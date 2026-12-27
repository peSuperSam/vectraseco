//! AMD Radeon Anti-Lag 2 (the F10 menu's option, or `VSECO_ANTILAG2=1`; off
//! by default): asks the AMD driver (`amdxc64.dll`,
//! `AmdExtD3DCreateInterface`) to pace each frame's game tick right before
//! the title reads input.
//!
//! The SDK asks for its `Update` immediately before the application reads
//! the frame's input, which for this title is the start of a game tick on
//! its update thread (`apps/larp` `hooks::ingame_ticking`, before
//! `reflex::tick_begin`). The submit thread runs the frame a tick or two
//! after the update that read the input, so a call there would pace the
//! wrong frame; the update thread is where Reflex sleeps for the same
//! reason ([`crate::reflex`]). Outside the game (menus, the loading screen)
//! no tick runs and the driver is not called: the last state it was given
//! stands until the next tick.
//!
//! The SDK's state (mode and optional `maxFPS`) is given only when either
//! changes; a null update on every tick inserts the latency-reducing delay.
//! `maxFPS` follows larp's frame-rate cap (`VSECO_FRAME_RATE`, else the
//! settings' `frame_rate`), not the display refresh: a 30 fps cap gives 30,
//! and 0 (uncapped) gives 0, which disables the frame-rate limiter.
//!
//! - Off by default: nothing is looked for, loaded or called until the
//!   option is asked for ([`set`], from the settings at start or from the
//!   menu while the title runs). The ask reaches the driver at the next
//!   game tick; turning it off gives the driver `MODE_OFF` at that tick,
//!   once, and then nothing more (the interface stays, unused).
//! - Beside FSR frame generation on AMD's own swap chain it stays on, as the
//!   SDK provides for: the end of each of the title's frames is marked before
//!   its present ([`before_present`]), and AMD's swap chain, given our context
//!   as private data of the swap chain, tells the driver which pictures are
//!   generated. A driver that refuses the mark (or the delay) ends that for
//!   the run ([`BESIDE_REFUSED`]), and the next rule holds.
//! - Off while any other frame generation runs (both pace the queue): the
//!   driver is told off once as soon as [`crate::dlssfg`] or Streamline's
//!   DLSS-G generates, and on again once it stops.
//! - A silent no-op, logged once, when the AMD driver extension is
//!   unavailable: a card of another make (`amdxc64.dll` not loaded) or a
//!   driver that does not export `AmdExtD3DCreateInterface`/refuses the
//!   interface. The tick path then costs one atomically-loaded flag.
//!
//! Windows only; on other targets the module is empty (the caller is the
//! Windows-only title hook in `apps/larp`).

#![cfg(windows)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::core::{GUID, HRESULT, Interface};

/// `IAmdExtAntiLagApi` (`44085fbe-e839-40c5-bf38-0ebc5ab4d0a6`).
const IID_ANTI_LAG: GUID = GUID::from_u128(0x44085fbe_e839_40c5_bf38_0ebc5ab4d0a6);

/// SDK `APIData_v1`: 32 bytes. `max_fps` is the SDK's optional frame-rate
/// limiter; 0 disables it. It is the application's maximum target rate, not
/// the rate a frame happened to take.
#[repr(C)]
struct ApiDataV1 {
    size: u32,
    version: u32,
    /// [`MODE_ON`] or [`MODE_OFF`].
    mode: u32,
    control: *const u8,
    control_len: u32,
    max_fps: u32,
}
const _: () = assert!(std::mem::size_of::<ApiDataV1>() == 32);

/// The SDK's modes (`ffx_antilag2_dx12.h`: 0 quiet, 1 on, 2 off).
const MODE_ON: u32 = 1;
const MODE_OFF: u32 = 2;

impl ApiDataV1 {
    fn mode(mode: u32, max_fps: u32) -> ApiDataV1 {
        ApiDataV1 {
            size: 32,
            version: 1,
            mode,
            control: std::ptr::null(),
            control_len: 0,
            max_fps,
        }
    }
}

/// SDK `APIData_v2`: 176 bytes, a mark of frame generation's.
#[repr(C)]
struct ApiDataV2 {
    size: u32,
    version: u32,
    flags: u32,
    frame: u64,
    reserved: [u64; 19],
}
const _: () = assert!(std::mem::size_of::<ApiDataV2>() == 176);
const _: () = assert!(std::mem::offset_of!(ApiDataV2, frame) == 16);

