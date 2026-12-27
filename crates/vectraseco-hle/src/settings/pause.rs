//! The "Vectra" row of the title's own pause menu, which opens the settings
//! menu (`super::menu`).
//!
//! When the title reads the two resources that describe its pause menu, it is
//! handed a copy in memory with one row more, cloned from its Settings row,
//! and an event that the row raises. The title lays the row out, moves its
//! focus and takes its presses as it does for its own rows. The row opens
//! the title's own Settings page with our tabs in it ([`page`]), or the menu
//! drawn over the game where that cannot be. No file is changed. Build
//! 1.0.2.1 only: every place is checked before anything is written, and
//! where one differs there is no row and F10 opens the menu ([`installed`]).
//! Credits: `NOTICE.md`.

mod icon;
mod page;
mod resources;

use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use vectraseco_loader::{
    LoadedImage,
    callhook::{self, Regs},
    detour,
};

pub(super) use page::{stale, takes_press};

/// The title's hash of `VECTRA_OPEN_MENU`, the event the row raises.
const OPEN_EVENT: u32 = title_hash("VECTRA_OPEN_MENU");
/// The title's hash of `VECTRA_PAUSE_MENU`, the row's text key.
const LABEL_KEY: u32 = title_hash("VECTRA_PAUSE_MENU");
/// The row's text: a name, the same in every language.
const LABEL: &CStr = c"Vectra";

