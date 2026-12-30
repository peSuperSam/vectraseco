//! Install root, `game-dir.txt`, and `vectraseco-launcher.json`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Console profile passed to `vectraseco.exe run --console`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConsoleProfile {
    SeriesX,
    SeriesS,
}

/// Host presentation mode (`VSECO_DISPLAY_MODE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DisplayMode {
    Borderless,
    Windowed,
}

/// Frame cap (`VSECO_FRAME_RATE`). [`FpsCap::Unset`] is Sem limite (240).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FpsCap {
    Unset,
    Fps30,
    Fps40,
    Fps60,
}

/// Button prompt glyphs (`VSECO_PROMPTS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PromptStyle {
    Auto,
    Keys,
    Xbox,
    PlayStation,
}

/// What the launcher window does after a successful spawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PostLaunchAction {
    Minimize,
    Close,
    KeepOpen,
}

/// Picture upscaler override (`VSECO_UPSCALER`). [`Upscaler::Auto`] leaves `settings.ini`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Upscaler {
    #[default]
    Auto,
    Off,
    Fsr,
    Dlss,
}

/// Upscaler quality (`VSECO_UPSCALER_SCALE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UpscalerScale {
    #[default]
    Auto,
    Native,
    UltraQuality,
    Quality,
    Balanced,
    Performance,
}

/// Frame generator (`VSECO_FRAME_GENERATOR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FrameGenerator {
    #[default]
    Auto,
    Off,
    Fsr,
    Dlss,
    Mvfg,
}

/// Generated frames between the title's (`VSECO_FRAME_GENERATION`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FrameGeneration {
    #[default]
    Auto,
    Off,
    X2,
    X3,
    X4,
}

/// FSR frame-generation version pin (`VSECO_FSR_FG_VERSION`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FsrFgVersion {
    #[default]
    Default,
    #[serde(rename = "3.1")]
    V31,
    #[serde(rename = "4.0")]
    V40,
}

/// AMD Anti-Lag 2 (`VSECO_ANTILAG2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AntiLag {
    #[default]
    Auto,
    On,
    Off,
}

/// Persisted launcher settings (`<root>/vectraseco-launcher.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherConfig {
    pub profile: ConsoleProfile,
    pub display_mode: DisplayMode,
    pub fps_cap: FpsCap,
    pub skip_intro: bool,
    pub dred: bool,
    /// Whether `dred` was saved by a version that has it off by default. Older ones
    /// had it on and saved it so, which nobody chose: `load` turns that off once.
    #[serde(default)]
    pub dred_chosen: bool,
    pub d3d12_debug: bool,
    pub shader_opt_639: bool,
    pub trainer: bool,
    pub prompts: PromptStyle,
    pub ds_triggers: bool,
    pub post_launch: PostLaunchAction,
    pub stream_budget_mb: Option<u64>,
    pub onboarding_seen: bool,
    /// `"auto"`, `"pt-BR"`, `"en"`, `"es"`, or another `locales/*.json` tag.
    pub language: String,
    pub upscaler: Upscaler,
    pub upscaler_scale: UpscalerScale,
    pub frame_generator: FrameGenerator,
    pub frame_generation: FrameGeneration,
    pub fsr_fg_version: FsrFgVersion,
    pub anti_lag: AntiLag,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            profile: ConsoleProfile::SeriesX,
            display_mode: DisplayMode::Borderless,
            fps_cap: FpsCap::Unset,
            skip_intro: true,
            dred: false,
            dred_chosen: true,
            d3d12_debug: false,
            shader_opt_639: true,
            trainer: true,
            prompts: PromptStyle::Auto,
            ds_triggers: true,
            post_launch: PostLaunchAction::Minimize,
            stream_budget_mb: None,
            onboarding_seen: false,
            language: "auto".to_owned(),
            upscaler: Upscaler::Auto,
            upscaler_scale: UpscalerScale::Auto,
            frame_generator: FrameGenerator::Auto,
            frame_generation: FrameGeneration::Auto,
            fsr_fg_version: FsrFgVersion::Default,
            anti_lag: AntiLag::Auto,
        }
    }
}

impl LauncherConfig {
    pub fn file(root: &Path) -> PathBuf {
        root.join("vectraseco-launcher.json")
    }

    /// Missing file yields [`LauncherConfig::default`].
    pub fn load(root: &Path) -> Result<Self> {
        let mut path = Self::file(root);
        if !path.is_file() {
            path = root.join("olyport-launcher.json");
        }
        if !path.is_file() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("não foi possível ler {}", path.display()))?;
        let mut config: Self = serde_json::from_str(&text)
            .with_context(|| format!("JSON inválido em {}", path.display()))?;
        config.dred &= config.dred_chosen;
        config.dred_chosen = true;
        Ok(config)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let path = Self::file(root);
        let text = serde_json::to_string_pretty(self)
            .context("não foi possível serializar a configuração")?;
        crate::cache::write_atomic(&path, text)
            .with_context(|| format!("não foi possível gravar {}", path.display()))?;
        Ok(())
    }
}