/// `signalEndOfFrameIdx` of the flags.
const END_OF_FRAME: u32 = 1 << 5;

/// The SDK's `Context`, which AMD's swap chain reads through the private data
/// ([`SwapChainData`]); written once, before it is given.
#[repr(C)]
struct SdkContext {
    api: *mut c_void,
    enabled: bool,
    max_fps: u32,
}
const _: () = assert!(std::mem::size_of::<SdkContext>() == 16);
// SAFETY: the driver's interface, as for [`Api`], and plain values never
// written again.
unsafe impl Send for SdkContext {}
// SAFETY: as above.
unsafe impl Sync for SdkContext {}

/// What FSR's swap chain (3.1.1 and later) looks for in the swap chain's
/// private data at each present (the SDK's README, `AntiLag2Data`).
#[repr(C)]
struct SwapChainData {
    context: *const SdkContext,
    enabled: bool,
}
const _: () = assert!(std::mem::size_of::<SwapChainData>() == 16);
/// `IID_IFfxAntiLag2Data`.
const SWAP_CHAIN_DATA: GUID = GUID::from_u128(0x5083ae5b_8070_4fca_8ee5_3582dd367d13);

/// `IUnknown` + `Update`.
#[repr(C)]
struct Vtbl {
    _query: usize,
    _add_ref: usize,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
    update: unsafe extern "system" fn(this: *mut c_void, data: *mut c_void) -> HRESULT,
}

struct Api(*mut c_void);
// SAFETY: the driver's interface, free-threaded as the SDK uses it (below).
unsafe impl Send for Api {}
// SAFETY: shared through the OnceLock; the tick's calls (`update`) are made
// with GIVING held. The end-of-frame mark comes from the thread that presents
// and AMD's swap chain calls from its own, without it, as the SDK has them.
unsafe impl Sync for Api {}

impl Api {
    /// The SDK's state update: the mode and the application's maximum
    /// frame rate. Called only when either changes, as the SDK asks.
    fn update_state(&self, mode: u32, max_fps: u32) -> HRESULT {
        let mut data = ApiDataV1::mode(mode, max_fps);
        // SAFETY: live interface returned by AmdExtD3DCreateInterface; first word is its vtable;
        // `data` lives through the call.
        unsafe {
            let vtbl = *(self.0 as *const *const Vtbl);
            ((*vtbl).update)(self.0, (&raw mut data).cast())
        }
    }

    /// The SDK's `MarkEndOfFrameRendering`: the title's frame is on the queue.
    fn mark_end_of_frame(&self) -> HRESULT {
        let mut data = ApiDataV2 {
            size: 176,
            version: 2,
            flags: END_OF_FRAME,
            frame: 0,
            reserved: [0; 19],
        };
        // SAFETY: as `update_state`.
        unsafe {
            let vtbl = *(self.0 as *const *const Vtbl);
            ((*vtbl).update)(self.0, (&raw mut data).cast())
        }
    }

    /// The SDK's per-frame marker: a null state inserts the latency-reducing
    /// delay at this point in the game tick.
    fn insert_delay(&self) -> HRESULT {
        // SAFETY: live interface; a null state asks the driver to insert its
        // delay, as the SDK's Update does every frame.
        unsafe {
            let vtbl = *(self.0 as *const *const Vtbl);
            ((*vtbl).update)(self.0, std::ptr::null_mut())
        }
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        // SAFETY: `Api` owns the one reference AmdExtD3DCreateInterface handed
        // out; releasing it once here frees an interface `create()` refused.
        unsafe {
            let vtbl = *(self.0 as *const *const Vtbl);
            ((*vtbl).release)(self.0);
        }
    }
}

