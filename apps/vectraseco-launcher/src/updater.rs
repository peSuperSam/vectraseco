//! Release list, verified download and reversible install.
//!
//! A release is installable only with three assets: the Windows zip,
//! `checksums.sha256` (which names the version and the zip's hash) and
//! `checksums.sha256.sig` (Ed25519, hex). Without [`UPDATE_PUBLIC_KEY`]
//! nothing is installed.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};

/// Public repository page (browser URL, no `.git`).
pub const GITHUB_REPO_URL: Option<&str> = Some("https://github.com/peSuperSam/vectraseco");
/// Owner page.
pub const GITHUB_ORG_URL: Option<&str> = Some("https://github.com/peSuperSam");
/// Where the releases are looked for, in this order, before the user's own
/// address ([`reserve_source`]). Each answers with the array of GitHub's
/// Releases API: Forgejo and Gitea send the same, and so can a plain file.
/// None is trusted: a package is installed only with the owner's signature.
pub const RELEASE_SOURCES: &[&str] = &["https://api.github.com/repos/peSuperSam/vectraseco/releases"];
/// Ed25519 public key of the release signer, as 64 hex digits. Printed by
/// `cargo run -p vectraseco-launcher --example sign_release -- keygen <file>`.
pub const UPDATE_PUBLIC_KEY: Option<&str> =
    Some("9825050daa60645a80f02f380248f013b59f3f2808d0cecc66a1bbde605908ce");
/// Ko-fi tip jar.
pub const KOFI_URL: Option<&str> = Some("https://ko-fi.com/pesupersam");
/// Documentation folder in the repository.
pub const DOCS_URL: Option<&str> = Some("https://github.com/peSuperSam/vectraseco/tree/main/docs");
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const MANIFEST: &str = "checksums.sha256";
const SIGNATURE: &str = "checksums.sha256.sig";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub tag: String,
    pub date: String,
    pub notes: String,
    pub prerelease: bool,
    /// The package, its manifest and the signature are all there.
    pub installable: bool,
    pub is_newer: bool,
    pub is_current: bool,
}

