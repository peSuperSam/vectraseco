//! Read-only lists for the Support screen, and `vectraseco.exe recommend`.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct FileEntry {
    pub name: String,
    pub bytes: u64,
    /// Seconds since 1970.
    pub modified: u64,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub ok: bool,
}

#[derive(Debug, Serialize)]
pub struct SupportInfo {
    pub logs: Vec<FileEntry>,
    pub backups: Vec<FileEntry>,
    pub checks: Vec<Check>,
    /// What [`clean_old_versions`] would free.
    pub old_bytes: u64,
}

pub fn info(root: &Path) -> SupportInfo {
    let bin = root.join("bin");
    let shaders = std::fs::read_dir(bin.join("shader-replace"))
        .is_ok_and(|mut entries| entries.next().is_some());
    SupportInfo {
        logs: newest(&root.join("logs"), ".log", 5),
        backups: newest(&root.join("backups"), ".zip", 50),
        old_bytes: old_versions(root).iter().map(|dir| removable_bytes(dir)).sum(),
        checks: vec![
            Check {
                id: "runtime",
                ok: crate::runner::resolve_runtime(root).is_some(),
            },
            Check {
                id: "shaders",
                ok: shaders,
            },
            Check {
                id: "agility",
                ok: bin.join("D3D12").join("D3D12Core.dll").is_file(),
            },
            Check {
                id: "fsr",
                ok: bin.join("fsr").is_dir(),
            },
            Check {
                id: "dlss",
                ok: bin.join("dlss").is_dir(),
            },
        ],
    }
}

/// Deletes one save backup, named as [`info`] lists it: a zip in `backups\`, no path.
pub fn delete_backup(root: &Path, name: &str) -> Result<()> {
    if !crate::saves::is_backup_name(name) {
        bail!("invalid_backup_name");
    }
    std::fs::remove_file(root.join("backups").join(name)).with_context(|| "file_in_use")
}

#[cfg(test)]
#[test]
fn only_a_listed_backup_is_deleted() {
    let root = std::env::temp_dir().join(format!("vectraseco-delete-backup-{}", std::process::id()));
    std::fs::create_dir_all(root.join("backups")).unwrap();
    for file in ["backups/saves-1.zip", "saves-keep.zip"] {
        std::fs::write(root.join(file), b"x").unwrap();
    }
    for name in ["../saves-keep.zip", "saves-/../../saves-keep.zip", "other.zip"] {
        assert!(delete_backup(&root, name).is_err(), "{name}");
    }
    delete_backup(&root, "saves-1.zip").unwrap();
    assert!(!root.join("backups/saves-1.zip").exists());
    assert!(root.join("saves-keep.zip").exists());
    std::fs::remove_dir_all(&root).unwrap();
}

/// The `antigo-<date>` folders the installer leaves.
fn old_versions(root: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("antigo-"))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect()
}

/// Everything in an old version's folder but `data`: those are saves.
fn removable(dir: &Path) -> Vec<std::fs::DirEntry> {
    std::fs::read_dir(dir)
        .map(|entries| entries.flatten().filter(|e| !e.file_name().eq_ignore_ascii_case("data")).collect())
        .unwrap_or_default()
}

fn removable_bytes(dir: &Path) -> u64 {
    fn size(path: &Path) -> u64 {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return 0;
        };
        if meta.is_dir() {
            std::fs::read_dir(path).map(|d| d.flatten().map(|e| size(&e.path())).sum()).unwrap_or(0)
        } else {
            meta.len()
        }
    }
    removable(dir).iter().map(|e| size(&e.path())).sum()
}

pub fn clean_old_versions(root: &Path) -> Result<()> {
    for dir in old_versions(root) {
        for entry in removable(&dir) {
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
        // Stays when it still holds saves.
        let _ = std::fs::remove_dir(&dir);
    }
    Ok(())
}

/// Adds the settings files and this PC's description to the runtime's log zip.
pub fn add_diagnostics(root: &Path, zip_path: &Path, pc: &str) -> Result<()> {
    let file = std::fs::OpenOptions::new().read(true).write(true).open(zip_path)?;
    let mut zip = zip::ZipWriter::new_append(file)?;
    let options = zip::write::SimpleFileOptions::default();
    for name in ["options.ini", "controls.ini", "vectraseco-launcher.json", "olyport-launcher.json", "user.env"] {
        if let Ok(bytes) = std::fs::read(root.join(name)) {
            zip.start_file(format!("diagnostic/{name}"), options)?;
            zip.write_all(&bytes)?;
        }
    }
    zip.start_file("diagnostic/pc.txt", options)?;
    zip.write_all(pc.as_bytes())?;
    zip.finish()?;
    Ok(())
}

#[cfg(test)]
#[test]
fn cleaning_old_versions_never_removes_saves() {
    let root = std::env::temp_dir().join(format!("vectraseco-old-versions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for file in ["antigo-1/bin/vectraseco.exe", "antigo-1/data/save.dat", "antigo-2/x.cmd", "bin/vectraseco.exe"] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    }
    clean_old_versions(&root).unwrap();
    assert!(root.join("antigo-1/data/save.dat").is_file());
    assert!(!root.join("antigo-1/bin").exists() && !root.join("antigo-2").exists());
    assert!(root.join("bin/vectraseco.exe").is_file());
    std::fs::remove_dir_all(&root).unwrap();
}

fn newest(dir: &Path, suffix: &str, limit: usize) -> Vec<FileEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<FileEntry> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let meta = entry.metadata().ok()?;
            if !meta.is_file() || !name.ends_with(suffix) {
                return None;
            }
            let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some(FileEntry {
                name,
                bytes: meta.len(),
                modified: modified.as_secs(),
            })
        })
        .collect();
    files.sort_by(|a, b| b.modified.cmp(&a.modified).then(b.name.cmp(&a.name)));
    files.truncate(limit);
    files
}

/// `vectraseco.exe recommend <game exe> [--apply]` with Play's environment. The
/// runtime owns the recommendations and their evidence.
pub fn recommend(
    root: &Path,
    game_dir: &Path,
    config: &crate::config::LauncherConfig,
    apply: bool,
) -> Result<String> {
    let prepared = crate::runner::prepare_launch(root, game_dir, config, std::env::vars_os())?;
    let mut command = Command::new(&prepared.program);
    command
        .current_dir(&prepared.current_dir)
        .arg("recommend")
        .arg(crate::config::game_executable(game_dir))
        .stdin(Stdio::null());
    if apply {
        command.arg("--apply");
    }
    for key in &prepared.env_remove {
        command.env_remove(key);
    }
    command.envs(prepared.env.iter().map(|(key, value)| (key, value)));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().context("vectraseco.exe não iniciou")?;
    if !output.status.success() {
        bail!(
            "recommend_failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_empty_and_checks_fail_on_an_empty_folder() {
        let root = std::env::temp_dir().join(format!("vectraseco-launcher-sup-{}", std::process::id()));
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::write(root.join("logs").join("a.log"), "x").unwrap();
        std::fs::write(root.join("logs").join("b.txt"), "x").unwrap();
        let info = info(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(info.logs.len(), 1);
        assert!(info.backups.is_empty());
        assert!(info.checks.iter().all(|check| !check.ok));
    }
}