/// What the layer's settings ask for: off until they give a value (the
/// file, `VSECO_ANTILAG2`, or the F10 menu, through `vectraseco_hle::settings`).
static WANTED: AtomicBool = AtomicBool::new(false);
/// The mode last given to the driver ([`MODE_ON`] or [`MODE_OFF`]),
/// [`NONE`] before the first tick that gave one.
static GIVEN: AtomicU32 = AtomicU32::new(NONE);
/// The maximum frame rate last given with [`GIVEN`], [`NONE`] before the
/// first state update.
static GIVEN_FPS: AtomicU32 = AtomicU32::new(NONE);
/// The driver refused a later state update: no further state or delay calls
/// are made for the run (said once).
static REFUSED: AtomicBool = AtomicBool::new(false);
/// The ask the driver was last given [`GIVEN`] for: whether the layer was
/// asked for Anti-Lag 2 at that call, which tells a change of the option
/// from one of frame generation in the log.
static ASKED: AtomicBool = AtomicBool::new(false);
/// The driver refused to go beside frame generation: off while that runs, as
/// with the generators it cannot go beside.
static BESIDE_REFUSED: AtomicBool = AtomicBool::new(false);
/// The swap chain last told that Anti-Lag 2 is on (0: none).
static TOLD: AtomicUsize = AtomicUsize::new(0);
const NONE: u32 = u32::MAX;
/// Serializes the driver's calls (the SDK's are not to overlap).
static GIVING: Mutex<()> = Mutex::new(());

/// Asks for Anti-Lag 2 (`on`) or for it off, from any thread at any time:
/// the settings do this at start and the menu while the title runs. The
/// driver hears it at the next game tick; while off, nothing is loaded.
pub fn set(on: bool) {
    WANTED.store(on, Relaxed);
}

/// For the settings menu: how Anti-Lag 2 stands now. Empty while it runs;
/// otherwise why it cannot, or where the last change went.
pub fn status() -> String {
    if !wanted() {
        return String::new();
    }
    // The driver's absence first: frame generation stopping would not help.
    if let Some(Err(why)) = API.get() {
        return vectraseco_core::i18n::format("status.not_there", &[why]);
    }
    if fg_enabled() && !beside_generation() {
        return vectraseco_core::i18n::text("status.antilag2_frame_generation").to_owned();
    }
    match API.get() {
        Some(Ok(_)) if GIVEN.load(Relaxed) == MODE_ON => String::new(),
        _ => vectraseco_core::i18n::text("status.antilag2_next_tick").to_owned(),
    }
}

/// `beside`: the frame generation is one it can run together with.
fn should_run(wanted: bool, fg_enabled: bool, beside: bool) -> bool {
    wanted && (!fg_enabled || beside)
}

/// The SDK's maximum rate: the title's cap. None beside frame generation,
/// where the driver might count the generated pictures too; the layer's own
/// clock keeps the cap there.
fn max_fps(run: bool, fg_enabled: bool) -> u32 {
    if run && !fg_enabled { crate::frame::target_fps() } else { 0 }
}

/// Whether Anti-Lag 2 can stay on while the generator in use generates: only
/// FSR's on AMD's own swap chain, until the driver refuses it.
pub fn beside_generation() -> bool {
    !BESIDE_REFUSED.load(Relaxed) && crate::dlssfg::amd_swap_chain_generates()
}

/// The driver refused a call it needs beside frame generation: back to off
/// while frames are generated.
fn refuse_beside(what: &str, hr: HRESULT) {
    if !BESIDE_REFUSED.swap(true, Relaxed) {
        tracing::warn!(?hr, "Anti-Lag 2: the driver refused {what} with frame generation; off while that runs");
    }
}

