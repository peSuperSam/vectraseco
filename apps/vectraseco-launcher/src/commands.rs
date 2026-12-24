//! Tauri commands over the existing launcher modules.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::config::{LauncherConfig, game_is_ready, read_game_dir, write_game_dir};
use crate::runner;
use crate::updater::{self, DOCS_URL, FLUXER_URL, GITHUB_ORG_URL, GITHUB_REPO_URL, KOFI_URL};

pub struct LauncherState {
    pub root: PathBuf,
    pub runtime_pid: Mutex<Option<u32>>,
    pub prepare_pid: Mutex<Option<u32>>,
    pub prepare_canceled: AtomicBool,
    /// An update is being installed: nothing else may start the runtime.
    pub installing: AtomicBool,
    /// A slow operation on the install folder or the saves is running. One at a
    /// time, and nothing starts the runtime meanwhile.
    pub working: AtomicBool,
    /// The ZIP a report is being made from, until it is written or given up.
    pub report_draft: Mutex<Option<PathBuf>>,
}

/// Holds [`LauncherState::working`] until dropped.
struct Working<'a>(&'a AtomicBool);

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn work(state: &LauncherState) -> Result<Working<'_>, String> {
    if state.working.swap(true, Ordering::AcqRel) {
        return Err("busy_operation".to_owned());
    }
    Ok(Working(&state.working))
}

