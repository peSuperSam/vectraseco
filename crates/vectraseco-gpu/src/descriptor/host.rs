//! Host descriptor heaps behind the title's shader-visible heaps (decision
//! 0007, step 3). A view heap holds the title's slots in the title's order
//! (slot `i` made from what the title wrote at slot `i`, when it writes it:
//! view creation and descriptor copies), for the indices shaders compute
//! into the heap; then the slots of the lists a draw's view tables are read
//! through (`crate::draw`, `table_lists`): a null slot, the single slots lists and root views take, and the
//! staged views (`super::stage`). A sampler heap holds the title's samplers
//! in the title's order, made again when a draw reads one through a table
//! and finds the slot changed.

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::{VIEW_TAG, View, view_at};
use crate::host::host;

/// Logs `what` the first time it happens.
macro_rules! once {
    ($($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!($($arg)*));
    }};
}

/// [`once!`] at debug level: what is expected and harmless.
macro_rules! once_debug {
    ($($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::debug!($($arg)*));
    }};
}

mod buffer_checks;
mod make_view;
mod memo;
mod nulls;
mod stripes;
#[cfg(test)]
use buffer_checks::buffer_view_ok;
#[cfg(feature = "diagnostics")]
use buffer_checks::made_how;
#[cfg(feature = "diagnostics")]
pub(super) use buffer_checks::shifts_line;
pub(super) use buffer_checks::write_shift;
use buffer_checks::{
    Kept, buffer_extent, buffer_srv_view_ok, buffer_uav_view_ok, element_size, elements_inside,
    left_null, null_buffer, raw_window, refusal, srv_desc, typeless_as_float, uav_desc,
};
pub(crate) use buffer_checks::{
    Shifts, buffer_copy, buffer_copy_by, buffer_copy_watched, buffer_null, buffer_range,
};
#[cfg(feature = "diagnostics")]
pub(crate) use make_view::texture_check;
pub(super) use make_view::{NotFed, fed_bytes, make};
pub(crate) use make_view::{
    TextureSide, TextureUse, in_texture, placed_texture, texture_use, view_words,
};
use make_view::{make_event_found, sampler_in_views};
#[cfg(test)]
use memo::{CopyMemo, MEMO_LIST, memo_scope_with, parse_copy_memo};
pub(crate) use memo::{clear_list_memo, copy_memo, find_in_list, memo_scope};
#[cfg(test)]
use nulls::{
    Channels, NULL_KIND_BUF_SRV, NULL_KIND_BUF_UAV, NULL_KIND_BUF_UAV_FLOAT, NULL_KIND_BUF_UAV_RAW,
    NULL_KIND_CBV, channels, null_buffer_view_desc, null_kind_buf_uav, null_like_desc,
    null_uav_buffer_desc, null_uav_desc, null_view_desc, unordered_format,
};
use nulls::{NULL_KIND_DEFAULT_SRV, NULL_KIND_OTHER, null_buffer_view, null_kind_for, null_view};
pub(super) use nulls::{null_for, null_for_retired};
use stripes::Stripes;

#[repr(align(64))]
struct MadeStripe(Mutex<()>);

pub(crate) struct HostHeap {
    pub(crate) heap: ID3D12DescriptorHeap,
    cpu: usize,
    /// The heap's first shader-visible handle (`GetGPUDescriptorHandleForHeapStart`).
    gpu: u64,
    step: u32,
    /// Slots mirroring the title's.
    count: u32,
    /// Dynamic slots from `dynamic_base` on: [`SINGLES`] in view heaps,
    /// none in sampler heaps.
    dynamic: u32,
    /// The first dynamic slot: the slot after the null slot that ends the
    /// title's ([`HostHeap::title_null`]).
    dynamic_base: u32,
    sampler: bool,
    /// View heaps: the title memory the raw view at the first dynamic slot
    /// shows, its first address and its end (both 0: no view), and under
    /// the lock whether its making was tried ([`HostHeap::heap_view`]).
    heap_view: ([std::sync::atomic::AtomicU64; 2], Mutex<bool>),
    /// The record (view index and generation) each slot was last made from
    /// ([`HostHeap::make_from`]). Protected per slot by the heap's fixed stripe mapping
    /// so all 8 recording threads do not serialize on one global mutex.
    stripes: Stripes,
    made_locks: Box<[MadeStripe]>,
    made: Box<[std::sync::atomic::AtomicU64]>,
    /// Per-slot null descriptor kind (protected by the same stripe)
    /// so repeated `By::Write` buffer views skip redundant `null_for` driver calls.
    null_kind: Box<[std::sync::atomic::AtomicU8]>,
    /// The host resource each slot views, held while the slot does: shaders
    /// index heaps directly, so a slot the title has not rewritten since it
    /// released the resource may still be read, and a freed host resource
    /// read there is a GPU page fault (the console reads stale memory).
    kept: Vec<Mutex<Option<ID3D12Resource>>>,
    /// Where the search for free dynamic slots starts, and which are taken
    /// (by lists not yet reset).
    next: Mutex<(u32, Vec<bool>)>,
    /// How many dynamic slots are free (changed under `next`'s lock): with
    /// fewer than a taker needs, the search is not made.
    free: std::sync::atomic::AtomicU32,
    /// The shortest run that found no free slots since slots were last
    /// given back (changed under `next`'s lock; `u32::MAX`: none). Until
    /// something is given back the free runs only shrink, so a run of that
    /// length or longer is refused without the search, which walks the
    /// whole ring under the lock every taker needs. (A free run that lies
    /// across the place the search starts from is seen by neither.)
    too_long: std::sync::atomic::AtomicU32,
    /// View heaps: the bytes per element of the buffer view at each title
    /// slot, for shaders that pick a buffer by an index they compute
    /// (`vectraseco_shader::emit::SLOT_STRIDES`): an upload buffer of
    /// `SLOT_STRIDES_COUNT` dwords, its GPU address and its mapping.
    strides: Option<(ID3D12Resource, u64, usize)>,
    /// Shadow copy of `strides` in normal RAM so no-op writes skip touching
    /// write-combined GPU memory (avoiding PCIe WC buffer flushes on subsequent locks).
    strides_held: Box<[std::sync::atomic::AtomicU32]>,
    /// View heaps: the bytes (0, 4, 8 or 12) by which the raw buffer view
    /// at each host slot begins before the console's view it was made from
    /// (`vectraseco_shader::emit::SLOT_SHIFTS`; 0 for any other view), written
    /// with the slot's descriptor ([`HostHeap::set_shift`]): as the
    /// stride table, `SLOT_STRIDES_COUNT` dwords, its GPU address and its
    /// mapping ([`Shifts`]). Every slot of the heap lies below that count.
    shifts: Option<(ID3D12Resource, u64, std::sync::Arc<Shifts>)>,
    /// Title slots holding buffer views. Such a view gets its host slot
    /// (and its memory a host copy) only when something reads it: a draw
    /// through a table, or [`HostHeap::buffer_slots`] for shaders that pick
    /// buffers from the whole heap.
    buffers: Mutex<std::collections::BTreeSet<u32>>,
    /// Lock-free 1-bit-per-slot shadow of `buffers` membership so non-buffer
    /// views skip locking `buffers` and `changed`.
    is_buffer: Box<[std::sync::atomic::AtomicU64]>,
    /// Of those and of the slots that left the set: the ones written since
    /// [`HostHeap::buffer_changes`] last took them.
    changed: Mutex<std::collections::HashSet<u32>>,
    /// Diagnostics: per slot (the title's, then the dynamic ones), why the
    /// placed texture view it was last made from reads nothing
    /// (`crate::nullviews`; 0: it reads its texture, or is no such view).
    #[cfg(feature = "diagnostics")]
    null_why: Vec<std::sync::atomic::AtomicU8>,
}

/// The key in `made` of a slot that shows a view made from its record while
/// that record names another texture now ([`HostHeap::make_from`]): a key
/// no record has (generation 0, which no record of a table entry carries
/// and no record of another kind can: their generations carry the kind's
/// bits), and not 0, which is a slot that shows nothing.
const REMADE_AWAY: u64 = u32::MAX as u64;

/// Who makes a title slot's host slot ([`HostHeap::mirror_by`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// The title's write of the slot's record (a device call that makes or
    /// copies a view), on the thread that writes.
    Write,
    /// A draw that reads the slot through a table, or a pass for one.
    Draw,
    /// A submission's drain, after the fills it sends ahead of its lists
    /// (`super::mirror_now`).
    Drain,
}

/// Whether `view` is of a texture the title may fill itself: a texture it
/// placed in memory, or a texture object.
pub(crate) fn is_texture_view(view: &View) -> bool {
    match view {
        View::Placed(false, resource, _) => resource[0] != 1,
        View::Shader(r, _) => crate::resource::buffer_bytes(*r as crate::object::This).is_none(),
        _ => false,
    }
}

