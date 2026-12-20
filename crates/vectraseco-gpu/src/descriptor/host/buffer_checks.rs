use super::*;

/// A view description from its words, with the format as the host has it.
pub(super) fn srv_desc(words: &[u32; 10]) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    let mut words = *words;
    words[0] = crate::resource::pc_format(words[0]);
    // SAFETY: 40 bytes in the host's layout.
    unsafe {
        std::ptr::from_ref(&words)
            .cast::<D3D12_SHADER_RESOURCE_VIEW_DESC>()
            .read_unaligned()
    }
}

pub(super) fn uav_desc(words: &[u32; 10]) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    let mut words = *words;
    words[0] = crate::resource::pc_format(words[0]);
    // SAFETY: 40 bytes in the host's layout.
    unsafe {
        std::ptr::from_ref(&words)
            .cast::<D3D12_UNORDERED_ACCESS_VIEW_DESC>()
            .read_unaligned()
    }
}

/// A buffer view of title memory at `address` on its host copy: the first
/// element moves by the copy's offset.
/// Bytes per element of a buffer view.
pub(super) fn element_size(desc: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> u64 {
    // SAFETY: a buffer view's union member.
    let buffer = unsafe { desc.Anonymous.Buffer };
    if buffer.StructureByteStride > 0 {
        u64::from(buffer.StructureByteStride)
    } else if buffer.Flags.0 & D3D12_BUFFER_SRV_FLAG_RAW.0 != 0 {
        4
    } else {
        crate::resource::element(desc.Format.0 as u32).map_or(0, |(bytes, _)| bytes)
    }
}

/// The title memory a buffer shader or unordered access view reads: its
/// address and length.
pub(crate) fn buffer_range(view: &View) -> Option<(u64, u64)> {
    let (base, words): (u64, &[u32; 10]) = match view {
        View::Shader(r, Some(desc)) => (
            crate::resource::buffer_bytes(*r as crate::object::This)?.0 as u64,
            desc,
        ),
        View::Placed(false, resource, desc) if resource[0] == 1 => (
            u64::from(desc[10]) | u64::from(desc[11]) << 32,
            desc[..10].try_into().ok()?,
        ),
        View::Unordered(r, _, Some(desc)) => {
            let base = crate::resource::buffer_bytes(*r as crate::object::This)?.0 as u64;
            return unordered_range(base, desc);
        }
        View::Placed(true, resource, desc) if resource[0] == 1 => {
            let base = u64::from(desc[10]) | u64::from(desc[11]) << 32;
            return unordered_range(base, desc[..10].try_into().ok()?);
        }
        _ => return None,
    };
    let desc = srv_desc(words);
    let element = element_size(&desc);
    // SAFETY: a buffer view's union member.
    let buffer = unsafe { desc.Anonymous.Buffer };
    Some((
        base + buffer.FirstElement * element,
        u64::from(buffer.NumElements) * element,
    ))
}

/// The title memory the host slot of buffer view `view` is made on
/// (address, bytes): the whole buffer the view is of, which is what
/// [`make`] finds the host copy by. [`buffer_range`] is the part of it the
/// view reads.
pub(crate) fn buffer_extent(view: &View) -> Option<(u64, u64)> {
    match view {
        View::Shader(r, Some(_)) | View::Unordered(r, _, Some(_)) => {
            let (data, len) = crate::resource::buffer_bytes(*r as crate::object::This)?;
            Some((data as u64, len))
        }
        // The resource description's width, cut to the buffer it pads
        // (`crate::shadow::view_extent`).
        View::Placed(_, resource, desc) if resource[0] == 1 => {
            let base = u64::from(desc[10]) | u64::from(desc[11]) << 32;
            let width = u64::from(resource[4]) | u64::from(resource[5]) << 32;
            let read_end = buffer_range(view).map_or(base.saturating_add(width), |(at, len)| {
                at.saturating_add(len)
            });
            Some((base, crate::shadow::view_extent(base, width, read_end)))
        }
        _ => None,
    }
}

/// The host copy buffer view `view` reads, and the title range (address,
/// bytes) it reads there; `None` for other views and empty ranges.
///
/// The copy is the one the view's slot shows: [`make`] finds it by the
/// whole buffer the view is of ([`buffer_extent`]). Looked up by the range
/// the view reads, as it was, the copy is another one wherever the two
/// lookups differ: for memory outside buffer objects, a view of a part of a
/// buffer that crosses a window line (the buffer's window is two cells, the
/// part's one), and for buffer objects, a part that also lies in a smaller
/// buffer object. The slot then showed a copy nothing brought up to date,
/// and what shaders wrote through it was looked for in the other copy.
pub(crate) fn buffer_copy(view: &View) -> Option<(crate::shadow::Found, u64, u64)> {
    buffer_copy_by(view).map(|(copy, _)| copy)
}

/// [`buffer_copy`], with the title range (address, bytes) the copy was
/// found by: the whole buffer, or the range the view reads.
pub(crate) fn buffer_copy_by(
    view: &View,
) -> Option<((crate::shadow::Found, u64, u64), (u64, u64))> {
    buffer_copy_watched(view)?.0
}

/// The host copy as [`buffer_copy_by`] gives it, if the view's memory has
/// one, with the title memory `[start, end)` whose host copies decide the
/// answer: the range the view reads together with the whole buffer it is
/// of. While no change of the copies there is told
/// (`super::stage::changed`), the answer stands. `None` for other views and
/// empty ranges.
#[allow(clippy::type_complexity)]
pub(crate) fn buffer_copy_watched(
    view: &View,
) -> Option<(
    Option<((crate::shadow::Found, u64, u64), (u64, u64))>,
    (u64, u64),
)> {
    let (address, len) = buffer_range(view)?;
    if len == 0 {
        return None;
    }
    let extent = buffer_extent(view);
    let end = address.saturating_add(len);
    let watch = extent.map_or((address, end), |(base, width)| {
        (
            base.min(address),
            base.saturating_add(width.max(1)).max(end),
        )
    });
    if let Some((base, width)) = extent
        // (The console is lax: a view may begin past its buffer's end.)
        && address >= base
        && address - base < width.max(1)
        && let Some(shadow) = crate::shadow::found(base, width)
    {
        return Some((Some(((shadow, address, len), (base, width))), watch));
    }
    let found =
        crate::shadow::found(address, len).map(|shadow| ((shadow, address, len), (address, len)));
    Some((found, watch))
}

/// [`buffer_range`] of an unordered access view of memory at `base`.
fn unordered_range(base: u64, words: &[u32; 10]) -> Option<(u64, u64)> {
    let desc = uav_desc(words);
    // SAFETY: a buffer view's union member.
    let buffer = unsafe { desc.Anonymous.Buffer };
    let element = if buffer.StructureByteStride > 0 {
        u64::from(buffer.StructureByteStride)
    } else if buffer.Flags.0 & D3D12_BUFFER_UAV_FLAG_RAW.0 != 0 {
        4
    } else {
        crate::resource::element(desc.Format.0 as u32)?.0
    };
    Some((
        base + buffer.FirstElement * element,
        u64::from(buffer.NumElements) * element,
    ))
}

/// The host resource a slot made by [`make`] views, if any.
pub(super) type Kept = Option<ID3D12Resource>;

/// An untyped buffer view (`first`, `count` elements of `element` bytes,
/// `offset` bytes into its host copy: a structured view and its stride, or
/// the title's raw view and 4) as a raw view: its first dword, its dwords,
/// and the bytes (0, 4, 8 or 12) by which it begins before the view's own.
/// Translated shaders read every untyped buffer through raw handles, at
/// `element * stride + offset` for a structured access (the stride from
/// the used-resource entry, or from the table by heap slot for a buffer
/// picked by index), and D3D12 leaves a raw read through a structured view
/// undefined. A raw view must begin on 16 bytes of its buffer
/// (`D3D12_RAW_UAV_SRV_BYTE_ALIGNMENT`); the console's untyped views begin
/// on any dword (the instance culling's index lists begin on 4). So the raw
/// view begins
/// on the 16 bytes at or below the view's start, with as many more dwords,
/// and the shader adds that shift to every byte offset through the slot and
/// takes it from the sizes it reports (`vectraseco_shader::emit::SLOT_SHIFTS`,
/// [`HostHeap::set_shift`]): it reads the view's own bytes, and the ones
/// before them are outside it. `None` where the bytes do not start on 4 or
/// are not whole dwords. A view of no elements has no dwords (and is
/// refused: left null, as the console's descriptor of no records reads
/// nothing).
pub(super) fn raw_window(
    offset: u64,
    first: u64,
    count: u32,
    element: u32,
) -> Option<(u64, u32, u32)> {
    if element == 0 {
        return None;
    }
    let start = first.checked_mul(u64::from(element))?.checked_add(offset)?;
    let bytes = u64::from(count) * u64::from(element);
    if !start.is_multiple_of(4) || !bytes.is_multiple_of(4) {
        return None;
    }
    let shift = start % 16;
    let dwords = if bytes == 0 {
        0
    } else {
        u32::try_from((shift + bytes) / 4).ok()?
    };
    Some(((start - shift) / 4, dwords, shift as u32))
}

/// A view heap's table of raw view shifts ([`HostHeap::set_shift`]): the
/// dwords shaders read, mapped, and what each of them holds, in memory of
/// ours.
///
/// The mapping is write-combined (the card's memory over the bus, or an
/// upload buffer). A store to it stays in the processor's write-combining
/// buffer, and the next locked instruction waits until that buffer has gone
/// out: the unlock of the lock its maker holds, at every view made. So a
/// dword is stored only when its slot's shift changes, and the table is
/// never read back.
pub(crate) struct Shifts {
    card: *mut u32,
    /// The shift each dword holds (0, 4, 8 or 12: `raw_window`).
    pub(super) held: Box<[std::sync::atomic::AtomicU8]>,
}
// SAFETY: the mapping stands for the run; a slot's dword has one writer at a
// time ([`write_shift`]).
unsafe impl Send for Shifts {}
// SAFETY: as above.
unsafe impl Sync for Shifts {}

/// Shifts stored to a table, and those its slot held already (diagnostics
/// builds).
#[cfg(feature = "diagnostics")]
static SHIFTS_SET: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

impl Shifts {
    /// Over the table mapped at `card`: `SLOT_STRIDES_COUNT` dwords of zero.
    pub(super) fn new(card: *mut u32) -> Self {
        let held = (0..vectraseco_shader::emit::SLOT_STRIDES_COUNT)
            .map(|_| std::sync::atomic::AtomicU8::new(0))
            .collect();
        Self { card, held }
    }
}

/// Host slot `index` of the heap whose table is `shifts` (none: no table)
/// holds a view that begins `shift` bytes early ([`HostHeap::set_shift`]).
/// By the slot's one maker at a time: the thread a staging slot is with, a
/// list's own slot, the title's writer of a slot of its heap.
pub(in crate::descriptor) fn write_shift(shifts: Option<&Shifts>, index: u32, shift: u32) {
    use std::sync::atomic::Ordering::{Relaxed, Release};
    let Some((shifts, held)) = shifts.and_then(|s| Some((s, s.held.get(index as usize)?))) else {
        return;
    };
    // (A shift past a byte never equals what is held, and is stored.)
    let same = u32::from(held.load(Relaxed)) == shift;
    #[cfg(feature = "diagnostics")]
    SHIFTS_SET[usize::from(same)].fetch_add(1, Relaxed);
    if same {
        return;
    }
    held.store(u8::try_from(shift).unwrap_or(u8::MAX), Release);
    // SAFETY: inside the mapping; shaders read it while we write (a
    // dword, written with the slot's descriptor, which they read at the
    // same time likewise).
    unsafe { shifts.card.add(index as usize).write_volatile(shift) };
}

/// The report's line (diagnostics builds).
#[cfg(feature = "diagnostics")]
pub(in crate::descriptor) fn shifts_line(frames: f64) {
    use std::sync::atomic::Ordering::Relaxed;
    let [stored, same] = [0, 1].map(|i| SHIFTS_SET[i].swap(0, Relaxed) as f64 / frames);
    tracing::debug!(
        "  raw view shifts per frame: {stored:.0} stored to the heap's table, {same:.0} left as the slot's shift was already"
    );
}

/// Whether the host accepts a buffer view with these fields of a buffer of
/// `width` bytes. It removes the device for one it does not (view creation
/// returns nothing), and the console is laxer: the title's heap holds
/// views past their memory's end, of no elements, of typeless formats
/// without the raw flag, with strides the host has no structured buffers
/// for. Since every buffer view of the heap is made for shaders that pick
/// them by index, one such view ended the run.
pub(super) fn buffer_view_ok(
    format: DXGI_FORMAT,
    first: u64,
    count: u32,
    stride: u32,
    raw: bool,
    width: u64,
    uav: bool,
) -> bool {
    use crate::resource::family;
    let f = format.0 as u32;
    let element = if raw {
        // raw: R32 typeless, counted in dwords, starting on 16 bytes
        if format != DXGI_FORMAT_R32_TYPELESS || stride != 0 || !first.is_multiple_of(4) {
            return false;
        }
        4
    } else if stride > 0 {
        // structured: no format, a stride the host takes
        if format != DXGI_FORMAT_UNKNOWN || stride > 2048 || !stride.is_multiple_of(4) {
            return false;
        }
        u64::from(stride)
    } else {
        // typed: a format with a size that is not typeless
        let typeless = family(f) == f && family(f + 1) == f;
        match crate::resource::element(f) {
            Some((bytes, 1)) if f != 0 && !typeless && bytes > 0 => bytes,
            _ => return false,
        }
    };
    count > 0
        && first
            .checked_add(u64::from(count))
            .and_then(|end| end.checked_mul(element))
            .is_some_and(|end| end <= width)
        && (raw || stride > 0 || {
            // VKD3D-Proton derives the typed UAV bit from storage images.
            // Buffer UAVs use storage texel buffers, e.g. R32G32B32_FLOAT on RADV.
            let required = if uav && !crate::host::on_wine() {
                D3D12_FORMAT_SUPPORT1_BUFFER | D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW
            } else {
                D3D12_FORMAT_SUPPORT1_BUFFER
            };
            buffer_format_support(format).0 & required.0 == required.0
        })
}

pub(super) fn buffer_srv_view_ok(
    format: DXGI_FORMAT,
    buffer: &D3D12_BUFFER_SRV,
    width: u64,
) -> bool {
    buffer_view_ok(
        format,
        buffer.FirstElement,
        buffer.NumElements,
        buffer.StructureByteStride,
        buffer.Flags.0 & D3D12_BUFFER_SRV_FLAG_RAW.0 != 0,
        width,
        false,
    )
}

pub(super) fn buffer_uav_view_ok(
    format: DXGI_FORMAT,
    buffer: &D3D12_BUFFER_UAV,
    width: u64,
) -> bool {
    buffer_view_ok(
        format,
        buffer.FirstElement,
        buffer.NumElements,
        buffer.StructureByteStride,
        buffer.Flags.0 & D3D12_BUFFER_UAV_FLAG_RAW.0 != 0,
        width,
        true,
    )
}

/// Typed buffer views need the device's format support as well as a legal
/// byte range. An element size alone does not imply buffer support.
fn buffer_format_support(format: DXGI_FORMAT) -> D3D12_FORMAT_SUPPORT1 {
    // All formats whose size `resource::element` knows fit here. Each is
    // queried once for the process's host device, with no lock afterwards.
    static FORMATS: [std::sync::OnceLock<D3D12_FORMAT_SUPPORT1>; 256] =
        [const { std::sync::OnceLock::new() }; 256];
    let Some(slot) = FORMATS.get(format.0 as usize) else {
        return D3D12_FORMAT_SUPPORT1_NONE;
    };
    if let Some(&cached) = slot.get() {
        return cached;
    }
    let Some(host) = host() else {
        return D3D12_FORMAT_SUPPORT1_NONE;
    };
    *slot.get_or_init(|| {
        let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
            Format: format,
            ..Default::default()
        };
        // SAFETY: a plain query into our own structure.
        let asked = unsafe {
            host.device.CheckFeatureSupport(
                D3D12_FEATURE_FORMAT_SUPPORT,
                (&raw mut support).cast(),
                size_of_val(&support) as u32,
            )
        };
        if asked.is_ok() {
            support.Support1
        } else {
            D3D12_FORMAT_SUPPORT1_NONE
        }
    })
}

