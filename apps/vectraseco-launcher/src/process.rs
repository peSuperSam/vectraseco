//! Win32 process inspection: is this install's `vectraseco.exe` still running?

use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

#[cfg(windows)]
use crate::runner::{LEGACY_RUNTIME_FILE, RUNTIME_FILE};
use crate::runner::resolve_runtime;

/// Whether `vectraseco.exe` from this install is still running.
pub fn runtime_is_running(root: &Path, pid: Option<u32>) -> bool {
    let Some(runtime) = resolve_runtime(root) else {
        return false;
    };
    if pid.is_some_and(|id| process_is_runtime(id, &runtime)) {
        return true;
    }
    find_runtime_pid(&runtime).is_some()
}

#[cfg(windows)]
fn process_is_runtime(pid: u32, runtime: &Path) -> bool {
    image_path(pid).is_some_and(|path| same_exe(&path, runtime))
}

#[cfg(not(windows))]
fn process_is_runtime(_pid: u32, _runtime: &Path) -> bool {
    false
}

#[cfg(windows)]
fn find_runtime_pid(runtime: &Path) -> Option<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: a process snapshot walked with a sized entry, then closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..std::mem::zeroed()
        };
        let mut pid = None;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            if exe_is_vectraseco(&entry.szExeFile) && process_is_runtime(entry.th32ProcessID, runtime)
            {
                pid = Some(entry.th32ProcessID);
                break;
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        pid
    }
}

#[cfg(not(windows))]
fn find_runtime_pid(_runtime: &Path) -> Option<u32> {
    None
}

#[cfg(windows)]
fn exe_is_vectraseco(name: &[u16]) -> bool {
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let name = String::from_utf16_lossy(&name[..end]);
    [RUNTIME_FILE, LEGACY_RUNTIME_FILE]
        .iter()
        .any(|file| name.eq_ignore_ascii_case(file))
}

#[cfg(windows)]
fn image_path(pid: u32) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    // SAFETY: query-only handle for this pid; closed before return.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 32768];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 || size == 0 {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(
            &buf[..size as usize],
        )))
    }
}

fn same_exe(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => left == right,
    }
}
