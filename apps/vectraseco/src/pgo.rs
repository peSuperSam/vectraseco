//! The learning build (`pgo-train`): what it counted, written as it runs.
//!
//! The compiler's profile runtime writes its counts once, from an exit
//! function, and the title's end (`TerminateProcess`) runs none. Here they are
//! written every [`EVERY`] and set back to zero, each time to a file of its
//! own named by the second it was written (UTC, as the log's times), so that
//! `llvm-profdata merge` can be given only the files of the lap and not the
//! menu's and the loading's. They go where `-C profile-generate` says.

use std::ffi::{CStr, CString, c_char, c_int};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const EVERY: Duration = Duration::from_secs(30);

// The profile runtime, linked by `-C profile-generate`.
unsafe extern "C" {
    fn __llvm_profile_get_filename() -> *const c_char;
    fn __llvm_profile_set_filename(name: *const c_char);
    fn __llvm_profile_write_file() -> c_int;
    fn __llvm_profile_reset_counters();
}

/// Starts the thread that writes them.
pub(crate) fn start() {
    // SAFETY: the runtime's own string, NUL-terminated and never freed.
    let default = unsafe { CStr::from_ptr(__llvm_profile_get_filename()) };
    let mut folder = PathBuf::from(default.to_string_lossy().into_owned());
    folder.pop();
    let spawned = std::thread::Builder::new()
        .name("vectraseco-pgo".into())
        .spawn(move || {
            if let Err(e) = std::fs::create_dir_all(&folder) {
                tracing::error!(folder = %folder.display(), "learning build: no folder for the counts: {e}");
                return;
            }
            tracing::info!(folder = %folder.display(), "learning build: the counts are written there as it runs");
            loop {
                std::thread::sleep(EVERY);
                write(&folder);
            }
        });
    if let Err(e) = spawned {
        tracing::error!("learning build: no thread to write the counts: {e}");
    }
}

fn write(folder: &std::path::Path) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_secs());
    let file = folder.join(format!("vectraseco-{}-{now}.profraw", std::process::id()));
    let Ok(name) = CString::new(file.to_string_lossy().into_owned()) else {
        return;
    };
    // SAFETY: the runtime copies the name. Other threads count meanwhile: a
    // count of theirs between the write and the reset is lost, no more.
    let failed = unsafe {
        __llvm_profile_set_filename(name.as_ptr());
        let failed = __llvm_profile_write_file();
        __llvm_profile_reset_counters();
        failed
    };
    if failed != 0 {
        tracing::error!(file = %file.display(), "learning build: the counts were not written");
    }
}
