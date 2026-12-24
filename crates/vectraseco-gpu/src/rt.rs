//! Host ray-tracing structures, the only ones the title's structures are made as.
//!
//! The title builds its structures through `XboxBvhBuilder.dll` ([`crate::bvh`] hooks the
//! calls). The DLL's prebuild, build, rehydrate and copy are not called: the prebuild is
//! answered with the host device's, and each other call is recorded on the host list of the
//! title's list as host D3D12 work in its place:
//!
//! - **prebuild** ([`prebuild`]): the host's sizes of the same inputs, translated as the build
//!   translates them ([`header`], [`describe`]: levels, counts, formats, flags, which buffers
//!   are present; no buffer is read, as D3D12's prebuild reads none). Every size the title has
//!   for a structure and its scratch comes from this call, so its arena, budget and caps count
//!   the host's bytes. Inputs the layer does not build by their description (procedural, a
//!   format or layout it does not take) are answered 0, the title's own word for no
//!   structure: it allocates and builds nothing for them;
//! - **build**: a bottom level from the call's geometry descriptions (vertex and index
//!   buffers from their host copies, each geometry's 3x4 transform as the title's bytes at the
//!   call ([`Job::transforms`]); the console's packed index format 53, as 16-bit indices, and
//!   its quantised vertex format 16 decoded by passes of ours first), a top level from its
//!   instance descriptions with every prebuilt bottom level's title address replaced by its
//!   host structure's (a pass of ours; an instance naming no host structure gets mask 0 and no
//!   structure, and is counted). An update needs the structure it updates; without one it is
//!   a full build, counted. Its scratch is the range of the title's scratch buffer the call
//!   names ([`title_scratch`]);
//! - **rehydrate**: a full build from the call's geometry descriptions (the build does not
//!   read the dehydrated bytes; diagnostics builds count their leaves' opaque bits), with
//!   scratch of the layer's own (the title gives a rehydrate none);
//! - **copy**: a clone of the source's host structure, or a compaction of it (below).
//!
//! **The title's structure memory is the layer's buffers.** Every block of it the title asks
//! for (`xmem_alloc_wc_256_or_break`: its arena's block, each top level's, the cube's and the
//! quad's) is a host buffer in the structures' state (reserved, below), and the title is
//! given its card address ([`block`]); the title's own allocator hands out ranges of the
//! arena's block as offsets from that address. So a structure the title allocates is named
//! by its card address: a build's or a copy's destination is used as it is, inside the block
//! it lies in, and an update is in place. A build or copy is refused, and counted, when the host's size is
//! larger than the range the title gave it (the arena's size entry for a range it handed out,
//! the block's size for a block) or when the address is in no such range ([`range_at`]). The
//! title's free (`xmem_free_bvh`, [`freed`]) of an arena range ends the layer's record of the
//! structure there and lets the arena have it back; of a block, releases the buffer once the
//! submissions in flight have run, and every record in it ends. The title's order (the fills
//! it waits before a free, its barriers) keeps a range from being written while a list that
//! reads what was there may run, as on the console.
//!
//! **Prebuilt structures** (a rehydrate's: the console builder's output inside a drawable's
//! streamed resource) are the one kind named by a title address, an address of streamed
//! memory. Each lies in a range on 256 bytes of a buffer of the layer's that several share
//! ([`Slab`], [`Lease`]); a rehydrate at a mapped address builds into the same range when it
//! is large enough, else into a new one. One ends when the streamed memory its address lies
//! in is taken back ([`released`]), as on the console, where it is bytes of that memory; its
//! range is free again once no top level built while it was alive can name it ([`Lease`]).
//! No buffer of the layer's that holds structures has a card range that meets streamed
//! memory's address range ([`structure_buffer`]), so a name is one kind or the other.
//!
//! The layer's record of a structure ([`Structure`], [`MAP`], by its name) says what it built
//! there: its level and flags (an update and a compaction need them), where the card writes
//! its compacted size, its copy of positions, and the buffer it lies in (held by the lists that
//! use it). Lifetime: a buffer is released only when the title frees it (a block) or its last
//! range goes (a slab), and no top level built from it and no list that used it (until that
//! list is reset) holds it. A top level holds the buffers its bottom levels lie in ([`Holds`]):
//! the arena's block and the slabs.
//!
//! Translated programs that query a structure view (`vectraseco_shader::emit::sites`) are bound
//! the host top level of the view's address ([`structure`]), or an empty top level of ours
//! when none was built there.
//!
//! The title's compacted-size asks are answered from the host structure's own post-build
//! information (emitted into a layer buffer at the build, copied into the title's destination
//! on the same list, which the layer puts back into title memory after the submission), and a
//! compaction copy compacts the host structure to the size in that layer buffer. Without host
//! ray tracing ([`ready`]: no hooks, or a device below tier 1.1) the calls make nothing, the
//! prebuild is the console library's own and the title's memory functions run as they were
//! ([`crate::bvh`]).
//!
//! Each host bottom level also has a copy of its triangles' positions in one pool buffer
//! ([`Range`]), written by a pass of ours ([`TRIANGLES`]) from the inputs its build reads, and
//! each host top level an array of one dword an instance: the pool offset of the copy of the
//! bottom level the instance names, or [`NONE`]. A replacement shader that declares them
//! (`shader_replace`, `positions` in its `.views`) reads both through root UAVs
//! ([`SLOT_POOL`], [`SLOT_INSTANCES`]).
//!
//! **Memory where it is used.** The blocks of the title's structure memory and the positions'
//! pool are named by addresses that must not change, and are used in a small part of their
//! size: each is a reserved buffer whose memory is mapped chunk by chunk where it is used
//! (`crate::sparse`), made whole where that cannot be. What names bytes of one holds the span
//! of those bytes for as long as it does, so a chunk is not unmapped under it: a structure's
//! record ([`Structure`]), the top levels built over it ([`Holds`]), every list that builds into
//! it, copies from or into it, or binds a top level (the list's holds, until its reset), and a
//! view-heap slot that shows a top level ([`Shown`]); a range of the pool, which its holders
//! hold ([`Range`]). A list recorded before a fill's builds and run behind them traces
//! structures it holds no span of ([`structure`] binds the record of the build before): such a
//! list is of the frame of that fill, and the title gives a structure's memory back two fills
//! after its last request at the earliest,
//! so by then it has been submitted, and an unmapping goes behind everything
//! submitted. A chunk mapped again holds anything: every taker writes its bytes before anything
//! reads them (a build, a structure copy, the passes that write a copy of positions or an
//! instance array).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, PCSTR, s};