struct Assets {
    zip: (String, String),
    manifest: String,
    signature: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpdateEvent {
    Checking,
    /// `offline`: the list is the copy kept from the last check.
    Releases {
        releases: Vec<Release>,
        offline: bool,
        /// The list came from a source after the first.
        reserve: bool,
    },
    Downloading {
        progress: String,
        /// Of the package, while it downloads and its size is known.
        percent: Option<u8>,
    },
    Installed {
        restart_needed: bool,
    },
    Error {
        message: String,
    },
}

fn emit(app: &AppHandle, event: UpdateEvent) {
    let _ = app.emit("update-event", event);
}

fn reserve_file(root: &Path) -> PathBuf {
    root.join("update-source.txt")
}

/// The address the user gave for when the built-in ones do not answer.
pub fn reserve_source(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(reserve_file(root)).ok()?;
    let url = text.trim_start_matches('\u{feff}').trim();
    is_source(url).then(|| url.to_owned())
}

/// Keeps `url` as the reserve address; an empty one removes it.
pub fn set_reserve_source(root: &Path, url: &str) -> Result<()> {
    let url = url.trim();
    if url.is_empty() {
        return match std::fs::remove_file(reserve_file(root)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    }
    if !is_source(url) {
        bail!("invalid_source");
    }
    std::fs::write(reserve_file(root), url).context("source_not_saved")
}

fn is_source(url: &str) -> bool {
    url.starts_with("https://") && crate::cache::is_web_url(url)
}

fn sources(root: &Path) -> Vec<String> {
    let built_in = RELEASE_SOURCES.iter().map(|url| (*url).to_owned());
    built_in.chain(reserve_source(root)).collect()
}

fn fetch_list(source: &str) -> Result<Value> {
    let join = if source.contains('?') { '&' } else { '?' };
    fetch_json(&format!("{source}{join}per_page=30"))
}

/// What `attempt` makes of the first source that works, and its place in the
/// list. When none does, the first one's error is the one to show.
fn first_working<T>(sources: &[String], mut attempt: impl FnMut(&str) -> Result<T>) -> Result<(usize, T)> {
    let mut failure = None;
    for (index, source) in sources.iter().enumerate() {
        match attempt(source) {
            Ok(value) => return Ok((index, value)),
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    Err(failure.unwrap_or_else(|| anyhow::anyhow!("updates_disabled")))
}

pub fn spawn_update_check(root: PathBuf, app: AppHandle) {
    std::thread::spawn(move || {
        emit(&app, UpdateEvent::Checking);
        let cached = root.join("updates").join("releases.json");
        let fetched = first_working(&sources(&root), |source| {
            let value = fetch_list(source)?;
            let releases = parse_releases(&value, CURRENT_VERSION)?;
            if std::fs::create_dir_all(root.join("updates")).is_ok() {
                let _ = std::fs::write(&cached, value.to_string());
            }
            Ok(releases)
        });
        match fetched {
            Ok((index, releases)) => emit(
                &app,
                UpdateEvent::Releases {
                    releases,
                    offline: false,
                    reserve: index > 0,
                },
            ),
            Err(error) => {
                let kept = std::fs::read_to_string(&cached)
                    .ok()
                    .and_then(|text| serde_json::from_str(&text).ok())
                    .and_then(|value| parse_releases(&value, CURRENT_VERSION).ok());
                match kept {
                    Some(releases) => emit(
                        &app,
                        UpdateEvent::Releases {
                            releases,
                            offline: true,
                            reserve: false,
                        },
                    ),
                    None => emit(
                        &app,
                        UpdateEvent::Error {
                            message: error.to_string(),
                        },
                    ),
                }
            }
        }
    });
}

/// Downloads, verifies and installs `tag` on a thread. `done` runs at the end.
pub fn spawn_install(root: PathBuf, tag: String, app: AppHandle, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        match install(&root, &tag, &app) {
            Ok(()) => emit(
                &app,
                UpdateEvent::Installed {
                    restart_needed: true,
                },
            ),
            Err(error) => emit(
                &app,
                UpdateEvent::Error {
                    // A code alone is translated by the window; anything else
                    // keeps the whole chain.
                    message: match error.to_string() {
                        code if !code.contains(' ') => code,
                        _ => format!("{error:#}"),
                    },
                },
            ),
        }
        done();
    });
}

pub fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && !tag.contains("..")
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

pub fn is_newer_version(latest_tag: &str, current: &str) -> bool {
    match (parse_version(latest_tag), parse_version(current)) {
        (Some(latest), Some(now)) => latest > now,
        _ => false,
    }
}

/// Drafts and releases without a usable tag are left out.
pub fn parse_releases(value: &Value, current: &str) -> Result<Vec<Release>> {
    let list = value.as_array().context("a lista de releases não veio")?;
    Ok(list
        .iter()
        .filter(|item| item["draft"] != Value::Bool(true))
        .filter_map(|item| {
            let tag = item["tag_name"].as_str().filter(|tag| valid_tag(tag))?;
            Some(Release {
                tag: tag.to_owned(),
                date: item["published_at"].as_str().unwrap_or("").to_owned(),
                notes: item["body"].as_str().unwrap_or("").to_owned(),
                prerelease: item["prerelease"] == Value::Bool(true),
                installable: assets(item).is_some(),
                is_newer: is_newer_version(tag, current),
                is_current: parse_version(tag).is_some()
                    && parse_version(tag) == parse_version(current),
            })
        })
        .collect())
}

fn assets(release: &Value) -> Option<Assets> {
    let list = release["assets"].as_array()?;
    let find = |wanted: &dyn Fn(&str) -> bool| {
        list.iter().find_map(|asset| {
            let name = asset["name"].as_str()?;
            let url = asset["browser_download_url"].as_str()?;
            wanted(name).then(|| (name.to_owned(), url.to_owned()))
        })
    };
    Some(Assets {
        zip: find(&|name| {
            let name = name.to_ascii_lowercase();
            name.ends_with(".zip") && name.contains("windows")
        })?,
        manifest: find(&|name| name == MANIFEST)?.1,
        signature: find(&|name| name == SIGNATURE)?.1,
    })
}

fn install(root: &Path, tag: &str, app: &AppHandle) -> Result<()> {
    let key = UPDATE_PUBLIC_KEY.context("update_no_key")?;
    if !valid_tag(tag) {
        bail!("invalid_tag");
    }
    let progress = |code: &str, percent: Option<u8>| {
        emit(
            app,
            UpdateEvent::Downloading {
                progress: code.to_owned(),
                percent,
            },
        );
    };
    progress("downloading_update", None);

    let updates = root.join("updates");
    let staging = updates.join("staging");
    remove_tree(&staging)?;
    std::fs::create_dir_all(&staging)?;

    let package = updates.join("package.zip");
    // A half download or a half extraction is not left on the disk.
    let result = (|| -> Result<()> {
    first_working(&sources(root), |source| fetch_package(source, tag, key, &package, &progress))?;
    progress("extracting_update", None);
    stage_package(&package, &staging)?;
    let launcher =
        std::env::current_exe().context("não foi possível localizar o launcher em execução")?;
    apply_staged(root, &staging, &launcher, &free_rollback(&updates)?)
    })();
    let _ = std::fs::remove_file(&package);
    let _ = remove_tree(&staging);
    result
}

/// Downloads `tag` from one source to `package`, checked against the signed
/// manifest that came with it.
fn fetch_package(
    source: &str,
    tag: &str,
    key: &str,
    package: &Path,
    progress: &dyn Fn(&str, Option<u8>),
) -> Result<()> {
    let list = fetch_list(source)?;
    let release = find_release(&list, tag).context("update_unsigned")?;
    let assets = assets(release).context("update_unsigned")?;
    let manifest = fetch_bytes(&assets.manifest)?;
    let signature = fetch_bytes(&assets.signature)?;
    verify_signature(key, &manifest, &signature)?;
    let expected = manifest_hash(&manifest, tag, &assets.zip.0)?;

    let mut shown = None;
    download_file(&assets.zip.1, package, |done, total| {
        let percent = percent(done, total);
        if percent != shown {
            shown = percent;
            progress("downloading_update", percent);
        }
    })?;
    progress("verifying_update", None);
    if sha256_hex(package)? != expected {
        bail!("update_hash_mismatch");
    }
    Ok(())
}

fn find_release<'a>(list: &'a Value, tag: &str) -> Option<&'a Value> {
    list.as_array()?
        .iter()
        .find(|item| item["draft"] != Value::Bool(true) && item["tag_name"].as_str() == Some(tag))
}

