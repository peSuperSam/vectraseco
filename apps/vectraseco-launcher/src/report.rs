//! A problem report: the runtime's log ZIP, cut down to what the user agrees
//! to send. Nothing here sends anything.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use zip::write::SimpleFileOptions;

/// The last two sessions tell a new problem from an old one.
const PLAY_LOGS: usize = 2;
const SETTINGS: &str = "launcher/vectraseco-launcher.json";
const PC: &str = "launcher/pc.txt";
const USER_ENV: &str = "launcher/user.env";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportFile {
    pub name: String,
    pub bytes: u64,
    /// Goes unless the user takes it out; the others go only if picked.
    pub on: bool,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub name: String,
    pub bytes: u64,
}

/// Runs the runtime's `zip-logs`, which hides the user's folder name, and
/// gives the new ZIP. It is a draft: [`make`] or the caller deletes it.
pub fn draft(root: &Path) -> Result<PathBuf> {
    let before = crate::cache::latest_logs_zip(root);
    let path = crate::cache::run_zip_logs(root)?;
    // An older ZIP is the user's own, not a draft.
    if before.as_ref() == Some(&path) {
        bail!("zip_logs_missing");
    }
    Ok(path)
}

/// What a report made from `draft` can hold. Logs older than the last
/// [`PLAY_LOGS`] sessions are left out.
pub fn files(root: &Path, draft: &Path, pc: &str) -> Result<Vec<ReportFile>> {
    let mut archive = open(draft)?;
    let mut play = Vec::new();
    let mut prepare = Vec::new();
    let mut rest = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        let file = ReportFile { name: entry.name().to_owned(), bytes: entry.size(), on: true };
        let base = file.name.rsplit('/').next().unwrap_or_default();
        if crate::cache::is_play_log_name(base.as_ref()) {
            play.push(file);
        } else if base.ends_with(".log") && file.name.contains("logs/") {
            prepare.push(ReportFile { on: false, ..file });
        } else {
            rest.push(file);
        }
    }
    // The stamp in the name sorts by time.
    for logs in [&mut play, &mut prepare] {
        logs.sort_by(|a, b| b.name.cmp(&a.name));
    }
    play.truncate(PLAY_LOGS);
    prepare.truncate(1);
    play.append(&mut prepare);
    play.append(&mut rest);
    for (name, on) in [(SETTINGS, true), (PC, true), (USER_ENV, false)] {
        if let Some(text) = own_text(root, name, pc) {
            play.push(ReportFile { name: name.to_owned(), bytes: text.len() as u64, on });
        }
    }
    Ok(play)
}

/// Writes `vectraseco-relato-….zip` beside the draft with the `chosen` files
/// and the user's own words, and deletes the draft.
pub fn make(root: &Path, draft: &Path, chosen: &[String], pc: &str, words: &str) -> Result<(PathBuf, Report)> {
    let offered = files(root, draft, pc)?;
    let mut archive = open(draft)?;
    let stamp = crate::cache::unix_utc_stamp(
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
    );
    let name = format!("vectraseco-relato-{stamp}.zip");
    let path = draft.with_file_name(&name);
    let written = (|| -> Result<()> {
        let mut zip = zip::ZipWriter::new(File::create(&path)?);
        let options = SimpleFileOptions::default();
        zip.start_file("relato.txt", options)?;
        zip.write_all(words.as_bytes())?;
        for file in offered.iter().filter(|file| chosen.contains(&file.name)) {
            zip.start_file(file.name.as_str(), options)?;
            match own_text(root, &file.name, pc) {
                Some(text) => zip.write_all(text.as_bytes())?,
                None => drop(std::io::copy(&mut archive.by_name(&file.name)?, &mut zip)?),
            }
        }
        zip.finish()?;
        Ok(())
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&path);
        return Err(error.context("report_failed"));
    }
    drop(archive);
    let _ = std::fs::remove_file(draft);
    let bytes = std::fs::metadata(&path).map_or(0, |meta| meta.len());
    Ok((path, Report { name, bytes }))
}

fn open(path: &Path) -> Result<zip::ZipArchive<File>> {
    zip::ZipArchive::new(File::open(path)?).context("zip_logs_failed")
}

