//! Read-only zip of `<root>\data\7952987A\saves` and `storage`.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

const SAVE_ID: &str = "7952987A";

/// Automatic copies kept; the ones made by hand are never removed here.
const AUTO_KEPT: usize = 10;

/// A backup asked for by the user.
pub fn backup(root: &Path) -> Result<PathBuf> {
    write_backup(root, "saves")
}

/// The copy made before each Play, keeping the newest [`AUTO_KEPT`].
pub fn auto_backup(root: &Path) -> Result<PathBuf> {
    let made = write_backup(root, "auto")?;
    let mut old: Vec<PathBuf> = std::fs::read_dir(root.join("backups"))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("auto-") && is_backup_name(name))
        })
        .collect();
    // The stamp in the name sorts by time.
    old.sort();
    old.reverse();
    for path in old.into_iter().skip(AUTO_KEPT) {
        std::fs::remove_file(path)?;
    }
    Ok(made)
}

/// A file name in `backups\\` that this module made: no path in it.
pub fn is_backup_name(name: &str) -> bool {
    ["saves-", "auto-", "antes-"].iter().any(|prefix| name.starts_with(prefix))
        && name.ends_with(".zip")
        && !name.contains(['/', '\\', ':'])
}

/// Puts a backup's saves back. The current ones are backed up first (`antes-`),
/// and they are only replaced once the whole zip was read.
pub fn restore(root: &Path, name: &str) -> Result<()> {
    if !is_backup_name(name) {
        bail!("invalid_backup_name");
    }
    let file = File::open(root.join("backups").join(name)).with_context(|| format!("could not open {name}"))?;
    let mut archive = zip::ZipArchive::new(file).with_context(|| format!("{name} is not a zip"))?;
    let save_root = root.join("data").join(SAVE_ID);
    let staged = save_root.join("restore-new");
    let _ = std::fs::remove_dir_all(&staged);
    let result = unpack(&mut archive, &staged, name).and_then(|()| {
        match write_backup(root, "antes") {
            Ok(_) => {}
            Err(e) if e.to_string() == "no_saves" => {}
            Err(e) => return Err(e),
        }
        swap(&staged, &save_root)
    });
    let _ = std::fs::remove_dir_all(&staged);
    result
}

fn unpack(archive: &mut zip::ZipArchive<File>, staged: &Path, name: &str) -> Result<()> {
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let Some(path) = entry.enclosed_name() else {
            bail!("backup_invalid");
        };
        if !(path.starts_with("saves") || path.starts_with("storage")) {
            bail!("backup_invalid");
        }
        if entry.is_dir() {
            continue;
        }
        let dest = staged.join(path);
        std::fs::create_dir_all(dest.parent().context("no parent")?)?;
        io::copy(&mut entry, &mut File::create(&dest)?)
            .with_context(|| format!("could not unpack {name}"))?;
    }
    Ok(())
}

/// Puts the unpacked folders in place of the live ones: all of them or none.
fn swap(staged: &Path, save_root: &Path) -> Result<()> {
    // (from, to) of every rename done, to be undone in reverse.
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut olds = Vec::new();
    let mut result = Ok(());
    'all: for folder in ["saves", "storage"] {
        let new = staged.join(folder);
        if !new.is_dir() {
            continue;
        }
        let live = save_root.join(folder);
        let old = save_root.join(format!("{folder}-old"));
        let _ = std::fs::remove_dir_all(&old);
        let mut steps = vec![(new, live.clone())];
        if live.exists() {
            steps.insert(0, (live, old.clone()));
            olds.push(old);
        }
        for (from, to) in steps {
            if let Err(error) = std::fs::rename(&from, &to) {
                result = Err(anyhow::Error::new(error).context("file_in_use"));
                break 'all;
            }
            moved.push((from, to));
        }
    }
    if result.is_err() {
        for (from, to) in moved.iter().rev() {
            let _ = std::fs::rename(to, from);
        }
    } else {
        for old in olds {
            let _ = std::fs::remove_dir_all(old);
        }
    }
    result
}

fn write_backup(root: &Path, prefix: &str) -> Result<PathBuf> {
    let save_root = root.join("data").join(SAVE_ID);
    let saves = save_root.join("saves");
    let storage = save_root.join("storage");
    if !dir_has_files(&saves) && !dir_has_files(&storage) {
        bail!("no_saves");
    }

    let backups = root.join("backups");
    std::fs::create_dir_all(&backups)
        .with_context(|| format!("não foi possível criar {}", backups.display()))?;
    let stamp = crate::cache::unix_utc_stamp(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    );
    // Never over an existing copy.
    let mut dest = backups.join(format!("{prefix}-{stamp}.zip"));
    let mut copy = 1;
    while dest.exists() {
        dest = backups.join(format!("{prefix}-{stamp}-{copy}.zip"));
        copy += 1;
    }
    // Under its own name only once whole, so a half zip is never offered.
    let partial = dest.with_extension("part");
    let written = (|| -> Result<()> {
        let file = File::create(&partial)
            .with_context(|| format!("não foi possível criar {}", partial.display()))?;
        let mut zip = zip::ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        add_tree(&mut zip, &saves, "saves", options)?;
        add_tree(&mut zip, &storage, "storage", options)?;
        zip.finish()?;
        std::fs::rename(&partial, &dest)?;
        Ok(())
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(error.context("backup_failed"));
    }
    Ok(dest)
}

fn dir_has_files(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if file_type.is_file() {
                return true;
            }
        }
    }
    false
}

