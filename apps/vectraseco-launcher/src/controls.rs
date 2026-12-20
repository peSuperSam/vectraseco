//! The keys and mouse options of `<root>\controls.ini`, for the editor. The
//! runtime owns the format (`gameinput/mouse.rs`).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;

/// Classic PC, the runtime's default profile.
const EXAMPLE: &str = include_str!("../../../docs/guides/controls.example.ini");

/// Lines that are options and not keys: kept unless the editor changes them.
const OPTIONS: [&str; 5] = ["sensitivity", "invert_y", "wheel_invert", "vehicle_auto_center", "keyboard_driving"];

fn decode(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        char::decode_utf16(rest.chunks_exact(2).map(|c| word([c[0], c[1]])))
            .map(|c| c.unwrap_or('\u{FFFD}'))
            .collect()
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).trim_start_matches('\u{FEFF}').to_owned(),
    }
}

fn entry(line: &str) -> Option<(String, String)> {
    let text = line.split([';', '#']).next().unwrap_or("").trim();
    let (key, value) = text.split_once('=')?;
    let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
    (!key.is_empty() && !value.is_empty()).then(|| (key, value.to_owned()))
}

fn text(root: &Path) -> Result<Option<String>> {
    match std::fs::read(root.join("controls.ini")) {
        Ok(bytes) => Ok(Some(decode(&bytes))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The file's entries, or the Classic PC ones when there is no file.
pub fn read(root: &Path) -> Result<BTreeMap<String, String>> {
    let text = text(root)?.unwrap_or_else(|| EXAMPLE.to_owned());
    Ok(text.lines().filter_map(entry).collect())
}

/// Writes `entries` as the Custom profile: under Classic the runtime would put
/// its own keys back. Comments and unknown lines stay. An empty map restores
/// Classic PC.
pub fn write(root: &Path, entries: &BTreeMap<String, String>) -> Result<()> {
    let classic = entries.is_empty();
    let old = text(root)?.unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|line| match entry(line) {
            Some((key, _)) => {
                key != "profile" && (OPTIONS.contains(&key.as_str()) || (!classic && !entries.contains_key(&key))) 
            }
            None => true,
        })
        .map(str::to_owned)
        .collect();
    lines.retain(|line| entry(line).is_none_or(|(key, _)| !entries.contains_key(&key)));
    for (key, value) in entries {
        let clean = !key.is_empty()
            && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            && !value.contains(['\n', '\r', ';', '#']);
        if clean && key != "profile" && !value.trim().is_empty() {
            lines.push(format!("{key} = {}", value.trim()));
        }
    }
    lines.push(format!("profile = {}", if classic { "classic" } else { "custom" }));
    crate::cache::write_atomic(&root.join("controls.ini"), lines.join("\n") + "\n")?;
    Ok(())
}

#[cfg(test)]
#[test]
fn saving_keys_makes_the_profile_custom_and_keeps_options() {
    let root = std::env::temp_dir().join(format!("vectraseco-controls-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut keys = read(&root).unwrap();
    assert_eq!(keys["move_up"], "W");
    std::fs::write(root.join("controls.ini"), "# mine\nprofile = classic\nsensitivity = 0.8\nmove_up = W\n").unwrap();
    keys = read(&root).unwrap();
    keys.insert("move_up".to_owned(), "UP".to_owned());
    write(&root, &keys).unwrap();
    let saved = std::fs::read_to_string(root.join("controls.ini")).unwrap();
    assert!(saved.contains("# mine") && saved.contains("move_up = UP") && saved.contains("profile = custom"));
    assert_eq!(read(&root).unwrap()["sensitivity"], "0.8");
    write(&root, &BTreeMap::new()).unwrap();
    let back = read(&root).unwrap();
    assert_eq!((back["profile"].as_str(), back.contains_key("move_up")), ("classic", false));
    std::fs::remove_dir_all(&root).unwrap();
}