fn percent(done: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|total| *total > 0)?;
    u8::try_from(done.min(total).saturating_mul(100) / total).ok()
}

/// Folders an update may put the replaced files in: `rollback`, `rollback-2`, ...
const ROLLBACKS: u32 = 20;

fn rollback_folder(updates: &Path, number: u32) -> PathBuf {
    updates.join(match number {
        1 => "rollback".to_owned(),
        _ => format!("rollback-{number}"),
    })
}

/// The first rollback folder that is not there or can be deleted. Windows does
/// not delete a running program, so the folder of the last update stays while
/// the launcher that made it is open: a second window, or an update asked for
/// again before reopening. That is no reason to refuse the new one.
fn free_rollback(updates: &Path) -> Result<PathBuf> {
    let mut first = None;
    for number in 1..=ROLLBACKS {
        let folder = rollback_folder(updates, number);
        match remove_tree(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) => first = first.or(Some(error)),
        }
    }
    Err(first.context("update_no_rollback")?)
}

/// What an update leaves behind. A rollback folder holds the launcher that was
/// running during it, so it can only go at a later start, and only once the
/// files that replaced it are there.
pub fn remove_leftovers(root: &Path) {
    let updates = root.join("updates");
    let _ = std::fs::remove_file(updates.join("package.zip"));
    let _ = remove_tree(&updates.join("staging"));
    if root.join("bin").join("vectraseco.exe").is_file() && root.join("bin").join("shader-replace").is_dir() {
        for number in 1..=ROLLBACKS {
            let _ = remove_tree(&rollback_folder(&updates, number));
        }
    }
}