fn add_tree(
    zip: &mut zip::ZipWriter<File>,
    src: &Path,
    prefix: &str,
    options: SimpleFileOptions,
) -> Result<()> {
    if !src.exists() {
        return Ok(());
    }
    let mut stack = vec![src.to_path_buf()];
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
                let rel = entry
                    .path()
                    .strip_prefix(src)
                    .unwrap_or(&entry.path())
                    .to_string_lossy()
                    .replace('\\', "/");
                let name = if rel.is_empty() {
                    prefix.to_owned()
                } else {
                    format!("{prefix}/{rel}")
                };
                zip.start_file(name, options)
                    .context("não foi possível adicionar o ficheiro ao zip")?;
                let mut file = File::open(entry.path())?;
                io::copy(&mut file, zip)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// A file held open in `storage` must leave `saves` as it was too.
    #[cfg(windows)]
    #[test]
    fn a_folder_in_use_leaves_both_as_they_were() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::env::temp_dir().join(format!("vectraseco-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in [
            ("live/saves/a", "old"),
            ("live/storage/b", "old"),
            ("new/saves/a", "new"),
            ("new/storage/b", "new"),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(root.join("live/storage/b"))
            .unwrap();
        assert!(super::swap(&root.join("new"), &root.join("live")).is_err());
        drop(held);
        for file in ["live/saves/a", "live/storage/b"] {
            assert_eq!(std::fs::read_to_string(root.join(file)).unwrap(), "old");
        }
        super::swap(&root.join("new"), &root.join("live")).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("live/storage/b")).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&root);
    }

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
    fn backup_zips_saves_and_leaves_data_untouched() {
        let scratch = Scratch::new("saves");
        let saves = scratch.0.join("data").join(SAVE_ID).join("saves");
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::write(saves.join("slot1.dat"), b"save-bytes").unwrap();
        let original = std::fs::read(saves.join("slot1.dat")).unwrap();

        let zip_path = backup(&scratch.0).unwrap();
        assert!(zip_path.starts_with(scratch.0.join("backups")));
        assert_eq!(std::fs::read(saves.join("slot1.dat")).unwrap(), original);

        let file = File::open(&zip_path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut entry = archive.by_name("saves/slot1.dat").unwrap();
        let mut bytes = Vec::new();
        io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
        assert_eq!(bytes, b"save-bytes");
    }

    #[test]
    fn missing_saves_are_refused() {
        let scratch = Scratch::new("nosaves");
        let error = backup(&scratch.0).unwrap_err().to_string();
        assert_eq!(error, "no_saves");
    }

    #[test]
    fn restore_puts_the_saves_back_and_keeps_what_was_there() {
        let scratch = Scratch::new("restore");
        let slot = scratch.0.join("data").join(SAVE_ID).join("saves").join("slot1.dat");
        std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
        std::fs::write(&slot, b"old").unwrap();
        let name = backup(&scratch.0).unwrap().file_name().unwrap().to_str().unwrap().to_owned();
        std::fs::write(&slot, b"new").unwrap();
        restore(&scratch.0, &name).unwrap();
        assert_eq!(std::fs::read(&slot).unwrap(), b"old");
        let kept = std::fs::read_dir(scratch.0.join("backups"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("antes-"))
            .count();
        assert_eq!(kept, 1);
        assert!(restore(&scratch.0, "../x.zip").is_err());
    }

    #[test]
    fn only_old_automatic_copies_are_pruned() {
        let scratch = Scratch::new("auto");
        let saves = scratch.0.join("data").join(SAVE_ID).join("saves");
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::write(saves.join("slot1.dat"), b"x").unwrap();
        backup(&scratch.0).unwrap();
        for _ in 0..AUTO_KEPT + 2 {
            auto_backup(&scratch.0).unwrap();
        }
        let names: Vec<String> = std::fs::read_dir(scratch.0.join("backups"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.iter().filter(|n| n.starts_with("auto-")).count(), AUTO_KEPT);
        assert_eq!(names.iter().filter(|n| n.starts_with("saves-")).count(), 1);
    }
}