/// Buffer views left null because the host would refuse them
/// ([`buffer_view_ok`]), since the start.
pub(crate) static REFUSED_VIEWS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Whether the host device is gone, and why (the first time it is asked
/// after that): for passes that make many views, to name the one that did
/// it.
pub(crate) fn device_removed() -> Option<String> {
    let host = host()?;
    // SAFETY: a plain query.
    let reason = unsafe { host.device.GetDeviceRemovedReason() };
    reason.err().map(|e| e.to_string())
}

/// Writes of title view-heap slots with a placed texture view and with a
/// view of a texture object, since the start (diagnostic counts).
pub(crate) static PLACED_TEXTURE_SLOTS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
pub(crate) static OBJECT_TEXTURE_SLOTS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Slots of a view heap the title gave back to its pool
/// ([`HostHeap::buffer_slot_freed`]), and those of them that held a buffer
/// view, since the last frame-rate line.
pub(crate) static FREED_SLOTS: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Bytes per element of a buffer view, as the console's descriptor holds
/// them for indexed reads (structured: the stride; raw: 1, the index is the
/// byte; typed: the format's); `None` if `view` is not a buffer view.
fn view_stride(view: &View) -> Option<u32> {
    let (stride, raw, format) = view_elements(view)?;
    Some(if stride > 0 {
        stride
    } else if raw {
        1
    } else {
        crate::resource::element(format).map_or(0, |(bytes, _)| bytes as u32)
    })
}

/// What else the table of strides says of a typed buffer view of an integer
/// format (`vectraseco_shader::emit::VIEW_INTEGER`, `VIEW_SIGNED`), OR'ed into
/// the stride; 0 for any other view.
fn view_kind(view: &View) -> u32 {
    use vectraseco_shader::emit::{VIEW_INTEGER, VIEW_SIGNED};
    match view_elements(view) {
        // R32G32B32A32, R32G32B32, R16G16B16A16, R32G32, R10G10B10A2,
        // R8G8B8A8, R16G16, R32, R8G8, R16, R8: UINT, then SINT.
        Some((0, false, 3 | 7 | 12 | 17 | 25 | 30 | 36 | 42 | 50 | 57 | 62)) => VIEW_INTEGER,
        Some((0, false, 4 | 8 | 14 | 18 | 32 | 38 | 43 | 52 | 59 | 64)) => {
            VIEW_INTEGER | VIEW_SIGNED
        }
        _ => 0,
    }
}

/// A buffer view's structure stride, whether it is raw, and its format;
/// `None` if `view` is not a buffer view.
fn view_elements(view: &View) -> Option<(u32, bool, u32)> {
    const BUFFER: u32 = 1;
    let (words, unordered): (&[u32; 10], bool) = match view {
        View::Shader(_, Some(d)) if d[1] == BUFFER => (d, false),
        View::Unordered(_, _, Some(d)) if d[1] == BUFFER => (d, true),
        View::Placed(unordered, resource, d) if resource[0] == BUFFER => {
            (d[..10].try_into().ok()?, *unordered)
        }
        _ => return None,
    };
    // SAFETY: buffer views' union members.
    Some(unsafe {
        if unordered {
            let d = uav_desc(words);
            let b = d.Anonymous.Buffer;
            (
                b.StructureByteStride,
                b.Flags.0 & D3D12_BUFFER_UAV_FLAG_RAW.0 != 0,
                d.Format.0 as u32,
            )
        } else {
            let d = srv_desc(words);
            let b = d.Anonymous.Buffer;
            (
                b.StructureByteStride,
                b.Flags.0 & D3D12_BUFFER_SRV_FLAG_RAW.0 != 0,
                d.Format.0 as u32,
            )
        }
    })
}

/// Host heaps' GPU ranges (start, bytes, bytes per slot, sampler), for
/// device-removed reports: a shader indexing a heap past its end faults.
static GPU_RANGES: Mutex<Vec<(u64, u64, u64, bool)>> = Mutex::new(Vec::new());

/// For device-removed reports: where host GPU address `va` lies against
/// the host descriptor heaps.
pub(crate) fn near_heaps(va: u64) -> String {
    let ranges = GPU_RANGES.lock().unwrap_or_else(|e| e.into_inner());
    let mut text = String::new();
    for &(start, bytes, step, sampler) in ranges.iter() {
        let kind = if sampler { "sampler" } else { "view" };
        let place = if va < start {
            format!("{:#x} below", start - va)
        } else if va < start + bytes {
            format!("inside, slot {}", (va - start) / step)
        } else {
            format!(
                "{:#x} past its end (slot {})",
                va - start - bytes,
                (va - start) / step
            )
        };
        text.push_str(&format!("; {kind} heap {start:#x}+{bytes:#x}: {place}"));
    }
    text
}

/// The host's limit for shader-visible view heaps on resource binding
/// tiers 1 and 2; tier 3 hardware may take more.
const PORTABLE_VIEWS: u32 = 1_000_000;

/// The size of every host view heap on a host that takes more than
/// [`PORTABLE_VIEWS`] (AMD): the title's heap (a little over 1,000,000
/// views in the retail game) plus the lists' slots ([`SINGLES`],
/// [`STAGED`]) fits, and the last slot is the null slot every view index at
/// or past it reads.
const UNCAPPED_VIEWS: u32 = 1 << 21;

/// Picks, once, the null slot at the end of every host view heap and tells
/// the translator now (`set_view_heap_limit`) instead of when the title's
/// heap is made: a shader keeps the limit it was translated with, and the
/// title makes 25 pipelines (their shaders translated at once) before it
/// makes its view heap. Called before a shader is translated and before a
/// view heap is made.
///
/// Every host clamps. A host that caps view heaps at [`PORTABLE_VIEWS`]
/// (NVIDIA) hung on a view index past the heap; one that does not (AMD
/// RDNA3, RX 7900 XT) took a page fault and removed the device on entering
/// the world: a compute program read view slot 16,777,088 (0xffff80) of a
/// heap of 1,507,328, past its end. Unclamped, that index is undefined on
/// any host.
pub(crate) fn probe_view_limit() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Some(host) = host() else { return };
        let fits = |count: u32| {
            // SAFETY: plain heap creation; the heap is released at once.
            let made: windows::core::Result<ID3D12DescriptorHeap> = unsafe {
                host.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: count,
                        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                        NodeMask: 0,
                    })
            };
            made.is_ok()
        };
        // Replacement shaders (`shader-replace`)
        // have `PORTABLE_VIEWS` (1,000,000) slot indices built in (null slot 999,999, title
        // end 606,782, heap view 606,783). Giving AMD `UNCAPPED_VIEWS` (2,097,152) shifted
        // those slots so lighting & RT shadows read garbage and rendered pitch black!
        // `VSECO_VIEW_HEAP=uncapped` opts back into the larger heap if needed.
        let uncapped = vectraseco_core::env::var("VSECO_VIEW_HEAP")
            .is_ok_and(|v| v.trim().eq_ignore_ascii_case("uncapped"));
        let views = if uncapped && fits(UNCAPPED_VIEWS) {
            UNCAPPED_VIEWS
        } else {
            PORTABLE_VIEWS
        };
        tracing::info!(
            views,
            "host view heaps: hold {views} views, view indices are clamped to the null slot at the end from the first \
             shader on"
        );
        vectraseco_shader::emit::set_view_heap_limit(views - 1);
        let end = title_end(views);
        tracing::debug!(
            title_slots = end,
            "descriptor tables as lists of view slots: the title's slots end at {end}, a null slot; {SINGLES} single \
             slots and {STAGED} staged views follow"
        );
        vectraseco_shader::emit::set_view_title_limit(end);
    });
}

/// The dynamic slots of a view heap: single slots a list takes for a constant view or a view that is not
/// staged, the views of the scratch chunks that hold lists, the root
/// UAVs' one-view tables and the runs of title memory's copies
/// (`crate::memory`). A list holds the slots it took until its submissions
/// have run, or it is reset or released.
const SINGLES: u32 = 1 << 17;

/// The slots of the view heap made first that hold the staged views
/// (`super::stage`), past the single slots.
const STAGED: u32 = 1 << 18;

/// Where the title's slots end in a host view heap of
/// `size` slots whose last one is null. The slot there is null too, what
/// an index a shader computes into the heap past the title's reads
/// (`vectraseco_shader::emit::set_view_title_limit`); the single slots and
/// the staged views follow it.
pub(super) fn title_end(size: u32) -> u32 {
    size.saturating_sub(2 + SINGLES + STAGED)
}

/// Diagnostics: the highest title slot a device call wrote (plus one; 0:
/// none), and the writes at or past the host's title slots.
#[cfg(feature = "diagnostics")]
pub(crate) static DEVICE_WRITES: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// The most samplers a host sampler heap takes, and what shaders clamp a
/// computed sampler index to.
const SAMPLERS: u32 = 2048;