/// How many of `count` elements of `element` bytes from `first` on lie in
/// `width` bytes: the console lets a view reach past its buffer's end, the
/// host refuses one (and the slot was left null: every read of it zero). A
/// view with no element inside keeps its count (and is refused).
pub(super) fn elements_inside(first: u64, count: u32, element: u64, width: u64) -> u32 {
    let room = (width / element.max(1)).saturating_sub(first);
    match u32::try_from(room) {
        Ok(0) | Err(_) => count,
        Ok(room) => count.min(room),
    }
}

/// Diagnostics: a buffer view left null, and why (one of [`buffer_null`],
/// named as `crate::nullviews` names it). Told at each doubling of the
/// distinct views of a kind.
pub(super) fn left_null(
    _why: u8,
    _unordered: bool,
    _address: u64,
    _len: u64,
    _element: u64,
    _first: u64,
) {
    #[cfg(feature = "diagnostics")]
    {
        type Seen =
            std::collections::BTreeMap<(u8, bool, u64), std::collections::HashSet<(u64, u64)>>;
        static SEEN: Mutex<Seen> = Mutex::new(Seen::new());
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let views = seen.entry((_why, _unordered, _element)).or_default();
        if views.insert((_address, _len)) && views.len().is_power_of_two() {
            tracing::warn!(
                views = views.len(),
                unordered = _unordered,
                element = _element,
                first = _first,
                len = _len,
                address = format_args!("{_address:#x}"),
                "buffer views left null: {}",
                crate::nullviews::name(_why)
            );
        }
    }
}

