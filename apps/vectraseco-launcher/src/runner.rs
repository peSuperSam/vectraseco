//! Command line and environment for `vectraseco.exe run`.

use std::ffi::{OsStr, OsString};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result, anyhow};

use crate::config::{
    AntiLag, ConsoleProfile, DisplayMode, FpsCap, FrameGeneration, FrameGenerator, FsrFgVersion,
    LauncherConfig, PromptStyle, Upscaler, UpscalerScale,
};
pub use crate::process::runtime_is_running;

pub(crate) const RUNTIME_FILE: &str = "vectraseco.exe";
/// The runtime of a version from before the rename. It reads `OLYPORT_*` only.
pub(crate) const LEGACY_RUNTIME_FILE: &str = "olyport.exe";

/// Resolved spawn plan. Tests inspect this instead of a live [`Command`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedLaunch {
    pub program: PathBuf,
    pub current_dir: PathBuf,
    pub args: Vec<String>,
    pub env_remove: Vec<OsString>,
    pub env: Vec<(String, String)>,
    /// Lines for the top of the session log. Names only, never values.
    pub notes: Vec<String>,
}

/// `<root>\bin\vectraseco.exe`, then `<root>\vectraseco.exe`.
pub fn resolve_runtime(root: &Path) -> Option<PathBuf> {
    [RUNTIME_FILE, LEGACY_RUNTIME_FILE]
        .into_iter()
        .flat_map(|file| [root.join("bin").join(file), root.join(file)])
        .find(|path| path.is_file())
}

/// Renames `VSECO_*` to `OLYPORT_*` when `program` is the old runtime.
fn name_env_for(program: &Path, env: &mut [(String, String)]) {
    let legacy = program
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(LEGACY_RUNTIME_FILE));
    if !legacy {
        return;
    }
    for (name, _) in env {
        if let Some(suffix) = name.strip_prefix("VSECO_") {
            *name = format!("OLYPORT_{suffix}");
        }
    }
}

pub fn launch(root: &Path, game_dir: &Path, config: &LauncherConfig) -> Result<Child> {
    let prepared = prepare_launch(root, game_dir, config, std::env::vars_os())?;
    create_runtime_dirs(root)?;
    spawn_prepared(&prepared)
}

/// One Play with the choices most likely to start: no frame generation, no extra
/// shader optimisation or debug layer, no mods, and neither `user.env` nor
/// `user.ps1`. Nothing is saved.
pub fn launch_safe(root: &Path, game_dir: &Path, config: &LauncherConfig) -> Result<Child> {
    let prepared = prepare_safe(root, game_dir, config, std::env::vars_os())?;
    create_runtime_dirs(root)?;
    spawn_prepared(&prepared)
}