/// The files the launcher adds to the runtime's.
fn own_text(root: &Path, name: &str, pc: &str) -> Option<String> {
    let text = match name {
        PC => pc.to_owned(),
        SETTINGS | USER_ENV => {
            let mut text = String::new();
            File::open(root.join(name.rsplit('/').next()?)).ok()?.read_to_string(&mut text).ok()?;
            text
        }
        _ => return None,
    };
    let profile = std::env::var("USERPROFILE").unwrap_or_default();
    Some(hide_user(&text, &profile))
}

/// Puts `<user>` for the last folder of `profile` wherever its path shows.
fn hide_user(text: &str, profile: &str) -> String {
    let Some((above, user)) = profile.trim_end_matches('\\').rsplit_once('\\') else {
        return text.to_owned();
    };
    if user.is_empty() {
        return text.to_owned();
    }
    let mut text = text.to_owned();
    for separator in ["\\", "\\\\", "/"] {
        let folder = format!("{above}\\").replace('\\', separator).to_ascii_lowercase();
        let wanted = format!("{folder}{}", user.to_ascii_lowercase());
        let mut from = 0;
        while let Some(found) = text[from..].to_ascii_lowercase().find(&wanted) {
            let start = from + found + folder.len();
            text.replace_range(start..start + user.len(), "<user>");
            from = start + "<user>".len();
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(files: &[ReportFile], on: bool) -> Vec<&str> {
        files.iter().filter(|file| file.on == on).map(|file| file.name.as_str()).collect()
    }

    #[test]
    fn a_report_holds_what_was_chosen_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("vectraseco-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::write(root.join("vectraseco-launcher.json"), "{}").unwrap();
        std::fs::write(root.join("user.env"), "SECRET=1").unwrap();
        let draft = root.join("logs/vectraseco-logs-1.zip");
        let mut zip = zip::ZipWriter::new(File::create(&draft).unwrap());
        for name in [
            "logs/vectraseco-play-20260101-000000.log",
            "logs/vectraseco-play-20260103-000000.log",
            "logs/vectraseco-play-20260102-000000.log",
            "logs/vectraseco-prepare-20260102-000000.log",
            "data/7952987A/crashes.log",
            "options.ini",
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(name.as_bytes()).unwrap();
        }
        zip.finish().unwrap();

        let offered = files(&root, &draft, "pc").unwrap();
        assert_eq!(
            names(&offered, true),
            [
                "logs/vectraseco-play-20260103-000000.log",
                "logs/vectraseco-play-20260102-000000.log",
                "data/7952987A/crashes.log",
                "options.ini",
                SETTINGS,
                PC,
            ]
        );
        assert_eq!(names(&offered, false), ["logs/vectraseco-prepare-20260102-000000.log", USER_ENV]);

        // A log that was not offered cannot be asked for.
        let chosen = ["options.ini", PC, "logs/vectraseco-play-20260101-000000.log"].map(str::to_owned);
        let (path, report) = make(&root, &draft, &chosen, "pc", "words").unwrap();
        assert!(!draft.exists() && report.bytes > 0);
        let mut archive = open(&path).unwrap();
        let mut found: Vec<String> = archive.file_names().map(str::to_owned).collect();
        found.sort();
        assert_eq!(found, [PC, "options.ini", "relato.txt"]);
        let mut text = String::new();
        archive.by_name("options.ini").unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "options.ini");
        drop(archive);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_users_folder_name_is_hidden_however_it_is_written() {
        let profile = r"C:\Users\Ana Lima";
        for (text, hidden) in [
            (r"A=c:\users\ana lima\x C:\Users\Ana Lima", r"A=c:\users\<user>\x C:\Users\<user>"),
            (r"C:\\Users\\Ana Lima\\x", r"C:\\Users\\<user>\\x"),
            ("C:/Users/Ana Lima/x", "C:/Users/<user>/x"),
            ("nothing of Ana Lima", "nothing of Ana Lima"),
        ] {
            assert_eq!(hide_user(text, profile), hidden);
        }
        assert_eq!(hide_user("x", ""), "x");
    }
}