/// Before the present of a frame of the title's that AMD's swap chain
/// generates from, with everything of the frame on the queue: its end marked,
/// and the swap chain told whether to name its pictures to the driver.
///
/// On the thread that presents, and without [`GIVING`]: the tick may be asleep
/// in the driver's delay with it, waiting for this very frame.
pub(crate) fn before_present(swap_chain: &windows::Win32::Graphics::Dxgi::IDXGISwapChain3) {
    let api = match API.get() {
        Some(Ok(api)) if GIVEN.load(Relaxed) == MODE_ON && beside_generation() => Some(api),
        _ => None,
    };
    let api = api.filter(|api| {
        let hr = api.mark_end_of_frame();
        if hr.is_err() {
            refuse_beside("the end of a frame", hr);
        }
        hr.is_ok()
    });
    let at = swap_chain.as_raw() as usize;
    // On is told at every present, as the SDK's sample does; off, once.
    if api.is_none() && TOLD.load(Relaxed) != at {
        return;
    }
    static CONTEXT: OnceLock<SdkContext> = OnceLock::new();
    let context = match api {
        Some(api) => std::ptr::from_ref(CONTEXT.get_or_init(|| SdkContext { api: api.0, enabled: true, max_fps: 0 })),
        None => std::ptr::null(),
    };
    let data = SwapChainData { context, enabled: api.is_some() };
    // SAFETY: the swap chain copies the 16 bytes; what they point to is kept
    // for the run, as the interface in it is.
    let set = unsafe {
        swap_chain.SetPrivateData(
            &SWAP_CHAIN_DATA,
            std::mem::size_of::<SwapChainData>() as u32,
            (&raw const data).cast(),
        )
    };
    if let Err(e) = &set {
        refuse_beside("the swap chain's data", e.code());
    }
    let told = if api.is_some() && set.is_ok() { at } else { 0 };
    if told != 0 && TOLD.load(Relaxed) == 0 {
        tracing::info!("Anti-Lag 2: on together with FSR frame generation");
    }
    TOLD.store(told, Relaxed);
}

fn wanted() -> bool {
    WANTED.load(Relaxed)
}

/// Whether frames are being generated: the same condition `crate::dlssfg`
/// takes its generation gate by, so Anti-Lag yields exactly while a
/// generated frame is pacing the queue.
///
/// - larp's own NGX/FSR path: a count was taken at a present
///   (`generated_each() != 0`);
/// - Streamline's DLSS-G: it owns the frame generation and a count is asked
///   for (`slfg::live() && dlssfg::asked_count() != 0`), since that backend
///   generates at each present without a count of ours.
fn fg_enabled() -> bool {
    crate::dlssfg::generated_each() != 0
        || (crate::slfg::live() && crate::dlssfg::asked_count() != 0)
}

/// The driver's interface, or why there is none; looked for at the first
/// tick that asks for it, and never while the option is off.
static API: OnceLock<Result<Api, String>> = OnceLock::new();

/// The driver's interface: `make` allows the first call to create it.
fn api(make: bool) -> Option<&'static Api> {
    let loaded = if make {
        API.get_or_init(|| {
            let made = crate::host::host()
                .map(|h| h.device.clone())
                .ok_or_else(|| "no host device".to_owned())
                .and_then(|device| create(&device));
            match &made {
                Ok(_) => tracing::info!("Anti-Lag 2 active"),
                Err(why) => tracing::info!("Anti-Lag 2 requested but unavailable: {why}"),
            }
            made
        })
    } else {
        API.get()?
    };
    loaded.as_ref().ok()
}