impl HostHeap {
    pub(crate) fn new(sampler: bool, count: u32) -> Option<Self> {
        let host = host()?;
        let kind = if sampler {
            D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER
        } else {
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV
        };
        let make = |count: u32| -> windows::core::Result<ID3D12DescriptorHeap> {
            // (A view heap's memory is in no pool of the account: the
            // system's figures around its making say what it takes.)
            if !sampler {
                host.log_video_memory(&format!("right before a view heap of {count} is made"));
            }
            // SAFETY: plain heap creation.
            let heap = unsafe {
                host.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: kind,
                        NumDescriptors: count,
                        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                        NodeMask: 0,
                    })
            };
            if !sampler {
                host.log_video_memory("right after that view heap is made");
            }
            heap
        };
        // A view heap: a null slot, the single slots and the staged views
        // past the title's.
        let extra = if sampler { 0 } else { 1 + SINGLES + STAGED };
        // A view heap ends at the null slot shaders clamp view indices to
        // (`probe_view_limit`), whatever the title's own count: the title's
        // slots, then the lists' ones, then null up to and with that slot.
        if !sampler {
            probe_view_limit();
        }
        let null = if sampler {
            0
        } else {
            vectraseco_shader::emit::view_heap_limit()
        };
        let (heap, count, size) = if sampler {
            // A sampler heap of the most a host takes, whatever the title's
            // count: shaders that pick a sampler by an index they compute
            // clamp it to 2,047 (`vectraseco_shader::emit::Shader::heap_handle`),
            // and an index past a smaller heap read what the host had after
            // it. Under vkd3d-proton that stopped the card (an MMU fault in
            // the draw of PS_DecorationBlend, whose title heap has 128
            // samplers; its breadcrumbs named the draw). The slots past the
            // title's hold a plain sampler.
            let size = count.max(SAMPLERS);
            match make(size) {
                Ok(heap) => {
                    // SAFETY: a live heap; slots inside it.
                    unsafe {
                        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
                        let step = host.device.GetDescriptorHandleIncrementSize(kind) as usize;
                        let plain = D3D12_SAMPLER_DESC {
                            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
                            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                            MaxLOD: f32::MAX,
                            MaxAnisotropy: 1,
                            ..Default::default()
                        };
                        for i in count..size {
                            host.device.CreateSampler(
                                &plain,
                                D3D12_CPU_DESCRIPTOR_HANDLE {
                                    ptr: start + i as usize * step,
                                },
                            );
                        }
                    }
                    (heap, count, size)
                }
                Err(e) => {
                    tracing::warn!(error = %e, count, sampler, "host descriptor heap: not made");
                    return None;
                }
            }
        } else if null == 0 {
            match make(count + extra) {
                Ok(heap) => (heap, count, count + extra),
                Err(e) => {
                    tracing::warn!(error = %e, count, sampler, "host descriptor heap: not made");
                    return None;
                }
            }
        } else {
            let size = null + 1;
            // The title's slots end where the translator was told.
            let end = title_end(size);
            if count > end {
                tracing::warn!(
                    count,
                    end,
                    "host view heap: title slots past {end} read a null slot"
                );
            }
            let fitted = count.min(end);
            match make(size) {
                Ok(heap) => (heap, fitted, size),
                Err(e) => {
                    tracing::warn!(error = %e, count, size, "host view heap: not made");
                    return None;
                }
            }
        };
        // SAFETY: a live heap.
        let (cpu, step) = unsafe {
            (
                heap.GetCPUDescriptorHandleForHeapStart().ptr,
                host.device.GetDescriptorHandleIncrementSize(kind),
            )
        };
        tracing::debug!(count, sampler, "host descriptor heap: made");
        // SAFETY: a live shader-visible heap.
        let gpu = unsafe { heap.GetGPUDescriptorHandleForHeapStart().ptr };
        GPU_RANGES.lock().unwrap_or_else(|e| e.into_inner()).push((
            gpu,
            u64::from(size) * u64::from(step),
            u64::from(step),
            sampler,
        ));
        let table = |what: &'static str| {
            (!sampler)
                .then(|| {
                    let bytes = u64::from(vectraseco_shader::emit::SLOT_STRIDES_COUNT) * 4;
                    // Read by shaders, only written by the CPU: in the card's
                    // memory, as the lists' scratch memory.
                    let made = host.card_mapped_buffer(crate::hostmem::Pool::Bind, bytes);
                    let (buffer, data) = match made {
                        Some(made) => made,
                        None => host.upload_buffer(crate::hostmem::Pool::Bind, bytes)?,
                    };
                    // SAFETY: the buffer's whole mapping; a live buffer.
                    let gpu = unsafe {
                        std::ptr::write_bytes(data, 0, bytes as usize);
                        buffer.GetGPUVirtualAddress()
                    };
                    crate::host::name(&buffer, || what.to_owned());
                    Some((buffer, gpu, data as usize))
                })
                .flatten()
        };
        let strides = table("element strides by view heap slot");
        let shifts = table("raw view shifts by view heap slot").map(|(buffer, gpu, data)| {
            (
                buffer,
                gpu,
                std::sync::Arc::new(Shifts::new(data as *mut u32)),
            )
        });
        // A view heap: [0, count) the title's, `title_null` null, the single
        // slots, the staged views, null to the end.
        let (dynamic, dynamic_base) = if sampler {
            (0, count)
        } else {
            let end = if null == 0 { count } else { title_end(size) };
            (SINGLES, end + 1)
        };
        let slots_end = if sampler {
            count
        } else {
            dynamic_base + SINGLES + STAGED
        };
        // The dynamic slots that are never handed out.
        let fixed = if cfg!(feature = "diagnostics") && vectraseco_shader::emit::loop_report() {
            2
        } else {
            1
        };
        let mode = vectraseco_core::env::var("VSECO_DESCRIPTOR_STRIPES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let stripes = Stripes::new(count as usize, mode);
        let h = HostHeap {
            heap,
            cpu,
            gpu,
            step,
            count,
            dynamic,
            dynamic_base,
            sampler,
            heap_view: Default::default(),
            made_locks: (0..stripes.len())
                .map(|_| MadeStripe(Mutex::new(())))
                .collect(),
            stripes,
            made: (0..count as usize)
                .map(|_| std::sync::atomic::AtomicU64::new(0))
                .collect(),
            null_kind: (0..count as usize)
                .map(|_| {
                    std::sync::atomic::AtomicU8::new(if sampler {
                        NULL_KIND_OTHER
                    } else {
                        NULL_KIND_DEFAULT_SRV
                    })
                })
                .collect(),
            kept: (0..slots_end).map(|_| Mutex::new(None)).collect(),
            // (A view heap's first dynamic slot is the heap view's for good:
            // `HostHeap::heap_view`; with the loop report its second is
            // the report's, `crate::loopreport`.)
            next: Mutex::new((0, (0..dynamic).map(|at| at < fixed).collect())),
            free: std::sync::atomic::AtomicU32::new(dynamic.saturating_sub(fixed)),
            too_long: std::sync::atomic::AtomicU32::new(u32::MAX),
            strides_held: if strides.is_some() && crate::perf_flags::opt_view_mirror() {
                let len = (count as usize).min(vectraseco_shader::emit::SLOT_STRIDES_COUNT as usize);
                (0..len)
                    .map(|_| std::sync::atomic::AtomicU32::new(0))
                    .collect()
            } else {
                Box::new([])
            },
            strides,
            shifts,
            buffers: Mutex::default(),
            is_buffer: (0..(count as usize).div_ceil(64))
                .map(|_| std::sync::atomic::AtomicU64::new(0))
                .collect(),
            changed: Mutex::default(),
            #[cfg(feature = "diagnostics")]
            null_why: (0..if sampler { 0 } else { slots_end })
                .map(|_| std::sync::atomic::AtomicU8::new(0))
                .collect(),
        };
        // A slot never written is undefined: shaders reading one (a slot
        // the title wrote in a way we do not know, or a table entry no
        // used-resource entry names) read a wild address. Every title slot
        // starts null instead (for sampler heaps, leave the linear fallback
        // slots in `count..size` intact).
        let started = std::time::Instant::now();
        if let Err(e) = h.fill_null(kind, null_fill_count(sampler, count, size)) {
            tracing::warn!(error = %e, "host descriptor heap: its slots not made null");
        }
        tracing::debug!(
            ms = started.elapsed().as_millis(),
            "host descriptor heap: its slots made null"
        );
        if !sampler {
            let shifts = h.shifts.as_ref().map(|s| s.2.clone());
            super::stage::use_region(
                &h.heap,
                h.cpu,
                h.step,
                dynamic_base + SINGLES,
                STAGED,
                shifts,
            );
            #[cfg(feature = "diagnostics")]
            crate::shows::heap(
                h.cpu,
                h.step,
                [dynamic_base, dynamic_base + SINGLES, slots_end],
            );
            #[cfg(feature = "diagnostics")]
            crate::loopreport::show(&h, dynamic_base);
        }
        Some(h)
    }

    /// Makes the first `total` slots null: one null slot in a CPU-side heap,
    /// doubled by copies to a block, the block copied over the heap.
    fn fill_null(&self, kind: D3D12_DESCRIPTOR_HEAP_TYPE, total: u32) -> windows::core::Result<()> {
        let block_size = null_fill_block_size(total);
        if block_size == 0 {
            return Ok(());
        }
        let Some(host) = host() else { return Ok(()) };
        // SAFETY: plain heap creation and copies inside live heaps.
        unsafe {
            let block: ID3D12DescriptorHeap =
                host.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: kind,
                        NumDescriptors: block_size,
                        ..Default::default()
                    })?;
            let start = block.GetCPUDescriptorHandleForHeapStart();
            let at = |i: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: start.ptr + (i * self.step) as usize,
            };
            if self.sampler {
                null_sampler(start);
            } else {
                null_view(start);
            }
            let mut filled = 1;
            while filled < block_size {
                let n = filled.min(block_size - filled);
                host.device
                    .CopyDescriptorsSimple(n, at(filled), start, kind);
                filled += n;
            }
            let mut done = 0;
            while done < total {
                let n = block_size.min(total - done);
                host.device
                    .CopyDescriptorsSimple(n, self.cpu(done), start, kind);
                done += n;
            }
        }
        Ok(())
    }

    /// A plain point sampler at slot `index`, for sampler slots without a
    /// view.
    fn null_sampler(&self, index: u32) {
        null_sampler(self.cpu(index));
    }
}

/// Number of initial slots `fill_null` makes null: a view heap's every slot;
/// a sampler heap's title slots only, as `count..size` already holds the
/// linear fallback samplers written when the heap is made.
#[inline]
fn null_fill_count(sampler: bool, count: u32, size: u32) -> u32 {
    if sampler { count } else { size }
}

/// Staging block size for `fill_null`: at most 64K descriptors, and no more
/// than the slots filled (a 2,048-slot sampler heap gets a 2,048-slot block,
/// not a 64K one).
#[inline]
fn null_fill_block_size(total: u32) -> u32 {
    total.min(1 << 16)
}

/// A plain point sampler at `at`.
fn null_sampler(at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let Some(host) = host() else { return };
    let desc = D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        ..Default::default()
    };
    // SAFETY: a slot of a sampler heap of ours.
    unsafe { host.device.CreateSampler(&desc, at) };
}

/// Diagnostics: what recording a draw's table entries costs, per frame
/// ([`drawstat::line`]). Counted on the recording thread with no shared
/// write (a thread's counts join the totals every 256 binds,
/// [`drawstat::flush`]: a list's tables are given back on another thread);
/// times are processor ticks, two reads a span, so that the counting does
/// not show in the frame time.
#[cfg(feature = "diagnostics")]
pub(crate) mod drawstat;

/// Whether the `failures`-th dynamic-slot refusal is worth a warning line:
/// the first, and every 1024th after — exhaustion that persists stays
/// visible in the log without a line per refused take.
fn dynamic_refusal_due(failures: u64) -> bool {
    failures == 1 || failures % 1024 == 0
}

