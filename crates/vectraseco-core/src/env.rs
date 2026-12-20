//! Environment variable lookups: `VSECO_*` first, then the older `OLYPORT_*`
//! and `LARP_*` names.

use std::ffi::OsString;

const PREFIXES: [&str; 3] = ["VSECO_", "OLYPORT_", "LARP_"];

/// The names `name` goes by, the one preferred first, if it has one of the prefixes.
fn names(name: &str) -> Option<[String; 3]> {
    let suffix = PREFIXES.iter().find_map(|prefix| name.strip_prefix(prefix))?;
    Some(PREFIXES.map(|prefix| format!("{prefix}{suffix}")))
}

/// Reads `name` from the environment, under any of its prefixes.
pub fn var_os(name: &str) -> Option<OsString> {
    match names(name) {
        Some(all) => all.iter().find_map(std::env::var_os),
        None => std::env::var_os(name),
    }
}

/// UTF-8 counterpart of [`var_os`].
pub fn var(name: &str) -> Result<String, std::env::VarError> {
    let Some(all) = names(name) else {
        return std::env::var(name);
    };
    for name in all {
        match std::env::var(name) {
            Err(std::env::VarError::NotPresent) => {}
            found => return found,
        }
    }
    Err(std::env::VarError::NotPresent)
}

/// The name to show for `name`: the one that is set, the preferred first (and
/// when none is).
pub fn set_name(name: &str) -> String {
    let Some(all) = names(name) else {
        return name.to_owned();
    };
    let set = all.iter().position(|n| std::env::var_os(n).is_some());
    all[set.unwrap_or(0)].clone()
}

#[cfg(test)]
mod tests {
    use super::{names, set_name, var};

    #[test]
    fn every_prefix_maps_to_the_same_names() {
        let all = ["VSECO_SHADER_OPT", "OLYPORT_SHADER_OPT", "LARP_SHADER_OPT"];
        for name in all {
            assert_eq!(names(name), Some(all.map(str::to_owned)));
        }
        assert_eq!(names("RUST_LOG"), None);
    }

    #[test]
    fn the_newest_name_that_is_set_wins() {
        let [new, old, oldest] = names("VSECO_ENV_ORDER_TEST").expect("prefixed");
        // SAFETY: variables of this test's own.
        unsafe { std::env::set_var(&oldest, "1") };
        assert_eq!(var(&new).as_deref(), Ok("1"));
        assert_eq!(set_name(&new), oldest);
        unsafe { std::env::set_var(&old, "2") };
        assert_eq!(var(&oldest).as_deref(), Ok("2"));
        unsafe { std::env::set_var(&new, "3") };
        assert_eq!(var(&oldest).as_deref(), Ok("3"));
        assert_eq!(set_name(&oldest), new);
    }

    #[test]
    fn an_unset_variable_is_shown_by_its_newest_name() {
        assert_eq!(set_name("LARP_NOT_SET_ANYWHERE"), "VSECO_NOT_SET_ANYWHERE");
        assert_eq!(set_name("RUST_LOG"), "RUST_LOG");
    }
}