pub fn verify_signature(public_key_hex: &str, message: &[u8], signature_hex: &[u8]) -> Result<()> {
    let key: [u8; 32] = from_hex(public_key_hex.trim()).context("update_bad_key")?;
    let text = std::str::from_utf8(signature_hex).context("update_bad_signature")?;
    let signature: [u8; 64] = from_hex(text.trim()).context("update_bad_signature")?;
    VerifyingKey::from_bytes(&key)
        .context("update_bad_key")?
        .verify_strict(message, &Signature::from_bytes(&signature))
        .context("update_bad_signature")
}

/// The signed manifest is `version <tag>` and `<sha256>  <file>` lines. The
/// version line stops an old signed package being served under a new tag.
pub fn manifest_hash(manifest: &[u8], tag: &str, file: &str) -> Result<String> {
    let text = std::str::from_utf8(manifest).context("update_bad_manifest")?;
    let text = text.trim_start_matches('\u{feff}');
    if !text
        .lines()
        .any(|line| line.trim().strip_prefix("version ") == Some(tag))
    {
        bail!("update_wrong_version");
    }
    text.lines()
        .filter_map(|line| line.trim().split_once("  "))
        .find(|(_, name)| *name == file)
        .map(|(hash, _)| hash.to_ascii_lowercase())
        .context("update_bad_manifest")
}

fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.is_ascii() {
        return None;
    }
    let mut out = [0; N];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub(crate) fn sha256_hex(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Extracts the package. Only the files an update may replace are accepted,
/// and the runtime, its shader replacements and the launcher must all come.
pub fn stage_package(package: &Path, staging: &Path) -> Result<()> {
    let file = File::open(package)
        .with_context(|| format!("não foi possível abrir {}", package.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("o pacote não é um zip válido")?;
    let mut shaders = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let relative = safe_zip_path(entry.name())
            .filter(|relative| allowed(relative))
            .with_context(|| format!("entrada inesperada no zip: {}", entry.name()))?;
        if relative.starts_with("bin/shader-replace") {
            shaders += 1;
        }
        let dest = staging.join(relative);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::io::copy(&mut entry, &mut File::create(&dest)?)?;
    }
    for exe in ["vectraseco-launcher.exe", "bin/vectraseco.exe"] {
        let mut magic = [0; 2];
        File::open(staging.join(exe))
            .and_then(|mut file| file.read_exact(&mut magic))
            .with_context(|| format!("update_incomplete: {exe}"))?;
        if &magic != b"MZ" {
            bail!("update_incomplete: {exe}");
        }
    }
    if shaders == 0 {
        bail!("update_incomplete: bin/shader-replace");
    }
    Ok(())
}

fn allowed(relative: &Path) -> bool {
    ["vectraseco-launcher.exe", "bin/vectraseco.exe", "LICENSE", "NOTICE.md"]
        .iter()
        .any(|name| relative == Path::new(name))
        || relative.starts_with("bin/shader-replace")
}

/// Swaps the staged files in, the old ones going to `rollback`. Any failure
/// puts back everything already moved. `shader-replace` is swapped whole, so
/// going back a version leaves no newer file behind.
pub fn apply_staged(root: &Path, staging: &Path, launcher: &Path, rollback: &Path) -> Result<()> {
    remove_tree(rollback)?;
    std::fs::create_dir_all(rollback)?;
    std::fs::create_dir_all(root.join("bin"))?;
    let units = [
        ("bin/vectraseco.exe", root.join("bin").join("vectraseco.exe")),
        ("bin/shader-replace", root.join("bin").join("shader-replace")),
        ("LICENSE", root.join("LICENSE")),
        ("NOTICE.md", root.join("NOTICE.md")),
        // Last: the running launcher, which may be renamed but not deleted.
        ("vectraseco-launcher.exe", launcher.to_path_buf()),
    ];
    // (from, to) of every rename done, to be undone in reverse.
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut step = |from: PathBuf, to: PathBuf| -> Result<()> {
        std::fs::rename(&from, &to)
            .with_context(|| format!("não foi possível mover {}", from.display()))?;
        moved.push((from, to));
        Ok(())
    };
    let mut swap = || -> Result<()> {
        for (index, (name, dest)) in units.iter().enumerate() {
            let source = staging.join(name);
            if !source.exists() {
                continue;
            }
            if dest.exists() {
                step(dest.clone(), rollback.join(index.to_string()))?;
            }
            step(source, dest.clone())?;
        }
        Ok(())
    };
    let result = swap();
    if result.is_err() {
        for (from, to) in moved.iter().rev() {
            let _ = std::fs::rename(to, from);
        }
    }
    result
}

fn remove_tree(path: &Path) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("não foi possível apagar {}", path.display()))
        }
        _ => Ok(()),
    }
}