use crate::askwhy::{Ask, Who};
use crate::host::{HostList, host, transition};
use crate::sparse::{Class, Span, Sparse};

/// The pool's size, `VSECO_RT_POSITIONS_MB` (MiB, 1 to 4095: a pool offset is a dword),
/// default [`POOL_MB`]. The triangles alive are not known before a run counts them; the report
/// says the pool's most used.
fn pool_bytes() -> u64 {
    let mb = vectraseco_core::env::var("VSECO_RT_POSITIONS_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&mb| (1..4096).contains(&mb))
        .unwrap_or(POOL_MB);
    mb << 20
}

/// [`pool_bytes`] by default. Not measured: the triangles alive (a copy is 36 bytes a
/// triangle). Host structures were 144.1 MB in one run and 229.4 MB in another.
const POOL_MB: u64 = 512;

/// The pool's chunk where it is a reserved buffer ([`Sparse`]): its ranges are taken first fit
/// ([`Runs`]), so what is in use lies low, and a chunk of several tiles is mapped in one go.
const POOL_CHUNK: u64 = 1 << 20;

/// A chunk of a block of the title's structure memory where it is a reserved buffer: one tile
/// (where the title's allocators put a structure in a block was not read).
const BLOCK_CHUNK: u64 = 64 << 10;

/// The root UAV `u<SLOT_POOL> space1` of a replacement that declares positions: the pool
/// ([`Range`]), read only.
pub(crate) const SLOT_POOL: u8 = 254;
/// The root UAV `u<SLOT_INSTANCES + k> space1`: the instance array of the top level bound at
/// `t<SLOT_RTAS + k>` (in the pool, read only), beside the structure view `k`.
pub(crate) const SLOT_INSTANCES: u8 = vectraseco_shader::emit::sites::SLOT_RTAS;

/// The structure view whose instance array root UAV `slot` is.
pub(crate) fn instances_view(slot: u8) -> Option<usize> {
    let k = slot.checked_sub(SLOT_INSTANCES)?;
    (k < vectraseco_shader::emit::sites::RTAS_VIEWS).then_some(usize::from(k))
}

/// Whether root UAV `slot` is one of the positions' ([`SLOT_POOL`], [`SLOT_INSTANCES`]).
pub(crate) fn is_positions_slot(slot: u8) -> bool {
    slot == SLOT_POOL || instances_view(slot).is_some()
}

/// An instance array's dword for an instance whose bottom level has no copy.
const NONE: u32 = u32::MAX;

// ---- the map ----

/// The layer's record of a host structure, by its name in [`MAP`].
struct Structure {
    /// The buffer it lies in: the [`Block`] of the title's structure memory its name lies in, or
    /// its [`Slab`]'s ([`lease`](Structure::lease)).
    resource: ID3D12Resource,
    /// Its card address: its name for one the title allocates, its range's for a prebuilt one.
    gpu: u64,
    /// The host's size of it.
    size: u64,
    /// Its range of a [`Slab`]: a prebuilt structure's (made by a rehydrate). `None`: one the
    /// title allocates.
    lease: Option<Arc<Lease>>,
    /// One the title allocates in a reserved [`Block`]: the span of its bytes ([`placed`]), held
    /// by the record, the top levels built over it ([`Holds`]) and every list and heap slot that
    /// names it. `None` in a slab or a block made whole.
    span: Option<Arc<Span>>,
    top: bool,
    /// Built with `ALLOW_UPDATE`.
    updatable: bool,
    /// Host build flags (without `PERFORM_UPDATE`) used when this structure was built,
    /// checked before permitting an in-place `PERFORM_UPDATE`.
    build_flags: u32,
    /// Stable signature of the geometry/instance layout used when this structure was built,
    /// checked before permitting an in-place `PERFORM_UPDATE`.
    geom_sig: u64,
    /// A top level: the bottom levels alive when it was built (what its instances may name).
    holds: Option<Arc<Holds>>,
    /// Previous top-level `holds` kept alive while an in-place rebuild is recorded
    /// but has not finished on the GPU yet, cleared by [`SwapShown::drop`].
    prev_holds: Option<Arc<Holds>>,
    /// Previous top-level `span` kept alive while an in-place rebuild is pending.
    prev_span: Option<Arc<Span>>,
    /// Monotonic generation of the build that last updated this record, matched
    /// by [`SwapShown::drop`] before clearing `prev_holds`/`prev_span`.
    build_gen: u64,
    /// A bottom level's copy of its positions, a top level's instance
    /// array (none for a bottom level whose copy was refused, or with no triangles).
    range: Option<Arc<Range>>,
    /// A top level: the copies of the bottom levels alive when it was built.
    ranges: Option<Arc<Copied>>,
    /// Built with `ALLOW_COMPACTION` (a clone keeps the flag; a compacted structure is not
    /// compacted again).
    compactable: bool,
    /// Where the card writes the compacted size of the full build it stands on (a [`PostBuild`]
    /// and its qword), kept through its updates: the size the title is given (only a full build
    /// asks) and sizes a compaction copy's destination from.
    compacted: Option<(Arc<PostBuild>, u32)>,
    /// An updated structure: where the card writes its newest update's compacted size.
    updated: Option<(Arc<PostBuild>, u32)>,
    /// A bottom level built with `ALLOW_UPDATE`: its packed index buffers as its full build
    /// decoded them, which its updates take ([`Kept`]). A copy keeps its source's.
    indices: Option<Arc<Kept>>,
}

/// A bottom level's packed index buffers decoded at its full build, kept for its updates: an
/// update's indices are its build's (D3D12 lets an update change positions, transforms and
/// instances only; Vulkan, which vkd3d builds through, requires the same index values), so an
/// update reads these instead of decoding the same indices again every time.
struct Kept {
    resource: ID3D12Resource,
    /// Each decoded geometry: (geometry, card address of its indices, triangles, corner swap).
    at: Vec<(usize, u64, u32, bool)>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Kept {}
// SAFETY: as above.
unsafe impl Sync for Kept {}

impl Kept {
    /// Whether these are the indices `decodes` would make: the same geometries, triangle
    /// counts and corner swaps (the indices themselves are the title's promise for an update).
    fn takes(&self, decodes: &[(usize, (u64, u64), u32, bool)]) -> bool {
        same_decodes(&self.at, decodes)
    }
}

/// [`Kept::takes`] of kept indices `at`.
fn same_decodes(
    at: &[(usize, u64, u32, bool)],
    decodes: &[(usize, (u64, u64), u32, bool)],
) -> bool {
    at.len() == decodes.len()
        && at
            .iter()
            .zip(decodes)
            .all(|(k, d)| k.0 == d.0 && k.2 == d.2 && k.3 == d.3)
}

impl Structure {
    /// The qword of `slot` as the card wrote it; 0 until then (volatile: written behind the
    /// CPU's back).
    fn qword(slot: &(Arc<PostBuild>, u32)) -> u64 {
        // SAFETY: the mapping of a buffer of at least `slot + 1` qwords, alive while `post` is;
        // the card writes it whole.
        unsafe { std::ptr::read_volatile(slot.0.data.cast::<u64>().add(slot.1 as usize)) }
    }

    /// The size a compaction copy recorded now compacts it to, if the card has written it: not
    /// 0 and no more than the structure. The copy reads the structure as its newest update left
    /// it: that update's compacted size once the card has run the update, else its full
    /// build's. The title compacts two fills after the build and updates the structure every
    /// fill in between, so the copy is recorded before the card has run the last update; the
    /// build's size is written whenever the title has read it (its readback is that qword, put
    /// into title memory after the list that wrote it has run, [`size_copied`]). D3D12 keeps an
    /// update's bytes ("the memory requirement for the output acceleration structure is the
    /// same as in the input") and does not say an update keeps the compacted size; the title
    /// takes it to, sizing the copy's destination from the build's. An update's size, written,
    /// that is larger than that range refuses the copy, counted ([`placed`]); one the card
    /// writes after the copy's recording is not seen here, and the card's copy takes that size:
    /// whether updates change it at all is counted ([`Structure::resized`]).
    fn compacted_size(&self) -> Option<u64> {
        let n = [&self.updated, &self.compacted]
            .into_iter()
            .flatten()
            .map(Self::qword)
            .find(|&n| n != 0)?;
        (n <= self.size).then_some(n)
    }

    /// Its newest update's compacted size, written, is not its full build's.
    fn resized(&self) -> bool {
        let written = |slot: &Option<(Arc<PostBuild>, u32)>| {
            slot.as_ref().map(Self::qword).filter(|&n| n != 0)
        };
        matches!((written(&self.updated), written(&self.compacted)), (Some(update), Some(build)) if update != build)
    }
}

/// A layer buffer the host builds of one call write their compacted sizes into
/// (D3D12 post-build information), a qword a structure built with `ALLOW_COMPACTION`: mapped,
/// zero until the card has written it. Held by the structures whose sizes it has (read at a
/// compaction copy) and by the list that writes it.
struct PostBuild {
    resource: ID3D12Resource,
    data: *mut u8,
}

// SAFETY: D3D12 objects are free-threaded; `data` is a persistent mapping only read.
unsafe impl Send for PostBuild {}
// SAFETY: as above.
unsafe impl Sync for PostBuild {}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Structure {}

/// The host structures by name, in address order: a card address in a [`Block`] for one the
/// title allocates, a title address of streamed memory for a prebuilt one (the two never meet:
/// [`structure_buffer`]). A range of streamed memory taken back finds the prebuilt structures
/// named in it ([`released`]); a block released, the structures in it ([`freed`]).
static MAP: std::sync::RwLock<Option<BTreeMap<u64, Structure>>> = std::sync::RwLock::new(None);

/// The last answer of each post-build slot of the title's staging buffer (its
/// address): the layer buffer holding the compacted size and where in its mapping. The title
/// numbers the slots from 0 in every build call, so at most its per-call limit of them exist.
static SLOTS: Mutex<BTreeMap<u64, (Arc<PostBuild>, usize)>> = Mutex::new(BTreeMap::new());

/// The title copies `len` bytes from `from` to `to` on `l` (its `CopyBufferRegion`). True if
/// `from` is a post-build slot the host answered ([`give_sizes`]): the title's copy of a
/// compacted size into the entry's readback buffer, which its CPU reads through `Map`
/// (`tex_readback_first_qword_q`). The host's size is stored at `to` when this list has run, in
/// place of the copy (the slot's bytes in title memory are not the answer when the copy is
/// recorded).
pub(crate) fn size_copied(l: &HostList, to: usize, from: usize, len: u64) -> bool {
    if len != 8 {
        return false;
    }
    let Some((post, at)) = SLOTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(from as u64))
        .cloned()
    else {
        return false;
    };
    l.defer_write(to as *mut u8, crate::queue::Written::Mapped(at), 8);
    l.hold(Box::new(post));
    C[C_POST_GIVEN].fetch_add(1, Ordering::Relaxed);
    true
}

fn map() -> std::sync::RwLockWriteGuard<'static, Option<BTreeMap<u64, Structure>>> {
    MAP.write().unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn map_read() -> std::sync::RwLockReadGuard<'static, Option<BTreeMap<u64, Structure>>> {
    MAP.read().unwrap_or_else(|e| e.into_inner())
}

