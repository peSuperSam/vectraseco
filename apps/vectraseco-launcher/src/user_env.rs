//! `<root>\user.env`, applied over the profile the way `bin\launch.ps1` does it.
//!
//! One `NAME=value` per line; `#` or `;` starts a comment line; one pair of
//! outer quotes is dropped; `NAME=` unsets the variable. A line that cannot be
//! used is reported and skipped: the game starts all the same.

use std::ffi::OsString;
use std::path::Path;

/// One usable line. `value: None` unsets the variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub value: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct UserEnv {
    pub entries: Vec<Entry>,
    /// Line numbers only, never values: these go into shared logs.
    pub warnings: Vec<String>,
}

/// A missing file is empty. An unreadable one is a warning.
/// The file's text, empty when there is none.
pub fn read_text(root: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(root.join("user.env")) {
        Ok(text) => Ok(text.trim_start_matches('\u{feff}').to_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// Saves the editor's text and returns the warnings Play would log for it.
pub fn write_text(root: &Path, text: &str) -> std::io::Result<Vec<String>> {
    crate::cache::write_atomic(&root.join("user.env"), text)?;
    Ok(parse(text.as_bytes()).warnings)
}

pub fn load(root: &Path) -> UserEnv {
    let path = crate::cache::user_env_path(root);
    if !path.is_file() {
        return UserEnv::default();
    }
    match std::fs::read(&path) {
        Ok(bytes) => parse(&bytes),
        Err(error) => UserEnv {
            entries: Vec::new(),
            warnings: vec![format!("user.env: não foi possível ler: {error}")],
        },
    }
}

pub fn parse(bytes: &[u8]) -> UserEnv {
    let mut parsed = UserEnv::default();
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    for (index, raw) in bytes.split(|byte| *byte == b'\n').enumerate() {
        let number = index + 1;
        let Ok(line) = std::str::from_utf8(raw) else {
            // A comment in another encoding is still only a comment.
            if !matches!(raw.trim_ascii_start().first(), Some(b'#' | b';')) {
                parsed
                    .warnings
                    .push(format!("user.env linha {number}: não está em UTF-8"));
            }
            continue;
        };
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        match entry(line) {
            Some(entry) => parsed.entries.push(entry),
            None => parsed
                .warnings
                .push(format!("user.env linha {number}: não é NAME=value")),
        }
    }
    parsed
}

fn entry(line: &str) -> Option<Entry> {
    let (name, value) = line.split_once('=')?;
    let name = name.trim_end();
    let first = name.chars().next()?;
    let valid = (first.is_ascii_alphabetic() || first == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    // A NUL would make the spawn itself fail.
    if !valid || value.contains('\0') {
        return None;
    }
    let value = value.trim_start();
    let value = ['"', '\'']
        .iter()
        .find_map(|&quote| value.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(value);
    Some(Entry {
        name: name.to_owned(),
        value: (!value.is_empty()).then(|| value.to_owned()),
    })
}

/// Apply `entries` in file order over the profile's `env` and `env_remove`.
///
/// An `OLYPORT_X` or `LARP_X` line also drops the profile's `VSECO_X`, which the runtime
/// would otherwise prefer, unless the file sets `VSECO_X` itself.
pub fn apply(entries: &[Entry], env: &mut Vec<(String, String)>, env_remove: &mut Vec<OsString>) {
    for entry in entries {
        // Windows names are case-insensitive.
        env.retain(|(key, _)| !key.eq_ignore_ascii_case(&entry.name));
        match &entry.value {
            Some(value) => {
                if let Some(primary) = primary_of(&entry.name)
                    && !entries
                        .iter()
                        .any(|other| other.name.eq_ignore_ascii_case(&primary))
                {
                    env.retain(|(key, _)| !key.eq_ignore_ascii_case(&primary));
                }
                env.push((entry.name.clone(), value.clone()));
            }
            None => env_remove.push(OsString::from(&entry.name)),
        }
    }
}

fn primary_of(name: &str) -> Option<String> {
    let upper = name.to_ascii_uppercase();
    upper
        .strip_prefix("OLYPORT_")
        .or_else(|| upper.strip_prefix("LARP_"))
        .map(|suffix| format!("VSECO_{suffix}"))
}

/// How long `user.ps1` may take before it is stopped and ignored.
#[cfg(windows)]
const SCRIPT_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Runs `<root>\user.ps1` the way `launch.ps1` dot-sources it, in a hidden
/// PowerShell holding the launch environment, and applies what it changed to
/// `env` and `env_remove`. Failures are warnings.
#[cfg(windows)]
pub fn run_script(
    root: &Path,
    env: &mut Vec<(String, String)>,
    env_remove: &mut Vec<OsString>,
    notes: &mut Vec<String>,
) {
    let script = root.join("user.ps1");
    if !script.is_file() {
        return;
    }
    match script_changes(root, &script, env, env_remove) {
        Ok((changes, failed)) => {
            apply(&changes, env, env_remove);
            if let Some(line) = failed {
                notes.push(format!("user.ps1: erro na linha {line}"));
            }
            notes.push(format!("user.ps1 executado: {} variáveis", changes.len()));
        }
        Err(error) => notes.push(format!("user.ps1 ignorado: {error}")),
    }
}

#[cfg(not(windows))]
pub fn run_script(
    _root: &Path,
    _env: &mut Vec<(String, String)>,
    _env_remove: &mut Vec<OsString>,
    _notes: &mut Vec<String>,
) {
}

/// The changes the script made, and the line it failed at.
#[cfg(windows)]
fn script_changes(
    root: &Path,
    script: &Path,
    env: &[(String, String)],
    env_remove: &[OsString],
) -> std::io::Result<(Vec<Entry>, Option<u32>)> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let quoted = |path: &Path| path.display().to_string().replace('\'', "''");
    // Base64 keeps names and values whole through the console's code page.
    let code = format!(
        "$here = '{here}'; $bin = Join-Path $here 'bin'; Set-Location -LiteralPath $here
$olyBefore = @{{}}; Get-ChildItem env: | ForEach-Object {{ $olyBefore[$_.Name] = $_.Value }}
$olyLine = 0
try {{ . '{script}' *> $null }} catch {{ $olyLine = $_.InvocationInfo.ScriptLineNumber }}
function olyb($t) {{ [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($t)) }}
$olyAfter = @{{}}; Get-ChildItem env: | ForEach-Object {{ $olyAfter[$_.Name] = $_.Value }}
foreach ($n in $olyAfter.Keys) {{ if ($olyBefore[$n] -cne $olyAfter[$n]) {{ 'OLYSET ' + (olyb $n) + ' ' + (olyb $olyAfter[$n]) }} }}
foreach ($n in $olyBefore.Keys) {{ if (-not $olyAfter.ContainsKey($n)) {{ 'OLYDEL ' + (olyb $n) }} }}
'OLYEND ' + $olyLine",
        here = quoted(root),
        script = quoted(script),
    );
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass"])
        .args(["-Command", &code])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // CREATE_NO_WINDOW
        .creation_flags(0x0800_0000);
    for key in env_remove {
        command.env_remove(key);
    }
    command.envs(env.iter().map(|(key, value)| (key, value)));
    let mut child = command.spawn()?;
    let mut stdout = child.stdout.take().expect("stdout was piped");
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        let _ = send.send(text);
    });
    let text = receive.recv_timeout(SCRIPT_LIMIT);
    if text.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    let text = text.map_err(|_| std::io::Error::other("demorou demais"))?;
    read_changes(&text).ok_or_else(|| std::io::Error::other("o PowerShell não terminou"))
}

#[cfg(windows)]
fn read_changes(text: &str) -> Option<(Vec<Entry>, Option<u32>)> {
    let mut changes = Vec::new();
    for line in text.lines() {
        let mut parts = line.trim().split(' ');
        match parts.next() {
            Some("OLYSET") => changes.push(Entry {
                name: decode(parts.next()?)?,
                value: Some(decode(parts.next()?)?),
            }),
            Some("OLYDEL") => changes.push(Entry {
                name: decode(parts.next()?)?,
                value: None,
            }),
            Some("OLYEND") => {
                let line: u32 = parts.next()?.parse().ok()?;
                return Some((changes, (line > 0).then_some(line)));
            }
            _ => {}
        }
    }
    None
}

#[cfg(windows)]
fn decode(text: &str) -> Option<String> {
    let mut out = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for byte in text.bytes().take_while(|byte| *byte != b'=') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(name: &str, value: &str) -> Entry {
        Entry {
            name: name.to_owned(),
            value: Some(value.to_owned()),
        }
    }

    fn unset(name: &str) -> Entry {
        Entry {
            name: name.to_owned(),
            value: None,
        }
    }

    #[cfg(windows)]
    #[test]
    fn user_ps1_changes_reach_the_launch_environment() {
        let root = std::env::temp_dir().join(format!("vectraseco-launcher-ps1-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("user.ps1"),
            "Write-Host 'noise'\r\n$env:VSECO_B = \"$env:VSECO_A Ação\"\r\nRemove-Item env:VSECO_A\r\nthrow 'x'\r\n",
        )
        .unwrap();
        let mut env = vec![("VSECO_A".to_owned(), "1".to_owned())];
        let (mut removed, mut notes) = (Vec::new(), Vec::new());
        run_script(&root, &mut env, &mut removed, &mut notes);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(env.len(), 1, "{notes:?}");
        assert_eq!(env[0].0, "VSECO_B");
        assert!(env[0].1.starts_with("1 "));
        assert_eq!(removed, vec![OsString::from("VSECO_A")]);
        assert!(notes[0].contains("linha 4"), "{notes:?}");
    }

    #[test]
    fn parses_the_launch_ps1_format() {
        let parsed = parse(
            b"\xEF\xBB\xBF; comment\r\n# other\r\n\r\n A = 1 \r\nB=\"two words\"\r\nC='x'\r\nD=\r\nE=\"\"\r\nF=a=b # kept\r\nG=\"open\r\n",
        );
        assert_eq!(
            parsed.entries,
            vec![
                set("A", "1"),
                set("B", "two words"),
                set("C", "x"),
                unset("D"),
                unset("E"),
                set("F", "a=b # kept"),
                set("G", "\"open"),
            ]
        );
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn bad_lines_warn_without_their_content_and_keep_the_rest() {
        let parsed = parse(b"secret\n1X=2\nA B=3\nC=\0\nD=\xFF\n; \xFF\nOK=1\n");
        assert_eq!(parsed.entries, vec![set("OK", "1")]);
        assert_eq!(parsed.warnings.len(), 5);
        assert!(parsed.warnings[0].contains("linha 1"));
        assert!(parsed.warnings.iter().all(|w| !w.contains("secret")));
    }

    #[test]
    fn overrides_and_unsets_the_profile_ignoring_case() {
        let mut env = vec![
            ("VSECO_SHADER_OPT".to_owned(), "639".to_owned()),
            ("VSECO_TRAINER".to_owned(), "1".to_owned()),
        ];
        let mut removed = Vec::new();
        apply(
            &[set("olyport_shader_opt", "127"), unset("VSECO_TRAINER")],
            &mut env,
            &mut removed,
        );
        assert_eq!(env, vec![("olyport_shader_opt".to_owned(), "127".to_owned())]);
        assert_eq!(removed, vec![OsString::from("VSECO_TRAINER")]);
    }

    #[test]
    fn a_legacy_name_wins_over_the_profile_but_not_over_the_file() {
        let profile = vec![("VSECO_SHADER_OPT".to_owned(), "639".to_owned())];
        let mut env = profile.clone();
        apply(&[set("LARP_SHADER_OPT", "1")], &mut env, &mut Vec::new());
        assert_eq!(env, vec![("LARP_SHADER_OPT".to_owned(), "1".to_owned())]);

        let mut env = profile;
        apply(
            &[set("OLYPORT_SHADER_OPT", "2"), set("LARP_SHADER_OPT", "1")],
            &mut env,
            &mut Vec::new(),
        );
        assert_eq!(env[0], ("OLYPORT_SHADER_OPT".to_owned(), "2".to_owned()));
    }
}