fn prepare_safe(
    root: &Path,
    game_dir: &Path,
    config: &LauncherConfig,
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<PreparedLaunch> {
    let program = resolve_runtime(root).ok_or_else(|| anyhow!("missing_runtime"))?;
    let safe = LauncherConfig {
        frame_generator: crate::config::FrameGenerator::Off,
        frame_generation: crate::config::FrameGeneration::Off,
        shader_opt_639: false,
        d3d12_debug: false,
        trainer: false,
        stream_budget_mb: None,
        ..config.clone()
    };
    let mut env = launch_env(root, &safe)?;
    env.retain(|(name, _)| name != "VSECO_NO_MODS");
    env.push(("VSECO_NO_MODS".to_owned(), "1".to_owned()));
    name_env_for(&program, &mut env);
    Ok(PreparedLaunch {
        program,
        current_dir: root.to_path_buf(),
        args: launch_args(game_dir, &safe)?,
        env_remove: keys_to_scrub(inherited),
        env,
        notes: vec!["safe mode: user.env and user.ps1 left out".to_owned()],
    })
}

pub fn prepare_launch(
    root: &Path,
    game_dir: &Path,
    config: &LauncherConfig,
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<PreparedLaunch> {
    let program = resolve_runtime(root).ok_or_else(|| {
        anyhow!(
            "vectraseco.exe não encontrado em {} nem em {}",
            root.join("bin").join(RUNTIME_FILE).display(),
            root.join(RUNTIME_FILE).display()
        )
    })?;
    let mut env_remove = keys_to_scrub(inherited);
    let mut env = launch_env(root, config)?;
    let user = crate::user_env::load(root);
    crate::user_env::apply(&user.entries, &mut env, &mut env_remove);
    let mut notes = user.warnings;
    if !user.entries.is_empty() {
        let names: Vec<String> = user
            .entries
            .iter()
            .map(|entry| match entry.value {
                Some(_) => entry.name.clone(),
                None => format!("{} (removida)", entry.name),
            })
            .collect();
        notes.push(format!("user.env aplicado: {}", names.join(", ")));
    }
    // After user.env, as in `launch.ps1`.
    crate::user_env::run_script(root, &mut env, &mut env_remove, &mut notes);
    name_env_for(&program, &mut env);
    Ok(PreparedLaunch {
        program,
        current_dir: root.to_path_buf(),
        args: launch_args(game_dir, config)?,
        env_remove,
        env,
        notes,
    })
}

fn create_runtime_dirs(root: &Path) -> Result<()> {
    for name in ["cache", "data", "logs"] {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("não foi possível criar {}", dir.display()))?;
    }
    Ok(())
}

fn write_notes(log: &mut impl Write, notes: &[String]) {
    for note in notes {
        let _ = writeln!(log, "launcher       {note}");
    }
}

/// `prepare-shaders <game_dir> --prepare-mode fast`: translations only, no
/// window. The game makes its pipelines itself at the menu.
pub fn prepare_shaders_args(game_dir: &Path) -> Result<Vec<String>> {
    Ok(vec![
        "prepare-shaders".to_owned(),
        utf8_path(game_dir)?,
        "--prepare-mode".to_owned(),
        "fast".to_owned(),
    ])
}

pub fn progress_line(text: &str) -> Option<(u64, u64)> {
    let rest = text.trim().strip_prefix("PROGRESS ")?;
    let (done, total) = rest.split_whitespace().next()?.split_once('/')?;
    let done: u64 = done.parse().ok()?;
    let total: u64 = total.parse().ok()?;
    (total > 0).then_some((done.min(total), total))
}

pub fn prepared_summary(text: &str) -> Option<(u64, u64, u64)> {
    let report = text.trim().strip_prefix("prepared")?.trim_start();
    if report == "0/0 shaders (no shader containers found)" {
        return Some((0, 0, 0));
    }
    let (counts, rest) = report.split_once(" shaders (")?;
    let (prepared, total) = counts.split_once('/')?;
    let (_, rest) = rest.split_once(" cached, ")?;
    let (_, rest) = rest.split_once(" newly translated, ")?;
    let (pipelines, rest) = rest.split_once(" pipelines, ")?;
    let skipped: u64 = rest.strip_suffix(" skipped)")?.parse().ok()?;
    let prepared: u64 = prepared.parse().ok()?;
    let total: u64 = total.parse().ok()?;
    let pipelines: u64 = pipelines.parse().ok()?;
    (prepared.checked_add(skipped)? == total).then_some((prepared, total, pipelines))
}

/// Spawn `vectraseco.exe prepare-shaders` with Play's environment. Stdout is piped
/// for `PROGRESS` lines; stderr goes to `vectraseco-prepare-*.log`.
pub fn launch_prepare(
    root: &Path,
    game_dir: &Path,
    config: &LauncherConfig,
) -> Result<(Child, PathBuf)> {
    let prepared = prepare_launch(root, game_dir, config, std::env::vars_os())?;
    create_runtime_dirs(root)?;
    let log_path = crate::cache::next_prepare_log_path(&root.join("logs"));
    let mut cmd = Command::new(&prepared.program);
    cmd.current_dir(&prepared.current_dir);
    cmd.args(prepare_shaders_args(game_dir)?);
    for key in &prepared.env_remove {
        cmd.env_remove(key);
    }
    for (key, value) in &prepared.env {
        cmd.env(key, value);
    }
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("não foi possível criar {}", log_path.display()))?;
    write_notes(&mut log, &prepared.notes);
    let err = log
        .try_clone()
        .with_context(|| format!("não foi possível duplicar {}", log_path.display()))?;
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::from(err));
    detach(&mut cmd);
    let child = cmd
        .spawn()
        .with_context(|| format!("não foi possível iniciar {}", prepared.program.display()))?;
    // Keep `log` alive until the child owns stderr; drop after spawn.
    drop(log);
    Ok((child, log_path))
}