/// `<root>` from the launcher executable.
///
/// `...\bin\vectraseco-launcher.exe` → the parent of `bin`.
/// `...\vectraseco-launcher.exe` → that directory.
pub fn detect_root() -> Result<PathBuf> {
    let exe =
        std::env::current_exe().context("não foi possível localizar o executável do launcher")?;
    root_from_exe_path(&exe).context("o executável do launcher não tem pasta pai")
}

pub fn root_from_exe_path(exe: &Path) -> Option<PathBuf> {
    let parent = exe.parent()?;
    if parent.file_name() == Some(OsStr::new("bin")) {
        parent.parent().map(Path::to_path_buf)
    } else {
        Some(parent.to_path_buf())
    }
}

pub fn game_dir_file(root: &Path) -> PathBuf {
    root.join("game-dir.txt")
}

pub fn game_executable(game_dir: &Path) -> PathBuf {
    game_dir.join("game_scarlett_master.exe")
}

pub fn game_is_ready(game_dir: &Path) -> bool {
    game_executable(game_dir).is_file()
}

/// Read `<root>/game-dir.txt` as UTF-8. A leading BOM is dropped, then whitespace is trimmed.
pub fn read_game_dir(root: &Path) -> Result<Option<PathBuf>> {
    let path = game_dir_file(root);
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("não foi possível ler {}", path.display()))?;
    let trimmed = text.trim().trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(PathBuf::from(trimmed)))
    }
}

/// Write `<root>/game-dir.txt` as UTF-8 without a BOM.
pub fn write_game_dir(root: &Path, game_dir: &Path) -> Result<()> {
    let text = game_dir
        .to_str()
        .context("path_not_utf8")?;
    let mut bytes = text.as_bytes().to_vec();
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    let path = game_dir_file(root);
    crate::cache::write_atomic(&path, bytes)
        .with_context(|| format!("não foi possível gravar {}", path.display()))?;
    Ok(())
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
    fn game_dir_txt_is_utf8_without_bom() {
        let scratch = Scratch::new("gamedir");
        let game = PathBuf::from(r"C:\Jogos\Ação");
        write_game_dir(&scratch.0, &game).unwrap();

        let bytes = std::fs::read(game_dir_file(&scratch.0)).unwrap();
        assert!(
            !bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
            "game-dir.txt must not start with a UTF-8 BOM"
        );
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(text.trim(), game.to_str().unwrap());
        assert_eq!(read_game_dir(&scratch.0).unwrap().unwrap(), game);

        std::fs::write(game_dir_file(&scratch.0), "  \u{feff}D:\\Outro  \r\n").unwrap();
        assert_eq!(
            read_game_dir(&scratch.0).unwrap().unwrap(),
            PathBuf::from(r"D:\Outro")
        );
    }

    #[test]
    fn root_follows_bin_or_the_executable_directory() {
        assert_eq!(
            root_from_exe_path(Path::new(r"C:\VectraSeco\bin\vectraseco-launcher.exe")),
            Some(PathBuf::from(r"C:\VectraSeco"))
        );
        assert_eq!(
            root_from_exe_path(Path::new(r"C:\VectraSeco\vectraseco-launcher.exe")),
            Some(PathBuf::from(r"C:\VectraSeco"))
        );
    }

    #[test]
    fn partial_json_keeps_defaults() {
        let scratch = Scratch::new("json");
        std::fs::write(LauncherConfig::file(&scratch.0), r#"{"profile":"SeriesS"}"#).unwrap();
        let loaded = LauncherConfig::load(&scratch.0).unwrap();
        assert_eq!(loaded.profile, ConsoleProfile::SeriesS);
        assert!(loaded.skip_intro);
        assert!(!loaded.dred);
        assert!(!loaded.d3d12_debug);
        assert!(loaded.shader_opt_639);
        assert!(loaded.trainer);
        assert_eq!(loaded.prompts, PromptStyle::Auto);
        assert!(loaded.ds_triggers);
        assert_eq!(loaded.fps_cap, FpsCap::Unset);
        assert_eq!(loaded.stream_budget_mb, None);
        assert!(!loaded.onboarding_seen);
        assert_eq!(loaded.language, "auto");
        assert_eq!(loaded.upscaler, Upscaler::Auto);
        assert_eq!(loaded.upscaler_scale, UpscalerScale::Auto);
        assert_eq!(loaded.frame_generator, FrameGenerator::Auto);
        assert_eq!(loaded.frame_generation, FrameGeneration::Auto);
        assert_eq!(loaded.fsr_fg_version, FsrFgVersion::Default);
        assert_eq!(loaded.anti_lag, AntiLag::Auto);
    }

    #[test]
    fn dred_left_on_by_an_older_version_is_turned_off_once() {
        let scratch = Scratch::new("dred");
        std::fs::write(LauncherConfig::file(&scratch.0), r#"{"dred":true}"#).unwrap();
        let mut config = LauncherConfig::load(&scratch.0).unwrap();
        assert!(!config.dred);
        // Turned on by the player from here on, it stays.
        config.dred = true;
        config.save(&scratch.0).unwrap();
        assert!(LauncherConfig::load(&scratch.0).unwrap().dred);
    }
}