/// Why a buffer view's host slot reads nothing, as `crate::nullviews`
/// counts it (its names there): no host copy of its memory; a typed view
/// not on an element of its copy, the copy a buffer of its own; the same
/// in the fed heap, with no buffer of those bytes on the
/// element's grid (`crate::shadow::Shadow::on_element`); a typeless typed view of channels under
/// 32 bits; no element; no element inside the copy; a raw view the host
/// refuses; another view the host refuses (format, stride); unordered
/// access to a copy shaders cannot write. Then two that are not made by
/// [`make`]: a structured view made structured as its bytes do not start
/// on 16 of its copy, which is not null but read through raw handles
/// (`crate::nullviews::MISMATCH`); a root view not on 16 bytes whose
/// program adds no bias to its offsets (`crate::draw`, root SRVs).
pub(crate) mod buffer_null {
    pub(crate) const NO_COPY: u8 = 10;
    pub(crate) const OFF_ELEMENT: u8 = 11;
    pub(crate) const OFF_ELEMENT_NO_ALIAS: u8 = 12;
    pub(crate) const TYPELESS: u8 = 13;
    pub(crate) const NO_ELEMENTS: u8 = 14;
    pub(crate) const PAST_END: u8 = 15;
    pub(crate) const RAW_REFUSED: u8 = 16;
    pub(crate) const REFUSED: u8 = 17;
    pub(crate) const NOT_WRITABLE: u8 = 18;
    #[cfg(feature = "diagnostics")]
    pub(crate) const STRUCTURED_OFF_16: u8 = 19;
    #[cfg(feature = "diagnostics")]
    pub(crate) const ROOT_OFF_16: u8 = 20;
}

