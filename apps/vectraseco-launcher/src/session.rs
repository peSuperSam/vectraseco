//! The last Play, for the Home screen (`<root>\last-session.json`).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// Seconds since 1970.
    pub started: u64,
    pub seconds: Option<u64>,
    /// None when the launcher was closed before the game.
    pub exit_code: Option<i32>,
    pub safe: bool,
    /// `seconds` was read off the log, not timed.
    #[serde(default)]
    pub estimated: bool,
    #[serde(default)]
    pub avg_fps: Option<f64>,
    #[serde(default)]
    pub worst_hitch_ms: Option<f64>,
    #[serde(default)]
    pub peak_commit_mb: Option<u64>,
    #[serde(default)]
    pub commit_limit_mb: Option<u64>,
    #[serde(default)]
    pub cache_warm: bool,
    #[serde(default)]
    pub nvidia_heap_low: bool,
    #[serde(default)]
    pub build_dev: bool,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn write(root: &Path, session: &Session) {
    if let Ok(text) = serde_json::to_string(session) {
        // The record is a convenience: a failed write never stops Play.
        let _ = std::fs::write(root.join("last-session.json"), text);
    }
}

fn read(root: &Path) -> Option<Session> {
    serde_json::from_str(&std::fs::read_to_string(root.join("last-session.json")).ok()?).ok()
}

pub fn started(root: &Path, safe: bool) {
    write(root, &Session { started: now(), safe, ..Session::default() });
}

pub fn ended(root: &Path, exit_code: i32) {
    if let Some(mut session) = read(root) {
        session.seconds = Some(now().saturating_sub(session.started));
        session.exit_code = Some(exit_code);
        write(root, &session);
    }
}

/// The last Play. One nobody timed takes its length from the newest log written
/// after it began.
pub fn last(root: &Path, running: bool) -> Option<Session> {
    let mut session = read(root)?;
    if session.seconds.is_none() && !running {
        let newest = std::fs::read_dir(root.join("logs"))
            .ok()?
            .flatten()
            .filter(|e| crate::cache::is_play_log_name(&e.file_name()))
            .filter_map(|e| e.metadata().ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .filter(|&t| t >= session.started)
            .max();
        session.seconds = newest.map(|t| t - session.started);
        session.estimated = session.seconds.is_some();
    }
    session.cache_warm = pipeline_cache_warm(root);
    if !running {
        if let Some(log) = crate::cache::latest_play_log_path(root) {
            fill_log_summary(&log, &mut session);
        }
    }
    Some(session)
}

/// Whether one of the newest five session logs ends with the card lost. The next
/// sessions then record where it stops (`VSECO_D3D12_DRED`): the first loss alone
/// does not say, and the record costs little.
pub fn card_lost_lately(root: &Path) -> bool {
    const SESSIONS: usize = 5;
    let Ok(entries) = std::fs::read_dir(root.join("logs")) else {
        return false;
    };
    let mut logs: Vec<_> = entries
        .flatten()
        .filter(|e| crate::cache::is_play_log_name(&e.file_name()))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    logs.sort();
    logs.iter().rev().take(SESSIONS).any(|(_, log)| ends_with_card_lost(log))
}

/// The loss is the last thing a session says.
fn ends_with_card_lost(log: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    const END: u64 = 64 << 10;
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(log)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(END)))?;
        let mut end = Vec::new();
        file.take(END).read_to_end(&mut end)?;
        Ok(end)
    };
    read().is_ok_and(|end| String::from_utf8_lossy(&end).contains("host GPU device removed"))
}

fn pipeline_cache_warm(root: &Path) -> bool {
    let dir = root.join("cache");
    let mut stack = vec![dir];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name() == "created-pipelines.bin" {
                if entry.metadata().is_ok_and(|m| m.len() > 0) {
                    return true;
                }
            } else if path.is_dir() && stack.len() < 32 {
                stack.push(path);
            }
        }
    }
    false
}

fn parse_after(line: &str, marker: &str) -> Option<f64> {
    let rest = line.split(marker).nth(1)?;
    let token = rest.split(|c: char| !c.is_ascii_digit() && c != '.').next()?;
    token.parse::<f64>().ok()
}

fn fill_log_summary(path: &Path, session: &mut Session) {
    use std::io::{BufRead, BufReader};
    let Ok(file) = std::fs::File::open(path) else {
        return;
    };
    let mut fps_sum = 0.0f64;
    let mut fps_count = 0u64;
    let mut worst_hitch = 0.0f64;
    let mut peak_commit = 0u64;
    let mut commit_limit = 0u64;
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if commit_limit == 0 && line.contains("commit limit ") {
            if let Some(v) = parse_after(&line, "commit limit ") {
                commit_limit = v as u64;
            }
        }
        if let Some(fps) = parse_after(&line, "in the world ") {
            if line.contains(" fps ") {
                fps_sum += fps;
                fps_count += 1;
            }
        }
        if let Some(ms) = parse_after(&line, "hitch: ") {
            if ms > worst_hitch {
                worst_hitch = ms;
            }
        }
        if line.contains("shader heap: 512 MiB") {
            session.nvidia_heap_low = true;
        }
        if !session.build_dev && line.contains("a development build, not a release") {
            session.build_dev = true;
        }
        if let Some(mb) = parse_after(&line, "the system's commit ") {
            peak_commit = peak_commit.max(mb as u64);
        } else if let Some(mb) = parse_after(&line, "process commit ") {
            peak_commit = peak_commit.max(mb as u64);
        }
    }
    session.avg_fps = (fps_count > 0).then(|| fps_sum / fps_count as f64);
    session.worst_hitch_ms = (worst_hitch > 0.0).then_some(worst_hitch);
    session.peak_commit_mb = (peak_commit > 0).then_some(peak_commit);
    session.commit_limit_mb = (commit_limit > 0).then_some(commit_limit);
}

#[cfg(test)]
#[test]
fn a_lost_card_is_remembered_for_five_sessions() {
    let root = std::env::temp_dir().join(format!("vectraseco-lost-{}", std::process::id()));
    assert!(!card_lost_lately(&root));
    std::fs::create_dir_all(root.join("logs")).unwrap();
    let play = |n: u64, text: &str| {
        let path = root.join(format!("logs/vectraseco-play-{n}.log"));
        std::fs::write(&path, text).unwrap();
        let at = UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + n);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(at).unwrap();
    };
    play(1, "a session that ended well");
    assert!(!card_lost_lately(&root));
    let long = "a line of the session\n".repeat(5000);
    play(2, &format!("{long}host GPU failure: host GPU device removed after 16 submissions"));
    for n in 3..=6 {
        play(n, &long);
    }
    assert!(card_lost_lately(&root));
    play(7, &long);
    assert!(!card_lost_lately(&root));
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(test)]
#[test]
fn a_session_is_timed_or_read_off_the_log() {
    let root = std::env::temp_dir().join(format!("vectraseco-session-{}", std::process::id()));
    std::fs::create_dir_all(root.join("logs")).unwrap();
    assert_eq!(last(&root, false), None);
    started(&root, true);
    assert_eq!(last(&root, true).unwrap().seconds, None);
    std::fs::write(root.join("logs/vectraseco-play-1.log"), b"x").unwrap();
    let guessed = last(&root, false).unwrap();
    assert!(guessed.estimated && guessed.safe && guessed.exit_code.is_none());
    ended(&root, 3);
    let timed = last(&root, false).unwrap();
    assert_eq!((timed.exit_code, timed.estimated), (Some(3), false));
    std::fs::remove_dir_all(&root).unwrap();
}