/// For what would overwrite or delete files in use.
fn idle(state: &LauncherState) -> Result<(), String> {
    if playing(state) {
        return Err("already_running".to_owned());
    }
    if preparing(state) {
        return Err("already_preparing".to_owned());
    }
    if state.installing.load(Ordering::Acquire) {
        return Err("already_installing".to_owned());
    }
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct InitState {
    root: String,
    root_name: String,
    config: LauncherConfig,
    game_dir: Option<String>,
    game_name: Option<String>,
    game_ready: bool,
    runtime_ready: bool,
    play_block_reason: Option<String>,
    cache_bytes: u64,
    cache_error: Option<String>,
    version: String,
    github_url: Option<String>,
    github_org_url: Option<String>,
    kofi_url: Option<String>,
    docs_url: Option<String>,
    fluxer_url: Option<String>,
    updates_enabled: bool,
    status: String,
    status_detail: String,
    on_onedrive: bool,
    playing: bool,
    user_env: bool,
    host: crate::host::HostInfo,
}

#[derive(Serialize)]
pub(crate) struct GamePick {
    game_dir: String,
    game_name: String,
    game_ready: bool,
    on_onedrive: bool,
    play_block_reason: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct LaunchOutcome {
    post_launch: crate::config::PostLaunchAction,
    /// Something that did not stop Play but that the user should know.
    warning: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct CacheReport {
    freed_bytes: u64,
    cache_bytes: u64,
}

#[derive(Clone, Serialize)]
pub(crate) struct GameExited {
    exit_code: i32,
}

#[derive(Clone, Serialize)]
pub(crate) struct PrepareProgress {
    done: u64,
    total: u64,
}

#[derive(Clone, Serialize)]
pub(crate) struct PrepareDone {
    ok: bool,
    message: String,
}

#[tauri::command(async)]
pub fn init_state(state: tauri::State<'_, LauncherState>) -> InitState {
    let root = &state.root;
    let mut status = String::new();
    let mut status_detail = String::new();
    let config = LauncherConfig::load(root).unwrap_or_else(|error| {
        status = "invalid_config".to_owned();
        status_detail = error.to_string();
        LauncherConfig::default()
    });
    let game_dir = match read_game_dir(root) {
        Ok(dir) => dir,
        Err(error) => {
            status = "game_dir_read_error".to_owned();
            status_detail = error.to_string();
            None
        }
    };
    let (cache_bytes, cache_error) = match crate::cache::get_cache_size(root) {
        Ok(bytes) => (bytes, None),
        Err(error) => (0, Some(error.to_string())),
    };
    let game_ready = game_dir.as_deref().is_some_and(game_is_ready);
    let runtime_ready = runner::resolve_runtime(root).is_some();
    let playing = playing(&state);
    InitState {
        root: root.display().to_string(),
        root_name: folder_name(root),
        config,
        game_name: game_dir.as_deref().map(folder_name),
        on_onedrive: game_dir.as_deref().is_some_and(on_onedrive),
        play_block_reason: play_block_reason(root, game_dir.as_deref()),
        game_dir: game_dir.map(|dir| dir.display().to_string()),
        game_ready,
        runtime_ready,
        cache_bytes,
        cache_error,
        version: updater::CURRENT_VERSION.to_owned(),
        github_url: GITHUB_REPO_URL.map(str::to_owned),
        github_org_url: GITHUB_ORG_URL.map(str::to_owned),
        kofi_url: KOFI_URL.map(str::to_owned),
        docs_url: DOCS_URL.map(str::to_owned),
        fluxer_url: FLUXER_URL.map(str::to_owned),
        updates_enabled: !updater::RELEASE_SOURCES.is_empty(),
        status,
        status_detail,
        playing,
        user_env: crate::cache::user_env_present(root),
        host: crate::host::collect(),
    }
}

#[tauri::command]
pub fn save_config(
    state: tauri::State<'_, LauncherState>,
    config: LauncherConfig,
) -> Result<(), String> {
    config.save(&state.root).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn pick_game_dir(state: tauri::State<'_, LauncherState>) -> Result<Option<GamePick>, String> {
    let picked = rfd::FileDialog::new()
        .set_title("Pasta do jogo")
        .pick_folder();
    let Some(dir) = picked else {
        return Ok(None);
    };
    write_game_dir(&state.root, &dir).map_err(|error| error.to_string())?;
    Ok(Some(GamePick {
        game_name: folder_name(&dir),
        game_ready: game_is_ready(&dir),
        on_onedrive: on_onedrive(&dir),
        play_block_reason: play_block_reason(&state.root, Some(&dir)),
        game_dir: dir.display().to_string(),
    }))
}

#[tauri::command(async)]
pub fn launch_game(
    app: AppHandle,
    state: tauri::State<'_, LauncherState>,
    safe: Option<bool>,
    detailed: Option<bool>,
) -> Result<LaunchOutcome, String> {
    let safe = safe.unwrap_or(false);
    if playing(&state) {
        return Err("already_running".to_owned());
    }
    if preparing(&state) {
        return Err("already_preparing".to_owned());
    }
    if state.installing.load(Ordering::Acquire) {
        return Err("already_installing".to_owned());
    }
    let _working = work(&state)?;
    let mut config = LauncherConfig::load(&state.root).map_err(|error| error.to_string())?;
    // For this Play only: the log then says where a card that is lost stopped.
    config.dred |= detailed.unwrap_or(false);
    let game_dir = read_game_dir(&state.root)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "missing_game_dir".to_owned())?;
    if let Some(reason) = play_block_reason(&state.root, Some(&game_dir)) {
        return Err(reason);
    }
    // A copy of the saves first; a failed one does not stop Play.
    let mut warning = None;
    if let Err(error) = crate::saves::auto_backup(&state.root)
        && error.to_string() != "no_saves"
    {
        warning = Some("auto_backup_failed".to_owned());
    }
    if !logs_writable(&state.root) {
        warning = Some("no_session_log".to_owned());
    }
    let child =
        if safe {
            runner::launch_safe(&state.root, &game_dir, &config)
        } else {
            runner::launch(&state.root, &game_dir, &config)
        }
        .map_err(|error| error.to_string())?;
    crate::session::started(&state.root, safe);
    let pid = child.id();
    *state
        .runtime_pid
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(pid);
    watch_game_exit(app, child, pid);
    Ok(LaunchOutcome {
        post_launch: config.post_launch,
        warning,
    })
}

#[tauri::command]
pub fn game_status(state: tauri::State<'_, LauncherState>) -> bool {
    playing(&state)
}

/// Off the window's thread, like every command that walks or writes many
/// files: on it, Windows calls the window unresponsive.
#[tauri::command(async)]
pub fn clear_cache(state: tauri::State<'_, LauncherState>) -> Result<CacheReport, String> {
    let _working = work(&state)?;
    idle(&state)?;
    let freed_bytes =
        crate::cache::clear_shader_cache(&state.root).map_err(|error| error.to_string())?;
    let cache_bytes =
        crate::cache::get_cache_size(&state.root).map_err(|error| error.to_string())?;
    Ok(CacheReport {
        freed_bytes,
        cache_bytes,
    })
}

#[tauri::command]
pub fn open_paths(state: tauri::State<'_, LauncherState>, target: String) -> Result<(), String> {
    let opened = match target.as_str() {
        "folder" => crate::cache::open_root_folder(&state.root),
        "log" => crate::cache::open_play_log(&state.root),
        "user_env" => crate::cache::open_user_env(&state.root),
        _ => return Err(format!("unknown_shortcut:{target}")),
    };
    opened.map_err(|error| error.to_string())
}

#[tauri::command]
pub fn open_log(state: tauri::State<'_, LauncherState>, name: String) -> Result<(), String> {
    crate::cache::open_log_named(&state.root, &name).map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_backup(state: tauri::State<'_, LauncherState>, name: String) -> Result<(), String> {
    let _working = work(&state)?;
    crate::support::delete_backup(&state.root, &name).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn restore_backup(state: tauri::State<'_, LauncherState>, name: String) -> Result<(), String> {
    let _working = work(&state)?;
    idle(&state)?;
    crate::saves::restore(&state.root, &name).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn clean_old_versions(state: tauri::State<'_, LauncherState>) -> Result<(), String> {
    let _working = work(&state)?;
    crate::support::clean_old_versions(&state.root).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn clean_legacy_images(state: tauri::State<'_, LauncherState>) -> Result<u64, String> {
    let _working = work(&state)?;
    idle(&state)?;
    crate::support::clean_legacy_images(&state.root).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_external(url: String) -> Result<(), String> {
    if !crate::cache::is_web_url(&url) {
        return Err("invalid_url".to_owned());
    }
    crate::cache::shell_open(&url).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn list_profiles(state: tauri::State<'_, LauncherState>) -> Result<Vec<String>, String> {
    crate::profiles::names(&state.root).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_profile(state: tauri::State<'_, LauncherState>, name: String) -> Result<(), String> {
    crate::profiles::save(&state.root, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn apply_profile(state: tauri::State<'_, LauncherState>, name: String) -> Result<(), String> {
    crate::profiles::apply(&state.root, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_profile(state: tauri::State<'_, LauncherState>, name: String) -> Result<(), String> {
    crate::profiles::delete(&state.root, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn reset_config(state: tauri::State<'_, LauncherState>) -> Result<(), String> {
    crate::profiles::reset(&state.root).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_controls(state: tauri::State<'_, LauncherState>) -> Result<std::collections::BTreeMap<String, String>, String> {
    crate::controls::read(&state.root).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_controls(state: tauri::State<'_, LauncherState>, entries: std::collections::BTreeMap<String, String>) -> Result<(), String> {
    crate::controls::write(&state.root, &entries).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn last_session(state: tauri::State<'_, LauncherState>) -> Option<crate::session::Session> {
    crate::session::last(&state.root, playing(&state))
}

#[tauri::command]
pub fn rename_benchmark(state: tauri::State<'_, LauncherState>, time: String, name: String) -> Result<(), String> {
    crate::benchmarks::rename(&state.root, &time, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_benchmark(state: tauri::State<'_, LauncherState>, time: String) -> Result<(), String> {
    // The runtime appends to the same file.
    if playing(&state) {
        return Err("already_running".to_owned());
    }
    crate::benchmarks::delete(&state.root, &time).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn pick_background(state: tauri::State<'_, LauncherState>) -> Result<Option<String>, String> {
    let picked = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "webp"]).pick_file();
    if let Some(picture) = picked {
        crate::background::set(&state.root, &picture).map_err(|e| e.to_string())?;
    }
    Ok(crate::background::data_url(&state.root))
}

#[tauri::command]
pub fn read_background(state: tauri::State<'_, LauncherState>) -> Result<Option<String>, String> {
    Ok(crate::background::data_url(&state.root))
}

#[tauri::command]
pub fn clear_background(state: tauri::State<'_, LauncherState>) -> Result<(), String> {
    crate::background::clear(&state.root).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_user_env(state: tauri::State<'_, LauncherState>) -> Result<String, String> {
    crate::user_env::read_text(&state.root).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_user_env(state: tauri::State<'_, LauncherState>, text: String) -> Result<Vec<String>, String> {
    crate::user_env::write_text(&state.root, &text).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn open_link(kind: String) -> Result<(), String> {
    let (url, missing) = match kind.as_str() {
        "kofi" => (KOFI_URL, "kofi_soon"),
        "github" => (GITHUB_REPO_URL, "github_soon"),
        "github_org" => (GITHUB_ORG_URL, "github_soon"),
        "docs" => (DOCS_URL, "docs_soon"),
        "fluxer" => (FLUXER_URL, "fluxer_soon"),
        "dlss" => (Some(crate::support::DLSS_URL), "dlss_download_failed"),
        _ => return Err(format!("unknown_shortcut:{kind}")),
    };
    let Some(url) = url else {
        return Err(missing.to_owned());
    };
    crate::cache::shell_open(url).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn check_updates(app: AppHandle, state: tauri::State<'_, LauncherState>) {
    updater::spawn_update_check(state.root.clone(), app);
}

#[tauri::command]
pub fn read_update_source(state: tauri::State<'_, LauncherState>) -> Option<String> {
    updater::reserve_source(&state.root)
}

#[tauri::command]
pub fn save_update_source(state: tauri::State<'_, LauncherState>, url: String) -> Result<(), String> {
    updater::set_reserve_source(&state.root, &url).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn install_release(
    app: AppHandle,
    state: tauri::State<'_, LauncherState>,
    tag: String,
) -> Result<(), String> {
    if !updater::valid_tag(&tag) {
        return Err("invalid_tag".to_owned());
    }
    if playing(&state) {
        return Err("already_running".to_owned());
    }
    if preparing(&state) {
        return Err("already_preparing".to_owned());
    }
    let _working = work(&state)?;
    if state.installing.swap(true, Ordering::AcqRel) {
        return Err("already_installing".to_owned());
    }
    let handle = app.clone();
    updater::spawn_install(state.root.clone(), tag, app, move || {
        handle
            .state::<LauncherState>()
            .installing
            .store(false, Ordering::Release);
    });
    Ok(())
}

#[tauri::command]
pub fn get_benchmarks(
    state: tauri::State<'_, LauncherState>,
) -> Result<Vec<crate::benchmarks::BenchmarkRow>, String> {
    crate::benchmarks::load(&state.root).map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn zip_logs(state: tauri::State<'_, LauncherState>) -> Result<String, String> {
    let _working = work(&state)?;
    let path = crate::cache::run_zip_logs(&state.root).map_err(|error| error.to_string())?;
    crate::support::add_diagnostics(&state.root, &path, &pc_text()).map_err(|error| error.to_string())?;
    // Shown once complete, so nothing else has the zip open while it is written.
    let _ = crate::cache::open_and_select(&path);
    Ok(path.display().to_string())
}

fn pc_text() -> String {
    let host = crate::host::collect();
    format!(
        "launcher {}\nwindows {}\ncpu {}\ngpu {}\nram {} GB\nvram {} GB\n",
        env!("CARGO_PKG_VERSION"), host.os, host.cpu, host.gpu, host.ram_gb, host.vram_gb
    )
}

/// Drops the draft of a report, if there is one.
fn drop_draft(state: &LauncherState) {
    let draft = state.report_draft.lock().unwrap_or_else(|error| error.into_inner()).take();
    if let Some(path) = draft {
        let _ = std::fs::remove_file(path);
    }
}

/// Gathers what a report could hold, for the user to choose from.
#[tauri::command(async)]
pub fn draft_report(state: tauri::State<'_, LauncherState>) -> Result<Vec<crate::report::ReportFile>, String> {
    let _working = work(&state)?;
    drop_draft(&state);
    let path = crate::report::draft(&state.root).map_err(|error| error.to_string())?;
    let files = crate::report::files(&state.root, &path, &pc_text());
    *state.report_draft.lock().unwrap_or_else(|error| error.into_inner()) = Some(path);
    files.map_err(|error| error.to_string())
}

/// Writes the report's ZIP and shows it in Explorer.
#[tauri::command(async)]
pub fn make_report(
    state: tauri::State<'_, LauncherState>,
    files: Vec<String>,
    words: String,
) -> Result<crate::report::Report, String> {
    let _working = work(&state)?;
    let draft = state
        .report_draft
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
        .ok_or_else(|| "report_failed".to_owned())?;
    let (path, report) = crate::report::make(&state.root, &draft, &files, &pc_text(), &words)
        .map_err(|error| error.to_string())?;
    *state.report_draft.lock().unwrap_or_else(|error| error.into_inner()) = None;
    let _ = crate::cache::open_and_select(&path);
    Ok(report)
}

#[tauri::command(async)]
pub fn discard_report(state: tauri::State<'_, LauncherState>) {
    drop_draft(&state);
}

#[tauri::command(async)]
pub fn prepare_shaders(
    app: AppHandle,
    state: tauri::State<'_, LauncherState>,
) -> Result<(), String> {
    if playing(&state) {
        return Err("already_running".to_owned());
    }
    if preparing(&state) {
        return Err("already_preparing".to_owned());
    }
    if state.installing.load(Ordering::Acquire) {
        return Err("already_installing".to_owned());
    }
    let _working = work(&state)?;
    let config = LauncherConfig::load(&state.root).map_err(|error| error.to_string())?;
    let game_dir = read_game_dir(&state.root)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "missing_game_dir".to_owned())?;
    if let Some(reason) = play_block_reason(&state.root, Some(&game_dir)) {
        return Err(reason);
    }
    let (mut child, log_path) = runner::launch_prepare(&state.root, &game_dir, &config)
        .map_err(|error| error.to_string())?;
    state.prepare_canceled.store(false, Ordering::Release);
    let pid = child.id();
    *state
        .prepare_pid
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(pid);
    std::thread::spawn(move || {
        let mut last_summary = None;
        if let Some(stdout) = child.stdout.take() {
            let mut log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
                .ok();
            for line in std::io::BufRead::lines(std::io::BufReader::new(stdout)) {
                let Ok(line) = line else {
                    break;
                };
                if let Some(file) = log.as_mut() {
                    let _ = writeln!(file, "{line}");
                }
                if let Some((done, total)) = runner::progress_line(&line) {
                    let _ = app.emit("prepare-progress", PrepareProgress { done, total });
                }
                if let Some(summary) = runner::prepared_summary(&line) {
                    last_summary = Some(summary);
                }
            }
        }
        let code = match child.wait() {
            Ok(status) => status.code().unwrap_or(-1),
            Err(_) => -1,
        };
        let canceled = {
            let state = app.state::<LauncherState>();
            let mut slot = state
                .prepare_pid
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if *slot == Some(pid) {
                *slot = None;
            }
            state.prepare_canceled.swap(false, Ordering::AcqRel)
        };
        let (ok, message) = if canceled {
            (false, "prepare_canceled".to_owned())
        } else {
            match last_summary {
                Some((0, 0, _)) => (false, "no_shaders".to_owned()),
                Some((done, total, pipelines)) if code == 0 => (
                    true,
                    format!("{done}/{total} shaders, {pipelines} pipelines"),
                ),
                Some(_) => (false, format!("prepare_failed:{code}")),
                None if code == 0 => (false, "no_prepare_summary".to_owned()),
                None => (false, format!("prepare_failed:{code}")),
            }
        };
        let _ = app.emit("prepare-done", PrepareDone { ok, message });
    });
    Ok(())
}

#[tauri::command]
pub fn stop_prepare_shaders(state: tauri::State<'_, LauncherState>) -> Result<bool, String> {
    let pid = *state
        .prepare_pid
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let Some(pid) = pid else {
        return Ok(false);
    };
    state.prepare_canceled.store(true, Ordering::Release);
    let killed = terminate_pid(pid);
    if !killed {
        state.prepare_canceled.store(false, Ordering::Release);
    }
    Ok(killed)
}

#[cfg(windows)]
fn terminate_pid(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: handle is checked for null and always closed.
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let ok = TerminateProcess(handle, 1) != 0;
        CloseHandle(handle);
        ok
    }
}

#[cfg(not(windows))]
fn terminate_pid(_pid: u32) -> bool {
    false
}

#[tauri::command(async)]
pub fn support_info(state: tauri::State<'_, LauncherState>) -> crate::support::SupportInfo {
    crate::support::info(&state.root)
}

/// Off the window's thread: it starts `vectraseco.exe` and waits for it.
#[tauri::command(async)]
pub fn recommend(state: tauri::State<'_, LauncherState>, apply: bool) -> Result<String, String> {
    if apply && playing(&state) {
        return Err("already_running".to_owned());
    }
    let config = LauncherConfig::load(&state.root).map_err(|error| error.to_string())?;
    let game_dir = read_game_dir(&state.root)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "missing_game_dir".to_owned())?;
    crate::support::recommend(&state.root, &game_dir, &config, apply)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn backup_saves(state: tauri::State<'_, LauncherState>) -> Result<String, String> {
    let _working = work(&state)?;
    let path = crate::saves::backup(&state.root).map_err(|error| error.to_string())?;
    let _ = crate::cache::open_and_select(&path);
    Ok(path.display().to_string())
}

#[tauri::command(async)]
pub fn install_dlss(state: tauri::State<'_, LauncherState>) -> Result<(), String> {
    let _working = work(&state)?;
    let pid = state.runtime_pid.lock().ok().and_then(|g| *g);
    if crate::runner::runtime_is_running(&state.root, pid) {
        return Err("already_running".to_owned());
    }
    crate::support::install_dlss(&state.root).map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn import_dlss(state: tauri::State<'_, LauncherState>) -> Result<bool, String> {
    let _working = work(&state)?;
    let pid = state.runtime_pid.lock().ok().and_then(|g| *g);
    if crate::runner::runtime_is_running(&state.root, pid) {
        return Err("already_running".to_owned());
    }
    let Some(path) = rfd::FileDialog::new()
        .add_filter("nvngx_dlss.dll", &["dll"])
        .pick_file()
    else {
        return Ok(false);
    };
    crate::support::import_dlss(&state.root, &path).map_err(|error| error.to_string())?;
    Ok(true)
}

#[tauri::command]
pub fn apply_nv_profile(state: tauri::State<'_, LauncherState>) -> Result<(), String> {
    let runtime = crate::runner::resolve_runtime(&state.root)
        .ok_or_else(|| "missing_runtime".to_owned())?;
    launch_elevated_nv_profile(&runtime)
}

#[cfg(windows)]
fn launch_elevated_nv_profile(runtime: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let wide = |s: &OsStr| -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() };
    let verb = wide(OsStr::new("runas"));
    let file = wide(runtime.as_os_str());
    let params = wide(OsStr::new("nv-profile --mb 2048"));
    // SAFETY: all strings are NUL-terminated UTF-16 and live for the duration of the call.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            1,
        )
    };
    if (result as isize) <= 32 {
        return Err(format!("nv_profile_failed:{}", result as isize));
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_elevated_nv_profile(_runtime: &Path) -> Result<(), String> {
    Err("windows_only".to_owned())
}

fn watch_game_exit(app: AppHandle, mut child: std::process::Child, pid: u32) {
    std::thread::spawn(move || {
        let code = match child.wait() {
            Ok(status) => status.code().unwrap_or(-1),
            Err(_) => -1,
        };
        {
            let state = app.state::<LauncherState>();
            let mut slot = state
                .runtime_pid
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if *slot == Some(pid) {
                *slot = None;
            }
        }
        crate::session::ended(&app.state::<LauncherState>().root, code);
        let _ = app.emit("game-exited", GameExited { exit_code: code });
        if code != 0 {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }
    });
}

fn logs_writable(root: &Path) -> bool {
    let logs = root.join("logs");
    let probe = logs.join(".probe");
    let ok = std::fs::create_dir_all(&logs).is_ok() && std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

fn preparing(state: &LauncherState) -> bool {
    let pid = state
        .prepare_pid
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    pid.is_some_and(|id| runner::runtime_is_running(&state.root, Some(id)))
}

fn playing(state: &LauncherState) -> bool {
    let mut pid = state
        .runtime_pid
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let running = runner::runtime_is_running(&state.root, *pid);
    if !running {
        *pid = None;
    }
    running
}

/// Whether the processor has the instructions the game's own code uses (AVX2,
/// FMA, BMI) and the release's `vectraseco.exe` is built with (x86-64-v3,
/// `pack-release.ps1`). Without them both end at once with no message; the
/// launcher itself is built for any x86-64 processor, so that it can say so.
fn processor_runs_game() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("fma")
            && std::arch::is_x86_feature_detected!("f16c")
            && std::arch::is_x86_feature_detected!("bmi1")
            && std::arch::is_x86_feature_detected!("bmi2")
            && std::arch::is_x86_feature_detected!("lzcnt")
            && std::arch::is_x86_feature_detected!("movbe")
    }
    #[cfg(not(target_arch = "x86_64"))]
    false
}

fn play_block_reason(root: &Path, game_dir: Option<&Path>) -> Option<String> {
    if !processor_runs_game() {
        return Some("old_processor".to_owned());
    }
    let Some(dir) = game_dir else {
        return Some("missing_game_dir".to_owned());
    };
    if !game_is_ready(dir) {
        return Some("missing_game_exe".to_owned());
    }
    if runner::resolve_runtime(root).is_none() {
        return Some("missing_runtime".to_owned());
    }
    None
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn on_onedrive(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .to_ascii_lowercase()
            .contains("onedrive")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "vectraseco-launcher-cmd-{label}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn play_block_reason_uses_stable_codes() {
        let scratch = Scratch::new("block");
        assert_eq!(
            play_block_reason(&scratch.0, None).as_deref(),
            Some("missing_game_dir")
        );
        let game = scratch.0.join("game");
        std::fs::create_dir_all(&game).unwrap();
        assert_eq!(
            play_block_reason(&scratch.0, Some(&game)).as_deref(),
            Some("missing_game_exe")
        );
        std::fs::write(game.join("game_scarlett_master.exe"), b"exe").unwrap();
        assert_eq!(
            play_block_reason(&scratch.0, Some(&game)).as_deref(),
            Some("missing_runtime")
        );
    }
}