/// The names of [`MAP`] whose bottom level changed in what a top level's instance pass reads of
/// it ([`bottom`]) since [`live`] last looked, noted under the map's lock: the parts of the
/// table they lie in are made again. `None`: too many to note, every part is.
static CHANGED: Mutex<Option<Vec<u64>>> = Mutex::new(Some(Vec::new()));

/// The names [`CHANGED`] notes at most (no top level may be built for long).
const MOST_CHANGED: usize = 1 << 14;

fn changed() -> std::sync::MutexGuard<'static, Option<Vec<u64>>> {
    CHANGED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Notes the bottom level at `at` as changed.
fn note_changed(at: u64) {
    let mut changed = changed();
    if changed.as_ref().is_some_and(|c| c.len() >= MOST_CHANGED) {
        *changed = None;
    }
    if let Some(names) = changed.as_mut() {
        names.push(at);
    }
}

/// What the instance pass reads of a bottom level, with the chunks of its span (what a top
/// level built over it holds of its memory); `None` for a top level.
#[allow(clippy::type_complexity)]
fn bottom(s: &Structure) -> Option<(u64, usize, usize, Option<(u64, u32, u32)>)> {
    use windows::core::Interface;
    (!s.top).then(|| {
        (
            s.gpu,
            s.resource.as_raw() as usize,
            s.range.as_ref().map_or(0, |r| Arc::as_ptr(r) as usize),
            s.span.as_ref().map(|p| p.chunks()),
        )
    })
}

