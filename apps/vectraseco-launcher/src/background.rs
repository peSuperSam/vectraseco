//! The picture behind the window, chosen by the user from their own files and
//! copied to `<root>\background.<ext>`.

use std::path::Path;

use anyhow::{Context, Result, bail};

const KINDS: [(&str, &str); 4] = [("png", "png"), ("jpg", "jpeg"), ("jpeg", "jpeg"), ("webp", "webp")];
const MAX_BYTES: u64 = 10 * 1024 * 1024;

pub fn clear(root: &Path) -> Result<()> {
    for (extension, _) in KINDS {
        match std::fs::remove_file(root.join(format!("background.{extension}"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

pub fn set(root: &Path, picture: &Path) -> Result<()> {
    let extension = picture
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|e| KINDS.iter().any(|(known, _)| known == e))
        .context("background_type")?;
    if std::fs::metadata(picture)?.len() > MAX_BYTES {
        bail!("background_too_big");
    }
    let bytes = std::fs::read(picture)?;
    clear(root)?;
    crate::cache::write_atomic(&root.join(format!("background.{extension}")), bytes)?;
    Ok(())
}

/// The picture as a `data:` URL, the one kind the window's policy loads.
pub fn data_url(root: &Path) -> Option<String> {
    KINDS.iter().find_map(|(extension, mime)| {
        let bytes = std::fs::read(root.join(format!("background.{extension}"))).ok()?;
        Some(format!("data:image/{mime};base64,{}", base64(&bytes)))
    })
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
#[test]
fn a_picture_is_copied_in_and_read_back() {
    assert_eq!(base64(b"Ma"), "TWE=");
    assert_eq!(base64(b"Man!"), "TWFuIQ==");
    let root = std::env::temp_dir().join(format!("vectraseco-background-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("art.PNG"), b"Man").unwrap();
    set(&root, &root.join("art.PNG")).unwrap();
    assert_eq!(data_url(&root).unwrap(), "data:image/png;base64,TWFu");
    assert!(set(&root, &root.join("art.exe")).is_err());
    clear(&root).unwrap();
    assert_eq!(data_url(&root), None);
    std::fs::remove_dir_all(&root).unwrap();
}
