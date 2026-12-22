//! Safe shader-cache deletion and shell shortcuts.
//!
//! The only directory this module deletes is `<root>/cache`, and only when that
//! path is a real direct child of the install root. `data` and `data/7952987A`
//! (saves) are never the deletion target.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

/// Session log prefix so files sort together and stay easy to spot in `logs\`.
const PLAY_LOG_PREFIX: &str = "vectraseco-play-";
const PREPARE_LOG_PREFIX: &str = "vectraseco-prepare-";
const LEGACY_PLAY_LOG_PREFIX: &str = "olyport-play-";
const LEGACY_PREPARE_LOG_PREFIX: &str = "olyport-prepare-";
const PLAY_LOG_SUFFIX: &str = ".log";
const LEGACY_PLAY_LOG: &str = "play.log";

/// Bytes in `<root>/cache`. A missing folder is `0`. Junctions and any path that
/// is not the real cache directory are rejected, same as deletion.
pub fn get_cache_size(root: &Path) -> Result<u64> {
    let target = root.join("cache");
    if !target.exists() {
        return Ok(0);
    }
    validate_cache_target(root, &target)?;
    directory_bytes(&target)
}

/// Writes a whole file or leaves the old one: a full disk or a crash never
/// leaves half a file of settings.
pub fn write_atomic(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let partial = path.with_file_name(name);
    let written = std::fs::write(&partial, bytes).and_then(|()| std::fs::rename(&partial, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// Delete `<root>/cache` and return the bytes counted before removal.
pub fn clear_shader_cache(root: &Path) -> Result<u64> {
    let target = root.join("cache");
    validate_cache_target(root, &target)?;
    // What an interrupted run left.
    let doomed = root.join("cache-clearing");
    if doomed.exists() {
        std::fs::remove_dir_all(&doomed).context("file_in_use")?;
    }
    if !target.exists() {
        return Ok(0);
    }
    let freed = directory_bytes(&target)?;
    // Windows refuses to rename a folder with a file open in it, so a cache in
    // use is refused whole, not half deleted.
    std::fs::rename(&target, &doomed).context("file_in_use")?;
    std::fs::remove_dir_all(&doomed).context("file_in_use")?;
    Ok(freed)
}

pub fn open_root_folder(root: &Path) -> Result<()> {
    open_shell(root)
}

pub fn user_env_path(root: &Path) -> PathBuf {
    root.join("user.env")
}

pub fn user_env_present(root: &Path) -> bool {
    user_env_path(root).is_file()
}

pub fn open_user_env(root: &Path) -> Result<()> {
    let path = user_env_path(root);
    if !path.is_file() {
        bail!("no_user_env");
    }
    open_shell(&path)
}

/// Newest `vectraseco-logs-*.zip` under `logs\`, then the install root.
pub fn latest_logs_zip(root: &Path) -> Option<PathBuf> {
    newest_zip(&root.join("logs")).or_else(|| newest_zip(root))
}

pub fn open_and_select(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        let child = Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()
            .with_context(|| format!("não foi possível mostrar {}", path.display()))?;
        drop(child);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        if let Some(parent) = path.parent() {
            open_shell(parent)
        } else {
            open_shell(path)
        }
    }
}

fn newest_zip(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !(lower.starts_with("vectraseco-logs-") || lower.starts_with("olyport-logs-"))
            || !lower.ends_with(".zip") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        if best.as_ref().is_none_or(|(time, _)| modified >= *time) {
            best = Some((modified, path));
        }
    }
    best.map(|(_, path)| path)
}

pub fn run_zip_logs(root: &Path) -> Result<PathBuf> {
    let runtime =
        crate::runner::resolve_runtime(root).ok_or_else(|| anyhow::anyhow!("missing_runtime"))?;
    let mut cmd = Command::new(&runtime);
    cmd.arg("zip-logs").current_dir(root);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().with_context(|| {
        format!(
            "não foi possível executar zip-logs em {}",
            runtime.display()
        )
    })?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        eprintln!("zip-logs: {text}");
        let last = text.lines().rev().find(|line| !line.trim().is_empty());
        match last {
            Some(line) => bail!("zip-logs: {}", line.trim()),
            None => bail!("zip_logs_failed"),
        }
    }
    latest_logs_zip(root).ok_or_else(|| anyhow::anyhow!("zip_logs_missing"))
}