/// Monotonic counter for [`Structure::build_gen`].
static BUILD_GEN: AtomicU64 = AtomicU64::new(1);

/// Releases `prev_holds`/`prev_span` on `MAP[dest]` only when `build_gen` still owns that entry.
fn take_prev_if_gen(dest: u64, build_gen: u64) -> Option<(Option<Arc<Holds>>, Option<Arc<Span>>)> {
    map().as_mut().and_then(|m| {
        let entry = m.get_mut(&dest)?;
        (entry.build_gen == build_gen).then(|| (entry.prev_holds.take(), entry.prev_span.take()))
    })
}

/// Maps `s` at `at`, returning any previous structure replaced so the caller
/// can keep it alive until its command list finishes on the GPU.
fn put(m: &mut BTreeMap<u64, Structure>, at: u64, s: Structure) -> Option<Structure> {
    let new = bottom(&s);
    #[cfg(feature = "diagnostics")]
    with(&ENDED, |e| e.remove(&at));
    let old = m.insert(at, s);
    if new != old.as_ref().and_then(bottom) {
        note_changed(at);
    }
    old
}

/// Takes the structure mapped at `at` out.
fn gone(m: &mut BTreeMap<u64, Structure>, at: u64) -> Option<Structure> {
    let old = m.remove(&at);
    if old.as_ref().is_some_and(|s| !s.top) {
        note_changed(at);
    }
    old
}