/// The title's hash of a name (Jenkins one-at-a-time over lower case).
const fn title_hash(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut hash = 0u32;
    let mut i = 0;
    while i < bytes.len() {
        hash = hash.wrapping_add(bytes[i].to_ascii_lowercase() as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

type DestroyReader = unsafe extern "system" fn(*mut u8);
static ORIGINAL_DESTROY: AtomicUsize = AtomicUsize::new(0);
type LookupText = unsafe extern "system" fn(*mut u8, u32, u32) -> *const c_char;
static ORIGINAL_LOOKUP: AtomicUsize = AtomicUsize::new(0);
type ReadStream = unsafe extern "system" fn(*mut u64, *mut u8, u32) -> u32;
static READ_STREAM: OnceLock<ReadStream> = OnceLock::new();
static STREAMS: Mutex<Vec<(Box<[u64; 6]>, Vec<u8>)>> = Mutex::new(Vec::new());
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether this build's pause menu gets our row: [`install`] found every place
/// it changes. The title reads the menu's resources later, some at its first
/// pause.
pub(super) fn installed() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Installs the action receiver before the title executes.
///
/// # Safety
///
/// The image must be the mapped, relocated Series 1.0.2.1 build. No title
/// thread may use the resources or the script event slot until this returns.
pub unsafe fn install(image: &LoadedImage) -> Result<(), &'static str> {
    let read = image
        .code_address(0x051d_2260)
        .map_err(|_| "invalid RBF stream reader")?;
    // SAFETY: this is the stream's read function on the identified build.
    let read = unsafe { std::mem::transmute::<usize, ReadStream>(read) };
    READ_STREAM
        .set(read)
        .map_err(|_| "pause resource reader already configured")?;
    let destructor = image
        .code_address(0x0164_2120)
        .map_err(|_| "invalid RBF reader destructor")?;
    // SAFETY: the title is stopped and the entry's whole instructions are checked.
    unsafe {
        detour(
            destructor,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
            &[],
            destroy_rbf_reader as *const () as usize,
            &ORIGINAL_DESTROY,
        )
    }
    .map_err(|_| "failed to hook RBF reader destructor")?;
    let text = image
        .code_address(0x0375_d280)
        .map_err(|_| "invalid UI text resolver")?;
    // SAFETY: the title is stopped and the original instructions and ABI are known.
    unsafe {
        detour(
            text,
            &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40],
            &[],
            lookup_text as *const () as usize,
            &ORIGINAL_LOOKUP,
        )
    }
    .map_err(|_| "failed to install pause label resolver")?;
    // SAFETY: both verified calls construct the RBF reader before reading
    // its input stream, and the title is still stopped.
    for rva in [0x0406_5888, 0x016b_31e8] {
        let site = image
            .code_address(rva)
            .map_err(|_| "invalid RBF constructor call")?;
        let constructor = image
            .code_address(0x016b_3200)
            .map_err(|_| "invalid RBF constructor")?;
        unsafe { callhook::redirect_call(site, constructor, observe_rbf_stream) }
            .map_err(|_| "failed to trace RBF input stream")?;
    }
    // The row stands without its own icon, so a failure here is no failure of the row.
    // SAFETY: by contract.
    if let Err(why) = unsafe { icon::install(image) } {
        tracing::warn!(why, "pause menu: the Vectra row keeps the title's icon");
    }
    // Without the page the row opens the drawn menu.
    // SAFETY: by contract.
    if let Err(why) = unsafe { page::install(image) } {
        tracing::warn!(why, "pause menu: the Vectra page is drawn over the game");
    }
    ACTIVE.store(true, Ordering::Release);
    // The pause menu's own open event, through the shared dispatcher.
    crate::scriptevents::register(takes_event);
    Ok(())
}

unsafe extern "C" fn observe_rbf_stream(regs: *mut Regs) {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: the verified calls pass a live stream as argument two.
    let stream = unsafe { (*regs).rdx as *const [u64; 6] };
    if stream.is_null() {
        return;
    }
    // SAFETY: this prefix of the stream includes the pointer, file offset,
    // buffer cursor, filled length and capacity used by the title reader.
    let fields = unsafe { stream.read_unaligned() };
    let buffer = fields[2] as *const u8;
    let position = fields[4] as u32;
    let size = (fields[4] >> 32) as usize;
    let capacity = fields[5] as u32 as usize;
    if buffer.is_null()
        || fields[3] != 0
        || position != 4
        || size < resources::PREFIX_LEN
        || !(size..=65_536).contains(&capacity)
    {
        return;
    }
    // SAFETY: the title's buffer reports `size` initialized bytes.
    let first = unsafe { std::slice::from_raw_parts(buffer, size) };
    if !first.starts_with(b"RBF0") {
        return;
    }
    let prefix = blake3::hash(&first[..resources::PREFIX_LEN]);
    let Some(resource) = resources::RESOURCES.iter().find(|r| r.matches(prefix)) else {
        return;
    };
    let patched = if let Some(patched) = resource.patched.get() {
        patched
    } else {
        let Some(read) = READ_STREAM.get() else {
            return;
        };
        // Read through a copy of the position and a separate refill buffer.
        // The title passes the stream's explicit byte offset to its backing reader.
        let mut staging = vec![0u8; capacity];
        staging[..size].copy_from_slice(first);
        let mut reader = fields;
        reader[2] = staging.as_mut_ptr() as u64;
        let mut original = vec![0u8; resource.size];
        // SAFETY: the copied stream refers to the same live backing reader,
        // uses our refill buffer and writes within `original`.
        let read_count = unsafe {
            read(
                reader.as_mut_ptr(),
                original.as_mut_ptr().add(position as usize),
                (original.len() - position as usize) as u32,
            )
        };
        if read_count as usize != original.len() - position as usize {
            tracing::warn!("pause menu: incomplete RBF resource read");
            return;
        }
        original[..position as usize].copy_from_slice(b"RBF0");
        let Some(patched) = resource.patch(&original) else {
            tracing::warn!("pause menu: RBF resource failed its content check");
            return;
        };
        tracing::info!(
            bytes = patched.len(),
            "pause menu: the Vectra row is in the title's resource"
        );
        resource.patched.get_or_init(|| patched)
    };
    // The patched bytes are shared and immutable, so the shadow gets its own
    // copy as the buffer: the title's reader refills through `fields[2]` up to
    // `fields[5]` and writes the cursor and filled length at `fields[4]`, so
    // it must never be handed the shared resource. Filled length and capacity
    // are the patched length, which keeps `size <= capacity` and means a
    // refill can never write past it.
    let mut buffer = patched.to_vec();
    let mut shadow = Box::new(fields);
    shadow[2] = buffer.as_mut_ptr() as u64;
    shadow[4] = ((buffer.len() as u64) << 32) | u64::from(position);
    shadow[5] = buffer.len() as u64;
    // SAFETY: the constructor stores argument two as its input stream.
    unsafe { (*regs).rdx = shadow.as_ptr() as u64 };
    STREAMS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((shadow, buffer));
}

unsafe extern "system" fn destroy_rbf_reader(reader: *mut u8) {
    // SAFETY: the destructor is called with a live reader, whose input stream
    // is the pointer at offset 8.
    let stream = if reader.is_null() {
        0
    } else {
        unsafe { reader.cast::<u64>().add(1).read_unaligned() }
    };
    let original = ORIGINAL_DESTROY.load(Ordering::Acquire);
    // SAFETY: the function the detour displaced, called as the title would.
    unsafe { std::mem::transmute::<usize, DestroyReader>(original)(reader) };
    // The original destructor has finished with the reader; only now can the
    // shadow stream it still points at be dropped.
    release_shadow_stream(stream);
}

fn release_shadow_stream(stream: u64) {
    let mut streams = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(index) = streams
        .iter()
        .position(|(shadow, _)| shadow.as_ptr() as u64 == stream)
    {
        streams.swap_remove(index);
    }
}

unsafe extern "system" fn lookup_text(cache: *mut u8, key: u32, policy: u32) -> *const c_char {
    if key == LABEL_KEY {
        return LABEL.as_ptr();
    }
    if let Some(text) = page::text(key) {
        return text;
    }
    // SAFETY: the detour publishes the function as it was before it patches
    // the entry; it has the title's text lookup ABI and gets the original
    // arguments.
    unsafe {
        let original = std::mem::transmute::<usize, LookupText>(ORIGINAL_LOOKUP.load(Ordering::Acquire));
        original(cache, key, policy)
    }
}

/// Takes the pause menu's own open event; every other event is the title's.
fn takes_event(event: u32) -> bool {
    if ACTIVE.load(Ordering::Acquire) && event == OPEN_EVENT {
        if page::ours() {
            return true;
        }
        tracing::info!("pause menu: opening the settings menu");
        super::menu::ask_open();
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_hash_as_the_title_hashes_them() {
        // The title's own text key of its Settings row.
        assert_eq!(title_hash("PM_INDX_SET"), 0x2226_fb22);
        assert_eq!(title_hash("pm_indx_set"), 0x2226_fb22);
        assert_ne!(OPEN_EVENT, LABEL_KEY);
    }

    #[test]
    fn the_shadow_stream_outlives_the_original_destructor() {
        let shadow = Box::new([0u64; 6]);
        let stream = shadow.as_ptr() as u64;
        let buffer = vec![0u8; 16];
        STREAMS.lock().unwrap().push((shadow, buffer));
        // The reader the title passes still holds the shadow pointer while
        // its original destructor runs; cleanup happens only afterwards.
        release_shadow_stream(stream);
        assert!(
            !STREAMS
                .lock()
                .unwrap()
                .iter()
                .any(|(s, _)| s.as_ptr() as u64 == stream)
        );
        release_shadow_stream(stream);
        assert!(STREAMS.lock().unwrap().is_empty());
    }
}