impl HostHeap {
    /// `n` consecutive free dynamic slots (view heaps only), taken until
    /// [`HostHeap::release`]: the first's index.
    pub(crate) fn dynamic(&self, n: u32) -> Option<u32> {
        let _zone = vectraseco_tracy::zone_fine!("tables: take dynamic slots");
        if self.sampler || n == 0 || n > self.dynamic {
            return None;
        }
        #[cfg(feature = "diagnostics")]
        let started = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        crate::copystat::add(crate::copystat::C::DynamicAsked, 1);
        let mut guard = self.next.lock().unwrap_or_else(|e| e.into_inner());
        let (next, taken) = &mut *guard;
        let enough = self.free.load(std::sync::atomic::Ordering::Relaxed) >= n
            && n < self.too_long.load(std::sync::atomic::Ordering::Relaxed);
        let n = n as usize;
        // Search from `next` on, then from the start.
        let starts = (*next as usize..self.dynamic as usize).chain(0..*next as usize);
        let mut run = 0;
        let mut found = None;
        let mut last = usize::MAX;
        for at in starts.take(if enough { self.dynamic as usize } else { 0 }) {
            // A run cannot wrap past the end.
            if at != last.wrapping_add(1) {
                run = 0;
            }
            last = at;
            run = if taken[at] { 0 } else { run + 1 };
            if run == n {
                found = Some(at + 1 - n);
                break;
            }
        }
        let Some(first) = found else {
            if enough {
                self.too_long
                    .fetch_min(n as u32, std::sync::atomic::Ordering::Relaxed);
            }
            static REFUSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let failures = REFUSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if dynamic_refusal_due(failures) {
                tracing::warn!(
                    n,
                    failures,
                    "dynamic descriptor slots: no free run, what asked for it is not made"
                );
            }
            #[cfg(feature = "diagnostics")]
            {
                use crate::copystat::{C, add};
                add(C::DynamicRefused, 1);
                add(C::DynamicNs, started.elapsed().as_nanos() as u64);
            }
            return None;
        };
        #[cfg(feature = "diagnostics")]
        crate::copystat::add(
            crate::copystat::C::DynamicNs,
            started.elapsed().as_nanos() as u64,
        );
        taken[first..first + n].fill(true);
        self.free
            .fetch_sub(n as u32, std::sync::atomic::Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        drawstat::free_left(self.free.load(std::sync::atomic::Ordering::Relaxed));
        *next = ((first + n) % self.dynamic as usize) as u32;
        Some(self.dynamic_base + first as u32)
    }

    /// Where the `size` bytes at title address `address` (a table's
    /// constant view's constants, a buffer view's bytes) lie in the heap
    /// view, in units of 16 bytes, if they lie in it on 16 bytes: what a
    /// list's dword names with `vectraseco_shader::emit::CONSTANTS_IN_HEAP`
    /// or `BYTES_IN_HEAP`.
    ///
    /// The heap view is a raw view of the title's graphics heap fed in the
    /// card's memory (`crate::heapfeed`: its card buffer, from the heap's
    /// title buffer's start), at the first dynamic slot of a view heap
    /// (`vectraseco_shader::emit::heap_view_slot`, the same number in every
    /// translated shader). It is made once, at the first ask after the card
    /// buffer is made, and never made again or let go: an offset a list
    /// names stands for the run. Memory outside it has no offset (none),
    /// nor has any memory before the card buffer is made, when the heap is
    /// not fed, or when the slot is not the one shaders know.
    pub(crate) fn heap_view(&self, address: u64, size: u32) -> Option<u32> {
        use std::sync::atomic::Ordering::{Acquire, Release};
        let (range, tried) = &self.heap_view;
        let within = |start: u64, end: u64| {
            (address >= start
                && address + u64::from(size) <= end
                && (address - start).is_multiple_of(16))
            .then(|| ((address - start) / 16) as u32)
        };
        // (The end is stored last: with it, the start is there.)
        let end = range[1].load(Acquire);
        let start = range[0].load(Acquire);
        if end != 0 {
            return within(start, end);
        }
        // (Tried and not made.)
        if start == u64::MAX {
            return None;
        }
        if self.sampler || self.dynamic == 0 {
            return None;
        }
        if self.dynamic_base != vectraseco_shader::emit::heap_view_slot() {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!(
                    "heap view: none in a view heap whose first dynamic slot {} is not the slot shaders read it at ({}), \
                     its tables' constants are read through views made at each bind",
                    self.dynamic_base,
                    vectraseco_shader::emit::heap_view_slot()
                );
            });
            return None;
        }
        let mut tried = tried.lock().unwrap_or_else(|e| e.into_inner());
        if *tried {
            let (end, start) = (range[1].load(Acquire), range[0].load(Acquire));
            return if end != 0 { within(start, end) } else { None };
        }
        // The heap fed in the card's memory (`crate::heapfeed`): a raw view
        // of its card buffer, from the heap's title buffer's start. Its
        // callers ask only for bytes of a fed copy, so the card buffer is
        // made; none if it is not (a later ask makes the view).
        let (buffer, from, len) = crate::heapfeed::card_buffer()?;
        *tried = true;
        let len = len.min(vectraseco_shader::emit::CONSTANTS_REACH);
        self.raw_at(self.dynamic_base, &buffer, 0, len);
        tracing::debug!(
            "heap view: a raw view of {from:#x}+{len:#x} of the title's graphics heap fed in the card's memory at \
             view heap slot {}; tables' constants there are read through it by offset",
            self.dynamic_base
        );
        range[0].store(from, Release);
        range[1].store(from + len, Release);
        within(from, from + len)
    }

    /// The null slot that ends the title's slots in a view heap, what a
    /// list's entry of no view names.
    pub(crate) fn title_null(&self) -> u32 {
        self.dynamic_base - 1
    }

    /// The title slots this heap has host slots for; fewer than the title's
    /// when the host caps its size.
    pub(crate) fn count(&self) -> u32 {
        self.count
    }

    /// The GPU address of the table of element strides by title slot (view
    /// heaps).
    pub(crate) fn strides_gpu(&self) -> Option<u64> {
        self.strides.as_ref().map(|s| s.1)
    }

    /// The GPU address of the table of raw view shifts by host slot (view
    /// heaps; see the field).
    pub(crate) fn shifts_gpu(&self) -> Option<u64> {
        self.shifts.as_ref().map(|s| s.1)
    }

    /// The table of raw view shifts by host slot (see the field).
    pub(crate) fn shifts_buffer(&self) -> Option<&ID3D12Resource> {
        self.shifts.as_ref().map(|s| &s.0)
    }

    /// Host slot `index` now holds a view that begins `shift` bytes before
    /// the console's view it was made from (0: any view but a raw buffer
    /// view made so; see the field). Written with the slot's descriptor,
    /// before any list that reads it is submitted.
    pub(crate) fn set_shift(&self, index: u32, shift: u32) {
        write_shift(self.shifts.as_ref().map(|s| &*s.2), index, shift);
    }

    /// The host view's raw byte shift cached for `slot` (`0, 4, 8, 12`, or
    /// `SHIFT_STRUCTURE` for acceleration-structure views).
    #[inline]
    pub(crate) fn shift_of(&self, slot: u32) -> u32 {
        self.shifts
            .as_ref()
            .and_then(|s| s.2.held.get(slot as usize))
            .map_or(0, |h| {
                u32::from(h.load(std::sync::atomic::Ordering::Acquire))
            })
    }

    /// The table's buffer, for a list to hold.
    pub(crate) fn strides_buffer(&self) -> Option<&ID3D12Resource> {
        self.strides.as_ref().map(|s| &s.0)
    }

    /// Makes host slot `index` (title slot `handle`) null again if it shows
    /// `texture` (a texture of `crate::texevents` whose memory the title
    /// released), at the end of its linger. True if it did.
    ///
    /// The linger's end is decided without this lock
    /// (`crate::texevents::lingered`), and a making on a recording thread
    /// may come between that and this: one that begins a hold of the slot
    /// on the released texture it shows, or makes the slot again of that
    /// texture. Made null after it, the slot would read null to every bind
    /// until the hold ends. Every making holds this lock from its read of
    /// the record to the end of its judgement, so the registry is asked
    /// again under it whether the linger is still over
    /// (`crate::texevents::linger_over`), and the slot is made null only
    /// then: the decision and the null are one step to every making.
    pub(crate) fn unmake_shown(&self, index: u32, handle: u64, texture: &ID3D12Resource) -> bool {
        use windows::core::Interface;
        let _stripe = self.made_locks[self.stripes.at(index)]
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let shows = self.kept.get(index as usize).is_some_and(|k| {
            k.lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_some_and(|kept| kept.as_raw() == texture.as_raw())
        });
        if !shows {
            return false;
        }
        if !crate::texevents::linger_over(handle) {
            #[cfg(feature = "diagnostics")]
            super::RECORDS[super::LINGER_REFUSED]
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return false;
        }
        #[cfg(feature = "diagnostics")]
        {
            let [tag, i, generation] = super::read_record::<3>(handle);
            crate::texevents::nulled_naming(
                (tag == VIEW_TAG)
                    .then(|| view_at(i, generation))
                    .flatten()
                    .as_ref(),
            );
        }
        self.unmake(index);
        true
    }

    /// Whether title slot `index` holds a host resource for what it shows.
    pub(crate) fn keeps(&self, index: u32) -> bool {
        self.kept
            .get(index as usize)
            .is_some_and(|k| k.lock().unwrap_or_else(|e| e.into_inner()).is_some())
    }

    /// Runs `f`, a write of a slot's record, under the lock every making
    /// holds over its read of the record and its judgement
    /// (`super::event_record`).
    pub(crate) fn apart<R>(&self, index: u32, f: impl FnOnce() -> R) -> R {
        let lock = &self.made_locks[self.stripes.at(index)].0;
        let _made = match lock.try_lock() {
            Ok(made) => made,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                #[cfg(feature = "diagnostics")]
                super::RECORDS[super::EVENT_WRITES_WAITED]
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                lock.lock().unwrap_or_else(|e| e.into_inner())
            }
        };
        f()
    }

    /// Makes host slot `index` null again, as it is before its view is
    /// made: a null view of the kind it held.
    fn unmake(&self, index: u32) {
        let Some(slot) = self.made.get(index as usize) else {
            return;
        };
        let key = slot.swap(0, std::sync::atomic::Ordering::Relaxed);
        if key == 0 {
            return;
        }
        match view_at(key as u32, (key >> 32) as u32) {
            Some(view) => {
                null_for(&view, self.cpu(index));
                self.null_kind[index as usize]
                    .store(null_kind_for(&view), std::sync::atomic::Ordering::Relaxed);
            }
            None => {
                null_view(self.cpu(index));
                self.null_kind[index as usize]
                    .store(NULL_KIND_DEFAULT_SRV, std::sync::atomic::Ordering::Relaxed);
            }
        }
        self.keep(index, None);
    }

    /// The title slots that hold buffer views.
    pub(crate) fn buffer_slots(&self) -> Vec<u32> {
        let buffers = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        buffers.iter().copied().collect()
    }

    /// Up to `most` of the title slots that hold buffer views, from slot
    /// `from` up, in order.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn buffer_slots_from(&self, from: u32, most: usize) -> Vec<u32> {
        let buffers = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        buffers.range(from..).take(most).copied().collect()
    }

    /// How many title slots hold buffer views.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn buffer_slot_count(&self) -> usize {
        self.buffers.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// The title slots whose buffer view was written, or went, since the
    /// last call.
    pub(crate) fn buffer_changes(&self) -> Vec<u32> {
        let mut changed = self.changed.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *changed).into_iter().collect()
    }

    /// Whether title slot `index` is among those the next
    /// [`HostHeap::buffer_changes`] gives.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn buffer_changed(&self, index: u32) -> bool {
        self.changed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&index)
    }

    /// The title gave title slot `index` back to its view pool
    /// (`super::view_slot_freed`): if the slot is among those holding
    /// buffer views, the next [`HostHeap::buffer_changes`] gives it, as it
    /// does a slot written, and whatever looks at it then finds no view
    /// there. Counted.
    pub(crate) fn buffer_slot_freed(&self, index: u32) {
        use std::sync::atomic::Ordering::Relaxed;
        FREED_SLOTS[0].fetch_add(1, Relaxed);
        if self
            .buffers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&index)
        {
            FREED_SLOTS[1].fetch_add(1, Relaxed);
            self.changed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(index);
        }
    }

    /// Records what title slot `index` now holds for shaders that pick
    /// buffers from the heap: its element stride in the table, and whether
    /// it is a buffer view at all.
    fn note_buffer(&self, index: u32, view: Option<&View>) {
        if self.sampler {
            return;
        }
        // Counted: slots written with a placed texture view, and with a
        // view of a texture object.
        match view {
            Some(View::Placed(false, resource, _)) if resource[0] != 1 => {
                PLACED_TEXTURE_SLOTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Some(View::Shader(r, _))
                if crate::resource::buffer_bytes(*r as crate::object::This).is_none() =>
            {
                OBJECT_TEXTURE_SLOTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            _ => {}
        }
        let opt = crate::perf_flags::opt_view_mirror();
        let stride = view.and_then(view_stride);
        // The stride, and in the bits above `VIEW_STRIDE_BITS` whether the
        // view is a typed one of an integer format (its d16 accesses move
        // bits); readers of the stride mask them off.
        let kind = view.map_or(0, view_kind);
        let stride_val = stride.unwrap_or(0) | kind;
        if let Some((_, _, data)) = &self.strides
            && index < vectraseco_shader::emit::SLOT_STRIDES_COUNT
        {
            let write_wc = if opt && let Some(held) = self.strides_held.get(index as usize) {
                held.swap(stride_val, std::sync::atomic::Ordering::Relaxed) != stride_val
            } else {
                true
            };
            if write_wc {
                // SAFETY: inside the mapping; shaders read it while we write (a
                // dword, either value is one the slot had).
                unsafe {
                    (*data as *mut u32)
                        .add(index as usize)
                        .write_volatile(stride_val)
                };
            }
        }
        let word = (index as usize) >> 6;
        let bit = 1u64 << (index & 63);
        if opt
            && stride.is_none()
            && self
                .is_buffer
                .get(word)
                .is_some_and(|w| w.load(std::sync::atomic::Ordering::Relaxed) & bit == 0)
        {
            return;
        }
        let mut buffers = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        let was = if stride.is_some() {
            if let Some(w) = self.is_buffer.get(word) {
                w.fetch_or(bit, std::sync::atomic::Ordering::Relaxed);
            }
            buffers.insert(index);
            true
        } else {
            if let Some(w) = self.is_buffer.get(word) {
                w.fetch_and(!bit, std::sync::atomic::Ordering::Relaxed);
            }
            buffers.remove(&index)
        };
        // A slot the pass over the heap's buffer views makes on this thread
        // is one it is looking at now: naming it for the next pass would only
        // make that pass look at it a second time and find it the same (in
        // AMD runs half of the 900 slots a pass looked at, 1.5 ms of 7 a
        // frame). A title write on another thread names its slot as before.
        // (`VSECO_PASS_ECHO=1` restores the old behaviour for A/B comparison.)
        if was && !(in_heap_pass() && !pass_echo()) {
            self.changed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(index);
        }
    }

    /// Gives back `n` dynamic slots from `first` (an index [`dynamic`]
    /// returned).
    ///
    /// [`dynamic`]: HostHeap::dynamic
    pub(crate) fn release(&self, first: u32, n: u32) {
        let Some(at) = first.checked_sub(self.dynamic_base) else {
            return;
        };
        let old = give_back(
            &self.next,
            &self.kept,
            self.dynamic_base,
            self.dynamic,
            at,
            n,
            |given| {
                self.free
                    .fetch_add(given, std::sync::atomic::Ordering::Relaxed);
                self.too_long
                    .store(u32::MAX, std::sync::atomic::Ordering::Relaxed);
            },
        );
        for old in old {
            crate::host::retire(old);
        }
    }

    /// Why slot `index` reads nothing although made from a placed texture
    /// view or a buffer view, or that its buffer view is structured and
    /// read raw (`crate::nullviews`; 0: it does not, or holds no such view).
    #[cfg(feature = "diagnostics")]
    pub(crate) fn null_why(&self, index: u32) -> u8 {
        self.null_why
            .get(index as usize)
            .map_or(0, |w| w.load(std::sync::atomic::Ordering::Relaxed))
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn set_null_why(&self, index: u32, why: u8) {
        if let Some(w) = self.null_why.get(index as usize) {
            w.store(why, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Makes slot `index` read nothing: a null view, or a plain sampler.
    pub(crate) fn make_null(&self, index: u32) {
        if self.sampler {
            self.null_sampler(index);
        } else {
            null_view(self.cpu(index));
        }
        self.set_shift(index, 0);
        #[cfg(feature = "diagnostics")]
        self.set_null_why(index, 0);
        if !self.held_by_lists(index) {
            self.keep(index, None);
        }
    }

    /// Whether slot `index` keeps nothing itself: a slot past the title's.
    /// What a list's single slot shows is held by the list, and what
    /// another user kept in the slot went when the slot was given back
    /// ([`HostHeap::release`]).
    fn held_by_lists(&self, index: u32) -> bool {
        index >= self.count
    }

    /// Makes slot `index` (a single slot of a list) from `view`, a null view if the host cannot: the host resource it
    /// shows, for the list to hold.
    pub(crate) fn make_held(&self, index: u32, view: &View) -> Option<ID3D12Resource> {
        #[cfg(feature = "diagnostics")]
        {
            crate::nullviews::clear();
            crate::nullviews::path(crate::nullviews::PATH_LIST);
        }
        // A sampler's record in a view heap is never made (`sampler_in_views`):
        // the null-view path below covers it.
        let kept = if !self.sampler && sampler_in_views(view, "a slot made for a list") {
            None
        } else {
            make(view, self.cpu(index))
        };
        if kept.is_none() {
            null_for(view, self.cpu(index));
        }
        self.set_shift(index, kept.as_ref().map_or(0, |k| k.1));
        let kept = kept.map(|k| k.0);
        #[cfg(feature = "diagnostics")]
        self.set_null_why(index, crate::nullviews::last());
        #[cfg(feature = "diagnostics")]
        if let Some(Some(resource)) = &kept {
            crate::host::shown_after_let_go(resource, index, "held by a list");
        }
        kept.flatten()
    }

    /// Makes slot `index` (as [`HostHeap::make_held`]) a null view of the
    /// kind `view` is.
    pub(crate) fn make_null_for(&self, index: u32, view: &View) {
        null_for(view, self.cpu(index));
        self.set_shift(index, 0);
    }

    /// Slot `index` now views `resource` (or nothing of the host's).
    fn keep(&self, index: u32, resource: Option<ID3D12Resource>) {
        #[cfg(feature = "diagnostics")]
        if let Some(resource) = &resource {
            crate::host::shown_after_let_go(resource, index, "kept by the slot");
        }
        if let Some(slot) = self.kept.get(index as usize) {
            let old = std::mem::replace(
                &mut *slot.lock().unwrap_or_else(|e| e.into_inner()),
                resource,
            );
            // A running submission may still read the old resource through
            // this slot.
            if let Some(old) = old {
                crate::host::retire(old);
            }
        }
    }

    /// Slot `index` now views `resource`. A slot that held it already is
    /// left as it is: the views made at a bind are nearly all of one buffer
    /// (the fed heap's), and a reference taken and the old one
    /// retired for each is a count all recording threads write, and with a
    /// submission running a lock they share and an allocation.
    fn keep_shown(&self, index: u32, resource: &ID3D12Resource) {
        use windows::core::Interface;
        #[cfg(feature = "diagnostics")]
        crate::host::shown_after_let_go(resource, index, "kept by the slot");
        if let Some(slot) = self.kept.get(index as usize) {
            let mut kept = slot.lock().unwrap_or_else(|e| e.into_inner());
            if kept
                .as_ref()
                .is_some_and(|k| k.as_raw() == resource.as_raw())
            {
                return;
            }
            let old = kept.replace(resource.clone());
            drop(kept);
            // As in `keep`.
            if let Some(old) = old {
                crate::host::retire(old);
            }
        }
    }

    /// Makes slot `index` (a dynamic one) a raw buffer view of `len` bytes
    /// of `buffer` from byte `offset` (a multiple of 16): a root SRV with a
    /// size, whose reads past it return zeros instead of reaching whatever
    /// the host placed after the buffer.
    pub(crate) fn raw_at(&self, index: u32, buffer: &ID3D12Resource, offset: u64, len: u64) {
        let Some(host) = host() else { return };
        let elements = (len / 4).clamp(1, u64::from(u32::MAX)) as u32;
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    FirstElement: offset / 4,
                    NumElements: elements,
                    StructureByteStride: 0,
                    Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                },
            },
        };
        crate::byteviews::srv(&host.device, buffer, &desc, 4, self.cpu(index));
        self.set_shift(index, 0);
        self.keep_shown(index, buffer);
    }

    /// Makes slot `index` (a dynamic one) a raw buffer view that reads
    /// zeros.
    pub(crate) fn null_raw_at(&self, index: u32) {
        null_buffer_view(self.cpu(index));
        self.set_shift(index, 0);
        self.keep(index, None);
    }

    /// Makes slot `index` (a dynamic one) a raw unordered access view of
    /// `len` bytes of `buffer` from byte `offset` (a multiple of 16): a
    /// root UAV with a size, whose accesses past it do nothing instead of
    /// reaching whatever the host placed after the buffer.
    pub(crate) fn raw_uav_at(&self, index: u32, buffer: &ID3D12Resource, offset: u64, len: u64) {
        let Some(host) = host() else { return };
        let elements = (len / 4).clamp(1, u64::from(u32::MAX)) as u32;
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    FirstElement: offset / 4,
                    NumElements: elements,
                    StructureByteStride: 0,
                    CounterOffsetInBytes: 0,
                    Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                },
            },
        };
        // SAFETY: a slot of our heap and a live buffer covering the range.
        unsafe {
            host.device.CreateUnorderedAccessView(
                buffer,
                None::<&ID3D12Resource>,
                Some(&desc),
                self.cpu(index),
            );
            crate::shows::wrote(
                self.cpu(index),
                Some(buffer),
                "as a root view's raw buffer view",
            )
        };
        self.set_shift(index, 0);
        self.keep_shown(index, buffer);
    }

    /// Makes slot `index` (a dynamic one) a raw unordered access view of
    /// nothing: reads give zeros, writes are dropped.
    pub(crate) fn null_raw_uav_at(&self, index: u32) {
        self.keep(index, None);
        self.set_shift(index, 0);
        let Some(host) = host() else { return };
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    NumElements: 1,
                    Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                    ..Default::default()
                },
            },
        };
        // SAFETY: a slot of our heap; a null resource is allowed with a desc.
        unsafe {
            host.device.CreateUnorderedAccessView(
                None::<&ID3D12Resource>,
                None::<&ID3D12Resource>,
                Some(&desc),
                self.cpu(index),
            )
        };
        crate::shows::wrote(self.cpu(index), None, "null");
    }

    /// The shader-visible handle of slot `index`.
    pub(crate) fn gpu_handle(&self, index: u32) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: self.gpu + u64::from(index) * u64::from(self.step),
        }
    }

    pub(crate) fn cpu(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.cpu + index as usize * self.step as usize,
        }
    }

    /// Makes host slot `index` from the record the title has at `handle`
    /// again, changed or not (`super::remake`), as `by` makes it: as
    /// [`HostHeap::mirror_by`], with the record taken for changed
    /// ([`HostHeap::make_from`]'s `again`).
    pub(crate) fn remake(&self, index: u32, handle: u64, by: By) {
        #[cfg(feature = "diagnostics")]
        super::RECORDS[super::REMADE].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = self.make_from(index, handle, by, true);
    }

    /// [`HostHeap::mirror_by`] for a draw (`for_draw`), else as at the
    /// title's write of the record.
    pub(crate) fn mirror(&self, index: u32, handle: u64, for_draw: bool) -> Option<View> {
        self.mirror_by(index, handle, if for_draw { By::Draw } else { By::Write })
    }

    /// Makes host slot `index` from the record the title has at `handle`
    /// if it changed since, and returns the view recorded there. Buffer
    /// views are made only for draws ([`By::Draw`]), which also copy their
    /// data: a host copy of a buffer is made on first use.
    pub(crate) fn mirror_by(&self, index: u32, handle: u64, by: By) -> Option<View> {
        self.make_from(index, handle, by, false)
    }

    /// [`HostHeap::mirror_by`]; `again`: the record is taken for changed
    /// whether it is or not ([`HostHeap::remake`]).
    ///
    /// The record is read under the lock over `made` and judged under it
    /// to the end: a making that read it before the lock could make the
    /// slot from a record older than the one a making on another thread
    /// made it from meanwhile, and the layer's writes of a record the
    /// slot's own (`super::event_record`) are made under it.
    ///
    /// `made` keeps the key of the record each slot was last made from: 0
    /// for a slot null or left for later, [`REMADE_AWAY`] for one that
    /// shows a view made from its record although that record names
    /// another texture now (kept on it by a hold, `crate::texevents::hold`):
    /// any making of the record makes the slot, and a record of no view
    /// makes it null.
    fn make_from(&self, index: u32, handle: u64, by: By, again: bool) -> Option<View> {
        let _zone = vectraseco_tracy::zone_fine!("views: mirror a title slot");
        let for_draw = by == By::Draw;
        // Diagnostics: the title slots device calls write (they must lie
        // below the host's own regions).
        #[cfg(feature = "diagnostics")]
        if !for_draw {
            use std::sync::atomic::Ordering::Relaxed;
            DEVICE_WRITES[0].fetch_max(u64::from(index) + 1, Relaxed);
            if index >= self.count {
                DEVICE_WRITES[1].fetch_add(1, Relaxed);
            }
        }
        if index >= self.count {
            // Diagnostic (NVIDIA heap cap): the highest title slot past the
            // host heap seen so far.
            static HIGHEST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if HIGHEST.fetch_max(index, std::sync::atomic::Ordering::Relaxed) < index {
                tracing::warn!(
                    index,
                    count = self.count,
                    for_draw,
                    "host view heap: a title slot past its end, not made"
                );
            }
            return None;
        }
        let stripe = &self.made_locks[self.stripes.at(index)].0;
        #[cfg(not(feature = "diagnostics"))]
        let _made_guard = if vectraseco_tracy::ON {
            stripe.try_lock().unwrap_or_else(|_| {
                let _wait = vectraseco_tracy::zone!("views: wait for a slot's lock");
                stripe.lock().unwrap_or_else(|e| e.into_inner())
            })
        } else {
            stripe.lock().unwrap_or_else(|e| e.into_inner())
        };
        // For a draw, the wait is timed only when another thread holds
        // the lock.
        #[cfg(feature = "diagnostics")]
        let _made_guard = {
            let free = if for_draw {
                drawstat::add(drawstat::LOOKED, 1);
                stripe.try_lock().ok()
            } else {
                None
            };
            free.unwrap_or_else(|| {
                let _blocked =
                    for_draw.then(|| drawstat::span(drawstat::LOCK_WAITS, drawstat::LOCK_T));
                stripe.lock().unwrap_or_else(|e| e.into_inner())
            })
        };
        let prev_made = self.made[index as usize].load(std::sync::atomic::Ordering::Relaxed);
        let [tag, i, generation] = super::read_record::<3>(handle);
        // Generations start at 1, so a made slot's key is never 0.
        let key = u64::from(generation) << 32 | u64::from(i);
        let view = (tag == VIEW_TAG).then(|| view_at(i, generation)).flatten();
        // A slot the title freed while it showed a texture of
        // `crate::texevents`' registry keeps showing it until the title's
        // pool has it back, for the lists that may pick it by an index from
        // before the free (`crate::texevents::freed_held`; made null then
        // by `crate::slotfree`). Asked only of a making that would change
        // the slot.
        let current = if view.is_some() { key } else { 0 };
        if (again || prev_made != current)
            && crate::texevents::freed_held(handle, view.as_ref(), for_draw)
        {
            return view;
        }
        let Some(view) = view else {
            // Not a view of ours (never written, or of a resource the
            // title released): nothing to read.
            if prev_made != 0 {
                #[cfg(feature = "diagnostics")]
                {
                    let buffer = self
                        .buffers
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .contains(&index);
                    let was = prev_made;
                    let what = || match view_at(was as u32, (was >> 32) as u32) {
                        _ if was == REMADE_AWAY => {
                            "a record that named another texture since".to_string()
                        }
                        // The title makes views of no resource (null views): nothing to describe.
                        Some(View::Shader(0, _)) | Some(View::Unordered(0, _, _)) => {
                            "a view of no resource (a null view of the title's)".to_string()
                        }
                        // (A view in the table is of a resource the title has not released.)
                        Some(View::Shader(r, _)) | Some(View::Unordered(r, _, _)) => {
                            format!(
                                "a view of an object, {}",
                                crate::resource::shape(r as crate::object::This)
                            )
                        }
                        Some(View::Placed(_, resource, _)) => format!(
                            "a placed view: resource dimension {} {}x{} format {}",
                            resource[0], resource[4], resource[6], resource[8]
                        ),
                        Some(_) => "a view of another kind".to_string(),
                        None => "a view that has ended".to_string(),
                    };
                    let showed = crate::slotfree::nulled(handle, buffer, what, || {
                        let kept = self
                            .kept
                            .get(index as usize)
                            .is_some_and(|k| k.lock().unwrap_or_else(|e| e.into_inner()).is_some());
                        let from = match view_at(was as u32, (was >> 32) as u32) {
                            _ if was == REMADE_AWAY => {
                                "a record that named another texture since".to_string()
                            }
                            Some(View::Placed(buffer, resource, desc)) => {
                                let at = u64::from(desc[10]) | u64::from(desc[11]) << 32;
                                format!(
                                    "a placed view (buffer {buffer}, resource dimension {}, view dimension {}) at {at:#x}, \
                                     a mip handle {}",
                                    resource[0],
                                    desc[1],
                                    crate::mips::is_handle(at)
                                )
                            }
                            Some(View::Shader(_, desc)) => {
                                format!(
                                    "a view of an object, view dimension {:?}",
                                    desc.map(|d| d[1])
                                )
                            }
                            Some(_) => "a view of another kind".to_string(),
                            None => "a view that has ended".to_string(),
                        };
                        format!(
                            "by {by:?}{}, made from {from}; a host resource kept {kept}; its null reason before {}",
                            if again { " (made again)" } else { "" },
                            self.null_why(index)
                        )
                    });
                    // The texture the slot lets go of with this null
                    // (`crate::host::let_go_at_null`).
                    let kept = self
                        .kept
                        .get(index as usize)
                        .and_then(|k| k.lock().unwrap_or_else(|e| e.into_inner()).clone());
                    if let (Some(showed), Some(texture)) = (showed, kept) {
                        crate::host::let_go_at_null(&texture, index, handle, &showed, || {
                            use windows::core::Interface;
                            let mut first = Vec::new();
                            let mut n = 0;
                            for (i, k) in self.kept.iter().enumerate() {
                                if i != index as usize
                                    && k.lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .as_ref()
                                        .is_some_and(|k| k.as_raw() == texture.as_raw())
                                {
                                    n += 1;
                                    if first.len() < 8 {
                                        first.push(i as u32);
                                    }
                                }
                            }
                            (n, first)
                        });
                    }
                }
                self.made[index as usize].store(0, std::sync::atomic::Ordering::Relaxed);
                self.null_kind[index as usize].store(
                    if self.sampler {
                        NULL_KIND_OTHER
                    } else {
                        NULL_KIND_DEFAULT_SRV
                    },
                    std::sync::atomic::Ordering::Relaxed,
                );
                self.make_null(index);
                self.note_buffer(index, None);
                crate::texevents::not_shown(handle);
            } else if for_draw {
                // Left for later and stale since: out of the sets and the stride table.
                self.note_buffer(index, None);
            } else {
                // (A slot made null meanwhile whose record names no view now:
                // a hold of it is over; the title's write ends it, not a bind.)
                crate::texevents::not_held(handle);
            }
            return None;
        };
        if !again && prev_made == key {
            // The title wrote back the view the slot shows: a hold of the
            // slot for another record is over.
            if !for_draw {
                crate::texevents::record_as_made(handle);
            }
        } else {
            // A record of `crate::texevents` whose texture's copy may not
            // have run before a list that reads this slot: the slot keeps
            // showing the same texture at its old levels until it has
            // (`crate::texevents::hold`; made then by the drain).
            let event = crate::texevents::takes(&view);
            let mut making = None;
            // (What the registry had for the record when that was decided:
            // the slot is made of it.)
            let mut judged = None;
            if event {
                match crate::texevents::hold(handle, key, &view, for_draw) {
                    crate::texevents::Hold::Keep => {
                        // Made again and kept: the slot shows what it was
                        // made of from this record, which names another
                        // texture now; the making that ends the hold makes
                        // it ([`REMADE_AWAY`]).
                        if again && prev_made == key {
                            self.made[index as usize]
                                .store(REMADE_AWAY, std::sync::atomic::Ordering::Relaxed);
                            #[cfg(feature = "diagnostics")]
                            super::RECORDS[super::REMADE_KEPT]
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        return Some(view);
                    }
                    crate::texevents::Hold::Make(m, found) => (making, judged) = (m, Some(found)),
                }
            } else {
                // A record that is not the registry's (a buffer view, a
                // structure view, another texture's): the slot shows no
                // texture of the registry from here on, and a hold of it
                // is over. (A buffer view in a slot made from nothing, as
                // buffer views written are, showed no texture: the registry
                // is not asked.)
                if view.is_buffer() && prev_made == 0 {
                    crate::texevents::not_held(handle);
                } else {
                    crate::texevents::not_shown(handle);
                }
            }
            self.note_buffer(index, Some(&view));
            // A view of a texture object that has no host copy yet waits
            // for it, as buffer views wait for a draw: the slot is made
            // when the texture gets its copy (`super::make_waiting`), or
            // here when a draw reads the slot through a table. One the
            // title fills and has stated written does not wait: the copy
            // is made here, and its making queues its fill from the
            // statement ahead of the next submission's lists
            // (`crate::texevents` `object_made`); until then the copy holds
            // the zeros a null slot reads. Not inside a submission's drain,
            // whose lists that fill would be sent behind: there the slot
            // waits and the next submission makes copy and slot
            // (`super::stated_late`).
            let waiting = if for_draw {
                None
            } else {
                view.waiting_texture()
            };
            let waiting = waiting.filter(|&texture| {
                let object = texture as crate::object::This;
                if !crate::resource::title_fills(object) || !crate::texevents::object_told(object) {
                    return true;
                }
                if by == By::Drain {
                    super::stated_late(texture);
                }
                #[cfg(feature = "diagnostics")]
                super::MAKINGS[if by == By::Drain {
                    super::COPY_LEFT_BY_DRAIN
                } else {
                    super::COPY_AT_WRITE
                }]
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                by == By::Drain
            });
            if let Some(texture) = waiting {
                super::wait_for(texture, handle);
                // A statement recorded between the question above and the
                // slot's waiting found no slot to make the copy for
                // (`crate::texevents` `feed`): asked again now that the
                // slot waits, and the next submission makes the copy.
                let object = texture as crate::object::This;
                if by != By::Drain
                    && crate::resource::title_fills(object)
                    && crate::texevents::object_told(object)
                {
                    super::stated_late(texture);
                }
            }
            let later = !for_draw && (view.is_buffer() || waiting.is_some());
            self.made[index as usize].store(
                if later { 0 } else { key },
                std::sync::atomic::Ordering::Relaxed,
            );
            #[cfg(feature = "diagnostics")]
            let _making = for_draw.then(|| {
                drawstat::add(drawstat::MADE_BUFFERS, u64::from(view.is_buffer()));
                drawstat::span(drawstat::MADE, drawstat::MADE_T)
            });
            #[cfg(feature = "diagnostics")]
            {
                use crate::nullviews as n;
                n::clear();
                n::path(if for_draw {
                    n::PATH_DRAW
                } else {
                    n::PATH_WRITTEN
                });
            }
            // With the bytes a raw buffer view begins early by.
            let kept = if later {
                None
            } else if let Some(title) = super::structure_address(&view) {
                // A structure view: the host top level at its address
                // (`crate::rt`, programs that pick it from the heap), its
                // shift the mark those programs trace only a slot with.
                crate::rt::show(handle, title, self.cpu(index))
                    .map(|k| (Some(k), vectraseco_shader::emit::SHIFT_STRUCTURE))
            } else if let Some(found) = judged {
                // A placed texture of the registry (every such record was
                // judged above): the texture `crate::texevents::hold` found
                // for it, under which it noted the slot in the same step,
                // so a mip handle's exchange or a release after the
                // judgement finds the slot and acts on it once this making
                // lets the lock go.
                let zone = if by == By::Drain {
                    vectraseco_tracy::zone!("views: make a drained slot's view")
                } else {
                    vectraseco_tracy::Zone::off()
                };
                let event = make_event_found(self.cpu(index), found.take());
                drop(zone);
                match (&event, making) {
                    // No entry for it yet: the slot reads null and is not
                    // counted made, so the record's event, which writes
                    // the same words, makes it. (Or the texture could not
                    // be shown.) It shows nothing of the registry.
                    (None, _) => {
                        self.made[index as usize].store(0, std::sync::atomic::Ordering::Relaxed);
                        crate::texevents::unshown(handle);
                    }
                    (Some(_), Some(m)) => crate::texevents::slot_made(m),
                    (Some(_), None) => {}
                }
                event.map(|(kept, _)| (kept, 0))
            } else if !self.sampler && sampler_in_views(&view, "a title slot mirrored") {
                None
            } else {
                make(&view, self.cpu(index))
            };
            let mut skip_keep_none = false;
            if kept.is_none() && !self.sampler {
                let wanted = null_kind_for(&view);
                if crate::perf_flags::opt_view_mirror()
                    && prev_made == 0
                    && wanted != NULL_KIND_OTHER
                    && self.null_kind[index as usize].load(std::sync::atomic::Ordering::Relaxed)
                        == wanted
                {
                    skip_keep_none = true;
                } else {
                    null_for(&view, self.cpu(index));
                    self.null_kind[index as usize]
                        .store(wanted, std::sync::atomic::Ordering::Relaxed);
                }
            } else if kept.is_some() {
                self.null_kind[index as usize]
                    .store(NULL_KIND_OTHER, std::sync::atomic::Ordering::Relaxed);
            }
            // A shader view the title placed at an object's memory, made
            // at its write.
            #[cfg(feature = "diagnostics")]
            if by == By::Write
                && !event
                && matches!(&view, View::Placed(false, resource, _) if resource[0] != 1)
            {
                use std::sync::atomic::Ordering::Relaxed;
                super::MAKINGS[super::PLACED_AT_WRITE].fetch_add(1, Relaxed);
                if kept.is_none() {
                    super::MAKINGS[super::PLACED_AT_WRITE_NULL].fetch_add(1, Relaxed);
                }
            }
            self.set_shift(index, kept.as_ref().map_or(0, |k| k.1));
            let kept = kept.map(|k| k.0);
            // A title slot keeps why it reads nothing for the draws that
            // read it later; a texture not copied yet is copied by then.
            #[cfg(feature = "diagnostics")]
            self.set_null_why(
                index,
                Some(crate::nullviews::last())
                    .filter(|&w| w != crate::nullviews::NOT_FILLED)
                    .unwrap_or(0),
            );
            if !skip_keep_none {
                let _zone = if by == By::Drain {
                    vectraseco_tracy::zone!("views: let a drained slot's old texture go")
                } else {
                    vectraseco_tracy::Zone::off()
                };
                self.keep(index, kept.flatten());
            }
        }
        Some(view)
    }

    /// Whether host slot `index` shows `buffer`; `None` if it shows no
    /// resource (diagnostics: a buffer view's slot must show the host copy
    /// that is brought up to date for it).
    #[cfg(feature = "diagnostics")]
    pub(crate) fn shows(&self, index: u32, buffer: &ID3D12Resource) -> Option<bool> {
        let kept = self
            .kept
            .get(index as usize)?
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let shown = kept.as_ref()?;
        Some(windows::core::Interface::as_raw(shown) == windows::core::Interface::as_raw(buffer))
    }

    /// The view host slot `index` was made from, in a few words, with the
    /// title and host addresses of a buffer view (diagnostics). "null" for
    /// a slot never made or left null.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn describe_slot(&self, index: u32) -> Option<String> {
        let _stripe = self.made_locks[self.stripes.at(index)]
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let key = self
            .made
            .get(index as usize)?
            .load(std::sync::atomic::Ordering::Relaxed);
        if key == 0 {
            return Some("null".into());
        }
        let view = view_at(key as u32, (key >> 32) as u32)?;
        let mut text: String = format!("{view:?}").chars().take(120).collect();
        if let Some((address, len)) = buffer_range(&view) {
            let host = crate::shadow::find(address, len.max(1)).map(|s| s.gpu(address));
            text.push_str(&format!(" title {address:#x}+{len:#x} host {host:#x?}"));
        }
        Some(text)
    }

    /// What a shader that picks title slot `index` of this view heap reads
    /// there, in a line (diagnostics, `VSECO_DUMP_DRAW_BYTES` `slot@`):
    /// whether the host slot is null (it holds no resource: a null view,
    /// which reads zeros), else the resource it views (dimension, size,
    /// levels, format); the view it was made from, and whether that is the
    /// one the title's slot (`handle`) holds now; why a placed texture view
    /// reads nothing; and for a texture of `crate::texevents` whether its
    /// first copy has drained. As now, on the
    /// thread that records the draw; slots that wait for a texture's host
    /// copy are made at submission (`crate::descriptor::make_waiting`).
    /// What [`HostHeap::describe_pick`] says of title slot `index`, as
    /// numbers to tell a change by (`crate::pickwatch`): the view the host
    /// slot was made from (0 none), the resource it holds (0 none), the
    /// view the title's slot (`handle`) holds now (0 none of ours), and its
    /// texture's state if the registry's (1 its first copy drained, 2 not,
    /// 3 no entry; 0 not the registry's). All 0 with 4 for a slot past the
    /// title's or a sampler heap.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn pick_key(&self, index: u32, handle: Option<u64>) -> (u64, usize, u64, u8) {
        let end = vectraseco_shader::emit::view_title_limit();
        if self.sampler || index >= self.count || (end != 0 && index >= end) {
            return (0, 0, 0, 4);
        }
        let made = {
            let _stripe = self.made_locks[self.stripes.at(index)]
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.made
                .get(index as usize)
                .map_or(0, |a| a.load(std::sync::atomic::Ordering::Relaxed))
        };
        let kept = self
            .kept
            .get(index as usize)
            .and_then(|k| {
                k.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .map(|r| windows::core::Interface::as_raw(r) as usize)
            })
            .unwrap_or(0);
        let title = handle.filter(|&h| h != 0).map_or(0, |h| {
            let [tag, i, generation] = super::read_record::<3>(h);
            if tag == VIEW_TAG {
                u64::from(generation) << 32 | u64::from(i)
            } else {
                0
            }
        });
        let ready =
            match view_at(title as u32, (title >> 32) as u32).filter(crate::texevents::takes) {
                Some(view) => match crate::texevents::peek_ready(&view) {
                    Some(true) => 1,
                    Some(false) => 2,
                    None => 3,
                },
                None => 0,
            };
        (made, kept, title, ready)
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn describe_pick(&self, index: u32, handle: Option<u64>) -> String {
        use std::fmt::Write as _;
        if self.sampler {
            return "a sampler heap".to_owned();
        }
        // A computed index is clamped to the end of the host's title slots
        // (`vectraseco_shader::emit::view_title_limit`), a null slot.
        let end = vectraseco_shader::emit::view_title_limit();
        if end != 0 && index >= end {
            return format!(
                "CLAMPED: past the host's title slots (they end at {end}; the title's heap has {}): the program reads \
                 the null slot, zeros",
                self.count
            );
        }
        if index >= self.count {
            return format!(
                "past the title's {} slots: one of the host's own (the null slot ends the title's)",
                self.count
            );
        }
        let made = {
            let _stripe = self.made_locks[self.stripes.at(index)]
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.made
                .get(index as usize)
                .map_or(0, |a| a.load(std::sync::atomic::Ordering::Relaxed))
        };
        let kept = self
            .kept
            .get(index as usize)
            .and_then(|k| k.lock().unwrap_or_else(|e| e.into_inner()).clone());
        let mut text = String::new();
        match &kept {
            None => text.push_str("NULL (holds no resource: reads zeros)"),
            Some(resource) => {
                // SAFETY: a live resource the slot holds.
                let d = unsafe { resource.GetDesc() };
                let _ = write!(
                    text,
                    "holds {:?} {}x{}x{} levels {} format {}",
                    d.Dimension, d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0
                );
            }
        }
        // The view in the title's slot now, and the one the host slot was
        // made from.
        let title = handle.filter(|&h| h != 0).map(|h| {
            let [tag, i, generation] = super::read_record::<3>(h);
            (tag == VIEW_TAG).then_some(u64::from(generation) << 32 | u64::from(i))
        });
        match made {
            0 => text.push_str("; made from nothing (never made, left null, or waiting)"),
            key => {
                let view = view_at(key as u32, (key >> 32) as u32);
                let words: String = view
                    .map_or("a view gone since".to_owned(), |v| format!("{v:?}"))
                    .chars()
                    .take(200)
                    .collect();
                let _ = write!(text, "; made from {words}");
            }
        }
        match title {
            None => text.push_str("; no title slot"),
            Some(None) => text.push_str("; the title's slot holds no view of ours"),
            Some(Some(key)) if key == made => text.push_str("; the title's slot holds that view"),
            Some(Some(key)) => {
                let view = view_at(key as u32, (key >> 32) as u32);
                let words: String = view
                    .map_or("a view gone since".to_owned(), |v| format!("{v:?}"))
                    .chars()
                    .take(200)
                    .collect();
                let _ = write!(text, "; the title's slot holds ANOTHER view: {words}");
            }
        }
        let why = self.null_why(index);
        if why == crate::nullviews::MISMATCH {
            let _ = write!(text, "; {}", crate::nullviews::name(why));
        } else if why != 0 {
            let _ = write!(text, "; reads nothing: {}", crate::nullviews::name(why));
        }
        // How far its texture is filled.
        let current = title
            .flatten()
            .and_then(|key| view_at(key as u32, (key >> 32) as u32));
        if let Some(view) = current.as_ref().filter(|v| crate::texevents::takes(v)) {
            let _ = write!(
                text,
                "; registry texture: {}",
                match crate::texevents::peek_ready(view) {
                    Some(true) => "first copy drained",
                    Some(false) => "first copy NOT drained",
                    None => "NO entry of that description at its address",
                }
            );
        }
        text
    }
}

