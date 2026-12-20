//! The last Play, for the Home screen (`<root>\last-session.json`).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    Some(session)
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
