//! Platform-level data formats, shared by every Xbox Series title.
//!
//! Each module is pure (bytes in, bytes out, no I/O): [`texture`] (the
//! GPU's tiled texture layouts and copies to and from linear rows). Planned:
//! BCPack textures, audio codecs (XMA2, Opus), and the zlib streams used by
//! hardware decompression.

pub mod abc;
pub mod bcpack;
pub mod gfx;
pub mod texture;
pub mod xma;

pub(crate) fn env_var_os(name: &str) -> Option<std::ffi::OsString> {
    let Some(suffix) = ["VSECO_", "OLYPORT_", "LARP_"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
    else {
        return std::env::var_os(name);
    };
    ["VSECO_", "OLYPORT_", "LARP_"]
        .iter()
        .find_map(|prefix| std::env::var_os(format!("{prefix}{suffix}")))
}

#[cfg(test)]
pub(crate) fn env_var(name: &str) -> Result<String, std::env::VarError> {
    let Some(suffix) = ["VSECO_", "OLYPORT_", "LARP_"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
    else {
        return std::env::var(name);
    };
    for prefix in ["VSECO_", "OLYPORT_", "LARP_"] {
        match std::env::var(format!("{prefix}{suffix}")) {
            Err(std::env::VarError::NotPresent) => {}
            found => return found,
        }
    }
    Err(std::env::VarError::NotPresent)
}