/// Marks the dynamic slots `at..at + n` (from `base` on in `kept`) free
/// and returns what they kept, for the caller to retire; `given` is told,
/// under `next`'s lock, how many of them were taken.
///
/// A list's slots keep nothing (the list holds what they show): what
/// another user of the slots kept goes here, not when the slot is next
/// written. It is taken while the slots still read taken and `next` is
/// held: once they read free, another taker may get them and keep its own
/// resources there, which a later take here would retire from under it.
/// Only slots that were taken are emptied.
fn give_back<T>(
    next: &Mutex<(u32, Vec<bool>)>,
    kept: &[Mutex<Option<T>>],
    base: u32,
    dynamic: u32,
    at: u32,
    n: u32,
    given: impl FnOnce(u32),
) -> Vec<T> {
    let mut old = Vec::new();
    let mut guard = next.lock().unwrap_or_else(|e| e.into_inner());
    let end = at.saturating_add(n).min(dynamic) as usize;
    if let Some(slots) = guard.1.get_mut(at as usize..end) {
        let mut count = 0;
        for (i, taken) in slots.iter_mut().enumerate() {
            if !*taken {
                continue;
            }
            count += 1;
            let index = (base as usize).saturating_add(at as usize + i);
            if let Some(slot) = kept.get(index)
                && let Some(resource) = slot.lock().unwrap_or_else(|e| e.into_inner()).take()
            {
                old.push(resource);
            }
            *taken = false;
        }
        given(count);
    }
    drop(guard);
    old
}

#[cfg(test)]
mod tests;

thread_local! {
    /// Whether this thread is inside the walk of slots of the pass over the
    /// heap's buffer views (`crate::draw`), see [`HostHeap::note_buffer`].
    static IN_HEAP_PASS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn in_heap_pass() -> bool {
    IN_HEAP_PASS.with(std::cell::Cell::get)
}

/// `VSECO_PASS_ECHO=1`: the pass names the slots it makes for the next pass, as it did.
fn pass_echo() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| vectraseco_core::env::var("VSECO_PASS_ECHO").is_ok_and(|v| v.trim() == "1"))
}

/// Marks this thread as walking the pass's slots until dropped.
pub(crate) struct HeapPassWalk;

impl HeapPassWalk {
    pub(crate) fn enter() -> Self {
        IN_HEAP_PASS.with(|c| c.set(true));
        Self
    }
}

impl Drop for HeapPassWalk {
    fn drop(&mut self) {
        IN_HEAP_PASS.with(|c| c.set(false));
    }
}