/// Diagnostics: why the buffer view being made reads nothing
/// (`crate::nullviews`, one of [`buffer_null`]), counted for the path
/// making it.
pub(super) fn null_buffer(_why: u8) {
    #[cfg(feature = "diagnostics")]
    crate::nullviews::made_null(_why);
}

/// Whether a structured view (`first`, `count` elements of `stride` bytes,
/// `offset` bytes into its host copy) is left structured by
/// [`raw_window`] for its start alone: whole dwords, but not starting on
/// 16 bytes.
#[cfg(feature = "diagnostics")]
fn structured_off_16(offset: u64, first: u64, count: u32, stride: u32) -> bool {
    let bytes = u64::from(count) * u64::from(stride);
    stride != 0
        && bytes.is_multiple_of(4)
        && u32::try_from(bytes / 4).is_ok()
        && first
            .checked_mul(u64::from(stride))
            .and_then(|b| b.checked_add(offset))
            .is_some_and(|start| !start.is_multiple_of(16))
}

/// Diagnostics: a buffer view made (`crate::nullviews::BUFFER_HOW`), from
/// the title's description `title` with `format`: as a raw view from the
/// 16 bytes at or below an untyped view's bytes, by the bytes it begins
/// early (`shift`, see `raw_window`), a structured view's and the title's
/// raw view's apart; else by the description. A structured view left
/// structured for its start alone (none is: `raw_window` takes any start on
/// 4) is noted as read through raw handles (`crate::nullviews::MISMATCH`)
/// for the stage that reads it.
#[cfg(feature = "diagnostics")]
pub(super) fn made_how(
    unordered: bool,
    format: DXGI_FORMAT,
    title: (u64, u32, u32, bool),
    shift: Option<u32>,
    offset: u64,
) {
    use crate::nullviews as n;
    let (first, count, stride, title_raw) = title;
    let how = if let Some(shift) = shift {
        let by = (shift / 4) as usize;
        if title_raw {
            n::HOW_RAW + by
        } else {
            n::HOW_STRUCTURED_RAW + by
        }
    } else if format == DXGI_FORMAT_UNKNOWN && stride > 0 {
        if structured_off_16(offset, first, count, stride) {
            n::made(n::MISMATCH);
            n::HOW_STRUCTURED_OFF_16
        } else {
            n::HOW_STRUCTURED_OTHER
        }
    } else {
        n::HOW_TYPED
    };
    n::BUFFER_HOW[usize::from(unordered)][how].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Diagnostics: which refusal of [`buffer_view_ok`] a view met.
pub(super) fn refusal(
    format: DXGI_FORMAT,
    first: u64,
    count: u32,
    raw: bool,
    unit: u64,
    width: u64,
) -> u8 {
    use buffer_null as w;
    let f = format.0 as u32;
    if count == 0 {
        w::NO_ELEMENTS
    } else if first.saturating_mul(unit.max(1)) >= width {
        w::PAST_END
    } else if raw {
        w::RAW_REFUSED
    } else if f != 0 && crate::resource::family(f) == f && crate::resource::family(f + 1) == f {
        w::TYPELESS
    } else {
        w::REFUSED
    }
}

/// The typed format a typed shader view of a typeless format is made in,
/// for the typeless formats of 32-bit channels (R32G32B32A32, R32G32B32,
/// R32G32, R32): its float one. The host takes no typeless typed view;
/// translated shaders declare every typed buffer they read with float
/// channels (`vectraseco-shader` `emit/lower.rs`, `buffer_load_format_*`),
/// and a load of 32-bit channels converts nothing whatever the number
/// format, so the float format gives the shader the title's bits as any
/// of the family would. Narrower typeless formats (whose number format
/// changes the values) are left refused.
pub(super) fn typeless_as_float(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R32G32B32A32_TYPELESS => DXGI_FORMAT_R32G32B32A32_FLOAT,
        DXGI_FORMAT_R32G32B32_TYPELESS => DXGI_FORMAT_R32G32B32_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R32_TYPELESS => DXGI_FORMAT_R32_FLOAT,
        _ => return None,
    })
}