fn create(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Result<Api, String> {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::core::s;
    type Create = unsafe extern "system" fn(
        outer: *mut c_void,
        riid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT;
    // SAFETY: queries already-loaded AMD D3D12 user-mode driver DLL.
    let module = unsafe { GetModuleHandleA(s!("amdxc64.dll")) }
        .map_err(|_| "amdxc64.dll not loaded".to_owned())?;
    // SAFETY: resolves documented AMD extension factory export.
    let proc = unsafe { GetProcAddress(module, s!("AmdExtD3DCreateInterface")) }
        .ok_or_else(|| "driver does not export AmdExtD3DCreateInterface".to_owned())?;
    // SAFETY: matches AMD Anti-Lag 2 SDK factory signature.
    let create_fn: Create = unsafe { std::mem::transmute(proc) };
    let mut out = std::ptr::null_mut();
    // SAFETY: host D3D12 device passed as outer IUnknown; out is local stack storage.
    let hr = unsafe { create_fn(device.as_raw(), &IID_ANTI_LAG, &mut out) };
    if hr.is_err() || out.is_null() {
        return Err(format!("driver returned no IAmdExtAntiLagApi ({hr:?})"));
    }
    let api = Api(out);
    // The first state here, not at the first tick: a driver that refuses it
    // is reported as unavailable (as before) and the interface is not kept,
    // instead of the state being tried again on every tick. The first tick's
    // null update then inserts the delay.
    let max_fps = max_fps(true, fg_enabled());
    let hr = api.update_state(MODE_ON, max_fps);
    if hr.is_err() {
        return Err(format!("driver refused Anti-Lag 2 initialization ({hr:?})"));
    }
    GIVEN.store(MODE_ON, Relaxed);
    GIVEN_FPS.store(max_fps, Relaxed);
    Ok(api)
}

/// One game tick's start, on the title's update thread, before the tick
/// reads the pad: on while no frame is generated, told off once when
/// generation starts.
///
/// The SDK gives the state (mode and maximum frame rate) only when either
/// changes, and then calls `UpdateAntiLagState` with no data on every frame
/// to insert the latency-reducing delay. We do both here: the state on a
/// change, then the null update on every tick that runs Anti-Lag 2.
///
/// Outside the game there is no tick, so the driver is not called there;
/// the last state it was given stands. Turning the option off (the menu) is
/// given at the next tick, once, and then nothing.
pub fn tick_start() {
    if REFUSED.load(Relaxed) {
        return;
    }
    let wanted = wanted();
    // Off, and the driver is not on (never told, or already told off):
    // nothing to load or take back. This is all a tick costs without the
    // option, before and after it was ever on.
    if !wanted && GIVEN.load(Relaxed) != MODE_ON {
        return;
    }
    let generates = fg_enabled();
    let run = should_run(wanted, generates, beside_generation());
    let mode = if run { MODE_ON } else { MODE_OFF };
    // The SDK's `maxFPS` is an optional limiter, not a refresh multiplier:
    // it is the title's maximum target rate. 0 disables it.
    let max_fps = max_fps(run, generates);
    let _one = GIVING.lock().unwrap_or_else(PoisonError::into_inner);
    let given = GIVEN.load(Relaxed);
    // Off, and the driver already knows (or was never told): nothing more
    // to say.
    if !run && given != MODE_ON {
        return;
    }
    let Some(api) = api(run) else {
        return;
    };
    // `create` may have given the first state; read it after the interface is
    // made so the first tick does not give it a second time.
    let given = GIVEN.load(Relaxed);
    let given_fps = GIVEN_FPS.load(Relaxed);
    let state_changed = given == NONE || given != mode || given_fps != max_fps;
    if state_changed {
        let hr = api.update_state(mode, max_fps);
        if hr.is_err() {
            REFUSED.store(true, Relaxed);
            tracing::warn!(
                ?hr,
                run,
                max_fps,
                "Anti-Lag 2: the driver refused a state update; off for this run"
            );
            return;
        }
        GIVEN.store(mode, Relaxed);
        GIVEN_FPS.store(max_fps, Relaxed);
        if given != NONE && run != (given == MODE_ON) {
            if wanted != ASKED.load(Relaxed) {
                tracing::info!("Anti-Lag 2 {}", if run { "on" } else { "off" });
            } else {
                tracing::info!(
                    "Anti-Lag 2: frame generation {}",
                    if run {
                        "stopped, on again"
                    } else {
                        "started, off"
                    }
                );
            }
        }
        // Log the cap on the first state and whenever it changes, so
        // `play.log` shows what the driver was given (it is not visible
        // anywhere else). 0 means the limiter is off.
        if run && (given == NONE || given_fps != max_fps) {
            tracing::info!(max_fps, "Anti-Lag 2: maximum frame rate");
        }
    }
    if run {
        let hr = api.insert_delay();
        if hr.is_err() && generates {
            refuse_beside("a tick's delay", hr);
        } else if hr.is_err() {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    ?hr,
                    "Anti-Lag 2: the driver refused a tick's delay (said once)"
                )
            });
        }
    }
    ASKED.store(wanted, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::{max_fps, set, should_run, wanted};

    #[test]
    fn beside_frame_generation_the_driver_gets_no_cap() {
        assert_eq!(max_fps(true, true), 0);
        assert_eq!(max_fps(false, false), 0);
    }

    #[test]
    fn antilag2_starts_off_is_asked_and_yields_to_a_framegen_it_cannot_go_beside() {
        // Off until the settings ask; asking loads nothing.
        assert!(!wanted());
        set(true);
        assert!(wanted());
        set(false);
        assert!(!wanted());

        for beside in [false, true] {
            assert!(!should_run(false, false, beside));
            assert!(!should_run(false, true, beside));
            assert!(should_run(true, false, beside));
        }
        assert!(!should_run(true, true, false));
        assert!(should_run(true, true, true));
    }
}
