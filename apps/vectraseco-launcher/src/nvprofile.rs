//! NVIDIA's shader heap, looked at before each Play and set when it is too small.
//!
//! The driver gives compiled shaders 512 MiB unless a profile says otherwise, and the
//! card can be lost when they do not fit. `vectraseco.exe nv-profile` reads and writes
//! that profile. Writing it needs an administrator, so Windows asks first.

use std::path::Path;

/// The least the game is left with: 1024 is a size a player can have picked.
const ENOUGH_MB: u32 = 1024;

/// What was found of the heap, as the window gets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Heap {
    Enough,
    Low,
    /// It could not be read: nothing is asked for on a guess.
    Unknown,
}

fn judge(mb: Option<u32>) -> Heap {
    match mb {
        Some(mb) if mb >= ENOUGH_MB => Heap::Enough,
        Some(_) => Heap::Low,
        None => Heap::Unknown,
    }
}

/// `nv-profile --read` ends with the size in MiB alone, 0 for the driver's own. The
/// runtime can say something of its start before it.
fn parse(output: &str) -> Option<u32> {
    output.lines().last()?.trim().parse().ok()
}

/// How writing the profile ended, from the helper's exit code and what is read after it.
fn outcome(exit_code: u32, now: Heap) -> Result<(), String> {
    match now {
        Heap::Enough => Ok(()),
        Heap::Unknown if exit_code == 0 => Ok(()),
        _ => Err("nv_profile_failed".to_owned()),
    }
}

#[cfg(windows)]
pub fn check(runtime: &Path) -> Heap {
    // Wine's driver has no such profile.
    if on_wine() {
        return Heap::Enough;
    }
    judge(read(runtime))
}

#[cfg(not(windows))]
pub fn check(_runtime: &Path) -> Heap {
    Heap::Enough
}

/// Asks Windows for permission, sets 2048 MiB, waits for it and reads it back.
/// `owner` is the window the question belongs to.
#[cfg(windows)]
pub fn apply(runtime: &Path, owner: isize) -> Result<(), String> {
    let exit_code = run_elevated(runtime, owner)?;
    outcome(exit_code, judge(read(runtime)))
}

#[cfg(not(windows))]
pub fn apply(_runtime: &Path, _owner: isize) -> Result<(), String> {
    Err("windows_only".to_owned())
}

#[cfg(windows)]
fn on_wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let ntdll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
    // SAFETY: both names are NUL-terminated, and ntdll is loaded in every process.
    unsafe {
        let module = GetModuleHandleW(ntdll.as_ptr());
        !module.is_null()
            && GetProcAddress(module, c"wine_get_version".as_ptr().cast()).is_some()
    }
}

#[cfg(windows)]
fn read(runtime: &Path) -> Option<u32> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    /// A driver that does not answer must not hold Play.
    const LONGEST: Duration = Duration::from_secs(5);
    let mut child = Command::new(runtime)
        .args(["nv-profile", "--read"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let began = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if began.elapsed() < LONGEST => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    // A few digits: they fit the pipe, so the wait above could not block on them.
    let text = std::io::read_to_string(child.stdout.take()?).ok()?;
    parse(&text)
}

/// Runs `nv-profile --mb 2048` as an administrator and gives its exit code.
#[cfg(windows)]
fn run_elevated(runtime: &Path, owner: isize) -> Result<u32, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_CANCELLED, GetLastError, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    /// Counted from the player's yes; the write itself takes well under a second.
    const LONGEST_MS: u32 = 30_000;
    let wide = |s: &OsStr| -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() };
    let verb = wide(OsStr::new("runas"));
    let file = wide(runtime.as_os_str());
    let params = wide(OsStr::new("nv-profile --mb 2048"));
    // SAFETY: the strings are NUL-terminated UTF-16 and outlive the call, the structure
    // carries its own size, and the process handle is closed once, after its last use.
    unsafe {
        let com = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            hwnd: owner as _,
            lpVerb: verb.as_ptr(),
            lpFile: file.as_ptr(),
            lpParameters: params.as_ptr(),
            nShow: SW_HIDE,
            ..std::mem::zeroed()
        };
        let started = ShellExecuteExW(&mut info) != 0;
        let error = GetLastError();
        if com >= 0 {
            CoUninitialize();
        }
        if !started {
            return Err(if error == ERROR_CANCELLED {
                "nv_profile_refused".to_owned()
            } else {
                "nv_profile_failed".to_owned()
            });
        }
        if info.hProcess.is_null() {
            return Err("nv_profile_failed".to_owned());
        }
        let ended = WaitForSingleObject(info.hProcess, LONGEST_MS) == WAIT_OBJECT_0;
        let mut code = 1;
        let known = ended && GetExitCodeProcess(info.hProcess, &mut code) != 0;
        CloseHandle(info.hProcess);
        Ok(if known { code } else { 1 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_heap_known_to_be_small_is_low() {
        let of = |text: &str| judge(parse(text));
        assert_eq!(of("0\r\n"), Heap::Low);
        assert_eq!(of("512\n"), Heap::Low);
        assert_eq!(of("1024\n"), Heap::Enough);
        assert_eq!(of("2048\n"), Heap::Enough);
        assert_eq!(of("D3D12 runtime: SDK version 616\r\n2048\r\n"), Heap::Enough);
        // No driver, an older runtime's text, or nothing at all.
        assert_eq!(of(""), Heap::Unknown);
        assert_eq!(of("vectraseco.exe: in no profile"), Heap::Unknown);
    }

    #[test]
    fn applied_means_read_back() {
        assert!(outcome(0, Heap::Enough).is_ok());
        assert!(outcome(0, Heap::Unknown).is_ok());
        assert!(outcome(0, Heap::Low).is_err());
        assert!(outcome(1, Heap::Low).is_err());
        assert!(outcome(1, Heap::Unknown).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_runtime_that_cannot_run_is_unknown() {
        assert_eq!(read(Path::new(r"C:\nowhere\vectraseco.exe")), None);
    }
}