/// `run <game_scarlett_master.exe> --execute [--console ...] [--stream-budget MB] [-- -skipToIIS]`.
///
/// `--execute` is a boolean flag and never takes a value.
pub fn launch_args(game_dir: &Path, config: &LauncherConfig) -> Result<Vec<String>> {
    let mut args = vec![
        "run".to_owned(),
        utf8_path(&game_dir.join("game_scarlett_master.exe"))?,
        "--execute".to_owned(),
        "--console".to_owned(),
        match config.profile {
            ConsoleProfile::SeriesX => "series-x",
            ConsoleProfile::SeriesS => "series-s",
        }
        .to_owned(),
    ];
    if let Some(megabytes) = config.stream_budget_mb {
        args.push("--stream-budget".to_owned());
        args.push(megabytes.to_string());
    }
    if config.skip_intro {
        args.push("--".to_owned());
        args.push("-skipToIIS".to_owned());
    }
    Ok(args)
}

/// Inherited `OLYPORT_*` and `LARP_*` keys that must be removed before the profile is applied.
pub fn keys_to_scrub(inherited: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<OsString> {
    inherited
        .into_iter()
        .filter_map(|(key, _value)| is_managed_key(&key).then_some(key))
        .collect()
}

pub fn launch_env(root: &Path, config: &LauncherConfig) -> Result<Vec<(String, String)>> {
    let mut env = vec![
        (
            "VSECO_CACHE_DIR".to_owned(),
            utf8_path(&root.join("cache"))?,
        ),
        (
            "VSECO_DATA_DIR".to_owned(),
            utf8_path(&root.join("data"))?,
        ),
        (
            "VSECO_DLSS_PATH".to_owned(),
            utf8_path(&root.join("bin").join("dlss"))?,
        ),
        (
            "VSECO_FSR_PATH".to_owned(),
            utf8_path(&root.join("bin").join("fsr"))?,
        ),
        (
            "VSECO_SHADER_REPLACE".to_owned(),
            utf8_path(&root.join("bin").join("shader-replace"))?,
        ),
        (
            "VSECO_DISPLAY_MODE".to_owned(),
            match config.display_mode {
                DisplayMode::Borderless => "borderless",
                DisplayMode::Windowed => "windowed",
            }
            .to_owned(),
        ),
    ];
    env.push((
        "VSECO_FRAME_RATE".to_owned(),
        frame_rate(config.fps_cap).to_owned(),
    ));
    env.extend([
        (
            "VSECO_D3D12_DRED".to_owned(),
            flag(config.dred).to_owned(),
        ),
        (
            "VSECO_D3D12_DEBUG".to_owned(),
            flag(config.d3d12_debug).to_owned(),
        ),
        (
            "VSECO_SHADER_OPT".to_owned(),
            if config.shader_opt_639 { "639" } else { "127" }.to_owned(),
        ),
        (
            "VSECO_TRAINER".to_owned(),
            flag(config.trainer).to_owned(),
        ),
        (
            "VSECO_PROMPTS".to_owned(),
            match config.prompts {
                PromptStyle::Auto => "auto",
                PromptStyle::Keys => "keys",
                PromptStyle::Xbox => "xbox",
                PromptStyle::PlayStation => "playstation",
            }
            .to_owned(),
        ),
        (
            "VSECO_DS_TRIGGERS".to_owned(),
            flag(config.ds_triggers).to_owned(),
        ),
    ]);
    if config.language != "auto" && !config.language.trim().is_empty() {
        env.push((
            "VSECO_LANGUAGE".to_owned(),
            config.language.trim().to_owned(),
        ));
    }
    if let Some(value) = upscaler_value(config.upscaler) {
        env.push(("VSECO_UPSCALER".to_owned(), value.to_owned()));
    }
    if let Some(value) = upscaler_scale_value(config.upscaler_scale) {
        env.push(("VSECO_UPSCALER_SCALE".to_owned(), value.to_owned()));
    }
    if let Some(value) = frame_generator_value(config.frame_generator) {
        env.push(("VSECO_FRAME_GENERATOR".to_owned(), value.to_owned()));
    }
    if let Some(value) = frame_generation_value(config.frame_generation) {
        env.push(("VSECO_FRAME_GENERATION".to_owned(), value.to_owned()));
    }
    if let Some(value) = fsr_fg_version_value(config.fsr_fg_version) {
        env.push(("VSECO_FSR_FG_VERSION".to_owned(), value.to_owned()));
    }
    if let Some(value) = anti_lag_value(config.anti_lag) {
        env.push(("VSECO_ANTILAG2".to_owned(), value.to_owned()));
    }
    Ok(env)
}

fn spawn_prepared(prepared: &PreparedLaunch) -> Result<Child> {
    let mut cmd = Command::new(&prepared.program);
    // `controls.ini`, `locales\` and `logs\` resolve from the install root.
    cmd.current_dir(&prepared.current_dir);
    cmd.args(&prepared.args);
    for key in &prepared.env_remove {
        cmd.env_remove(key);
    }
    for (key, value) in &prepared.env {
        cmd.env(key, value);
    }
    attach_session_log(&mut cmd, &prepared.current_dir, &prepared.notes);
    detach(&mut cmd);
    cmd.spawn()
        .with_context(|| format!("não foi possível iniciar {}", prepared.program.display()))
}

fn attach_session_log(cmd: &mut Command, current_dir: &Path, notes: &[String]) {
    let logs = current_dir.join("logs");
    let path = crate::cache::next_play_log_path(&logs);
    let Ok(mut log) = OpenOptions::new().create(true).append(true).open(&path) else {
        return;
    };
    write_notes(&mut log, notes);
    let Ok(err) = log.try_clone() else {
        return;
    };
    cmd.stdout(Stdio::from(log));
    cmd.stderr(Stdio::from(err));
}

#[cfg(windows)]
fn detach(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
    // CREATE_NO_WINDOW is ignored with DETACHED_PROCESS. Redirected stdio
    // already owns the log; this just hides the empty console of a console exe.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn detach(_cmd: &mut Command) {}

fn is_managed_key(key: &OsStr) -> bool {
    let Some(text) = key.to_str() else {
        return false;
    };
    let text = text.to_ascii_uppercase();
    text.starts_with("VSECO_") || text.starts_with("OLYPORT_") || text.starts_with("LARP_")
}

fn frame_rate(cap: FpsCap) -> &'static str {
    match cap {
        // The title's own cap is often 30. 240 is the F10 ceiling and reads as unlocked.
        FpsCap::Unset => "240",
        FpsCap::Fps30 => "30",
        FpsCap::Fps40 => "40",
        FpsCap::Fps60 => "60",
    }
}

fn flag(on: bool) -> &'static str {
    if on { "1" } else { "0" }
}

