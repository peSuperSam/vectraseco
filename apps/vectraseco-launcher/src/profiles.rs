//! Named sets of the screen's settings and `user.env` (`<root>\profiles.json`),
//! and going back to the defaults.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::LauncherConfig;

#[derive(Serialize, Deserialize)]
struct Profile {
    config: LauncherConfig,
    user_env: String,
}

fn load(root: &Path) -> Result<BTreeMap<String, Profile>> {
    match std::fs::read_to_string(root.join("profiles.json")) {
        Ok(text) => serde_json::from_str(&text).context("profiles_invalid"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e.into()),
    }
}

fn store(root: &Path, all: &BTreeMap<String, Profile>) -> Result<()> {
    crate::cache::write_atomic(&root.join("profiles.json"), serde_json::to_string_pretty(all)?)?;
    Ok(())
}

pub fn names(root: &Path) -> Result<Vec<String>> {
    Ok(load(root)?.into_keys().collect())
}

/// Saves the current settings as `name`, over one of the same name.
pub fn save(root: &Path, name: &str) -> Result<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        bail!("invalid_profile_name");
    }
    let mut all = load(root)?;
    let profile = Profile {
        config: LauncherConfig::load(root)?,
        user_env: crate::user_env::read_text(root)?,
    };
    all.insert(name.to_owned(), profile);
    store(root, &all)
}

pub fn delete(root: &Path, name: &str) -> Result<()> {
    let mut all = load(root)?;
    all.remove(name);
    store(root, &all)
}

/// The language, the tour and what the window does after Play are the launcher's
/// own: a profile or a reset leaves them.
fn replace_config(root: &Path, mut new: LauncherConfig) -> Result<()> {
    let now = LauncherConfig::load(root)?;
    new.language = now.language;
    new.onboarding_seen = now.onboarding_seen;
    new.post_launch = now.post_launch;
    new.save(root)
}

pub fn apply(root: &Path, name: &str) -> Result<()> {
    let mut all = load(root)?;
    let profile = all.remove(name).context("no_such_profile")?;
    replace_config(root, profile.config)?;
    if !profile.user_env.is_empty() || root.join("user.env").exists() {
        crate::user_env::write_text(root, &profile.user_env)?;
    }
    Ok(())
}

pub fn reset(root: &Path) -> Result<()> {
    replace_config(root, LauncherConfig::default())
}

#[cfg(test)]
#[test]
fn a_profile_brings_the_settings_back_and_keeps_the_language() {
    let root = std::env::temp_dir().join(format!("vectraseco-profiles-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut config = LauncherConfig {
        skip_intro: false,
        ..LauncherConfig::default()
    };
    config.save(&root).unwrap();
    std::fs::write(root.join("user.env"), "VSECO_HDR=1\n").unwrap();
    save(&root, "mine").unwrap();
    config.skip_intro = true;
    config.language = "en".to_owned();
    config.save(&root).unwrap();
    std::fs::write(root.join("user.env"), "").unwrap();
    apply(&root, "mine").unwrap();
    let back = LauncherConfig::load(&root).unwrap();
    assert!(!back.skip_intro);
    assert_eq!(back.language, "en");
    assert_eq!(crate::user_env::read_text(&root).unwrap(), "VSECO_HDR=1\n");
    reset(&root).unwrap();
    assert!(LauncherConfig::load(&root).unwrap().skip_intro);
    std::fs::remove_dir_all(&root).unwrap();
}