fn safe_zip_path(name: &str) -> Option<PathBuf> {
    let name = name.replace('\\', "/");
    let mut relative = PathBuf::new();
    for component in Path::new(&name).components() {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!relative.as_os_str().is_empty()).then_some(relative)
}

/// Ordered by the SemVer precedence rules: the derived order follows the fields
/// (and the variants of `Identifier`) as they are declared.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    /// A final version ranks above every pre-release of the same numbers.
    is_final: bool,
    pre: Vec<Identifier>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    Number(u64),
    Text(String),
}

/// Loose on purpose: a leading `v`, a missing minor or patch and `+build`
/// (ignored) are accepted.
fn parse_version(text: &str) -> Option<Version> {
    let text = text.trim().trim_start_matches(['v', 'V']);
    let text = text.split('+').next()?;
    let (numeric, pre) = match text.split_once('-') {
        Some((numeric, pre)) => (numeric, Some(pre)),
        None => (text, None),
    };
    let mut parts = numeric.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    let is_final = pre.is_none();
    let pre = match pre {
        Some(pre) => pre.split('.').map(parse_identifier).collect::<Option<_>>()?,
        None => Vec::new(),
    };
    Some(Version { major, minor, patch, is_final, pre })
}

fn parse_identifier(text: &str) -> Option<Identifier> {
    if text.is_empty() {
        None
    } else if text.bytes().all(|byte| byte.is_ascii_digit()) {
        text.parse().ok().map(Identifier::Number)
    } else {
        Some(Identifier::Text(text.to_owned()))
    }
}

fn get(url: &str, timeout: Duration) -> Result<ureq::http::Response<ureq::Body>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(timeout))
        .build()
        .into();
    agent
        .get(url)
        .header("User-Agent", "vectraseco-launcher")
        .header("Accept", "application/vnd.github+json, application/octet-stream")
        .call()
        .with_context(|| format!("falha ao acessar {url}"))
}

fn fetch_json(url: &str) -> Result<Value> {
    get(url, Duration::from_secs(10))?
        .body_mut()
        .read_json()
        .context("a resposta não veio em JSON")
}

fn fetch_bytes(url: &str) -> Result<Vec<u8>> {
    get(url, Duration::from_secs(30))?
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_vec()
        .context("update_bad_manifest")
}