fn upscaler_value(value: Upscaler) -> Option<&'static str> {
    match value {
        Upscaler::Auto => None,
        Upscaler::Off => Some("off"),
        Upscaler::Fsr => Some("fsr"),
        Upscaler::Dlss => Some("dlss"),
    }
}

fn upscaler_scale_value(value: UpscalerScale) -> Option<&'static str> {
    match value {
        UpscalerScale::Auto => None,
        UpscalerScale::Native => Some("native"),
        UpscalerScale::UltraQuality => Some("ultra quality"),
        UpscalerScale::Quality => Some("quality"),
        UpscalerScale::Balanced => Some("balanced"),
        UpscalerScale::Performance => Some("performance"),
    }
}

fn frame_generator_value(value: FrameGenerator) -> Option<&'static str> {
    match value {
        FrameGenerator::Auto => None,
        FrameGenerator::Off => Some("off"),
        FrameGenerator::Fsr => Some("fsr"),
        FrameGenerator::Dlss => Some("dlss"),
        FrameGenerator::Mvfg => Some("mvfg"),
    }
}

fn frame_generation_value(value: FrameGeneration) -> Option<&'static str> {
    match value {
        FrameGeneration::Auto => None,
        FrameGeneration::Off => Some("off"),
        FrameGeneration::X2 => Some("2x"),
        FrameGeneration::X3 => Some("3x"),
        FrameGeneration::X4 => Some("4x"),
    }
}

fn fsr_fg_version_value(value: FsrFgVersion) -> Option<&'static str> {
    match value {
        FsrFgVersion::Default => None,
        FsrFgVersion::V31 => Some("3.1"),
        FsrFgVersion::V40 => Some("4.0"),
    }
}

