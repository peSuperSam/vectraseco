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
    /// What [`clean_legacy_images`] would free (`cache/images/larp-image-*.dll`).
    pub legacy_images_bytes: u64,
}

pub fn info(root: &Path) -> SupportInfo {
    let bin = root.join("bin");
    let shaders = std::fs::read_dir(bin.join("shader-replace"))
        .is_ok_and(|mut entries| entries.next().is_some());
    SupportInfo {
        logs: newest(&root.join("logs"), ".log", 5),
        backups: newest(&root.join("backups"), ".zip", 50),
        old_bytes: old_versions(root).iter().map(|dir| removable_bytes(dir)).sum(),
        legacy_images_bytes: legacy_images(root)
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
            .sum(),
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
                ok: bin.join("dlss").join("nvngx_dlss.dll").is_file(),
            },
        ],
    }
}

/// Official NVIDIA DLSS release pinned by tag and SHA-256 so the repository and
/// installer never redistribute the proprietary DLL themselves.
pub const DLSS_URL: &str =
    "https://github.com/NVIDIA/DLSS/raw/v310.9.16/lib/Windows_x86_64/rel/nvngx_dlss.dll";
pub const DLSS_SHA256: &str =
    "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e";

/// Downloads `nvngx_dlss.dll` directly from NVIDIA's repository (up to 3
/// attempts), checks its SHA-256 digest, and places it in
/// `<root>\bin\dlss\nvngx_dlss.dll`.
pub fn install_dlss(root: &Path) -> Result<()> {
    let dir = root.join("bin").join("dlss");
    std::fs::create_dir_all(&dir).context("dlss_write_failed")?;
    let part = dir.join("nvngx_dlss.dll.part");
    let mut last_err = None;
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_secs(attempt));
        }
        match crate::updater::download_file(DLSS_URL, &part, |_, _| {}) {
            Ok(()) => {
                let done = place_verified(&part, &dir.join("nvngx_dlss.dll"), DLSS_SHA256);
                if done.is_err() {
                    let _ = std::fs::remove_file(&part);
                }
                return done;
            }
            Err(err) => {
                let _ = std::fs::remove_file(&part);
                last_err = Some(err);
            }
        }
    }
    match last_err {
        Some(err) => bail!("dlss_download_failed: {err:#}"),
        None => bail!("dlss_download_failed"),
    }
}

/// Verifies a user-supplied `nvngx_dlss.dll` against [`DLSS_SHA256`] and
/// installs it into `<root>\bin\dlss\nvngx_dlss.dll`.
pub fn import_dlss(root: &Path, source: &Path) -> Result<()> {
    let dir = root.join("bin").join("dlss");
    std::fs::create_dir_all(&dir).context("dlss_write_failed")?;
    let part = dir.join("nvngx_dlss.dll.part");
    std::fs::copy(source, &part).context("dlss_write_failed")?;
    let done = place_verified(&part, &dir.join("nvngx_dlss.dll"), DLSS_SHA256);
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// Moves `part` over `dest` when its digest is `sha256`. The rename replaces
/// `dest` in one step: a copy already there stays until the new one is in place.
fn place_verified(part: &Path, dest: &Path, sha256: &str) -> Result<()> {
    if crate::updater::sha256_hex(part).context("dlss_download_failed")? != sha256 {
        bail!("dlss_checksum_mismatch");
    }
    std::fs::rename(part, dest).context("file_in_use")
}

#[cfg(test)]
#[test]
fn a_bad_dlss_download_keeps_the_installed_one() {
    let root = std::env::temp_dir().join(format!("vectraseco-dlss-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let (part, dest) = (root.join("new.part"), root.join("model.dll"));
    std::fs::write(&part, b"new").unwrap();
    std::fs::write(&dest, b"old").unwrap();
    let error = place_verified(&part, &dest, DLSS_SHA256).unwrap_err();
    assert_eq!(error.to_string(), "dlss_checksum_mismatch");
    assert_eq!(std::fs::read(&dest).unwrap(), b"old");

    let digest = crate::updater::sha256_hex(&part).unwrap();
    place_verified(&part, &dest, &digest).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    assert!(!part.exists());

    let src = root.join("picked.dll");
    std::fs::write(&src, b"wrong").unwrap();
    let err = import_dlss(&root, &src).unwrap_err();
    assert_eq!(err.to_string(), "dlss_checksum_mismatch");
    std::fs::remove_dir_all(&root).unwrap();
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

/// Legacy translated-image DLLs left behind after renaming to `vectraseco-image-*.dll`.
fn legacy_images(root: &Path) -> Vec<std::path::PathBuf> {
    let dir = root.join("cache").join("images");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let lower = name.to_ascii_lowercase();
            (lower.starts_with("larp-image-") && lower.ends_with(".dll"))
                .then(|| e.path())
        })
        .collect()
}

pub fn clean_legacy_images(root: &Path) -> Result<u64> {
    let mut freed = 0u64;
    for path in legacy_images(root) {
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        std::fs::remove_file(&path).with_context(|| "file_in_use")?;
        freed += len;
    }
    Ok(freed)
}

/// Adds the settings files and this PC's description to the runtime's log zip.
/// Not `user.env`: it holds whatever the user wrote there.
pub fn add_diagnostics(root: &Path, zip_path: &Path, pc: &str) -> Result<()> {
    let file = std::fs::OpenOptions::new().read(true).write(true).open(zip_path)?;
    let mut zip = zip::ZipWriter::new_append(file)?;
    let options = zip::write::SimpleFileOptions::default();
    for name in ["options.ini", "controls.ini", "vectraseco-launcher.json", "olyport-launcher.json"] {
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