/// `progress` gets the bytes written so far and the size, when the server tells it.
pub(crate) fn download_file(
    url: &str,
    dest: &Path,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    let mut response = get(url, Duration::from_secs(30 * 60))?;
    let total = response.body().content_length();
    let mut file =
        File::create(dest).with_context(|| format!("não foi possível criar {}", dest.display()))?;
    let mut reader = response.body_mut().as_reader();
    let mut buffer = vec![0; 64 * 1024];
    let mut done = 0;
    loop {
        let read = reader.read(&mut buffer).context("falha ao baixar o arquivo")?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read]).context("falha ao gravar o arquivo baixado")?;
        done += read as u64;
        progress(done, total);
    }
    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "vectraseco-launcher-update-{label}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.0.join(name)).unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn package(scratch: &Scratch, entries: &[(&str, &str)]) -> PathBuf {
        let path = scratch.0.join("package.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for (name, text) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn releases_keep_versions_and_mark_what_can_be_installed() {
        let asset = |name: &str| serde_json::json!({"name": name, "browser_download_url": name});
        let json = serde_json::json!([
            {"tag_name": "v0.2.0", "body": "notas", "assets": [
                asset("vectraseco-windows.zip"), asset(MANIFEST), asset(SIGNATURE)]},
            {"tag_name": "v0.1.0", "assets": [asset("vectraseco-windows.zip")]},
            {"tag_name": "v0.3.0", "draft": true},
            {"tag_name": "../x"}
        ]);
        let releases = parse_releases(&json, "0.1.0").unwrap();
        assert_eq!(releases.len(), 2);
        assert!(releases[0].installable && releases[0].is_newer);
        assert!(!releases[1].installable && releases[1].is_current);
    }

    #[test]
    fn versions_are_ordered_by_semver_precedence() {
        let order = [
            "0.1.4",
            "0.1.5-1",
            "0.1.5-alpha",
            "0.1.5-alpha.1",
            "0.1.5-beta.1",
            "0.1.5-beta.2",
            "0.1.5-beta.10",
            "0.1.5-rc.1",
            "0.1.5",
            "0.1.6-beta.1",
        ];
        for (i, older) in order.iter().enumerate() {
            for (j, newer) in order.iter().enumerate() {
                assert_eq!(is_newer_version(newer, older), j > i, "{newer} over {older}");
            }
        }
    }

    #[test]
    fn loose_version_forms_are_read_and_unreadable_ones_are_neither_newer_nor_current() {
        for (loose, exact) in [
            (" v0.1.5 ", "0.1.5"),
            ("V0.1", "0.1.0"),
            ("1", "1.0.0"),
            ("0.1.5+build-7", "0.1.5"),
            ("v0.1.5-beta.1+abc", "0.1.5-beta.1"),
        ] {
            assert!(parse_version(loose) == parse_version(exact), "{loose}");
            assert!(parse_version(loose).is_some(), "{loose}");
        }
        for bad in ["", "nightly", "v", "0.x.1", "0.1.5-", "0.1.5-beta..1"] {
            assert!(parse_version(bad).is_none(), "{bad}");
            assert!(!is_newer_version(bad, "0.1.0") && !is_newer_version("0.1.0", bad), "{bad}");
            if valid_tag(bad) {
                let releases = parse_releases(&serde_json::json!([{"tag_name": bad}]), bad).unwrap();
                assert!(!releases[0].is_newer && !releases[0].is_current, "{bad}");
            }
        }
    }

    #[test]
    fn a_beta_user_is_offered_the_final_version_and_only_the_exact_one_is_current() {
        let json = serde_json::json!([
            {"tag_name": "v0.1.5"},
            {"tag_name": "v0.1.5-beta.2", "prerelease": true},
            {"tag_name": "v0.1.5-beta.1", "prerelease": true}
        ]);
        let marks = |current: &str| -> Vec<(bool, bool)> {
            let releases = parse_releases(&json, current).unwrap();
            releases.iter().map(|item| (item.is_newer, item.is_current)).collect()
        };
        assert_eq!(marks("0.1.5-beta.1"), [(true, false), (true, false), (false, true)]);
        assert_eq!(marks("0.1.5-beta.2"), [(true, false), (false, true), (false, false)]);
        assert_eq!(marks("0.1.5"), [(false, true), (false, false), (false, false)]);
    }

    #[test]
    fn the_next_source_is_used_when_one_fails() {
        let sources = ["https://a", "https://b", "https://c"].map(str::to_owned);
        let (index, found) = first_working(&sources, |source| match source {
            "https://a" => bail!("down"),
            other => Ok(other.to_owned()),
        })
        .unwrap();
        assert_eq!((index, found.as_str()), (1, "https://b"));
        let error = first_working(&sources, |source| -> Result<()> { bail!("{source}") });
        assert_eq!(error.unwrap_err().to_string(), "https://a");
    }

    #[test]
    fn the_reserve_address_must_be_https_and_comes_last() {
        let scratch = Scratch::new("source");
        assert_eq!(sources(&scratch.0).len(), RELEASE_SOURCES.len());
        for bad in ["http://a.example/r", "file:///c:/r.json", "https://a b"] {
            assert!(set_reserve_source(&scratch.0, bad).is_err(), "{bad}");
        }
        set_reserve_source(&scratch.0, " https://a.example/r.json ").unwrap();
        assert_eq!(sources(&scratch.0).last().unwrap(), "https://a.example/r.json");
        set_reserve_source(&scratch.0, "").unwrap();
        set_reserve_source(&scratch.0, "").unwrap();
        assert_eq!(reserve_source(&scratch.0), None);
    }

    #[test]
    fn a_release_is_found_by_tag_and_progress_needs_a_size() {
        let list = serde_json::json!([{"tag_name": "v1", "draft": true}, {"tag_name": "v2"}]);
        assert!(find_release(&list, "v1").is_none());
        assert!(find_release(&list, "v2").is_some());
        assert_eq!(percent(50, None), None);
        assert_eq!(percent(0, Some(0)), None);
        assert_eq!(percent(1, Some(3)), Some(33));
        assert_eq!(percent(9, Some(3)), Some(100));
    }

    #[test]
    fn the_built_in_key_is_usable_and_refuses_other_signers() {
        let manifest = b"version v9.9.9\n";
        let other = SigningKey::from_bytes(&[7; 32]).sign(manifest);
        let error = verify_signature(UPDATE_PUBLIC_KEY.unwrap(), manifest, hex(&other.to_bytes()).as_bytes());
        assert_eq!(error.unwrap_err().to_string(), "update_bad_signature");
    }

    #[test]
    fn only_a_signed_manifest_for_this_version_is_accepted() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = hex(key.verifying_key().as_bytes());
        let manifest = b"version v0.2.0\nABCD  vectraseco-windows.zip\n";
        let signature = hex(&key.sign(manifest).to_bytes());
        verify_signature(&public, manifest, signature.as_bytes()).unwrap();
        assert!(verify_signature(&public, b"other", signature.as_bytes()).is_err());
        assert!(verify_signature(&public, manifest, b"00").is_err());
        assert_eq!(
            manifest_hash(manifest, "v0.2.0", "vectraseco-windows.zip").unwrap(),
            "abcd"
        );
        assert!(manifest_hash(manifest, "v0.3.0", "vectraseco-windows.zip").is_err());
        assert!(manifest_hash(manifest, "v0.2.0", "other.zip").is_err());
    }

    #[test]
    fn a_package_must_be_complete_and_hold_nothing_else() {
        let scratch = Scratch::new("stage");
        let full = [
            ("vectraseco-launcher.exe", "MZl"),
            ("bin/vectraseco.exe", "MZr"),
            ("bin/shader-replace/a.dxil", "a"),
        ];
        stage_package(&package(&scratch, &full), &scratch.0.join("ok")).unwrap();
        assert!(
            stage_package(&package(&scratch, &full[..2]), &scratch.0.join("short")).is_err()
        );
        for bad in ["user.env", "../vectraseco.exe", "data/save"] {
            let mut entries = full.to_vec();
            entries.push((bad, "x"));
            assert!(stage_package(&package(&scratch, &entries), &scratch.0.join("bad")).is_err());
        }
    }

    #[test]
    fn a_swap_replaces_the_shader_folder_whole_and_undoes_itself_on_failure() {
        let scratch = Scratch::new("swap");
        scratch.write("bin/vectraseco.exe", "old");
        scratch.write("bin/shader-replace/newer.dxil", "old");
        scratch.write("vectraseco-launcher.exe", "old");
        scratch.write("staging/bin/vectraseco.exe", "new");
        scratch.write("staging/bin/shader-replace/a.dxil", "new");
        scratch.write("staging/vectraseco-launcher.exe", "new");
        let launcher = scratch.0.join("vectraseco-launcher.exe");
        let staging = scratch.0.join("staging");
        let rollback = scratch.0.join("rollback");

        // A launcher path whose folder is not there makes the last step fail.
        let lost = scratch.0.join("nowhere").join("vectraseco-launcher.exe");
        assert!(apply_staged(&scratch.0, &staging, &lost, &rollback).is_err());
        assert_eq!(scratch.read("bin/vectraseco.exe"), "old");
        assert_eq!(scratch.read("bin/shader-replace/newer.dxil"), "old");
        assert_eq!(scratch.read("staging/bin/vectraseco.exe"), "new");

        apply_staged(&scratch.0, &staging, &launcher, &rollback).unwrap();
        assert_eq!(scratch.read("bin/vectraseco.exe"), "new");
        assert_eq!(scratch.read("vectraseco-launcher.exe"), "new");
        assert!(!scratch.0.join("bin/shader-replace/newer.dxil").exists());
        assert!(rollback.join("1").join("newer.dxil").is_file());
    }

    /// Not a test: the program `an_open_launcher_does_not_stop_the_next_update`
    /// keeps running, until its input closes.
    #[test]
    #[ignore = "run by another test"]
    fn stays_open() {
        println!("open");
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    }

    #[test]
    fn an_open_launcher_does_not_stop_the_next_update() {
        let scratch = Scratch::new("open");
        let updates = scratch.0.join("updates");
        let launcher = scratch.0.join("vectraseco-launcher.exe");
        let staging = updates.join("staging");
        std::fs::copy(std::env::current_exe().unwrap(), &launcher).unwrap();
        let mut open = std::process::Command::new(&launcher)
            .args(["--exact", "updater::tests::stays_open", "--ignored", "--nocapture"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // While Windows is still starting it, its file cannot be moved either.
        let mut said = std::io::BufReader::new(open.stdout.take().unwrap());
        let mut line = String::new();
        while !line.contains("open") {
            line.clear();
            assert_ne!(std::io::BufRead::read_line(&mut said, &mut line).unwrap(), 0);
        }

        scratch.write("bin/vectraseco.exe", "one");
        scratch.write("bin/shader-replace/a.dxil", "one");
        for (version, folder) in [("two", "rollback"), ("three", "rollback-2")] {
            scratch.write("updates/staging/bin/vectraseco.exe", version);
            scratch.write("updates/staging/vectraseco-launcher.exe", version);
            let rollback = free_rollback(&updates).unwrap();
            assert_eq!(rollback, updates.join(folder));
            apply_staged(&scratch.0, &staging, &launcher, &rollback).unwrap();
            assert_eq!(scratch.read("bin/vectraseco.exe"), version);
            assert_eq!(scratch.read("vectraseco-launcher.exe"), version);
        }
        // What the update stopped on before: the first launcher is still open.
        #[cfg(windows)]
        assert_eq!(
            std::fs::remove_dir_all(updates.join("rollback")).unwrap_err().raw_os_error(),
            Some(5)
        );

        drop(open.stdin.take());
        open.wait().unwrap();
        remove_leftovers(&scratch.0);
        assert!(!updates.join("rollback").exists() && !updates.join("rollback-2").exists());
        assert_eq!(scratch.read("bin/vectraseco.exe"), "three");
    }
}