fn anti_lag_value(value: AntiLag) -> Option<&'static str> {
    match value {
        AntiLag::Auto => None,
        AntiLag::On => Some("1"),
        AntiLag::Off => Some("0"),
    }
}

fn utf8_path(path: &Path) -> Result<String> {
    path.to_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow!("path_not_utf8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("vectraseco-launcher-{label}-{}", std::process::id()));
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
    fn the_old_runtime_is_given_the_names_it_reads() {
        let mut env = vec![("VSECO_ROOT".to_owned(), "r".to_owned())];
        name_env_for(Path::new("bin/vectraseco.exe"), &mut env);
        assert_eq!(env[0].0, "VSECO_ROOT");
        name_env_for(Path::new("bin/olyport.exe"), &mut env);
        assert_eq!(env[0].0, "OLYPORT_ROOT");
    }

    #[test]
    fn series_s_skip_intro_args_keep_execute_as_a_flag() {
        let game = Path::new(r"D:\Games\Title");
        let config = LauncherConfig {
            profile: ConsoleProfile::SeriesS,
            skip_intro: true,
            stream_budget_mb: Some(3977),
            ..LauncherConfig::default()
        };
        let args = launch_args(game, &config).unwrap();
        let exe = game
            .join("game_scarlett_master.exe")
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            args,
            vec![
                "run".to_owned(),
                exe,
                "--execute".to_owned(),
                "--console".to_owned(),
                "series-s".to_owned(),
                "--stream-budget".to_owned(),
                "3977".to_owned(),
                "--".to_owned(),
                "-skipToIIS".to_owned(),
            ]
        );
        let execute = args.iter().position(|arg| arg == "--execute").unwrap();
        assert_ne!(args[execute + 1], "1");
        assert_eq!(args.iter().filter(|arg| *arg == "--execute").count(), 1);
    }

    #[test]
    fn prepare_shaders_args_are_headless_fast() {
        let game = Path::new(r"D:\Games\Title");
        assert_eq!(
            prepare_shaders_args(game).unwrap(),
            vec![
                "prepare-shaders".to_owned(),
                game.to_str().unwrap().to_owned(),
                "--prepare-mode".to_owned(),
                "fast".to_owned(),
            ]
        );
    }

    #[test]
    fn progress_and_summary_match_the_runtime_contract() {
        assert_eq!(progress_line("PROGRESS 64/129"), Some((64, 129)));
        assert_eq!(progress_line("PROGRESS 129/129 extra"), Some((129, 129)));
        assert!(progress_line("containers   scanning").is_none());
        assert_eq!(
            prepared_summary("prepared     0/0 shaders (no shader containers found)"),
            Some((0, 0, 0))
        );
        assert_eq!(
            prepared_summary(
                "prepared     10/12 shaders (8 cached, 2 newly translated, 9 pipelines, 2 skipped)"
            ),
            Some((10, 12, 9))
        );
        assert!(
            prepared_summary(
                "prepared     10/12 shaders (8 cached, 2 newly translated, 9 pipelines, 1 skipped)"
            )
            .is_none()
        );
    }

    #[test]
    fn series_x_without_skip_or_budget() {
        let game = Path::new(r"D:\Games\Title");
        let config = LauncherConfig {
            profile: ConsoleProfile::SeriesX,
            skip_intro: false,
            stream_budget_mb: None,
            ..LauncherConfig::default()
        };
        let args = launch_args(game, &config).unwrap();
        assert_eq!(
            args,
            vec![
                "run".to_owned(),
                game.join("game_scarlett_master.exe")
                    .to_str()
                    .unwrap()
                    .to_owned(),
                "--execute".to_owned(),
                "--console".to_owned(),
                "series-x".to_owned(),
            ]
        );
    }

    #[test]
    fn scrub_then_inject_drops_stale_larp_and_vectraseco_keys() {
        let root = Path::new(r"C:\VectraSeco");
        let config = LauncherConfig {
            fps_cap: FpsCap::Unset,
            shader_opt_639: false,
            display_mode: DisplayMode::Windowed,
            dred: true,
            d3d12_debug: false,
            trainer: true,
            prompts: PromptStyle::PlayStation,
            ds_triggers: false,
            ..LauncherConfig::default()
        };
        let inherited = [
            (OsString::from("LARP_SHADER_OPT"), OsString::from("1")),
            (OsString::from("larp_cache_dir"), OsString::from(r"C:\old")),
            (OsString::from("VSECO_FRAME_RATE"), OsString::from("15")),
            (
                OsString::from("VSECO_DISPLAY_MODE"),
                OsString::from("borderless"),
            ),
            (OsString::from("PATH"), OsString::from(r"C:\Windows")),
            (OsString::from("LARPX"), OsString::from("keep")),
        ];
        let removed = keys_to_scrub(inherited);
        assert!(removed.iter().any(|key| key == "LARP_SHADER_OPT"));
        assert!(removed.iter().any(|key| key == "larp_cache_dir"));
        assert!(removed.iter().any(|key| key == "VSECO_FRAME_RATE"));
        assert!(removed.iter().any(|key| key == "VSECO_DISPLAY_MODE"));
        assert!(!removed.iter().any(|key| key == "PATH"));
        assert!(!removed.iter().any(|key| key == "LARPX"));

        let env = launch_env(root, &config).unwrap();
        let value = |name: &str| {
            env.iter()
                .find(|(key, _)| key == name)
                .map(|(_, item)| item.as_str())
        };
        assert_eq!(value("VSECO_DISPLAY_MODE"), Some("windowed"));
        assert_eq!(value("VSECO_SHADER_OPT"), Some("127"));
        assert_eq!(value("VSECO_D3D12_DRED"), Some("1"));
        assert_eq!(value("VSECO_D3D12_DEBUG"), Some("0"));
        assert_eq!(value("VSECO_TRAINER"), Some("1"));
        assert_eq!(value("VSECO_PROMPTS"), Some("playstation"));
        assert_eq!(value("VSECO_DS_TRIGGERS"), Some("0"));
        assert_eq!(value("VSECO_FRAME_RATE"), Some("240"));
        assert!(env.iter().all(|(key, _)| !key.starts_with("LARP_")));
        assert_eq!(value("VSECO_CACHE_DIR"), root.join("cache").to_str());
        assert_eq!(value("VSECO_DATA_DIR"), root.join("data").to_str());
        assert_eq!(
            value("VSECO_DLSS_PATH"),
            root.join("bin").join("dlss").to_str()
        );
        assert_eq!(
            value("VSECO_FSR_PATH"),
            root.join("bin").join("fsr").to_str()
        );
        assert_eq!(
            value("VSECO_SHADER_REPLACE"),
            root.join("bin").join("shader-replace").to_str()
        );
        assert!(value("VSECO_LANGUAGE").is_none());
        assert!(value("VSECO_UPSCALER").is_none());
        assert!(value("VSECO_ANTILAG2").is_none());
    }

    #[test]
    fn picture_overrides_and_language_are_injected_when_set() {
        let root = Path::new(r"C:\VectraSeco");
        let config = LauncherConfig {
            language: "pt-BR".to_owned(),
            upscaler: Upscaler::Fsr,
            upscaler_scale: UpscalerScale::Quality,
            frame_generator: FrameGenerator::Fsr,
            frame_generation: FrameGeneration::X2,
            fsr_fg_version: FsrFgVersion::V31,
            anti_lag: AntiLag::On,
            ..LauncherConfig::default()
        };
        let env = launch_env(root, &config).unwrap();
        let value = |name: &str| {
            env.iter()
                .find(|(key, _)| key == name)
                .map(|(_, item)| item.as_str())
        };
        assert_eq!(value("VSECO_LANGUAGE"), Some("pt-BR"));
        assert_eq!(value("VSECO_UPSCALER"), Some("fsr"));
        assert_eq!(value("VSECO_UPSCALER_SCALE"), Some("quality"));
        assert_eq!(value("VSECO_FRAME_GENERATOR"), Some("fsr"));
        assert_eq!(value("VSECO_FRAME_GENERATION"), Some("2x"));
        assert_eq!(value("VSECO_FSR_FG_VERSION"), Some("3.1"));
        assert_eq!(value("VSECO_ANTILAG2"), Some("1"));
    }

    #[test]
    fn frame_rate_is_240_when_unlimited_and_set_when_capped() {
        let root = Path::new(r"C:\VectraSeco");
        let unlimited = launch_env(root, &LauncherConfig::default()).unwrap();
        assert!(
            unlimited
                .iter()
                .any(|(key, value)| key == "VSECO_FRAME_RATE" && value == "240")
        );
        assert!(
            unlimited
                .iter()
                .any(|(key, value)| key == "VSECO_SHADER_OPT" && value == "639")
        );

        let capped = LauncherConfig {
            fps_cap: FpsCap::Fps40,
            ..LauncherConfig::default()
        };
        let env = launch_env(root, &capped).unwrap();
        assert!(
            env.iter()
                .any(|(key, value)| key == "VSECO_FRAME_RATE" && value == "40")
        );
    }

    #[test]
    fn runtime_is_running_is_false_without_a_process() {
        let scratch = Scratch::new("running");
        assert!(!runtime_is_running(&scratch.0, None));
        assert!(!runtime_is_running(&scratch.0, Some(u32::MAX)));
    }

    #[test]
    fn runtime_prefers_bin_then_falls_back_to_root() {
        let scratch = Scratch::new("runtime");
        assert!(resolve_runtime(&scratch.0).is_none());

        let at_root = scratch.0.join("vectraseco.exe");
        std::fs::write(&at_root, b"root").unwrap();
        assert_eq!(resolve_runtime(&scratch.0), Some(at_root));

        let in_bin = scratch.0.join("bin").join("vectraseco.exe");
        std::fs::create_dir_all(in_bin.parent().unwrap()).unwrap();
        std::fs::write(&in_bin, b"bin").unwrap();
        assert_eq!(resolve_runtime(&scratch.0), Some(in_bin));
    }

    #[test]
    fn prepare_applies_user_env_after_the_profile() {
        let scratch = Scratch::new("userenv");
        let in_bin = scratch.0.join("bin").join("vectraseco.exe");
        std::fs::create_dir_all(in_bin.parent().unwrap()).unwrap();
        std::fs::write(&in_bin, b"bin").unwrap();
        std::fs::write(
            scratch.0.join("user.env"),
            "VSECO_SHADER_OPT=127\nVSECO_DS_TRIGGERS=\nsecret\n",
        )
        .unwrap();

        let prepared = prepare_launch(
            &scratch.0,
            Path::new(r"D:\Games\Title"),
            &LauncherConfig::default(),
            [(OsString::from("LARP_TRAINER"), OsString::from("0"))],
        )
        .unwrap();
        let value = |name: &str| {
            prepared
                .env
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, item)| item.as_str())
        };
        assert_eq!(value("VSECO_SHADER_OPT"), Some("127"));
        assert_eq!(value("VSECO_DS_TRIGGERS"), None);
        assert!(prepared.env_remove.iter().any(|key| key == "LARP_TRAINER"));
        assert!(
            prepared
                .env_remove
                .iter()
                .any(|key| key == "VSECO_DS_TRIGGERS")
        );
        assert_eq!(prepared.notes.len(), 2);
        assert!(prepared.notes[1].contains("VSECO_SHADER_OPT"));
        assert!(!prepared.notes.iter().any(|note| note.contains("127")));

        create_runtime_dirs(&scratch.0).unwrap();
        for name in ["cache", "data", "logs"] {
            assert!(scratch.0.join(name).is_dir());
        }
    }

    #[test]
    fn prepare_sets_current_dir_to_the_install_root() {
        let scratch = Scratch::new("prepare");
        let in_bin = scratch.0.join("bin").join("vectraseco.exe");
        std::fs::create_dir_all(in_bin.parent().unwrap()).unwrap();
        std::fs::write(&in_bin, b"bin").unwrap();

        let prepared = prepare_launch(
            &scratch.0,
            Path::new(r"D:\Games\Title"),
            &LauncherConfig::default(),
            std::iter::empty::<(OsString, OsString)>(),
        )
        .unwrap();
        assert_eq!(prepared.current_dir, scratch.0);
        assert_eq!(prepared.program, in_bin);
        assert!(prepared.args.iter().any(|arg| arg == "--execute"));
        assert_eq!(
            prepared
                .args
                .get(
                    prepared
                        .args
                        .iter()
                        .position(|arg| arg == "--execute")
                        .unwrap()
                        + 1
                )
                .map(String::as_str),
            Some("--console")
        );
    }
}