/// Next session log under `logs_dir`: `vectraseco-play-YYYYMMDD-HHMMSS.log`.
pub fn next_play_log_path(logs_dir: &Path) -> PathBuf {
    next_stamped_log(logs_dir, PLAY_LOG_PREFIX)
}

/// Next prepare-shaders log: `vectraseco-prepare-YYYYMMDD-HHMMSS.log`.
pub fn next_prepare_log_path(logs_dir: &Path) -> PathBuf {
    next_stamped_log(logs_dir, PREPARE_LOG_PREFIX)
}

fn next_stamped_log(logs_dir: &Path, prefix: &str) -> PathBuf {
    let stamp = unix_utc_stamp(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    );
    let first = logs_dir.join(stamped_log_file_name(prefix, &stamp, 0));
    if !first.exists() {
        return first;
    }
    for n in 1u32.. {
        let candidate = logs_dir.join(stamped_log_file_name(prefix, &stamp, n));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("the finite directory cannot contain every u32 suffix")
}

/// Newest session log in `<root>/logs`, including a leftover `play.log`.
pub fn latest_play_log(root: &Path) -> Option<PathBuf> {
    newest_in(&root.join("logs"))
}

/// Open the newest session log: Play's (or a legacy `play.log`) or the
/// shader preparation's, so a failure of either is what shows.
pub fn open_play_log(root: &Path) -> Result<()> {
    let prepare = std::fs::read_dir(root.join("logs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            (name.starts_with(PREPARE_LOG_PREFIX) || name.starts_with(LEGACY_PREPARE_LOG_PREFIX))
                && name.ends_with(PLAY_LOG_SUFFIX)
        })
        .map(|entry| entry.path());
    let modified = |path: &PathBuf| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let Some(log) = latest_play_log(root)
        .into_iter()
        .chain(prepare)
        .max_by_key(|path| modified(path))
    else {
        bail!("no_log");
    };
    open_shell(&log)
}

pub fn open_log_named(root: &Path, name: &str) -> Result<()> {
    if name.contains('/') || name.contains('\\') || name.contains("..") || !name.to_ascii_lowercase().ends_with(".log") {
        bail!("invalid_log");
    }
    let path = root.join("logs").join(name);
    if !path.is_file() {
        bail!("no_log");
    }
    open_shell(&path)
}

pub(crate) fn latest_play_log_path(root: &Path) -> Option<PathBuf> {
    latest_play_log(root)
}

pub(crate) fn is_play_log_name(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower == LEGACY_PLAY_LOG
        || ((lower.starts_with(PLAY_LOG_PREFIX) || lower.starts_with(LEGACY_PLAY_LOG_PREFIX))
            && lower.ends_with(PLAY_LOG_SUFFIX))
}

#[cfg(test)]
fn play_log_file_name(stamp: &str, n: u32) -> String {
    stamped_log_file_name(PLAY_LOG_PREFIX, stamp, n)
}

fn stamped_log_file_name(prefix: &str, stamp: &str, n: u32) -> String {
    if n == 0 {
        format!("{prefix}{stamp}{PLAY_LOG_SUFFIX}")
    } else {
        format!("{prefix}{stamp}-{n}{PLAY_LOG_SUFFIX}")
    }
}

pub(crate) fn unix_utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i32;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    let (year, month, day) = civil_from_unix_days(days);
    format!("{year:04}{month:02}{day:02}-{hour:02}{min:02}{sec:02}")
}

/// Civil date from days since 1970-01-01 (Howard Hinnant).
fn civil_from_unix_days(z: i32) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i32 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn newest_in(logs: &Path) -> Option<PathBuf> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    let entries = std::fs::read_dir(logs).ok()?;
    for entry in entries.flatten() {
        if !is_play_log_name(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        if best.as_ref().is_none_or(|(time, _)| modified >= *time) {
            best = Some((modified, path));
        }
    }
    best.map(|(_, path)| path)
}