/// Appends bottom-level entries and their optional holds. The table and offsets have one
/// item per bottom level; the hold lists and ranges contain only present values.
fn live_parts<'a, I, B, L, S, R>(
    items: I,
    count: usize,
    buffer_key: impl Fn(&B) -> usize,
) -> (Vec<u64>, Vec<u32>, Vec<B>, Vec<L>, Vec<S>, Vec<R>)
where
    I: IntoIterator<
        Item = (
            bool,
            u64,
            u64,
            u32,
            &'a B,
            Option<&'a L>,
            Option<&'a S>,
            Option<&'a R>,
        ),
    >,
    B: Clone + 'a,
    L: Clone + 'a,
    S: Clone + 'a,
    R: Clone + 'a,
{
    let mut table = Vec::with_capacity(count * 2);
    let mut offsets = Vec::with_capacity(count);
    let mut buffers = Vec::new();
    let mut held_buffers: Vec<usize> = Vec::new();
    let mut leases = Vec::with_capacity(count);
    let mut spans = Vec::with_capacity(count);
    let mut ranges = Vec::with_capacity(count);
    for (top, address, gpu, offset, buffer, lease, span, range) in items {
        if top {
            continue;
        }
        table.extend_from_slice(&[address, gpu]);
        offsets.push(offset);
        // Hold a shared slab once, without AddRef/Release for each BLAS in it.
        let key = buffer_key(buffer);
        if !held_buffers.contains(&key) {
            held_buffers.push(key);
            buffers.push(buffer.clone());
        }
        if let Some(lease) = lease {
            leases.push(lease.clone());
        }
        if let Some(span) = span {
            spans.push(span.clone());
        }
        if let Some(range) = range {
            ranges.push(range.clone());
        }
    }
    (table, offsets, buffers, leases, spans, ranges)
}