fn validate_cache_target(root: &Path, target: &Path) -> Result<()> {
    if target.file_name() != Some(OsStr::new("cache")) {
        bail!(
            "recusando exclusão de {}: o alvo precisa se chamar cache, nunca data nem 7952987A",
            target.display()
        );
    }

    let root_canon = std::fs::canonicalize(root)
        .with_context(|| format!("raiz do launcher inexistente: {}", root.display()))?;

    if !target.exists() {
        let parent = target.parent().context("cache sem pasta pai")?;
        let parent_canon = std::fs::canonicalize(parent)
            .with_context(|| format!("pasta pai inexistente: {}", parent.display()))?;
        if parent_canon != root_canon {
            bail!("cache não é filho direto da raiz");
        }
        return Ok(());
    }

    refuse_reparse(target)?;

    let target_canon = std::fs::canonicalize(target)
        .with_context(|| format!("não foi possível canonizar {}", target.display()))?;
    if target_canon.file_name() != Some(OsStr::new("cache")) {
        bail!(
            "recusando exclusão: {} resolve para {}",
            target.display(),
            target_canon.display()
        );
    }
    let parent = target_canon.parent().context("cache canônico sem pai")?;
    if parent != root_canon {
        bail!("cache não é filho direto da raiz");
    }

    let data = root_canon.join("data");
    let save = data.join("7952987A");
    if overlaps_protected(&target_canon, &data)? {
        bail!("recusando exclusão da pasta data");
    }
    if overlaps_protected(&target_canon, &save)? {
        bail!("recusando exclusão de 7952987A");
    }
    Ok(())
}

fn overlaps_protected(target: &Path, protected: &Path) -> Result<bool> {
    let protected = if protected.exists() {
        std::fs::canonicalize(protected)?
    } else {
        protected.to_path_buf()
    };
    Ok(target == protected || target.starts_with(&protected) || protected.starts_with(target))
}

/// Junctions and symlinks can alias `cache` onto `data` or `7952987A`.
#[cfg(windows)]
fn refuse_reparse(path: &Path) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    let meta = std::fs::symlink_metadata(path)
        .with_context(|| format!("não foi possível inspecionar {}", path.display()))?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        bail!(
            "recusando exclusão: {} é um link e pode apontar para data ou 7952987A",
            path.display()
        );
    }
    Ok(())
}

#[cfg(not(windows))]
fn refuse_reparse(path: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(path)
        .with_context(|| format!("não foi possível inspecionar {}", path.display()))?;
    if meta.file_type().is_symlink() {
        bail!(
            "recusando exclusão: {} é um link e pode apontar para data ou 7952987A",
            path.display()
        );
    }
    Ok(())
}

fn directory_bytes(path: &Path) -> Result<u64> {
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)
            .with_context(|| format!("não foi possível listar {}", dir.display()))?
        {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if file_type.is_file() {
                total = total.saturating_add(entry.metadata()?.len());
            }
        }
    }
    Ok(total)
}

/// Whether `url` is a web address to hand to the browser: `http` or `https`,
/// with no space, control character or quote in it.
pub(crate) fn is_web_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|rest| {
        !rest.is_empty() && !url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"')
    })
}