/// The bottom levels alive, as a top level's instance pass reads them: the table of (name,
/// card address) in the order of the names (the two equal for a structure the title
/// allocates; the pass puts a prebuilt one's card address in place of its title address),
/// beside each entry the pool offset of its copy, what a top level built from the table holds
/// ([`Holds`]), and the copies' ranges.
struct Live {
    table: Vec<u64>,
    offsets: Vec<u32>,
    holds: Arc<Holds>,
    ranges: Arc<Copied>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Live {}
// SAFETY: as above.
unsafe impl Sync for Live {}

/// [`Live`]s made, for the report.
static TABLES: AtomicU64 = AtomicU64::new(0);

/// A part of a [`Live`]: neighbouring bottom levels, up to [`parts::PART`] of them. The parts no
/// change fell in are the same ones in the next [`Live`], so that making one costs no count of
/// every structure alive.
struct Part {
    table: Vec<u64>,
    offsets: Vec<u32>,
    held: Arc<HeldPart>,
    ranges: Arc<Vec<Arc<Range>>>,
}

/// The parts of the table as they were when [`live`] last looked, and the [`Live`] made of them.
struct KeptLive {
    parts: Parts<Part>,
    live: Arc<Live>,
}

static LIVE: Mutex<Option<KeptLive>> = Mutex::new(None);

/// The parts of the bottom levels in `m` named from `from` up to `to` (`None`: to the end).
fn live_part(m: &BTreeMap<u64, Structure>, from: u64, to: Option<u64>) -> Vec<(u64, Part)> {
    let bottoms: Vec<(u64, &Structure)> = m
        .range(from..)
        .take_while(|(name, _)| to.is_none_or(|to| **name < to))
        .filter(|(_, s)| !s.top)
        .map(|(&name, s)| (name, s))
        .collect();
    parts::cut(&bottoms)
        .map(|part| {
            let items = part.iter().map(|&(address, s)| {
                (
                    s.top,
                    address,
                    s.gpu,
                    s.range.as_ref().map_or(NONE, |r| r.at as u32),
                    &s.resource,
                    s.lease.as_ref(),
                    s.span.as_ref(),
                    s.range.as_ref(),
                )
            });
            let (table, offsets, buffers, leases, spans, ranges) =
                live_parts(items, part.len(), |r| r.as_raw() as usize);
            let made = Part {
                table,
                offsets,
                held: Arc::new(HeldPart {
                    buffers,
                    leases,
                    spans,
                }),
                ranges: Arc::new(ranges),
            };
            (part[0].0, made)
        })
        .collect()
}

/// The bottom levels alive now ([`Live`]): the one made last while no bottom level changed
/// since, else made here of the last one's parts, those with a changed name read from the map
/// again (it is locked for that only).
fn live() -> Arc<Live> {
    // (dropped after the lock below is let go: what no top level holds any more ends here)
    let mut ended: Vec<Part> = Vec::new();
    let _last: Option<Arc<Live>>;
    let mut kept = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let mut parts;
    {
        let m = map_read();
        // `None`: every part is made again.
        let mut names = changed().replace(Vec::new());
        if let Some(kept) = kept.as_ref()
            && names.as_ref().is_some_and(Vec::is_empty)
        {
            return kept.live.clone();
        }
        (parts, _last) = kept
            .take()
            .map_or((Parts::new(), None), |k| (k.parts, Some(k.live)));
        // Parts left with few entries by what ended are put together again.
        let entries: usize = parts.iter().map(|p| p.offsets.len()).sum();
        if names.is_none() || parts.len() > 8 + entries / (parts::PART / 4) {
            ended.extend(std::mem::replace(&mut parts, Parts::new()));
        }
        let none = BTreeMap::new();
        let m = m.as_ref().unwrap_or(&none);
        ended.extend(parts.refresh(names.get_or_insert_default(), |from, to| {
            live_part(m, from, to)
        }));
    }
    let entries: usize = parts.iter().map(|p| p.offsets.len()).sum();
    let mut table = Vec::with_capacity(entries * 2);
    let mut offsets = Vec::with_capacity(entries);
    for part in parts.iter() {
        table.extend_from_slice(&part.table);
        offsets.extend_from_slice(&part.offsets);
    }
    let live = Arc::new(Live {
        table,
        offsets,
        holds: Arc::new(Holds(parts.iter().map(|p| p.held.clone()).collect())),
        ranges: Arc::new(parts.iter().map(|p| p.ranges.clone()).collect()),
    });
    TABLES.fetch_add(1, Ordering::Relaxed);
    *kept = Some(KeptLive {
        parts,
        live: live.clone(),
    });
    live
}

/// What a top level holds of the bottom levels alive when it was built ([`Live`]): the buffers
/// they lie in, each once (the arena's [`Block`], the [`Slab`]s), the prebuilt ones'
/// ranges ([`Lease`]) and the spans of the others' bytes in a reserved block ([`Span`]), so
/// that no buffer a top level's instances may name is released, no slab range is another
/// structure's, and no chunk of a bottom level's memory is unmapped, while the top level stands
/// or a list that built or used it is not reset (a top-level build may read its bottom levels).
/// (A range of the arena is the title's to hand out again, by its own order.)
struct Holds(#[allow(dead_code)] Vec<Arc<HeldPart>>);

/// [`Holds`] of the bottom levels of one [`Part`].
struct HeldPart {
    #[allow(dead_code)]
    buffers: Vec<ID3D12Resource>,
    #[allow(dead_code)]
    leases: Vec<Arc<Lease>>,
    #[allow(dead_code)]
    spans: Vec<Arc<Span>>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for HeldPart {}
// SAFETY: as above.
unsafe impl Sync for HeldPart {}

/// The copies of the bottom levels alive when a top level was built, by [`Part`].
type Copied = Vec<Arc<Vec<Arc<Range>>>>;

/// What a top level holds, held by a list as one thing.
struct Held(#[allow(dead_code)] Arc<Holds>);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Held {}

/// `list` keeps what a top level holds until it is reset: the set once, whatever its
/// length.
fn keep_holds(list: &HostList, holds: &Arc<Holds>) {
    if list.first(Arc::as_ptr(holds) as usize) {
        list.hold(Box::new(Held(holds.clone())));
    }
}

/// `list` keeps the span of a structure's bytes (if it has one) until it is reset: once.
fn keep_span(list: &HostList, span: &Option<Arc<Span>>) {
    if let Some(span) = span
        && list.first(Arc::as_ptr(span) as usize)
    {
        list.hold(Box::new(span.clone()));
    }
}

/// The record at `at` ends, as the title gives the memory there back (counted: a structure
/// was there, or none was).
fn end_at(at: u64) {
    let gone = map().as_mut().and_then(|m| gone(m, at));
    C[if gone.is_some() {
        C_FREED
    } else {
        C_FREED_OTHER
    }]
    .fetch_add(1, Ordering::Relaxed);
    ended(at, gone);
}

/// The structure at `at`, taken out of the map, ends: the heap slots that show it stop, and the
/// diagnostics' records of it. Dropped here, with no lock of this module held: its buffer, and
/// its range of a [`Slab`], live on while a top level or a list holds them.
fn ended(at: u64, gone: Option<Structure>) {
    // The heap slots that show it keep it until the title writes them again.
    if let Some(old) = heap_slots().as_mut().and_then(|s| s.built.remove(&at)) {
        crate::host::retire(old);
    }
    #[cfg(feature = "diagnostics")]
    {
        with(&MADE, |m| m.remove(&at));
        with(&TOPS, |m| m.remove(&at));
    }
    drop(gone);
}

/// The streaming allocator takes back `[at, at + len)` of its arena (`crate::pager`, a block or
/// a small page's slots, beside `crate::pieces::released`): the structures named in it end, as
/// [`freed`] ends one. On the console a prebuilt structure is bytes of its resource's memory
/// and goes with it; the title frees none. A structure the title
/// allocates is named by a card address, which never lies in streamed memory's range
/// ([`structure_buffer`]), so only prebuilt ones are found here (any other is counted).
///
/// Called under the title's pager lock and the allocator's, from a title thread: this module's
/// locks are taken one at a time here ([`MAP`], then [`HEAP_SLOTS`], the diagnostics' maps, and
/// [`SLABS`] and the positions' pool as the structures drop), and no lock of this module is held
/// where the pager's are taken.
pub(crate) fn released(at: usize, len: usize) {
    if made().is_none() || len == 0 {
        return;
    }
    let (from, to) = (at as u64, at as u64 + len as u64);
    let ended_here: Vec<(u64, Structure)> = {
        let mut m = map();
        let Some(m) = m.as_mut() else { return };
        let names: Vec<u64> = m.range(from..to).map(|(&a, _)| a).collect();
        names
            .into_iter()
            .filter_map(|a| gone(m, a).map(|s| (a, s)))
            .collect()
    };
    for (name, s) in ended_here {
        C[C_ENDED_WITH_MEMORY].fetch_add(1, Ordering::Relaxed);
        if s.lease.is_none() {
            C[C_ENDED_UNLEASED].fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(feature = "diagnostics")]
        with(&ENDED, |e| e.insert(name, ()));
        ended(name, Some(s));
    }
}

/// The host GPU address of the top level a structure view names, for a translated query
/// (`draw.rs`): the host structure mapped at `title`, else our empty one; kept alive with
/// what it holds until `list` is reset. `None` before [`Ready`] is made: the dispatch is
/// dropped. Counted for the program `hash` (as logs name it), whose structure view `view`
/// (its slot: `sites::view_slot` for a program of the table, the `k` a replacement's
/// declaration gives otherwise) this is.
///
/// Beside it, from the same look-up, the address of that top level's instance array
/// ([`SLOT_INSTANCES`]): for the empty top level, or one with no instances, the pool's start
/// (a top level with no instances has no hit, so it is not read).
pub(crate) fn structure(
    list: &HostList,
    title: Option<u64>,
    hash: &str,
    view: u32,
) -> Option<(u64, u64)> {
    #[cfg(feature = "diagnostics")]
    if let (Some(t), Some(k)) = (
        title,
        u64::from_str_radix(hash, 16)
            .ok()
            .and_then(vectraseco_shader::emit::sites::program),
    ) {
        with(&BOUND_TOPS, |m| m.insert((k, view), t));
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = view;
    let ready = made();
    let Some(ready) = ready else {
        count(hash, P_DROPPED);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                "host ray tracing: a program translated with ray queries is dispatched before the host side is ready \
                 (no builder call yet, the builder not hooked, or the tier refused): its dispatches are dropped until it is"
            );
        });
        return None;
    };
    list.note_rt_read();
    let pool = ready.copies.gpu;
    if let Some(title) = title
        && let Some(s) = map_read()
            .as_ref()
            .and_then(|m| m.get(&title))
            .filter(|s| s.top)
    {
        list.keep(&s.resource);
        keep_span(list, &s.span);
        keep_span(list, &s.prev_span);
        if let Some(holds) = &s.holds {
            keep_holds(list, holds);
        }
        if let Some(prev) = &s.prev_holds {
            keep_holds(list, prev);
        }
        if let Some(r) = &s.ranges {
            list.hold(Box::new(r.clone()));
        }
        let array = match &s.range {
            Some(r) => {
                list.hold(Box::new(r.clone()));
                pool + r.at
            }
            None => pool,
        };
        count(hash, P_BOUND_HOST);
        return Some((s.gpu, array));
    }
    if drop_unbuilt()
        && let Some(t) = title.filter(|&t| t != 0 && in_structure_memory(t))
    {
        count(hash, P_DROPPED);
        dropped_unbuilt(
            hash,
            t,
            "a top level in the title's structure memory not built yet",
        );
        return None;
    }
    list.keep(&ready.empty);
    count(hash, P_BOUND_EMPTY);
    Some((ready.empty_gpu, pool))
}

/// Whether `at` lies in a block of the title's structure memory ([`Block`], named by its card
/// address): a top level the title allocated, built or not.
fn in_structure_memory(at: u64) -> bool {
    let b = blocks();
    b.by_gpu
        .range(..=at)
        .next_back()
        .is_some_and(|(&gpu, block)| at - gpu < block.width)
}

/// Radeon can hang while tracing a top level that is still waiting
/// for its first build.
/// Other adapters retain the existing empty-TLAS fallback by default.
fn drop_unbuilt() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        drop_unbuilt_for(
            vectraseco_shader::emit::host_is_amd(),
            vectraseco_core::env::var("VSECO_DROP_UNBUILT_RT")
                .ok()
                .as_deref(),
        )
    })
}

fn drop_unbuilt_for(amd: bool, asked: Option<&str>) -> bool {
    match asked.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("1" | "on" | "true") => true,
        Some("0" | "off" | "false") => false,
        _ => amd,
    }
}

/// A dispatch of the program `hash` dropped by [`drop_unbuilt`]'s rule: said once per program.
fn dropped_unbuilt(hash: &str, title: u64, why: &str) {
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|h| h == hash) {
        said.push(hash.to_owned());
        tracing::warn!(
            hash,
            title = format_args!("{title:#x}"),
            why,
            "host ray tracing: a dispatch over structures nothing has built is dropped (VSECO_DROP_UNBUILT_RT=0 runs it)"
        );
    }
}

mod jobs;
use jobs::{Job, host_inputs, next_indexed, place_transforms};
#[cfg(feature = "diagnostics")]
use jobs::{T_CHANGED, T_SAME, T_UNREADABLE, TRANSFORM_CHECK, component, vertex_bytes};
pub(crate) use jobs::{built, copied, prebuild, rehydrated};
mod build;
#[cfg(test)]
use build::{
    ALLOW_COMPACTION, ALLOW_UPDATE, PREFER_FAST_BUILD, PREFER_FAST_TRACE, batch_needs_barrier,
    geom_signature, takes_size, update_compatible,
};
use build::{
    MOST_GROUPS, PERFORM_UPDATE, arrays_end, effective_build_flags, pre_copy_uav_targets,
    record_jobs, top_asks, uav_barrier_for,
};
mod memory;
use memory::{Lease, blocks, heap_slots, placed, range_at, shown_built};
#[cfg(feature = "diagnostics")]
use memory::{UNBUILT, block_counts, heap_counts, slab_counts};
pub(crate) use memory::{
    block, counters, freed, heap_structures, pool, show, walks_bound, walks_unbuilt, window_opened,
};
mod parts;
use parts::Parts;
mod pool;
#[cfg(any(test, feature = "diagnostics"))]
use pool::COUNTS_DWORDS;
#[cfg(any(test, feature = "diagnostics"))]
pub(crate) use pool::POSITION_COUNTS_AT;
pub(crate) use pool::Range;
use pool::{
    C, C_ASIDE, C_BLOCKS_MADE, C_BLOCKS_RELEASED, C_BLOCKS_TITLE, C_BUILDS, C_CALL_BUILDS,
    C_CALL_COPIES, C_CALL_REHYDRATES, C_COMPACT_UNFLAGGED, C_COMPACT_UNREAD, C_COMPACTED,
    C_COMPACTED_FROM, C_COMPACTED_TO, C_COPIES, C_COPY_OTHER_MODE, C_COPY_WITHOUT, C_DECODED,
    C_DECODES_KEPT, C_ENDED_UNLEASED, C_ENDED_WITH_MEMORY, C_FREED, C_FREED_NEITHER, C_FREED_OTHER,
    C_IN_PLACE, C_LARGER, C_NO_LIST, C_NO_MEMORY, C_POSITION_VERTICES, C_POSITIONS, C_POST_ASKED,
    C_POST_GIVEN, C_POST_NO_BUFFER, C_POST_NO_COPY, C_POST_OTHER_TYPE, C_POST_UNFLAGGED,
    C_PREBUILD_BOTTOM, C_PREBUILD_CONSOLE, C_PREBUILD_STREAM, C_PREBUILD_TOP, C_REHYDRATE_OVER,
    C_REHYDRATES, C_SCRATCH_NONE, C_SCRATCH_NOT_OWNED, C_SCRATCH_SHORT, C_SCRATCH_UNALIGNED,
    C_SLABS_MADE, C_SLABS_RELEASED, C_TOPS, C_TRANSFORMS, C_UNPLACED, C_UPDATE_RESIZED,
    C_UPDATE_UNSIZED, C_UPDATE_WITHOUT, C_UPDATES, Copies, MET_AT_OPEN, P_BOUND_EMPTY,
    P_BOUND_HOST, P_DROPPED, P_WALKS_BOUND, POS, Ready, Refusal, Runs, SCRATCH_MOST, X_ARRAYS,
    X_ARRAYS_MOVED, X_COPIED, X_IN_PLACE, X_TRIANGLES, X_WRITTEN, allocate, buffer, copy_len,
    count, made, ready, triangles_of,
};
#[cfg(feature = "diagnostics")]
use pool::{
    C_NAMED_ENDED, C_PREBUILD_ZERO, C_REFUSED, DECLARED, P, TIER, X_ARRAYS_REFUSED, X_REFUSED,
    X_WITH, X_WITHOUT, ranges,
};
#[cfg(test)]
use pool::{COUNT_DWORDS, COUNTS_BYTES, CountsHeap, POSITION_COUNTS, counts_heap_for};
mod decode;
#[cfg(feature = "diagnostics")]
use decode::{
    BOUND_TOPS, ENDED, Geometry, KEPT_BUILDS, L_GEOMETRY_ONLY, L_LEAF_ONLY, L_LEAVES,
    L_NO_GEOMETRY, L_OPAQUE, L_STRUCTURES, L_TAKEN, L_UNREADABLE, LEAVES, MADE, MISMATCHED,
    MISMATCHED_KEPT, Made, Source, TOPS, leaf_flags, samples, with,
};
use decode::{
    COPY, COPY_ROOT, DECODE, DECODE_ROOT, HEADER, INSTANCES, INSTANCES_ROOT, POSITIONS, Pass,
    TRIANGLES, TRIANGLES_ROOT, decoded_indices, pass,
};

#[cfg(test)]
mod tests;

#[cfg(feature = "diagnostics")]
mod report;
#[cfg(feature = "diagnostics")]
pub(crate) use report::report;