/// Opens a file or a web address with its default program. Never through
/// `cmd /C start`: there an `&` in `target` begins another command.
#[cfg(windows)]
pub(crate) fn shell_open(target: &str) -> Result<()> {
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let wide: Vec<u16> = target.encode_utf16().chain([0]).collect();
    // A thread of its own: shell handlers want COM, in this mode.
    let code = std::thread::spawn(move || {
        // SAFETY: `wide` ends in 0 and outlives the call; COM is left only
        // if it was entered.
        unsafe {
            let com = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            let code = ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            ) as isize;
            if com >= 0 {
                CoUninitialize();
            }
            code
        }
    })
    .join()
    .map_err(|_| anyhow::anyhow!("open_failed"))?;
    // Up to 32 is an error code.
    if code <= 32 {
        bail!("open_failed:{code}");
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn shell_open(target: &str) -> Result<()> {
    drop(Command::new("xdg-open").arg(target).spawn()?);
    Ok(())
}

pub(crate) fn open_shell(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        if path.is_dir() {
            let child = Command::new("explorer")
                .arg(path)
                .spawn()
                .with_context(|| format!("não foi possível abrir {}", path.display()))?;
            drop(child);
            return Ok(());
        }
        let text = path
            .to_str()
            .context("o caminho não é UTF-8 e não pode ser aberto")?;
        shell_open(text).with_context(|| format!("não foi possível abrir {}", path.display()))
    }
    #[cfg(not(windows))]
    {
        let child = Command::new("xdg-open")
            .arg(path)
            .spawn()
            .with_context(|| format!("não foi possível abrir {}", path.display()))?;
        drop(child);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("vectraseco-launcher-{label}-{}", std::process::id()));
            let _ = std::fs::remove_dir(path.join("cache"));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir(self.0.join("cache"));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn clear_shader_cache_removes_cache_and_keeps_saves() {
        let scratch = Scratch::new("clear");
        let shader = scratch.0.join("cache").join("shaders");
        std::fs::create_dir_all(&shader).unwrap();
        std::fs::write(shader.join("a.bin"), [1, 2, 3, 4]).unwrap();
        let save = scratch.0.join("data").join("7952987A");
        std::fs::create_dir_all(&save).unwrap();
        std::fs::write(save.join("save.dat"), b"keep").unwrap();

        assert_eq!(get_cache_size(&scratch.0).unwrap(), 4);
        let freed = clear_shader_cache(&scratch.0).unwrap();
        assert_eq!(freed, 4);
        assert_eq!(get_cache_size(&scratch.0).unwrap(), 0);
        assert!(!scratch.0.join("cache").exists());
        assert_eq!(std::fs::read(save.join("save.dat")).unwrap(), b"keep");
    }

    #[test]
    fn missing_cache_is_a_no_op() {
        let scratch = Scratch::new("empty-cache");
        let save = scratch.0.join("data").join("7952987A");
        std::fs::create_dir_all(&save).unwrap();
        std::fs::write(save.join("save.dat"), b"keep").unwrap();
        assert_eq!(get_cache_size(&scratch.0).unwrap(), 0);
        assert_eq!(clear_shader_cache(&scratch.0).unwrap(), 0);
        assert_eq!(std::fs::read(save.join("save.dat")).unwrap(), b"keep");
    }

    #[test]
    fn rejects_data_save_id_and_indirect_cache_paths() {
        let scratch = Scratch::new("reject");
        std::fs::create_dir_all(scratch.0.join("data").join("7952987A")).unwrap();
        std::fs::create_dir_all(scratch.0.join("cache")).unwrap();
        std::fs::create_dir_all(scratch.0.join("nested").join("cache")).unwrap();

        assert!(validate_cache_target(&scratch.0, &scratch.0.join("cache")).is_ok());
        assert!(validate_cache_target(&scratch.0, &scratch.0.join("data")).is_err());
        assert!(validate_cache_target(&scratch.0, &scratch.0.join("7952987A")).is_err());
        assert!(
            validate_cache_target(&scratch.0, &scratch.0.join("data").join("7952987A")).is_err()
        );
        assert!(
            validate_cache_target(&scratch.0, &scratch.0.join("nested").join("cache")).is_err()
        );
    }

    #[test]
    fn only_web_addresses_go_to_the_browser() {
        assert!(is_web_url("https://example.test/a?b=1&c=2#d"));
        assert!(is_web_url("http://example.test"));
        for bad in [
            "",
            "https://",
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\System32\\calc.exe",
            "javascript:alert(1)",
            "https://example.test/ & calc",
            "https://example.test/\"&calc",
            "https://example.test/\ncalc",
        ] {
            assert!(!is_web_url(bad), "{bad:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn refuses_cache_junction_pointing_at_saves() {
        let scratch = Scratch::new("junction");
        let save = scratch.0.join("data").join("7952987A");
        std::fs::create_dir_all(&save).unwrap();
        std::fs::write(save.join("save.dat"), b"keep").unwrap();
        let cache = scratch.0.join("cache");
        let status = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &cache.to_string_lossy(),
                &save.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(
            status.success(),
            "mklink /J deveria criar a junction de teste"
        );

        let error = clear_shader_cache(&scratch.0).expect_err("a junction não pode ser apagada");
        let message = error.to_string();
        assert!(
            message.contains("7952987A") || message.contains("link") || message.contains("data"),
            "{message}"
        );
        assert_eq!(std::fs::read(save.join("save.dat")).unwrap(), b"keep");
        assert!(cache.exists(), "a tentativa recusada não remove o link");
    }

    #[test]
    fn utc_stamp_is_compact_and_ordered() {
        assert_eq!(unix_utc_stamp(0), "19700101-000000");
        assert_eq!(unix_utc_stamp(1_700_000_000), "20231114-221320");
        assert!(unix_utc_stamp(1_700_000_000) < unix_utc_stamp(1_700_000_001));
    }

    #[test]
    fn session_log_names_carry_the_vectraseco_prefix() {
        assert_eq!(
            play_log_file_name("20261215-062215", 0),
            "vectraseco-play-20261215-062215.log"
        );
        assert_eq!(
            play_log_file_name("20261215-062215", 2),
            "vectraseco-play-20261215-062215-2.log"
        );
        assert!(is_play_log_name(OsStr::new(
            "vectraseco-play-20261215-062215.log"
        )));
        assert!(is_play_log_name(OsStr::new("play.log")));
        assert!(!is_play_log_name(OsStr::new("vectraseco-logs-1.zip")));
        assert!(!is_play_log_name(OsStr::new("stacks.TXT")));
    }

    #[test]
    fn next_play_log_avoids_replacing_an_existing_session() {
        let scratch = Scratch::new("play-log");
        let logs = scratch.0.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let first = next_play_log_path(&logs);
        std::fs::write(&first, b"keep").unwrap();
        let second = next_play_log_path(&logs);
        assert_ne!(first, second);
        assert!(is_play_log_name(first.file_name().unwrap()));
        assert!(is_play_log_name(second.file_name().unwrap()));
        assert_eq!(std::fs::read(&first).unwrap(), b"keep");
    }

    #[test]
    fn latest_play_log_prefers_the_newest_prefixed_file() {
        let scratch = Scratch::new("latest-log");
        let logs = scratch.0.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let legacy = logs.join("play.log");
        let older = logs.join("vectraseco-play-20260101-000000.log");
        let newer = logs.join("vectraseco-play-20261215-062215.log");
        std::fs::write(&legacy, b"old").unwrap();
        std::fs::write(&older, b"older").unwrap();
        std::fs::write(&newer, b"newer").unwrap();
        std::fs::write(logs.join("stacks.TXT"), b"no").unwrap();
        let file = std::fs::File::options().write(true).open(&legacy).unwrap();
        file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(10))
            .unwrap();
        let file = std::fs::File::options().write(true).open(&older).unwrap();
        file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(20))
            .unwrap();
        let file = std::fs::File::options().write(true).open(&newer).unwrap();
        file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(30))
            .unwrap();
        assert_eq!(latest_play_log(&scratch.0), Some(newer));
    }

    #[test]
    fn latest_logs_zip_prefers_logs_folder() {
        let scratch = Scratch::new("logszip");
        let logs = scratch.0.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let zip = logs.join("vectraseco-logs-1.zip");
        std::fs::write(&zip, b"zip").unwrap();
        std::fs::write(scratch.0.join("vectraseco-logs-0.zip"), b"old").unwrap();
        assert_eq!(latest_logs_zip(&scratch.0), Some(zip));
    }
}
