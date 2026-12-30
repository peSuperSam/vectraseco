//! Host copies of title buffers (decision 0007, step 3 and "Copies of title
//! memory"). Title buffers are title memory, which the host GPU cannot
//! read, so a buffer a draw uses gets a persistent host buffer of its size
//! on first use (system memory shaders may also write), and the ranges each
//! submission reads (vertex, index and constant data, buffer views) are
//! brought up to date from title memory before it runs: the 64 KiB pages
//! the title wrote since they were last copied ([`crate::watch`]: write
//! watching, or read-only guards on physical-page views), all of it where
//! neither works. A title GPU address inside the buffer is the same offset
//! in its copy. Ranges shaders write go back to title memory after the
//! submission ([`Shadow::gpu_writes`]).
//!
//! Root views of the engine's size are taken exactly that far, whole
//! (`crate::rootsize`, `Shadow::take_exact`).
//! The rules about ranges shaders write are the same there.
//!
//! The copy-back of what shaders wrote runs on a thread of its own (the
//! relay), beside the submitting thread and outside the submission lock;
//! `crate::host::late` says what it does (it is off in the timing run;
//! what follows is not). So a copy keeps:
//!
//! - the ranges shaders may be writing are counted per submission
//!   ([`Flights`]): a range two flights declared stays closed to refreshes
//!   until both have been copied back;
//! - the merge of what the card wrote never stores into memory the card
//!   may be writing ([`merge_piece`]): what it learns goes into title
//!   memory and into the copy's reference (the snapshot, or the CPU's side
//!   of a copy in the card's memory), under that reference's lock. Into
//!   title memory it stores only the bytes the card changed: the title's
//!   threads may be writing the bytes between them ([`store_runs`]);
//! - what goes up to a copy in the card's memory is numbered
//!   ([`card_dirty`]), so that a merge can tell the title's bytes the card
//!   had not received from bytes the card wrote.
//!
//! The table of title buffers' lock, and the lock of the uploads waiting
//! ([`first_sends`]), protect what they hold; a host call that makes memory
//! is made with no such lock held, since the frame's threads wait for
//! them, and its result is stored under the lock with the entry looked up
//! again ([`lookup`], [`owned_upload`], `crate::staging`).
//!
//! shortcut: only the ranges draws are known to read are brought up to
//! date (vertex and index buffer views, constant buffers in tables, root
//! descriptors, buffer views in tables); buffers read through directly
//! indexed heaps keep what their first use copied.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON, ID3D12Resource,
};

use crate::host::{HostList, host};
use crate::watch::PAGE;

pub(crate) mod cold_skip;
mod workers;
use workers::*;
pub(crate) use workers::{back_line, find_all, merged_stats, take_snapshots, wide_behind, wide_run};
#[cfg(feature = "diagnostics")]
pub(crate) use workers::{gaps_stats, snap_stats, wide_stats};
mod uploads;
use uploads::*;
pub(crate) use uploads::{
    OwnedSend, Registered, let_go_object, let_go_taken, meets_registered, object_written,
    owned_sends, owned_sends_waiting, readback_written, register, register_object, taken_written,
    trim_uploads,
};
#[cfg(feature = "diagnostics")]
pub(crate) use uploads::OWNED_UPLOADS;
mod card;
use card::*;
pub(crate) use card::{
    CARD_STATS, CardSpan, card_dirty, card_hash_bytes, card_stats, joined, preparing,
    relay_fetched,
};

/// A title buffer's host copy.
pub(crate) struct Shadow {
    pub(crate) buffer: ID3D12Resource,
    /// `buffer`'s bytes and creation flags, asked of the host once
    /// ([`Shadow::host_shape`]).
    host_shape: std::sync::OnceLock<(
        u64,
        windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAGS,
    )>,
    data: *mut u8,
    gpu: u64,
    /// Where the title buffer starts and how long it is.
    start: u64,
    len: u64,
    /// Per page of title memory from `start`'s on: the write-watch asking
    /// after which it was last copied (0: never).
    copied: Mutex<Vec<u64>>,
    /// Per 2 MiB chunk (`cold_skip::CHUNK_PAGES`) from `start`: last journal
    /// chunk mark verified completely fresh (0: unverified).
    verified: Mutex<Vec<u64>>,
    /// Whether the memory is write-watched: unknown, yes, no.
    watched: AtomicU8,
    /// Ranges shaders of a submission not yet copied back may be writing:
    /// title memory there is older than the copy.
    pending: Mutex<Pending>,
    /// How many submissions not yet copied back declared each range of `pending` ([`Flights`]). Locked inside `pending`'s
    /// lock.
    flights: Mutex<Flights>,
    /// The copy's bytes before the submission ran, for the ranges its
    /// shaders write (`pending`), each at its offset in the copy: what the
    /// GPU wrote differs. Room for the whole copy; only those ranges' bytes
    /// are set (and read).
    before: Mutex<Option<Vec<u8>>>,
    /// When the copy was last asked for (`crate::host::moment`): a window
    /// outside buffers nothing asked for in a while, and nothing holds, is
    /// let go ([`let_go_idle`]).
    used: AtomicU64,
    /// The lowest and highest title address asked for in the copy (a
    /// window is 4 MiB whatever was asked: measured for the memory line).
    asked: [AtomicU64; 2],
    /// Asks for the copy that gave no length (root views: they read from
    /// their address to the copy's end, whatever lies there).
    unsized_asks: AtomicU64,
    /// A number no other copy has had. Its address is no name for a copy:
    /// one let go and another made may share it.
    id: u64,
    /// Frame stamp (`frame + 1`) when an unwatched copy was last refreshed
    /// whole by `draw::State::heap_buffers`; `0` means never refreshed
    /// ([`Shadow::whole_due`], [`advance_whole_stamp`]).
    whole_at: AtomicU64,
    /// With [`cards`], for a big title buffer: `buffer` is in the card's
    /// own memory, and this is the rest of the copy.
    card: Option<Card>,
    /// The frame a title buffer's copy was last asked for in (for the
    /// count of small copies asked for per frame, [`SMALL`]).
    seen: AtomicU64,
    /// A window of title memory outside buffers, not a title buffer's copy.
    window: bool,
    /// Whether its bytes may have changed since the last submission that
    /// copied taken buffers over windows ([`taken_overlays`]): of a window,
    /// what refreshes wrote; of a taken buffer, what the card may have.
    changed: AtomicBool,
    /// `buffer` is in the card's memory and `data` maps it there
    /// (write-combined, over the bus): the CPU writes it and must not read
    /// it ([`WINDOW_MAPPED_MOST`]).
    mapped: bool,
    /// The memory is the GPU's
    /// ([`Shadow::owned`]). `buffer` is in the card's memory and the only
    /// holder of the bytes; `data` is null and nothing is copied either way.
    owned: bool,
    /// Of such a copy: a buffer of the write-combined heap the GPU owns from
    /// its creation to its release (`crate::wcheap`), not the alias pool.
    taken: bool,
    /// Of such a copy: a buffer of pieces (`crate::pieces`), over the
    /// pieces' addresses of its slots, not a title buffer's.
    pieces: bool,
    /// Of such a copy: the title's graphics heap fed in the card's memory
    /// (`crate::heapfeed`, [`Shadow::fed_copy`]). Shaped as the copy of
    /// memory the GPU owns, but its truth is title memory, whose bytes go
    /// up to it at its making and at each range the title announces
    /// written; what shaders write stays in it.
    fed: bool,
    /// Of the fed heap: the host heap `buffer` is placed over, for buffers
    /// of the same bytes on another element grid ([`Shadow::on_element`]).
    lines: Option<Lines>,
    /// Of such a copy: a buffer object the CPU writes and the GPU only
    /// reads (`crate::bufobj`). Shaped as the copy of memory the GPU owns,
    /// but its truth is title memory, whose bytes go up to it at its first
    /// use and at each close of a write lock on it.
    uploaded: Option<Arc<crate::bufobj::Object>>,
    /// Of a buffer object's copy: the write-watch asking whose writes, and all
    /// before them, went up to it ([`uploads::part_to_send`]); 0 until an
    /// upload of the whole buffer was asked about. Changed under
    /// `uploads::OWNED_SENDS`.
    went: AtomicU64,
    /// Of a taken buffer's copy: a readback object (`crate::copyback`),
    /// whose ranges the lists declare written are copied back into title
    /// memory behind their submission.
    readback: Option<Arc<crate::copyback::readbacks::Readback>>,
    /// What the copy holds of final ranges (streamed chunks, the
    /// write-combined heap's buffers), and at which generation
    /// (`crate::finals`).
    held: crate::finals::Held,
    /// Its place in a heap shared with other copies (`crate::ownedslab`).
    slab: Option<crate::ownedslab::Placed>,
}

/// The host heap a copy's buffer is placed in, from [`LEAD`] to its end,
/// and the buffers placed in it from another 64 KiB line on
/// ([`Shadow::on_element`]).
struct Lines {
    heap: windows::Win32::Graphics::Direct3D12::ID3D12Heap,
    /// The copy's buffer's bytes; the heap has [`LEAD`] more below them.
    bytes: u64,
    /// Where the CPU writes the copy's buffer, if it maps it.
    mapped: Option<usize>,
    /// By the heap byte it starts at: the buffer from there to the heap's
    /// end. Made at the first view that needs it and kept while the copy
    /// stands.
    made: Mutex<Vec<(u64, ID3D12Resource)>>,
}

/// Bytes of a fed heap's host heap below its copy's buffer: two 64 KiB
/// lines, from which buffers start before the copy, for typed views in
/// its first lines off the copy's element grid (12-byte elements move
/// 4 bytes a line, so two lines below reach every dword) ([`grid_start`]).
const LEAD: u64 = 2 << 16;

/// For a view `offset` bytes into a copy placed `lead` bytes into its host
/// heap, with elements of `element` bytes: the heap byte, on a 64 KiB line
/// and not the copy's own first byte, from which a buffer has the view's
/// first byte a whole number of elements in. Lines above the copy's start
/// are tried before those below it, nearest first. `None` if no line up to
/// the view's byte has it, or `element` is 0.
fn grid_start(offset: u64, element: u64, lead: u64) -> Option<u64> {
    const LINE: u64 = 1 << 16;
    if element == 0 {
        return None;
    }
    let at = lead.checked_add(offset)?;
    // The grid repeats within `element` lines either way.
    let above = (1..element).map(|k| lead + k * LINE);
    let below = (1..element).filter_map(|k| lead.checked_sub(k * LINE));
    above
        .chain(below)
        .find(|&from| from <= at && (at - from).is_multiple_of(element))
}

/// Small title buffers' copies (under [`CARD_LEAST`]), alive
/// (they stay in the PC's memory). Then, since the frame-rate line that
/// last logged them (it takes them): 1/2 copies asked for (bound, or brought
/// up to date) in the card's memory and in the PC's only.
pub(crate) static SMALL: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Since the last frame line, why `Shadow::merge_under_writes` asked for
/// a settle: the copy not write-watched, the journal could not say what
/// the title wrote, no snapshot, more changed runs than a submission
/// takes for copies in the card's memory.
pub(crate) static MERGE_SETTLES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The most bytes of windows outside buffers whose copies are buffers in
/// the card's memory that the CPU maps (a GPU upload heap: write-combined
/// over the large BAR): 4,096 MB.
///
/// Windows hold what draws and dispatches read from the title's own
/// allocator (root views, vertices, indices, views of memory): one run had
/// 1,452 of them alive, 5,976 MB, every one in the PC's memory, so every
/// such read crossed the bus (the walks' page directory, in that memory,
/// cost the walks 71 ms a frame against 12 in the card's). A mapped window
/// is one buffer: the refresh copies title memory into it as before, the
/// stores going over the bus as the card's copies do now ("sent up"), and
/// shaders read it in the card's memory. Nothing is staged, hashed or sent.
///
/// What it needs is that the CPU never reads the copy: the refresh writes
/// it, and the paths that read a copy are those for shader writes (the
/// snapshot before a submission, the compare and copy-back after), which
/// windows do not take (that run: "0.0 MB compared in 0 ranges of windows outside
/// buffers"; counted on the memory line if one does: it works, slowly),
/// and diagnostics.
///
/// A window is mapped while the bytes are under this number and the card
/// has room by the layer's budget, as for title buffers (`card_for`).
const WINDOW_MAPPED_MOST: u64 = 4096 << 20;

/// Mapped windows ([`WINDOW_MAPPED_MOST`]): bytes alive, windows made,
/// windows left in the PC's memory for room, and declarations of shader
/// writes to them (each makes the CPU read the copy over the bus).
pub(crate) static MAPPED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Bytes the CPU read from copies mapped in the card's memory (`data` of a
/// copy with `mapped`, write-combined over the bus) since the last
/// frame-rate line, by caller: a snapshot of a declared range (0), the
/// compare of the relay's landing and of a waited-for submission (1,
/// `find_all`), unused (2), the relay's merge (3), diagnostics (4:
/// `cpu_side`).
pub(crate) static MAPPED_READ: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Counts `bytes` read by the CPU from a mapped copy, for `caller` of
/// [`MAPPED_READ`].
fn mapped_read(caller: usize, bytes: usize) {
    MAPPED_READ[caller].fetch_add(bytes as u64, Ordering::Relaxed);
}

/// What can lose or spoil bytes shaders wrote between their submission
/// and its landing, counted since the last frame-rate line (each also said
/// in a warning, the first few times):
///
/// 0. a declared range released (no longer closed to refreshes, its
///    snapshot free to be given back or taken again) by a landing flight
///    while another flight still in the air declared it too
///    (`crate::host`'s landing);
/// 1. a range a landing flight would have released twice, once as a range
///    its shaders write and once as a range its card copies write (it is
///    released once);
/// 2. a snapshot given back with parts still noted for
///    [`take_snapshots`] (they would be copied into memory handed to
///    another copy, and the range compared with nothing);
/// 3. unused;
/// 4. a landing's compare or merge of a declared range of a copy in the
///    PC's memory that found no snapshot: what shaders wrote there is not
///    put back;
/// 5. pieces a landing's merge left because title memory was not there
///    (for a copy in the card's memory: its CPU side took the card's bytes
///    and title memory did not);
/// 6. snapshot parts taken by [`take_snapshots`] (for scale);
/// 7. 4 KiB pieces of our writes into title memory
///    (`crate::host::write_mapped`) that failed: a page not there, or one
///    guarded again between its opening and the write
///    (`crate::watch::our_write`).
pub(crate) static RACE: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// Counts one of [`RACE`]'s kinds and, the first eight times of each,
/// says it with `what`.
pub(crate) fn race(kind: usize, what: impl FnOnce() -> String) {
    let n = RACE[kind].fetch_add(1, Ordering::Relaxed);
    static SAID: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
    if kind != 6 && SAID[kind].fetch_add(1, Ordering::Relaxed) < 8 {
        tracing::warn!(
            kind,
            count = n + 1,
            "shader-written bytes at risk: {}",
            what()
        );
    }
}

/// A buffer of `size` bytes in the card's memory that the CPU maps, for a
/// window, if it is to be there ([`WINDOW_MAPPED_MOST`]).
fn window_mapped_for(size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    let host = host()?;
    let room = crate::cardmem::may_place(size);
    if !room || MAPPED[0].fetch_add(size, Ordering::Relaxed) + size > WINDOW_MAPPED_MOST {
        if room {
            MAPPED[0].fetch_sub(size, Ordering::Relaxed);
        }
        MAPPED[2].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    let made = host.card_mapped_buffer_as(crate::hostmem::Pool::Copies, size, true);
    if made.is_none() {
        MAPPED[0].fetch_sub(size, Ordering::Relaxed);
    } else {
        MAPPED[1].fetch_add(1, Ordering::Relaxed);
    }
    made
}

/// How many submissions that are not copied back yet declared each range shaders may be writing (range, count, the last
/// submission that declared it).
///
/// Without it a range declared by two flights was one entry, and the end
/// of the first flight's copy-back removed it while the second was still
/// writing: the next refresh would have put title bytes over what the
/// second flight's shaders were writing.
///
/// A map by range (one run: a list searched from the start at each of the
/// 6,900 declarations a frame, with every flight in the air holding its
/// ranges once the settles were gone).
/// A copy's ranges shaders may be writing ([`Shadow::writing`]), in the
/// order declared, with a set of them: whether a range is there already is
/// asked at every declaration (6,900 a frame in that run), and a list of the
/// ranges of every flight in the air was searched from the start each
/// time.
///
/// `closed` holds the ranges declared only by [`Shadow::closing`]: closed
/// to refreshes and with no snapshot (nothing of them is put back).
#[derive(Default)]
struct Pending {
    list: Vec<(usize, usize)>,
    set: crate::host::FastSet<(usize, usize)>,
    closed: crate::host::FastSet<(usize, usize)>,
}

impl Pending {
    fn contains(&self, range: &(usize, usize)) -> bool {
        self.set.contains(range)
    }

    fn push(&mut self, range: (usize, usize)) {
        if self.set.insert(range) {
            self.list.push(range);
        }
    }

    fn retain(&mut self, mut keep: impl FnMut(&(usize, usize)) -> bool) {
        let (set, closed) = (&mut self.set, &mut self.closed);
        self.list.retain(|r| {
            let kept = keep(r);
            if !kept {
                set.remove(r);
                closed.remove(r);
            }
            kept
        });
    }

    /// Whether `range` is declared only as closed ([`Shadow::closing`]).
    fn closed(&self, range: &(usize, usize)) -> bool {
        !self.closed.is_empty() && self.closed.contains(range)
    }
}

impl std::ops::Deref for Pending {
    type Target = [(usize, usize)];
    fn deref(&self) -> &[(usize, usize)] {
        &self.list
    }
}

#[derive(Default)]
struct Flights(crate::host::FastMap<(usize, usize), (u32, u64)>);

impl Flights {
    /// Submission `number` declares `range`: counted once for it, however
    /// often it declares it.
    fn declare(&mut self, range: (usize, usize), number: u64) {
        let f = self.0.entry(range).or_insert((0, 0));
        if f.0 == 0 || f.1 != number {
            f.0 += 1;
            f.1 = number;
        }
    }

    /// One submission that declared `ranges` (each once) is copied back:
    /// the ranges no other submission still holds.
    fn done(&mut self, ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
        let mut free = Vec::new();
        for range in ranges {
            match self.0.get_mut(range) {
                Some(f) => {
                    f.0 = f.0.saturating_sub(1);
                    if f.0 == 0 {
                        self.0.remove(range);
                        free.push(*range);
                    }
                }
                // Not counted (declared before anything counted): free.
                None => free.push(*range),
            }
        }
        free
    }
}

/// The merge of what the card wrote in a stretch of a copy. `now` is what
/// the card's memory holds there, read once; `was` is the copy's reference
/// for the stretch (its snapshot, or the CPU's side of a copy in the card's
/// memory): what the card's memory held when it was last looked at;
/// `title` is title memory as just read. Every byte the card changed
/// (`now` differs from `was`) goes into `title`; every other byte of
/// `title` keeps what was read, so a byte the title wrote and the card did
/// not keeps the title's value. The runs of changed bytes that title memory
/// did not already hold are added to `runs`, as (offset in the stretch plus
/// `at`, bytes): those, and only those, are stored into title memory
/// ([`store_runs`]). A byte between them is not stored, not even with the
/// value just read: a title thread may write it between the read and the
/// store, and nothing excludes it (title writes to write-watched memory
/// fault nowhere), so the store would undo the title's write.
///
/// Nothing is stored into `now`'s source here, and the relay's callers
/// store nothing there: the card may be writing it for a later flight at
/// this moment, and a store there, even of the value just read, could undo
/// that write. Each caller sets the reference itself. (The merge of a
/// waited-for submission stores the merged stretch back into the copy.)
fn merge_piece(
    now: &[u8],
    was: &[u8],
    title: &mut [u8],
    at: usize,
    runs: &mut Vec<(usize, usize)>,
) {
    for (a, n) in changed_runs(now, was) {
        let (card, title) = (&now[a..a + n], &mut title[a..a + n]);
        if title != card {
            title.copy_from_slice(card);
            runs.push((at + a, n));
        }
    }
}

/// Stores the runs of a merge ([`merge_piece`]) into title memory: `runs`
/// are (offset, bytes) in `bytes`, whose offset 0 is title address `start`,
/// in order. One [`crate::watch::our_write`] over the runs' cover, from the
/// first run's first byte to the last run's last: the notices of a layer
/// write (final ranges, buffer objects, the title's textures, the fed heap)
/// and the opening of the guarded blocks are made once for the cover, under
/// one hold of the guards' lock, and the runs are written one by one
/// inside it. The notices over the cover are more than was stored, never
/// less: each only makes its consumer take title memory again. The bytes
/// between runs are not written, so the kernel's write watch marks only
/// the pages of runs; a title write between them marks its own.
///
/// What it costs: one kernel write (`crate::host::write_mapped`) per run,
/// all of them inside the one hold of the guards' lock, which a title
/// write to a guarded block anywhere waits for. A stretch of values the
/// card changed in some bytes and not others (floats whose high byte
/// stays) is a run every few bytes ([`STORED`] counts them). The bytes
/// stored; the runs not wholly stored (title memory not writable there,
/// `crate::host::write_mapped`) are added to `failed`, in order.
fn store_runs(
    start: usize,
    bytes: &[u8],
    runs: &[(usize, usize)],
    failed: &mut Vec<(usize, usize)>,
) -> usize {
    let (Some(&(first, _)), Some(&(last, n))) = (runs.first(), runs.last()) else {
        return 0;
    };
    let mut stored = 0;
    crate::watch::our_write(start + first, last + n - first, || {
        for &(a, n) in runs {
            if crate::host::write_mapped((start + a) as *mut u8, bytes[a..a + n].as_ptr(), n) {
                stored += n;
            } else {
                failed.push((a, n));
            }
        }
    });
    #[cfg(feature = "diagnostics")]
    for (count, v) in STORED.iter().zip([1, runs.len(), last + n - first, stored]) {
        count.fetch_add(v as u64, Ordering::Relaxed);
    }
    stored
}

/// A relay's reference (`held`, the stretch of the copy's reference that
/// starts at offset `from` of the merged stretch) takes what the card wrote
/// (`now`), except where a run of the merge could not be stored (`failed`,
/// offsets in the merged stretch, in order): there it keeps what it held,
/// so the card's bytes still differ from it and the next merge that looks
/// at the piece (a later flight's relay while a flight declares the range,
/// or a card copy's landing) stores them again. Once the range is done
/// with, a PC copy's snapshot goes, and bytes still not stored are lost.
///
/// The cost where title memory stays unwritable (decommitted under us):
/// every later relay of the range stores those runs again, each through
/// the store's 64 KiB and then 4 KiB pieces, for as long as the range is
/// relayed. The refusal is logged for its first few occurrences and
/// counted after (`race`).
fn take_stored(held: &mut [u8], now: &[u8], from: usize, failed: &[(usize, usize)]) {
    let end = from + held.len();
    let mut at = from;
    for &(a, n) in failed {
        let (a, b) = (a.max(from), (a + n).min(end));
        if a >= b {
            continue;
        }
        if at < a {
            held[at - from..a - from].copy_from_slice(&now[at - from..a - from]);
        }
        at = at.max(b);
    }
    if at < end {
        held[at - from..].copy_from_slice(&now[at - from..]);
    }
}

/// Diagnostics, since the last frame-rate line, of [`store_runs`]: stores,
/// their runs, the bytes from each store's first run to its last, and the
/// bytes stored ([`back_line`] says them).
#[cfg(feature = "diagnostics")]
static STORED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// `[from, to)` without the ranges of `skip`, in order.
pub(crate) fn outside(
    from: usize,
    to: usize,
    mut skip: Vec<(usize, usize)>,
) -> Vec<(usize, usize)> {
    skip.sort_unstable();
    let mut out = Vec::new();
    let mut at = from;
    for (a, b) in skip {
        if b <= at {
            continue;
        }
        if a >= to {
            break;
        }
        if a > at {
            out.push((at, a));
        }
        at = at.max(b);
    }
    if at < to {
        out.push((at, to));
    }
    out
}

/// Host copies alive (also those only a list, a descriptor pass or a
/// snapshot still holds) and the bytes of title memory they copy.
pub(crate) static LIVE: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Of them, copies of memory the GPU owns ([`Shadow::owned`]): how many,
/// their buffers' bytes in the card's memory, and how many are windows
/// outside buffers.
static OWNED_LIVE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// For the reservations' lines: [`OWNED_LIVE`].
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn owned_copies() -> [u64; 3] {
    std::array::from_fn(|i| OWNED_LIVE[i].load(Ordering::Relaxed))
}

/// For the alias pool's line (`crate::regions::log_pool`): the copies of
/// memory the GPU owns that start in `[from, to)` and are not taken
/// buffers' ([`Shadow::owned`]), each once: its title memory (start,
/// length) and whether it is a window outside buffers. Read only.
#[cfg(feature = "diagnostics")]
pub(crate) fn owned_in(from: u64, to: u64) -> Vec<(u64, u64, bool)> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut add = |s: &Arc<Shadow>| {
        if s.owned
            && !s.taken
            && !s.fed
            && !s.pieces
            && s.uploaded.is_none()
            && seen.insert(Arc::as_ptr(s) as usize)
        {
            out.push((s.start, s.len, s.window));
        }
    };
    for entry in buffers().range((from, 0)..(to, 0)) {
        if let Some(s) = &entry.1.shadow {
            add(s);
        }
    }
    for s in LOOSE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .range((from, 0)..(to, 0))
    {
        add(s.1);
    }
    out
}

/// Of them, copies of taken buffers of the write-combined heap
/// ([`Shadow::taken`]): how many, and their buffers' bytes in the card's
/// memory.
static TAKEN_LIVE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// For the write-combined heap's lines: [`TAKEN_LIVE`].
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn taken_copies() -> [u64; 2] {
    std::array::from_fn(|i| TAKEN_LIVE[i].load(Ordering::Relaxed))
}

/// Copies of buffer objects of `crate::bufobj` ([`Shadow::uploaded_copy`]): how
/// many, and their buffers' bytes in the card's memory. Not among
/// [`OWNED_LIVE`].
static UPLOADED_LIVE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// For the buffer objects' lines: [`UPLOADED_LIVE`].
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn uploaded_copies() -> [u64; 2] {
    std::array::from_fn(|i| UPLOADED_LIVE[i].load(Ordering::Relaxed))
}

/// The largest buffer object whose copy is a piece of a heap of ours
/// ([`Shadow::uploaded_copy`]); larger ones are few and stay committed.
const UPLOADED_PLACED: u64 = 1 << 20;

/// [`Shadow::first_upload`] of a copy of `len` bytes.
fn first_upload_len(len: u64, object: bool) -> u64 {
    if object {
        len.next_multiple_of(256)
    } else {
        len
    }
}

impl Drop for Shadow {
    fn drop(&mut self) {
        // Never counted (`Shadow::pieces`).
        if self.pieces {
            return;
        }
        LIVE[0].fetch_sub(1, Ordering::Relaxed);
        LIVE[1].fetch_sub(self.len, Ordering::Relaxed);
        let window = self.window;
        if self.mapped {
            MAPPED[0].fetch_sub(self.len, Ordering::Relaxed);
        }
        if self.uploaded.is_some() {
            UPLOADED_LIVE[0].fetch_sub(1, Ordering::Relaxed);
            UPLOADED_LIVE[1].fetch_sub(self.len.next_multiple_of(1 << 16), Ordering::Relaxed);
        } else if self.fed {
            // Not among the copies of memory the GPU owns.
        } else if self.owned {
            OWNED_LIVE[0].fetch_sub(1, Ordering::Relaxed);
            OWNED_LIVE[1].fetch_sub(self.len.next_multiple_of(1 << 16), Ordering::Relaxed);
            if window {
                OWNED_LIVE[2].fetch_sub(1, Ordering::Relaxed);
            }
            if self.taken {
                TAKEN_LIVE[0].fetch_sub(1, Ordering::Relaxed);
                TAKEN_LIVE[1].fetch_sub(self.len.next_multiple_of(1 << 16), Ordering::Relaxed);
            }
        } else if self.card.is_none()
            && !window
            && !self.mapped
            && self.len.next_multiple_of(1 << 16) < CARD_LEAST
        {
            SMALL[0].fetch_sub(1, Ordering::Relaxed);
        }
        if let Some(card) = &mut self.card {
            CARD_BYTES[0].fetch_sub(card.size, Ordering::Relaxed);
            if card
                .before
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
                .is_some()
            {
                CARD_BYTES[1].fetch_sub(card_hash_bytes(card.size), Ordering::Relaxed);
            }
        }
    }
}

/// The 64 KiB pieces, cut at multiples of 64 KiB of title memory, that
/// hold offsets `[from, to)` of a copy of memory from `start` on
/// (`from < to`); piece 0 holds offset 0.
fn pieces_of(start: usize, from: usize, to: usize) -> std::ops::Range<usize> {
    let first = start / PIECE;
    (start + from) / PIECE - first..(start + to - 1) / PIECE - first + 1
}

/// The offsets that piece `piece` holds of a copy of `len` bytes of memory
/// from `start` on.
fn piece_at(start: usize, len: usize, piece: usize) -> (usize, usize) {
    let first = start / PIECE;
    let lo = ((first + piece) * PIECE).saturating_sub(start);
    let hi = ((first + piece + 1) * PIECE - start).min(len);
    (lo, hi)
}

/// Copies of windows outside buffers let go since the start, and their
/// bytes.
static LET_GO: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// For the memory line: the windows let go since the start and their
/// bytes, and of the bytes of the windows alive, how many lie between the
/// lowest and the highest address ever asked for in each.
#[cfg(feature = "diagnostics")]
pub(crate) fn windows() -> [u64; 3] {
    let asked: u64 = {
        let loose = LOOSE.lock().unwrap_or_else(|e| e.into_inner());
        loose
            .values()
            .map(|s| {
                let low = s.asked[0].load(Ordering::Relaxed);
                let high = s.asked[1].load(Ordering::Relaxed);
                high.saturating_sub(low)
            })
            .sum()
    };
    [
        LET_GO[0].load(Ordering::Relaxed),
        LET_GO[1].load(Ordering::Relaxed),
        asked,
    ]
}

/// For the memory line, of the windows alive: the bytes of their pages
/// ever copied from title memory (the rest of each window is memory the
/// host zeroed and nothing read: what a window made no bigger than what is
/// read would not hold); the windows a descriptor slot shows and their
/// bytes (they stay until the title writes the slot again); the windows a
/// list or a pass over the heap holds and their bytes; and the windows
/// asked for without a length (root views) and their bytes.
#[cfg(feature = "diagnostics")]
pub(crate) fn window_use() -> [u64; 7] {
    let mut out = [0u64; 7];
    let loose = LOOSE.lock().unwrap_or_else(|e| e.into_inner());
    for s in loose.values() {
        let copied = s.copied.lock().unwrap_or_else(|e| e.into_inner());
        let pages = copied.iter().filter(|&&at| at != 0).count() as u64;
        out[0] += (pages * PAGE as u64).min(s.len);
        if crate::host::references(&s.buffer) > 1 {
            out[1] += 1;
            out[2] += s.len;
        }
        if Arc::strong_count(s) > 1 {
            out[3] += 1;
            out[4] += s.len;
        }
        if s.unsized_asks.load(Ordering::Relaxed) > 0 {
            out[5] += 1;
            out[6] += s.len;
        }
    }
    out
}

/// Lets go of the copies of windows outside buffers that nothing names any
/// more. They were never freed, and the world's streaming keeps asking for
/// new ones: 648 windows (2.8 GB) when the cutscene began, 974 (4.3 GB)
/// eight minutes later. A window goes when
/// - only the table of windows holds its copy: no list not yet reset reads
///   or writes it, no pass over the heap keeps its range, no submission is
///   comparing it;
/// - only the copy holds its host buffer: no descriptor slot views it (a
///   slot keeps the buffer it views, `HostHeap::kept`), so no draw can read
///   it through a slot made earlier;
/// - nothing asked for it for `IDLE_MS` and `IDLE_FRAMES` frames.
///
/// The next read of that memory makes a new copy and copies the window
/// again. Called before a submission starts, by the thread that submits.
pub(crate) fn let_go_idle() {
    let_go_idle_from(&LOOSE, &CARDED, idle_window_test, retire_idle);
}

fn idle_window_test() -> impl Fn(&Shadow) -> bool {
    const IDLE_FRAMES: u64 = 4;
    let idle_ms = crate::host::ram_idle_ms(crate::host::available_physical_ram());
    // With the card's memory at its target, a window whose copy is in
    // it goes after the shortest wait, whatever the PC's memory says.
    let vram_tight = crate::cardmem::figures().is_some_and(|f| f.used + f.reserve() >= f.target());
    let vram_idle_ms = if vram_tight {
        idle_ms.min(2_000)
    } else {
        idle_ms
    };
    move |s| {
        let limit_ms = if s.mapped || s.card.is_some() {
            vram_idle_ms
        } else {
            idle_ms
        };
        !s.owned
            && crate::host::long_ago(s.used.load(Ordering::Relaxed), limit_ms, IDLE_FRAMES)
            && crate::host::references(&s.buffer) == 1
    }
}

fn let_go_idle_from<T, F: Fn(&T) -> bool>(
    loose: &Mutex<BTreeMap<(u64, u64), Arc<T>>>,
    carded: &Mutex<Vec<std::sync::Weak<T>>>,
    prepare: impl FnOnce() -> F,
    retire: impl FnOnce(Vec<Arc<T>>),
) {
    // Skip memory queries on an empty sweep and keep them outside the map lock.
    let gone: Vec<_> = if loose.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        Vec::new()
    } else {
        let idle = prepare();
        // Held from the look to the removal: `loose` hands a copy out
        // under the same lock, so none is handed out in between.
        let mut map = loose.lock().unwrap_or_else(|e| e.into_inner());
        map.extract_if(.., |_, s| Arc::strong_count(s) == 1 && idle(s))
            .map(|(_, s)| s)
            .collect()
    };
    if !gone.is_empty() {
        retire(gone);
    }
    // Even a sweep with no evictions may find dead entries skipped by card_dirty.
    if let Ok(mut carded) = carded.try_lock() {
        carded.retain(|weak| weak.strong_count() > 0);
    }
}

fn retire_idle(gone: Vec<Arc<Shadow>>) {
    let (went, bytes) = (gone.len(), gone.iter().map(|s| s.len).sum::<u64>());
    crate::host::trail(|| {
        format!(
            "sweep: {went} host copies of windows of title memory let go ({} KiB), held by no list and no slot",
            bytes >> 10
        )
    });
    LET_GO[0].fetch_add(went as u64, Ordering::Relaxed);
    LET_GO[1].fetch_add(bytes, Ordering::Relaxed);
    batch_shadow_chunks(
        gone,
        |s| s.len,
        |bytes, batch| {
            crate::host::retire_release(bytes, batch);
        },
    );
}

const IDLE_SHADOW_BATCH_BYTES: usize = 16 * 1024 * 1024;

/// Keep oversized windows intact in their own batch.
fn batch_shadow_chunks<T>(
    items: Vec<T>,
    len_of: impl Fn(&T) -> u64,
    mut emit: impl FnMut(usize, Vec<T>),
) {
    let mut batch = Vec::new();
    let mut bytes = 0usize;
    for item in items {
        let len = usize::try_from(len_of(&item)).unwrap_or(usize::MAX);
        if !batch.is_empty() && bytes.saturating_add(len) > IDLE_SHADOW_BATCH_BYTES {
            emit(bytes, std::mem::take(&mut batch));
            bytes = 0;
        }
        bytes = bytes.saturating_add(len);
        batch.push(item);
    }
    if !batch.is_empty() {
        emit(bytes, batch);
    }
}

/// Of windows outside buffers, each given as its copy (the `Arc`'s
/// address), its bytes, the holders of the `Arc` and the references on its
/// host buffer, each copy once: how many there are and their bytes; those
/// something holds beside their table (a list not yet reset, a pass over
/// the heap, a numbering of `crate::memory`) and their bytes; those a view
/// slot shows (a slot keeps the buffer it views) and their bytes. The last
/// two are what [`let_go_idle`] leaves however long nothing asked for them.
fn windows_held(windows: impl Iterator<Item = (usize, u64, usize, u32)>) -> [u64; 6] {
    let mut seen = std::collections::HashSet::new();
    let mut out = [0u64; 6];
    for (copy, bytes, holders, references) in windows {
        if !seen.insert(copy) {
            continue;
        }
        out[0] += 1;
        out[1] += bytes;
        if holders > 1 {
            out[2] += 1;
            out[3] += bytes;
        }
        if references > 1 {
            out[4] += 1;
            out[5] += bytes;
        }
    }
    out
}

/// Every build's memory line, once a minute and at the first report: the
/// process's memory beside what of the layer's grows with the time played
/// and what keeps it (a run whose memory grows for hours says here which of
/// these grew with it).
pub(crate) fn memory_line() {
    const EVERY_MS: u64 = 60_000;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let next = NEXT.load(Ordering::Relaxed);
    if now < next
        || NEXT
            .compare_exchange(next, now + EVERY_MS, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let windows = {
        let loose = LOOSE.lock().unwrap_or_else(|e| e.into_inner());
        windows_held(loose.values().map(|s| {
            (
                Arc::as_ptr(s) as usize,
                s.len,
                Arc::strong_count(s),
                crate::host::references(&s.buffer),
            )
        }))
    };
    let kept: u64 = POOL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|v| v.capacity() as u64)
        .sum();
    let numbered = crate::memory::held();
    let (started, finished) = crate::host::submissions();
    let waiting = crate::host::retired_waiting();
    tracing::info!(
        "memory: process {} MB private and resident; host copies of title memory {} alive {} MB; placed textures kept \
         {}; snapshot buffers kept {} MB; submissions started and not finished {}; objects waiting for one to finish {}{}",
        crate::host::private_resident() >> 20,
        LIVE[0].load(Ordering::Relaxed),
        LIVE[1].load(Ordering::Relaxed) >> 20,
        crate::resource::placed_textures(),
        kept >> 20,
        started.saturating_sub(finished),
        waiting,
        crate::host::commit_fields(crate::host::private_bytes(), crate::host::system_commit()),
    );
    tracing::info!(
        "  windows of title memory outside buffers {} alive {} MB ({} MB mapped in the card's memory), {} of them {} MB \
         held beside their table, {} of them {} MB shown by a view slot, {} let go so far {} MB",
        windows[0],
        windows[1] >> 20,
        MAPPED[0].load(Ordering::Relaxed) >> 20,
        windows[2],
        windows[3] >> 20,
        windows[4],
        windows[5] >> 20,
        LET_GO[0].load(Ordering::Relaxed),
        LET_GO[1].load(Ordering::Relaxed) >> 20,
    );
    tracing::info!(
        "  copies numbered for shaders that read title memory by address {} alive {} MB, {} of them {} MB named by \
         none lately, {} held by nothing else let go so far {} MB",
        numbered[0],
        numbered[1] >> 20,
        numbered[2],
        numbered[3] >> 20,
        numbered[4],
        numbered[5] >> 20,
    );
}

/// For the memory line: host copies alive and their bytes, of them the
/// windows of memory outside buffers and their bytes, and the snapshot
/// buffers kept for reuse and the bytes they reserve.
#[cfg(feature = "diagnostics")]
pub(crate) fn memory() -> [u64; 6] {
    let (windows, window_bytes) = {
        let loose = LOOSE.lock().unwrap_or_else(|e| e.into_inner());
        // Each copy once: a window may stand under several keys.
        let mut seen = std::collections::HashSet::new();
        let bytes: u64 = loose
            .values()
            .filter(|s| seen.insert(Arc::as_ptr(s) as usize))
            .map(|s| s.len)
            .sum();
        (seen.len() as u64, bytes)
    };
    let (kept, kept_bytes) = {
        let pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        (
            pool.len() as u64,
            pool.iter().map(|v| v.capacity() as u64).sum::<u64>(),
        )
    };
    [
        LIVE[0].load(Ordering::Relaxed),
        LIVE[1].load(Ordering::Relaxed),
        windows,
        window_bytes,
        kept,
        kept_bytes,
    ]
}

// SAFETY: D3D12 resources are free-threaded; `data` is a persistent mapping
// written only on the submitting thread.
unsafe impl Send for Shadow {}
// SAFETY: as above.
unsafe impl Sync for Shadow {}

/// Advances a monotonic frame gate where `0` means never run and `frame + 1`
/// stamps `frame`, admitting only strictly newer frames even under
/// out-of-order concurrent arrivals (e.g. `11, 10, 11`).
/// `saturating_add(1)` gives both `u64::MAX - 1` and `u64::MAX` the stamp
/// `u64::MAX`, which is admitted once.
fn advance_whole_stamp(whole_at: &AtomicU64, frame: u64) -> bool {
    let stamp = frame.saturating_add(1);
    whole_at.fetch_max(stamp, Ordering::Relaxed) < stamp
}

impl Shadow {
    /// The host GPU address of a title address inside the buffer.
    pub(crate) fn gpu(&self, address: u64) -> u64 {
        self.gpu + (address - self.start)
    }

    /// The title memory the copy is of: its start and length.
    pub(crate) fn span(&self) -> (u64, u64) {
        (self.start, self.len)
    }

    /// The offset of a title address in the copy, if it lies in it.
    pub(crate) fn offset_in(&self, address: u64) -> Option<u64> {
        address.checked_sub(self.start).filter(|&at| at < self.len)
    }

    /// Bytes from a title address to the buffer's end.
    pub(crate) fn left(&self, address: u64) -> u64 {
        (self.start + self.len).saturating_sub(address)
    }

    /// Bytes from a title address to the end of the host buffer: a copy in
    /// the card's memory is made on 64 KiB ([`Shadow::owned_copy`],
    /// [`Shadow::uploaded_copy`]), so a view the host wants on 256 bytes
    /// has room past the title's last byte.
    pub(crate) fn room(&self, address: u64) -> u64 {
        let width = if self.owned {
            self.len.next_multiple_of(1 << 16)
        } else {
            self.len
        };
        (self.start + width).saturating_sub(address)
    }

    /// Whether the memory behind the copy turned out not to be write-watched:
    /// every refresh then copies its whole range.
    pub(crate) fn unwatched(&self) -> bool {
        self.watched.load(Ordering::Relaxed) == NOT_WATCHED
    }

    /// Asks for the lines of memory a refresh ask reads ([`Shadow::refresh`])
    /// ahead of it, the copy's own count among them.
    pub(crate) fn ahead(self: &Arc<Self>) {
        // (The counts lie before the copy.)
        crate::ahead::line(Arc::as_ptr(self).cast::<u64>().wrapping_sub(2));
        crate::ahead::line(&raw const self.start);
        crate::ahead::line(&raw const self.watched);
        crate::ahead::line(&raw const self.owned);
        crate::ahead::line(&raw const self.uploaded);
        // (Written once a frame where the memory is not watched, [`Shadow::whole_due`].)
        crate::ahead::line(&raw const self.whole_at);
    }

    /// Nearer the ask, with those here: the buffer object's that a use of
    /// its copy looks at ([`Shadow::owned_use`]).
    pub(crate) fn ahead_of_use(&self) {
        if let Some(object) = &self.uploaded {
            object.ahead();
        }
    }

    /// Whether this unwatched copy is due for its once-per-frame whole refresh
    /// at `frame`, atomically advancing its monotonic stamp when admitted.
    /// Reserving `0` for "never refreshed" admits frame `0` once while
    /// rejecting stale and duplicate frames.
    pub(crate) fn whole_due(&self, frame: u64) -> bool {
        advance_whole_stamp(&self.whole_at, frame)
    }

    /// The copy's own number (see the field).
    #[allow(dead_code)]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// An answer of [`find`] the bind path kept (`crate::draw`) is used again: a window's use is noted
    /// as [`loose`] notes each ask, so that [`let_go_idle`] lets it go only
    /// after the idle time from its last use.
    pub(crate) fn used_again(&self) {
        if self.window {
            crate::host::note_used(&self.used);
        }
    }

    /// A use by `list` of `len` bytes at `address` of a copy it asked for
    /// already ([`Shadow::refresh`]) with nothing emptied since
    /// (`HostList::refresh_key`): the list holds the copy and brings it up
    /// to date, so what is left of the ask is the window's use noted
    /// ([`Shadow::used_again`]) and, for a buffer object's copy, the list's
    /// use of it while a write lock on it is open (a lock may open between
    /// two uses).
    pub(crate) fn used_by(
        self: &Arc<Self>,
        list: &HostList,
        address: u64,
        len: u64,
        ask: crate::askwhy::Ask,
    ) {
        self.used_again();
        if let Some(object) = &self.uploaded
            && object.lock_open()
            && list.note_open_use(object)
        {
            #[cfg(feature = "diagnostics")]
            crate::bufobj::rings::used(
                object,
                address,
                len,
                len.min(self.start + self.len - address),
                ask.who_words(),
            );
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = (address, len, ask);
    }

    /// Whether the copy is a window of memory in no known buffer.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn window(&self) -> bool {
        self.window
    }

    /// Offset of a title address from the buffer's start.
    pub(crate) fn offset(&self, address: u64) -> u64 {
        address - self.start
    }

    /// Brings `len` bytes at `address` up to date when `list` is submitted,
    /// and keeps the copy alive until the list is reset. `ask`: who asks,
    /// and what the title declared (diagnostics, `crate::askwhy`).
    pub(crate) fn refresh(
        self: &Arc<Self>,
        list: &HostList,
        address: u64,
        len: u64,
        ask: crate::askwhy::Ask,
    ) {
        let _zone = vectraseco_tracy::zone_fine!("mirror: refresh asked");
        // The layer's card buffer: only held.
        if self.owned {
            self.owned_use(list, address, len, ask);
            return;
        }
        let len = len.min(self.start + self.len - address);
        list.defer_refresh(self, address as usize, len as usize, ask);
    }

    /// Diagnostics (the bind path's repeat check, `crate::draw`): whether
    /// [`Shadow::refresh`] of `len` bytes at `address` in `list` would push
    /// nothing now: the list asked it since its refreshes were last emptied,
    /// or holds this copy whose card buffer is the layer's.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn refresh_asked(self: &Arc<Self>, list: &HostList, address: u64, len: u64) -> bool {
        if self.owned {
            return list.holds_copy(self);
        }
        let len = len.min(self.start + self.len - address);
        list.refresh_asked(self, address as usize, len as usize)
    }

    /// Whether the copy's card buffer is the layer's own (memory the GPU
    /// owns, a buffer of pieces, and unlike [`Shadow::owned`] also a buffer
    /// object's copy and the fed heap): what a list needs of it is only
    /// that the list holds it ([`Shadow::owned_use`]).
    pub(crate) fn only_held(&self) -> bool {
        self.owned
    }

    /// An ask of `list` for `asked` bytes at `address` (by `ask`) of a copy
    /// whose card buffer is the layer's ([`Shadow::only_held`]): nothing to
    /// bring up to date; the copy, and with it its buffer, lives until the
    /// list is reset, and the submission's plan counts it as read by the
    /// list (`HostList::hold_copy`, once per list). Whether this was the
    /// list's first hold of it. A buffer object's copy also notes the use
    /// if a write lock on the object is open now: a list's read of it under
    /// an open lock is asked here, or follows an ask in the same list made
    /// while that lock was open (`crate::bufobj::opened`).
    pub(crate) fn owned_use(
        self: &Arc<Self>,
        list: &HostList,
        address: u64,
        asked: u64,
        ask: crate::askwhy::Ask,
    ) -> bool {
        let len = asked.min(self.start + self.len - address);
        let first = list.hold_copy(self);
        // A buffer object's copy: its truth is title memory, which is not
        // the GPU's. A list that uses it while a write lock on it is open is
        // noted (the open-lock count), and the first use of each list said
        // to the open-lock diagnostic of the two watched rings.
        if let Some(object) = &self.uploaded {
            if object.lock_open() && list.note_open_use(object) {
                #[cfg(feature = "diagnostics")]
                crate::bufobj::rings::used(object, address, asked, len, ask.who_words());
            }
            #[cfg(not(feature = "diagnostics"))]
            let _ = (address, len, asked, ask);
            return first;
        }
        // The fed heap: its truth is title memory, not the GPU's. With the
        // feed's check the list notes the read, for its submission.
        if self.fed {
            #[cfg(feature = "diagnostics")]
            if crate::heapfeed::check_on() {
                list.fed_read(address, len, ask);
            }
            return first;
        }
        #[cfg(feature = "diagnostics")]
        crate::regions::kept(address as usize, len as usize);
        #[cfg(not(feature = "diagnostics"))]
        let _ = (address, len);
        first
    }

    /// Brings exactly `len` bytes at `address` up to date when `list` is
    /// submitted, copied whole from title memory with nothing asked of the
    /// guards or the write watch ([`Shadow::take_exact`]): a root view read
    /// by the engine's size (`crate::rootsize`). Keeps the copy alive until
    /// the list is reset.
    pub(crate) fn refresh_exact(
        self: &Arc<Self>,
        list: &HostList,
        address: u64,
        len: u64,
        ask: crate::askwhy::Ask,
    ) {
        let _zone = vectraseco_tracy::zone_fine!("mirror: exact refresh asked");
        if self.owned {
            self.owned_use(list, address, len, ask);
            return;
        }
        let len = len.min(self.start + self.len - address);
        list.defer_exact(self, address as usize, len as usize, ask);
    }

    /// The host buffer's bytes and its creation flags: what every buffer
    /// view made on it is bounded and typed by. Asked of the host once, a
    /// call into it otherwise at every view.
    pub(crate) fn host_shape(
        &self,
    ) -> (
        u64,
        windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAGS,
    ) {
        *self.host_shape.get_or_init(|| {
            // SAFETY: a live buffer.
            let d = unsafe { self.buffer.GetDesc() };
            (d.Width, d.Flags)
        })
    }

    fn new(buffer: ID3D12Resource, data: *mut u8, gpu: u64, start: u64, len: u64) -> Shadow {
        let pages = (start + len).div_ceil(PAGE as u64) - start / PAGE as u64;
        LIVE[0].fetch_add(1, Ordering::Relaxed);
        LIVE[1].fetch_add(len, Ordering::Relaxed);
        Shadow {
            buffer,
            host_shape: std::sync::OnceLock::new(),
            data,
            gpu,
            start,
            len,
            copied: Mutex::new(vec![0; pages as usize]),
            verified: Mutex::new(Vec::new()),
            watched: AtomicU8::new(0),
            pending: Mutex::default(),
            flights: Mutex::default(),
            before: Mutex::default(),
            used: AtomicU64::new(crate::host::moment()),
            asked: [AtomicU64::new(u64::MAX), AtomicU64::new(0)],
            unsized_asks: AtomicU64::new(0),
            id: {
                static NEXT: AtomicU64 = AtomicU64::new(1);
                NEXT.fetch_add(1, Ordering::Relaxed)
            },
            whole_at: AtomicU64::new(0),
            card: None,
            seen: AtomicU64::new(u64::MAX),
            window: false,
            changed: AtomicBool::new(true),
            mapped: false,
            owned: false,
            taken: false,
            pieces: false,
            fed: false,
            lines: None,
            uploaded: None,
            went: AtomicU64::new(0),
            readback: None,
            held: Default::default(),
            slab: None,
        }
    }

    /// The host copy object of a buffer of pieces (`crate::pieces`):
    /// `buffer` holds the pieces at addresses `[start, start + len)` (`start`
    /// on 64 KiB), and the copy is memory the GPU owns, as
    /// [`Shadow::owned_copy`]'s, with no page of it noted and not counted
    /// with the copies.
    pub(crate) fn pieces(buffer: ID3D12Resource, start: u64, len: u64) -> Shadow {
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        let mut shadow = Shadow::new(buffer, std::ptr::null_mut(), gpu, start, 0);
        LIVE[0].fetch_sub(1, Ordering::Relaxed);
        shadow.len = len;
        *shadow.watched.get_mut() = NOT_WATCHED;
        shadow.owned = true;
        shadow.pieces = true;
        shadow
    }

    /// Whether this is a buffer of pieces (`crate::pieces`).
    pub(crate) fn pieces_buffer(&self) -> bool {
        self.pieces
    }

    /// The host copy of `[start, start + len)`, memory the GPU owns
    /// (`crate::regions::owned`): a buffer in the card's memory of the
    /// copy's size on 64 KiB, made zeroed, that no CPU maps. Shaped as a
    /// copy so that everything that binds, views or keeps one works on it
    /// unchanged; what copies does nothing ([`Shadow::refresh`],
    /// [`Shadow::gpu_writes`], [`Shadow::update`]).
    ///
    /// A buffer of the title's alias pool is placed in the pool's heap
    /// where its host copies share memory (`crate::poolheap`): its bytes
    /// are then another resource's outside its own passes, as on the
    /// console, and it is not zeroed. Another copy of 1 MiB or less is
    /// placed in a heap shared with other such copies, in a range never
    /// placed before (`crate::ownedslab`), so it is still zeroed.
    fn owned_copy(start: u64, len: u64, window: bool) -> Option<Shadow> {
        let size = len.next_multiple_of(1 << 16);
        let pooled = if window {
            None
        } else {
            crate::poolheap::buffer(start as usize, size)
        }
        .and_then(|(heap, offset)| {
            let buffer = host()?
                .owned_title_buffer(size, Some((&heap, offset)))
                .filter(|buffer| crate::poolheap::hold(buffer, &heap));
            if buffer.is_none() {
                crate::poolheap::refused();
            }
            buffer
        });
        // Else placed with other copies (`crate::ownedslab`), zeroed as a
        // committed buffer is.
        let mut slab = None;
        let pooled = pooled.or_else(|| {
            let (heap, offset, placed) = crate::ownedslab::place(size)?;
            let buffer = host()?
                .owned_title_buffer(size, Some((&heap, offset)))
                .filter(|buffer| crate::poolheap::hold(buffer, &heap))?;
            slab = Some(placed);
            Some(buffer)
        });
        let buffer = match pooled {
            Some(buffer) => buffer,
            None => crate::copyheaps::buffer(size, |heap, offset| {
                host()?.owned_title_buffer(size, Some((heap, offset)))
            })
            .or_else(|| host()?.owned_title_buffer(size, None))?,
        };
        crate::host::name(&buffer, || {
            format!("title memory {start:#x}+{len:#x}, the GPU's")
        });
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        let mut shadow = Shadow::new(buffer, std::ptr::null_mut(), gpu, start, len);
        *shadow.watched.get_mut() = NOT_WATCHED;
        shadow.window = window;
        shadow.owned = true;
        shadow.slab = slab;
        shadow.taken = !window && crate::regions::in_taken(start as usize, len as usize);
        OWNED_LIVE[0].fetch_add(1, Ordering::Relaxed);
        OWNED_LIVE[1].fetch_add(size, Ordering::Relaxed);
        if window {
            OWNED_LIVE[2].fetch_add(1, Ordering::Relaxed);
        }
        if shadow.taken {
            TAKEN_LIVE[0].fetch_add(1, Ordering::Relaxed);
            TAKEN_LIVE[1].fetch_add(size, Ordering::Relaxed);
            shadow.readback = crate::copyback::readbacks::of(start as usize, len as usize);
        }
        tracing::trace!(
            start = format_args!("{start:#x}"),
            len,
            window,
            "host copy: of memory the GPU owns, made in the card's memory"
        );
        Some(shadow)
    }

    /// Whether the memory is the GPU's (`crate::regions::owned`): the
    /// copy is the only holder of its bytes, in the card's memory. Not a
    /// buffer object's copy ([`Shadow::uploaded_copy`]) nor the fed heap
    /// ([`Shadow::fed_copy`]): they have that shape, but title memory holds
    /// their bytes too, and the layer's readers read them there.
    pub(crate) fn owned(&self) -> bool {
        self.owned && self.uploaded.is_none() && !self.fed
    }

    #[cfg(test)]
    pub(crate) fn test_fed(bytes: &'static [u8]) -> Arc<Shadow> {
        Arc::new(Self::fed_copy(bytes.as_ptr() as u64, bytes.len() as u64).unwrap())
    }

    /// A copy of title memory `[start, start + len)` in `buffer`, for tests
    /// that only name it: made without the card.
    #[cfg(test)]
    pub(crate) fn test_over(buffer: ID3D12Resource, start: u64, len: u64) -> Shadow {
        Shadow::new(buffer, std::ptr::null_mut(), 0, start, len)
    }

    /// The title's graphics heap fed (`crate::heapfeed`): a buffer in the
    /// card's memory of the heap's title buffer's size on 64 KiB, made
    /// zeroed, that the CPU maps where the feed writes it in place
    /// ([`Shadow::fed_mapped`]), placed over a host heap of its own
    /// ([`Shadow::on_element`] places more in it). Shaped as [`Shadow::owned_copy`]'s, so that
    /// everything that binds, views or keeps a copy works on it unchanged:
    /// nothing refreshes it, guards it, compares it or copies it back
    /// ([`Shadow::refresh`], [`Shadow::gpu_writes`], [`Shadow::update`]);
    /// its bytes go up from title memory through the feed. Not counted with
    /// the copies of memory the GPU owns.
    fn fed_copy(start: u64, len: u64) -> Option<Shadow> {
        let size = len.next_multiple_of(1 << 16);
        let host = host()?;
        let pool = crate::hostmem::Pool::FedHeap;
        let (buffer, heap, mapped) = Self::fed_mapped_buffer(host, size)
            .map(|(buffer, heap, data)| (buffer, heap, Some(data as usize)))
            .or_else(|| {
                let (buffer, heap) = host.uav_buffer_in_heap(pool, size, LEAD)?;
                Some((buffer, heap, None))
            })?;
        crate::host::name(&buffer, || {
            format!("the title's graphics heap {start:#x}+{len:#x}, fed in the card's memory")
        });
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        let mut shadow = Shadow::new(buffer, std::ptr::null_mut(), gpu, start, len);
        *shadow.watched.get_mut() = NOT_WATCHED;
        shadow.owned = true;
        shadow.fed = true;
        shadow.lines = Some(Lines {
            heap,
            bytes: size,
            mapped,
            made: Mutex::new(Vec::new()),
        });
        Some(shadow)
    }

    /// The fed heap's buffer in card memory the CPU maps, where the feed
    /// writes it in place (`crate::heapfeed`'s `direct`): AMD's driver on
    /// Windows, with such memory to be had, and without the feed's check.
    fn fed_mapped_buffer(
        host: &crate::host::Host,
        size: u64,
    ) -> Option<(
        ID3D12Resource,
        windows::Win32::Graphics::Direct3D12::ID3D12Heap,
        *mut u8,
    )> {
        #[cfg(feature = "diagnostics")]
        if crate::heapfeed::check_on() {
            return None;
        }
        if !host.is_amd() || crate::host::on_wine() {
            return None;
        }
        host.mapped_uav_buffer_in_heap(crate::hostmem::Pool::FedHeap, size, LEAD)
    }

    /// Where the CPU writes the fed heap's card buffer, if it maps it.
    pub(crate) fn fed_mapped(&self) -> Option<usize> {
        self.lines.as_ref()?.mapped
    }

    /// Whether the copy's bytes can be had in a buffer on another element
    /// grid ([`Shadow::on_element`]): the fed heap.
    pub(crate) fn has_grids(&self) -> bool {
        self.lines.is_some()
    }

    /// A host buffer showing the copy's bytes in which title address
    /// `address` lies a whole number of `element`s from the buffer's first
    /// byte: the buffer, the offset of `address` in it, and its bytes.
    /// `None` if the copy has no such buffer.
    ///
    /// A host typed buffer view begins a whole number of elements into its
    /// buffer (`FirstElement`); the console's begins at any address on 4
    /// bytes. The title's views of 12-byte elements (R32G32B32: the entity
    /// boxes `CS_ShadowTileClassify` reads, which the title puts on a
    /// transient page on 16 bytes each frame) are so on an element of the
    /// copy's buffer one time in three, and the other two the view read
    /// nothing. A buffer placed in the same host heap 64 KiB further moves
    /// the grid by 65,536 mod 12 = 4 bytes, so a buffer from the heap's 0th,
    /// 1st or 2nd line has such a view on an element.
    ///
    /// The fed heap's copy is placed in a heap of the layer's for this
    /// ([`Shadow::fed_copy`]), [`LEAD`] bytes up: the buffers from its other
    /// lines take no memory and show the copy's bytes, which
    /// reach the card through the copy's own buffer alone (the feed's
    /// copies, in submissions of their own ahead of the lists'; shaders'
    /// writes). No aliasing barrier is recorded between a list's write
    /// through the copy's buffer and its read of the same bytes through
    /// one of these, which D3D12 asks for of overlapping placed resources
    /// within one submission: the host is taken to read a buffer's bytes
    /// where they lie.
    ///
    /// A view in the copy's first lines has no line above the copy's start
    /// below it: its buffer starts in the [`LEAD`] lines below the copy,
    /// whose bytes no view reads (a view begins in the copy). Every other
    /// copy is a buffer of its own with no heap to place in: its views off
    /// its elements are left null. Unordered views off an element are not
    /// made here at all (`crate::descriptor::host` `buffer_uav`).
    pub(crate) fn on_element(
        &self,
        address: u64,
        element: u64,
    ) -> Option<(ID3D12Resource, u64, u64)> {
        let lines = self.lines.as_ref()?;
        let offset = address.checked_sub(self.start)?;
        let from = grid_start(offset, element, LEAD)?;
        let end = LEAD + lines.bytes;
        if from >= end {
            return None;
        }
        let bytes = end - from;
        let at = LEAD + offset - from;
        let mut made = lines.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(buffer) = made.iter().find(|m| m.0 == from) {
            return Some((buffer.1.clone(), at, bytes));
        }
        let buffer = host()?.uav_buffer_from(&lines.heap, from, bytes)?;
        crate::host::name(&buffer, || {
            format!(
                "the title's graphics heap fed in the card's memory from {from:#x}, for typed views on an element"
            )
        });
        tracing::debug!(
            "fed graphics heap: a buffer of {} MB placed at {from:#x} of its host heap of {} MB for typed buffer views of \
             {element}-byte elements on its element grid",
            bytes >> 20,
            end >> 20
        );
        made.push((from, buffer.clone()));
        Some((buffer, at, bytes))
    }

    /// Whether this is the fed heap ([`Shadow::fed_copy`]).
    pub(crate) fn fed(&self) -> bool {
        self.fed
    }

    /// Whether what shaders write stays in the host buffer with nothing to
    /// declare, compare or copy back: the fed heap (its card buffer holds
    /// the card's writes alone).
    pub(crate) fn writes_stay(&self) -> bool {
        self.fed
    }

    /// The readback object this is the copy of (`crate::copyback`).
    pub(crate) fn readback(&self) -> Option<&Arc<crate::copyback::readbacks::Readback>> {
        self.readback.as_ref()
    }

    /// Whether this is the copy of a buffer object of `crate::bufobj`'s
    /// class ([`Shadow::uploaded_copy`]).
    pub(crate) fn uploaded(&self) -> bool {
        self.uploaded.is_some()
    }

    /// Diagnostics (the bind path's repeat check, `crate::draw`): the buffer
    /// object this is the copy of.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn object(&self) -> Option<&Arc<crate::bufobj::Object>> {
        self.uploaded.as_ref()
    }

    /// The copy of the buffer object `object` (`crate::bufobj`): as
    /// [`Shadow::owned_copy`]'s, a buffer in the card's memory of the
    /// object's size on 64 KiB that no CPU maps; counted apart from the
    /// copies of memory the GPU owns.
    ///
    /// Up to [`UPLOADED_PLACED`] bytes it is a piece of a heap of ours
    /// (`crate::heaps`): the title makes such objects by the hundred in one
    /// frame, and a committed buffer each held the recording thread for tens
    /// of milliseconds. A piece holds what the buffer before it left there,
    /// so the first upload also writes what a view may read past the
    /// object's last byte ([`Shadow::first_upload`]).
    fn uploaded_copy(object: Arc<crate::bufobj::Object>) -> Option<Shadow> {
        let (start, len) = (object.start as u64, object.len as u64);
        let size = len.next_multiple_of(1 << 16);
        let buffer = crate::copyheaps::buffer(size, |heap, offset| {
            host()?.uav_buffer_from(heap, offset, size)
        })
        .or_else(|| {
            // A card short of memory keeps to its own way (packed above).
            if size > UPLOADED_PLACED || crate::cardmem::pack_copies() {
                return None;
            }
            crate::heaps::buffer(
                &host()?.device,
                crate::heaps::Kind::Card,
                crate::hostmem::Pool::Copies,
                size,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            )
        })
        .or_else(|| host()?.uav_buffer(crate::hostmem::Pool::Copies, size))?;
        crate::host::name(&buffer, || {
            format!("buffer object {start:#x}+{len:#x}, uploaded")
        });
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        let mut shadow = Shadow::new(buffer, std::ptr::null_mut(), gpu, start, len);
        *shadow.watched.get_mut() = NOT_WATCHED;
        shadow.owned = true;
        shadow.uploaded = Some(object);
        UPLOADED_LIVE[0].fetch_add(1, Ordering::Relaxed);
        UPLOADED_LIVE[1].fetch_add(size, Ordering::Relaxed);
        Some(shadow)
    }

    /// Bytes the copy's first upload writes: title memory's, and of a buffer
    /// object's copy zeros after them up to where a view may end (on 256
    /// bytes, [`Shadow::room`]).
    fn first_upload(&self) -> u64 {
        first_upload_len(self.len, self.uploaded.is_some())
    }

    /// `[address, address + len)` cut to the buffer, as offsets in the copy.
    fn inside(&self, address: usize, len: usize) -> (usize, usize) {
        let (start, end) = (self.start as usize, (self.start + self.len) as usize);
        let from = address.clamp(start, end);
        (from - start, (address + len).clamp(from, end) - start)
    }

    /// Shaders of `list` may write `[address, address + len)` of the copy
    /// (unordered access): after the list's submission has run, the range
    /// is copied back into title memory, where the title reads it; until
    /// then no refresh copies title memory over it. Call after the
    /// [`Shadow::refresh`] that gives the shaders the title's data.
    ///
    /// shortcut: what shaders wrote is found by keeping the range's bytes
    /// before the submission (a copy per declared range and submission);
    /// a GPU-side dirty mask would save that if big ranges make it slow.
    #[track_caller]
    pub(crate) fn gpu_writes(self: &Arc<Self>, list: &HostList, address: u64, len: u64) {
        let _zone = vectraseco_tracy::zone_fine!("mirror: shader writes declared");
        list.note_card_write();
        #[cfg(feature = "diagnostics")]
        if self.fed {
            crate::argstat::written(address, len.min(self.left(address)));
        }
        // The fed heap: what shaders write stays in its card buffer, and
        // nothing comes back (the title's CPU reads none of it). The list
        // holds it, as any copy it uses.
        if self.fed {
            list.hold_copy(self);
            return;
        }
        let len = len.min(self.left(address));
        // A buffer object's copy: shaders writing it is a fault of the
        // class's rule. The object leaves the class (mirrored from its next
        // lookup); what these shaders write stays in this copy.
        if let Some(object) = &self.uploaded {
            object.leave(crate::bufobj::Leave::ShaderWrites);
            list.hold_copy(self);
            return;
        }
        // Memory the GPU owns: what shaders write stays in the copy; of a
        // readback object it is copied back behind the submission.
        if self.owned {
            if self.pieces {
                crate::pieces::gpu_written(address, len);
            }
            list.hold_copy(self);
            if self.readback.is_some() {
                list.note_readback(self, address as usize, len as usize);
            }
            #[cfg(feature = "diagnostics")]
            crate::regions::unbacked(address as usize, len as usize);
            return;
        }
        list.defer_gpu_write(self, address as usize, len as usize);
    }

    /// At submission: a card copy of a flight writes `[address, address +
    /// len)` of this copy from another copy's bytes (`crate::host`'s
    /// refreshes done on the card, its `Closed` ranges). As [`Shadow::writing`]
    /// for refreshes (they leave the range alone until the flight lands)
    /// and for the flights' counts, but with no snapshot: nothing of such a
    /// range is put back into title memory, and the title's bytes are not
    /// put in beside it either ([`Shadow::merge_under_writes`]: the card
    /// copy would write over them).
    ///
    /// Five runs: these ranges were declared with `writing`, and in
    /// windows mapped in the card's memory ([`WINDOW_MAPPED_MOST`]) its
    /// snapshot read them over the bus, write-combined:
    /// under 1 MB a frame took the snapshots from 2.3 ms (a run that had no
    /// such ranges) to 26-120 ms, 62% of the submitting thread (a run's
    /// profile: `copy_jobs` in `take_snapshots`, the loads of the copy).
    pub(crate) fn closing(&self, address: usize, len: usize) {
        if self.owned {
            return;
        }
        let range = (address, address + len);
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        self.flights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .declare(range, PREPARED.load(Ordering::Relaxed));
        if pending.contains(&range) {
            return;
        }
        pending.push(range);
        pending.closed.insert(range);
    }

    /// At submission, after the range's refresh: a submitted list's shaders
    /// write this range. Its bytes are kept to tell later what the GPU wrote:
    /// one snapshot per copy and submission, each byte taken once, when the
    /// first range holding it is declared (the world declares overlapping
    /// views of its 174 MB heap dozens of times, from different offsets: a
    /// snapshot grown to cover each was copied whole every time), in reused
    /// memory (fresh snapshots cost ~2.3 million page faults per world
    /// frame).
    pub(crate) fn writing(&self, address: usize, len: usize) {
        if self.owned {
            return;
        }
        if self.mapped {
            MAPPED[3].fetch_add(1, Ordering::Relaxed);
        }
        let range = (address, address + len);
        let mut pending = locked(&self.pending, 2);
        #[cfg(feature = "diagnostics")]
        {
            SNAP_STATS[0].fetch_add(1, Ordering::Relaxed);
            SNAP_STATS[1].fetch_add(pending.len() as u64, Ordering::Relaxed);
        }
        // Counted for this submission (once), whether or not an earlier one
        // still holds the range (the copy-back runs on its own thread).
        {
            let mut flights = locked(&self.flights, 3);
            #[cfg(feature = "diagnostics")]
            SNAP_STATS[11].fetch_add(flights.0.len() as u64, Ordering::Relaxed);
            flights.declare(range, PREPARED.load(Ordering::Relaxed));
        }
        // Dispatches declare the same ranges thousands of times. A range
        // declared closed only (`closing`) has no snapshot yet: it gets one
        // now, as a range shaders write.
        if pending.contains(&range) {
            if !pending.closed(&range) || self.card.is_some() {
                return;
            }
            pending.closed.remove(&range);
        }
        // In the card's memory: no snapshot. What shaders wrote is found on
        // the card (`Host::card_before` reads the declared ranges from the
        // lists).
        if self.card.is_some() {
            pending.push(range);
            return;
        }
        // The parts no declared range holds yet: their bytes are taken now,
        // just after the range's refresh (a part declared earlier has not
        // been refreshed since, and keeps the bytes taken then).
        let mut parts = vec![self.inside(address, len)];
        for &(a, e) in pending.iter() {
            // (Most declared ranges lie elsewhere in the copy. A closed
            // range has no bytes in the snapshot.)
            if e <= address || a >= address + len || (a, e) == range || pending.closed(&(a, e)) {
                continue;
            }
            let (a, e) = self.inside(a, e - a);
            let mut rest = Vec::with_capacity(parts.len() + 1);
            for (from, to) in parts {
                if e <= from || a >= to {
                    rest.push((from, to));
                    continue;
                }
                if from < a {
                    rest.push((from, a));
                }
                if e < to {
                    rest.push((e, to));
                }
            }
            parts = rest;
        }
        pending.push(range);
        let taken: usize = parts
            .iter()
            .map(|&(from, to)| to.saturating_sub(from))
            .sum();
        BACK_CLASS[usize::from(!self.window)].fetch_add(taken as u64, Ordering::Relaxed);
        if self.mapped {
            mapped_read(0, taken);
        }
        let total = self.len as usize;
        let mut before = locked(&self.before, 4);
        #[cfg(feature = "diagnostics")]
        let made = std::time::Instant::now();
        let snapshot = before.get_or_insert_with(|| {
            #[cfg(feature = "diagnostics")]
            SNAP_STATS[6].fetch_add(1, Ordering::Relaxed);
            pooled(total)
        });
        #[cfg(feature = "diagnostics")]
        SNAP_STATS[7].fetch_add(made.elapsed().as_micros() as u64, Ordering::Relaxed);
        let at = snapshot.as_mut_ptr() as usize;
        // Noted, and taken with the submission's other snapshots when its
        // refreshes are done (`take_snapshots`): the range is declared from
        // here on, so nothing changes its bytes before then. The snapshot's
        // memory stays where it is until the range is done with
        // (`copy_back_done`).
        #[cfg(feature = "diagnostics")]
        SNAP_STATS[10].fetch_add(taken as u64, Ordering::Relaxed);
        let mut snaps = SNAPS.lock().unwrap_or_else(|e| e.into_inner());
        let data = self.data as usize;
        snaps.extend(
            parts
                .into_iter()
                .filter(|&(from, to)| from < to)
                .map(|(from, to)| (data + from, at + from, to - from)),
        );
    }

    /// After the submission ran: copies the bytes its shaders wrote back
    /// into title memory (unmapped pages left alone), and only those: the
    /// title's threads write the same buffers while the GPU runs (its
    /// command memory shares the big GPU heap with what shaders write), and
    /// putting back the copy's older bytes there broke the title's own
    /// records (a fence list read as -1, title+0x4e9b54a). So not the
    /// title's bytes either, as they were read a moment before: only the
    /// runs of bytes the GPU changed are stored ([`merge_piece`],
    /// [`store_runs`]). Returns the bytes
    /// written. The range must lie in ranges declared with
    /// [`Shadow::writing`] and not yet done: `Host::execute` passes the
    /// union of a submission's ranges, each byte once, then calls
    /// [`Shadow::copy_back_done`]. `found` is the pieces of the range that
    /// differ from the snapshot, found beforehand ([`find_all`]).
    pub(crate) fn copy_back_with(
        &self,
        address: usize,
        len: usize,
        found: Vec<(usize, usize)>,
    ) -> usize {
        let _zone = vectraseco_tracy::zone!("what shaders wrote: copy back");
        // (Memory the GPU owns has no declared ranges to put back.)
        if self.owned {
            return 0;
        }
        let snapshot = self.before.lock().unwrap_or_else(|e| e.into_inner());
        let mut written = 0;
        let (from, to) = self.inside(address, len);
        let start = self.start as usize;
        self.compared(from, to);
        if let Some(before) = &*snapshot
            && from < to
        {
            // SAFETY: `writing` set the snapshot's bytes of every declared
            // range, at the copy's offsets.
            let before =
                unsafe { std::slice::from_raw_parts(before.as_ptr().add(from), to - from) };
            // By 64 KiB piece: title memory read only where the GPU wrote.
            let differing = found;
            #[cfg(feature = "diagnostics")]
            let syncing = {
                use crate::copystat::{C, add};
                add(C::BackDiffer, differing.len() as u64);
                std::time::Instant::now()
            };
            // The pieces' guards opened together.
            self.opening(differing.iter().copied());
            // Sized to each stretch read (`back_piece`): a zeroed 64 KiB per
            // range, most of whose ranges differ nowhere, was most of the
            // work for small ranges.
            let (mut title, mut runs) = (Vec::new(), Vec::new());
            for (at, n) in differing {
                // SAFETY: inside the mapping; only the submitting thread
                // writes it.
                let host = unsafe { std::slice::from_raw_parts_mut(self.data.add(at), n) };
                let old = &before[at - from..at - from + n];
                let read = |first: usize, title: &mut [u8]| {
                    crate::host::read_into((start + at + first) as *const u8, title)
                };
                let Some(first) = back_piece(host, old, &mut title, &mut runs, read) else {
                    continue;
                };
                // Only the runs the GPU changed ([`merge_piece`]). The last
                // landing of the range: a run not stored stays in the copy
                // alone, as where title memory is not there to read.
                written += store_runs(start + at + first, &title, &runs, &mut Vec::new());
            }
            // Our write shows as a title write at the copy's next refresh,
            // which copies those pages once more (some dozens of MB a
            // frame). Asking about the whole range here, to note them
            // current, cost more: 19-31 askings a frame over 110-174 MB of
            // view memory, each a walk of its guards.
            #[cfg(feature = "diagnostics")]
            crate::copystat::add(
                crate::copystat::C::BackSyncUs,
                syncing.elapsed().as_micros() as u64,
            );
        }
        written
    }

    /// Offsets `[from, to)` of the copy are compared with the snapshot: for
    /// the frame line's counts.
    fn compared(&self, from: usize, to: usize) {
        #[cfg(feature = "diagnostics")]
        crate::copystat::add(crate::copystat::C::BackCompared, (to - from) as u64);
        let (bytes, ranges) = if self.window { (2, 5) } else { (3, 6) };
        BACK_CLASS[bytes].fetch_add((to - from) as u64, Ordering::Relaxed);
        BACK_CLASS[ranges].fetch_add(1, Ordering::Relaxed);
        if !self.window && self.len >= 1 << 20 {
            BACK_CLASS[4].fetch_add((to - from) as u64, Ordering::Relaxed);
        }
    }

    /// The relay: the declared range `[address, address + len)` of a copy
    /// in the PC's memory is about to be looked through
    /// (`crate::shadow::find_all`) by the thread that settles: counted as
    /// [`Shadow::copy_back_with`] counts it.
    pub(crate) fn relay_compared(&self, address: usize, len: usize) {
        let (from, to) = self.inside(address, len);
        self.compared(from, to);
    }

    /// The relay, for a copy in the PC's memory: offsets `[at, at + n)`
    /// are a 64 KiB piece of a declared range that differed from the
    /// snapshot when it was looked through. What the card wrote there
    /// since the snapshot was last brought up goes into title memory, those
    /// bytes only ([`merge_piece`]), and the stretch from the first to the
    /// last of them into the snapshot, so that the next flight's merge
    /// finds only what the card writes from now on.
    /// The copy is read once and never written: a later flight's shaders
    /// may be writing it at this moment. Under the snapshot's lock, which
    /// [`Shadow::merge_under_writes`] holds while it reads title memory
    /// and puts the title's bytes into the copy and the snapshot: the two
    /// never see each other half done. `now` and `title` are scratch
    /// memory. Returns the bytes written to title memory.
    pub(crate) fn relay_merge(
        &self,
        at: usize,
        n: usize,
        now: &mut Vec<u8>,
        title: &mut Vec<u8>,
    ) -> usize {
        let start = self.start as usize;
        if self.card.is_some() || self.owned || n == 0 || at + n > self.len as usize {
            return 0;
        }
        let mut snapshot = self.before.lock().unwrap_or_else(|e| e.into_inner());
        let Some(before) = snapshot.as_mut() else {
            let (id, start) = (self.id, self.start as usize);
            race(4, || {
                format!(
                    "copy {id}: merge of {:#x}+{n:#x} found no snapshot",
                    start + at
                )
            });
            return 0;
        };
        if self.mapped {
            mapped_read(3, n);
        }
        now.clear();
        now.reserve(n);
        // SAFETY: inside the copy's mapping (checked above), read into
        // room just reserved; the card may write the mapping meanwhile, and
        // each byte read is one it held at some moment.
        unsafe {
            std::ptr::copy_nonoverlapping(self.data.add(at), now.as_mut_ptr(), n);
            now.set_len(n);
        }
        // SAFETY: the snapshot's allocation holds the copy's length
        // (`writing`), and these offsets are in a range declared and not
        // done with, whose bytes it holds; nothing else touches them
        // without the lock held here.
        let held = unsafe { std::slice::from_raw_parts_mut(before.as_mut_ptr().add(at), n) };
        let Some(first) = first_difference(now, held) else {
            return 0;
        };
        let last = last_difference(now, held).unwrap_or(first);
        let (at, n) = (at + first, last + 1 - first);
        let (now, held) = (&now[first..=last], &mut held[first..=last]);
        title.clear();
        title.resize(n, 0);
        // Title memory not there: looked at again when the next flight
        // that declared the range lands (the snapshot stays as it is).
        if !crate::host::read_into((start + at) as *const u8, title) {
            let id = self.id;
            race(5, || {
                format!(
                    "copy {id}: merge of {:#x}+{n:#x} left, title memory not there",
                    start + at
                )
            });
            return 0;
        }
        let mut runs = Vec::new();
        merge_piece(now, held, title, 0, &mut runs);
        // The snapshot takes the card's bytes only where they reached title
        // memory ([`take_stored`]), as it does not where it could not be read.
        let mut failed = Vec::new();
        let stored = store_runs(start + at, title, &runs, &mut failed);
        take_stored(held, now, 0, &failed);
        stored
    }

    /// After [`Shadow::copy_back_with`] of a submission's ranges: every submitted
    /// step that declared one of `ranges` (`(address, end)`, as declared) is
    /// done with it (one submission runs at a time), and the snapshot with
    /// the last range.
    ///
    /// Several submissions may hold a range: `ranges` are
    /// those of one of them (each once), and a range is done with when the
    /// last submission that declared it is ([`Flights`]).
    pub(crate) fn copy_back_done(&self, ranges: &[(usize, usize)]) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let free = self
            .flights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .done(ranges);
        if !free.is_empty() {
            if free.len() <= 8 {
                pending.retain(|r| !free.contains(r));
            } else {
                let free: crate::host::FastSet<(usize, usize)> = free.into_iter().collect();
                pending.retain(|r| !free.contains(r));
            }
        }
        if !pending.is_empty() || self.card.is_some() {
            return;
        }
        let mut before = self.before.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bytes) = before.take() {
            drop(before);
            // Parts noted for the snapshot and not yet taken: none, if
            // nothing declared is released early (the lock order is
            // `pending`, `before`, `SNAPS`, as in `writing`).
            {
                let (lo, hi) = (
                    bytes.as_ptr() as usize,
                    bytes.as_ptr() as usize + bytes.capacity(),
                );
                let snaps = SNAPS.lock().unwrap_or_else(|e| e.into_inner());
                let noted = snaps
                    .iter()
                    .filter(|&&(_, to, _)| to >= lo && to < hi)
                    .count();
                if noted > 0 {
                    let (id, start) = (self.id, self.start);
                    race(2, || {
                        format!(
                            "copy {id} at {start:#x}: snapshot given back with {noted} parts noted, {} ranges released now",
                            ranges.len()
                        )
                    });
                }
            }
            give_back(bytes);
        }
    }

    /// Whether `range` (address, end) is among the ranges shaders may be
    /// writing ([`Shadow::writing`], [`Shadow::closing`]) not yet done.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn holds(&self, range: (usize, usize)) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&range)
    }

    /// Whether shaders of a submission not yet copied back may be writing
    /// the copy.
    pub(crate) fn writes_pending(&self) -> bool {
        !self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    /// Whether [`Shadow::update`] of `[address, address + len)` would leave
    /// title bytes behind, and why: a range shaders may be writing holds a
    /// page the title wrote since the copy last took it. The answer comes
    /// from the write-watch journal alone, as the submission's one asking
    /// left it (`crate::watch::asked`); where the journal cannot say it is
    /// yes. A page the copy never took whole counts as written if the title
    /// ever wrote it. Why: 0 the memory
    /// is not write-watched, 1 the submission's asking did not cover the
    /// range (view memory that is guarded and not write-watched), 2 the
    /// journal has a page there that the title wrote since the copy took
    /// it (whole 64 KiB pages: the title may have written other bytes of
    /// the page than the declared ones).
    pub(crate) fn stale_why(&self, address: usize, len: usize) -> Option<usize> {
        let (start, end) = (self.start as usize, (self.start + self.len) as usize);
        let (from, to) = (address.max(start), (address + len).min(end));
        if from >= to {
            return None;
        }
        let busy: Vec<(usize, usize)> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|&&(a, e)| a < to && e > from)
            .map(|&(a, e)| (a.max(from), e.min(to)))
            .collect();
        if busy.is_empty() {
            return None;
        }
        if self.watched.load(Ordering::Relaxed) == NOT_WATCHED {
            return Some(0);
        }
        let base = start / PAGE;
        let copied = self.copied.lock().unwrap_or_else(|e| e.into_inner());
        busy.into_iter()
            .find_map(|(a, e)| match crate::watch::asked(a, e) {
                Some((_, written)) => written
                    .into_iter()
                    .any(|(page, write)| {
                        page >= base
                            && copied
                                .get(page - base)
                                .is_none_or(|&at| at == 0 || write > at)
                    })
                    .then_some(2),
                None => Some(1),
            })
    }

    /// Where [`Shadow::stale_why`] says yes: puts the bytes the
    /// title changed into the copy, in the ranges shaders may be writing,
    /// and only those bytes, so that what the shaders write beside them
    /// stays (`crate::host::late`). For each page of such a range
    /// that the title wrote since the copy last took it, title memory as
    /// it is now is compared with what the copy held when the range was
    /// given to the shaders: the copy's CPU side for a copy in the card's
    /// memory (the changed runs go up before the next submission, each a
    /// copy of its own bytes, `runs_left` of them at most), the snapshot
    /// for the others (the changed bytes go into the copy and into the
    /// snapshot, so the compare after the card ran takes them for the
    /// title's and not the shaders').
    ///
    /// Whether the caller must still settle the flights: the journal
    /// cannot say what was written, a snapshot is missing, or `runs_left`
    /// ran out. Pages done before that stay done.
    pub(crate) fn merge_under_writes(
        &self,
        address: usize,
        len: usize,
        runs_left: &mut usize,
    ) -> bool {
        let (start, end) = (self.start as usize, (self.start + self.len) as usize);
        let (from, to) = (address.max(start), (address + len).min(end));
        // Memory the GPU owns: the title's bytes are never put in.
        if from >= to || self.owned {
            return false;
        }
        // Not the closed ranges ([`Shadow::closing`]): a card copy of a
        // flight writes them over whatever is put in now, and the step
        // that reads them is itself done on the card behind it.
        let busy: Vec<(usize, usize)> = {
            let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending
                .iter()
                .filter(|&&(a, e)| a < to && e > from && !pending.closed(&(a, e)))
                .map(|&(a, e)| (a.max(from), e.min(to)))
                .collect()
        };
        if busy.is_empty() {
            return false;
        }
        if self.watched.load(Ordering::Relaxed) == NOT_WATCHED {
            MERGE_SETTLES[0].fetch_add(1, Ordering::Relaxed);
            return true;
        }
        let base = start / PAGE;
        let mut title = vec![0u8; PAGE];
        for (a, e) in busy {
            // As the refresh itself asks (`update_free`): the journal if
            // the submission's asking covered the range, else the kernel,
            // else the guards. The journal alone said nothing for copies
            // of view memory, which is guarded and not write-watched, and
            // those were all of one run's cases: the flights were settled
            // 4-5 times a frame for "0 pages looked at".
            let Some((now, written)) = crate::watch::writes(a, e) else {
                MERGE_SETTLES[1].fetch_add(1, Ordering::Relaxed);
                return true;
            };
            let stale: Vec<usize> = {
                let copied = self.copied.lock().unwrap_or_else(|e| e.into_inner());
                written
                    .into_iter()
                    .filter(|&(page, write)| {
                        page >= base
                            && copied
                                .get(page - base)
                                .is_none_or(|&at| at == 0 || write > at)
                    })
                    .map(|(page, _)| page)
                    .collect()
            };
            for page in stale {
                let (lo, hi) = ((page * PAGE).max(a), ((page + 1) * PAGE).min(e));
                if lo >= hi {
                    continue;
                }
                let n = hi - lo;
                let title = &mut title[..n];
                // The lock of the copy's reference (the snapshot, or the
                // CPU's side of a copy in the card's memory), from before
                // title memory is read until the title's bytes are in: with
                // the copy-back on its own thread (the module's notes) that thread
                // puts what the card wrote into title memory and into the
                // reference under the same lock, and a page read before
                // such a merge and compared after it would take the card's
                // bytes for the title's.
                let mut before = self.before.lock().unwrap_or_else(|e| e.into_inner());
                // A page that is not there is left as it is, and looked at
                // again next time.
                if !crate::host::read_into(lo as *const u8, title) {
                    continue;
                }
                MERGED[0].fetch_add(1, Ordering::Relaxed);
                let at = lo - start;
                if self.card.is_some() {
                    // SAFETY: inside the mapping of the copy's CPU side,
                    // which only the submitting thread writes.
                    let held = unsafe { std::slice::from_raw_parts_mut(self.data.add(at), n) };
                    let runs = changed_runs(title, held);
                    if runs.len() > *runs_left {
                        MERGE_SETTLES[3].fetch_add(1, Ordering::Relaxed);
                        return true;
                    }
                    *runs_left -= runs.len();
                    for (r, m) in runs {
                        held[r..r + m].copy_from_slice(&title[r..r + m]);
                        self.card_changed(at + r, at + r + m);
                        MERGED[1].fetch_add(1, Ordering::Relaxed);
                        MERGED[2].fetch_add(m as u64, Ordering::Relaxed);
                    }
                } else {
                    let Some(snapshot) = before.as_mut() else {
                        MERGE_SETTLES[2].fetch_add(1, Ordering::Relaxed);
                        return true;
                    };
                    // SAFETY: the snapshot's allocation holds the copy's
                    // bytes at the copy's offsets (`writing`), and these
                    // are in a declared range.
                    let held =
                        unsafe { std::slice::from_raw_parts_mut(snapshot.as_mut_ptr().add(at), n) };
                    for (r, m) in changed_runs(title, held) {
                        // SAFETY: inside the copy's mapping. The card may be
                        // writing the copy beside these bytes; they are
                        // written here and nothing around them.
                        unsafe {
                            std::ptr::copy_nonoverlapping(
                                title.as_ptr().add(r),
                                self.data.add(at + r),
                                m,
                            )
                        };
                        held[r..r + m].copy_from_slice(&title[r..r + m]);
                        self.bytes_changed();
                        MERGED[1].fetch_add(1, Ordering::Relaxed);
                        MERGED[2].fetch_add(m as u64, Ordering::Relaxed);
                    }
                }
                drop(before);
                // Taken, if the range holds all of the page that is in the
                // copy; else the rest of it is the refresh's, which notes
                // only whole pages, and the page is looked at again.
                if (page * PAGE).max(start) >= a && ((page + 1) * PAGE).min(end) <= e {
                    let mut copied = self.copied.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(at) = copied.get_mut(page - base) {
                        *at = now;
                    }
                }
            }
        }
        false
    }

    /// At submission: copies what changed of `[address, address + len)`
    /// since it was last copied (all of it if the memory is not
    /// write-watched). Returns the bytes copied.
    pub(crate) fn update(&self, address: usize, len: usize) -> usize {
        let _zone = vectraseco_tracy::zone_fine!("mirror: bring a range up to date");
        // Memory the GPU owns: the copy holds its bytes.
        if self.owned {
            return 0;
        }
        let (start, end) = (self.start as usize, (self.start + self.len) as usize);
        let (from, to) = (address.max(start), (address + len).min(end));
        if from >= to {
            return 0;
        }
        let mut busy: Vec<(usize, usize)> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .filter(|&(a, e)| a < to && e > from)
            .collect();
        // Diagnostics: the bytes left alone under shader writes
        // (`crate::askwhy`).
        #[cfg(feature = "diagnostics")]
        if !busy.is_empty() && crate::askwhy::on() {
            let left: usize = outside(from, to, busy.clone())
                .iter()
                .map(|r| r.1 - r.0)
                .sum();
            crate::askwhy::busy(to - from - left);
        }
        // Diagnostics: the write-combined heap's bytes asked about, by
        // class (`crate::wcheap`).
        #[cfg(feature = "diagnostics")]
        if crate::regions::meets_wc_heap(from, to - from) {
            crate::wcheap::refresh(&self.held, &outside(from, to, busy.clone()));
        }
        // Final ranges there (`crate::finals`): taken once per generation,
        // never asked about; the rest as below.
        if crate::finals::touches(from, to) {
            if let Some(bytes) = self.update_final(&outside(from, to, busy.clone())) {
                return bytes;
            }
        }
        if !busy.is_empty() {
            // Around ranges shaders are writing: the gaps, each as below
            // (in the world most submissions have such ranges; copying the
            // gaps whole cost ~1 s per frame).
            busy.sort_unstable();
            let mut gaps = Vec::new();
            let mut at = from;
            for (a, e) in busy {
                if a > at {
                    gaps.push((at, a));
                }
                at = at.max(e);
            }
            if at < to {
                gaps.push((at, to));
            }
            #[cfg(feature = "diagnostics")]
            {
                GAPS[0].fetch_add(1, Ordering::Relaxed);
                GAPS[1].fetch_add(gaps.len() as u64, Ordering::Relaxed);
            }
            return gaps.into_iter().map(|(a, e)| self.update_free(a, e)).sum();
        }
        self.update_free(from, to)
    }

    /// [`Shadow::update`] of `gaps` (in order, apart; where no shader
    /// writes) when final ranges lie there (`crate::finals::refresh`):
    /// their parts the copy does not hold at their generation are copied,
    /// the others left alone with nothing asked, and the rest of each gap
    /// is brought up to date as
    /// [`Shadow::update_free`] does ([`Shadow::update_pieces`]). `None`
    /// (nothing done) if no final range meets a gap.
    fn update_final(&self, gaps: &[(usize, usize)]) -> Option<usize> {
        let mut any = false;
        let mut bytes = 0;
        // The parts outside final ranges, each with its gap.
        let mut pieces: Vec<(usize, usize, (usize, usize))> = Vec::new();
        for &(from, to) in gaps {
            let once = |a: usize, b: usize| {
                #[cfg(feature = "diagnostics")]
                crate::regions::why(a, b, crate::regions::Why::Final);
                self.copy(a, b)
            };
            match crate::finals::refresh(&self.held, from, to, crate::finals::Path::Refresh, once) {
                Some((plain, copied)) => {
                    any = true;
                    bytes += copied;
                    pieces.extend(plain.into_iter().map(|(a, b)| (a, b, (from, to))));
                }
                None => pieces.push((from, to, (from, to))),
            }
        }
        if !any {
            return None;
        }
        #[cfg(feature = "diagnostics")]
        if crate::askwhy::on() {
            let all: usize = gaps.iter().map(|g| g.1 - g.0).sum();
            let plain: usize = pieces.iter().map(|p| p.1 - p.0).sum();
            crate::askwhy::finals(all - plain);
        }
        Some(bytes + self.update_pieces(&pieces))
    }

    /// Brings `pieces` (in order, apart; each with the gap of
    /// [`Shadow::update`] it lies in) up to date as [`Shadow::update_free`]
    /// does, where the rest of their gaps is final ranges just brought up
    /// to date. The pieces of a gap whose pages meet are one asking of the
    /// write watch or the guards; a final range that covers a whole page
    /// between two pieces splits them, and its pages are not asked about. A
    /// page is noted copied if its gap holds all of it that is in the copy:
    /// the bytes of it outside the pieces are final and in the copy.
    fn update_pieces(&self, pieces: &[(usize, usize, (usize, usize))]) -> usize {
        let mut bytes = 0;
        let mut i = 0;
        while i < pieces.len() {
            let span = pieces[i].2;
            let mut k = i + 1;
            while k < pieces.len()
                && pieces[k].2 == span
                && pieces[k].0 / PAGE <= (pieces[k - 1].1 - 1) / PAGE + 1
            {
                k += 1;
            }
            let group: Vec<(usize, usize)> = pieces[i..k].iter().map(|&(a, b, _)| (a, b)).collect();
            i = k;
            let (first, last) = (group[0].0, group[group.len() - 1].1);
            if self.watched.load(Ordering::Relaxed) != NOT_WATCHED {
                #[cfg(feature = "diagnostics")]
                let asking = std::time::Instant::now();
                if let Some((now, written)) = crate::watch::writes(first, last) {
                    self.watched.store(1, Ordering::Relaxed);
                    #[cfg(feature = "diagnostics")]
                    {
                        crate::watch::observe(first, last);
                        let us = asking.elapsed().as_micros() as u64;
                        crate::regions::asked(first, us);
                        crate::askwhy::asked(first, last, us);
                    }
                    let copied = self.copy_stale_pieces(&group, span, now, &written);
                    #[cfg(feature = "diagnostics")]
                    {
                        use crate::copystat::{C, add};
                        let asked: usize = group.iter().map(|r| r.1 - r.0).sum();
                        add(C::Checked, asked as u64);
                        add(C::Unchanged, asked.saturating_sub(copied) as u64);
                    }
                    bytes += copied;
                    continue;
                }
                self.watched.store(NOT_WATCHED, Ordering::Relaxed);
            }
            // Not watched (or nothing asked): copied whole.
            bytes += group
                .iter()
                .map(|&(a, b)| self.update_free(a, b))
                .sum::<usize>();
        }
        bytes
    }

    /// [`Shadow::copy_stale`] of the pieces of one asking (in order, apart,
    /// in the gap `span`): which pages are stale is decided for all of
    /// them before any page is noted, so a page two pieces share is copied
    /// in both; a page is noted copied at `now` if `span` holds all of it
    /// that is in the copy.
    fn copy_stale_pieces(
        &self,
        pieces: &[(usize, usize)],
        span: (usize, usize),
        now: u64,
        written: &[(usize, u64)],
    ) -> usize {
        let base = self.start as usize / PAGE;
        let (start, end) = (self.start as usize, (self.start + self.len) as usize);
        let first = pieces[0].0 / PAGE;
        let last = (pieces[pieces.len() - 1].1 - 1) / PAGE;
        let mut copied = self.copied.lock().unwrap_or_else(|e| e.into_inner());
        let mut writes = written.iter().skip_while(|&&(p, _)| p < first).peekable();
        // Per page of the pieces: stale, and why.
        let mut stale: Vec<Option<bool>> = Vec::with_capacity(last + 1 - first);
        for page in first..=last {
            let write = match writes.peek() {
                Some(&&(p, w)) if p == page => {
                    writes.next();
                    w
                }
                _ => 0,
            };
            let at = &mut copied[page - base];
            if *at == 0 || write > *at {
                stale.push(Some(*at == 0));
                if (page * PAGE).max(start) >= span.0 && ((page + 1) * PAGE).min(end) <= span.1 {
                    *at = now;
                }
            } else {
                stale.push(None);
            }
        }
        let mut bytes = 0;
        for &(a, b) in pieces {
            let mut run: Option<usize> = None;
            let (lo, hi) = (a / PAGE, (b - 1) / PAGE);
            for page in lo..=hi + 1 {
                let is_stale = page <= hi && stale[page - first].is_some();
                #[cfg(feature = "diagnostics")]
                if let Some(Some(never)) = (page <= hi).then(|| stale[page - first]) {
                    let (x, y) = ((page * PAGE).max(a), ((page + 1) * PAGE).min(b));
                    crate::regions::why(
                        x,
                        y,
                        if never {
                            crate::regions::Why::First
                        } else {
                            crate::regions::Why::Written
                        },
                    );
                    crate::askwhy::said(y - x);
                }
                if is_stale {
                    run.get_or_insert(page);
                } else if let Some(r) = run.take() {
                    bytes += self.copy((r * PAGE).max(a), (page * PAGE).min(b));
                }
            }
        }
        bytes
    }

    /// [`Shadow::update`] of `[from, to)` (inside the buffer) where no
    /// shader writes.
    fn update_free(&self, from: usize, to: usize) -> usize {
        if self.watched.load(Ordering::Relaxed) != NOT_WATCHED {
            #[cfg(feature = "diagnostics")]
            let asking = std::time::Instant::now();
            let mut marks = Vec::new();
            let use_skip = cold_skip::mode() != 0;
            if let Some((now, written)) =
                crate::watch::writes_marked(from, to, use_skip.then_some(&mut marks))
            {
                self.watched.store(1, Ordering::Relaxed);
                #[cfg(feature = "diagnostics")]
                {
                    crate::watch::observe(from, to);
                    let us = asking.elapsed().as_micros() as u64;
                    crate::regions::asked(from, us);
                    crate::askwhy::asked(from, to, us);
                }
                let copied = self.copy_stale(
                    from,
                    to,
                    now,
                    &written,
                    use_skip.then_some(marks.as_slice()),
                );
                #[cfg(feature = "diagnostics")]
                {
                    use crate::copystat::{C, add};
                    add(C::Checked, (to - from) as u64);
                    add(C::Unchanged, (to - from).saturating_sub(copied) as u64);
                }
                return copied;
            }
            self.watched.store(NOT_WATCHED, Ordering::Relaxed);
        }
        #[cfg(feature = "diagnostics")]
        crate::copystat::add(crate::copystat::C::WholeBytes, (to - from) as u64);
        #[cfg(feature = "diagnostics")]
        crate::askwhy::whole(to - from);
        #[cfg(feature = "diagnostics")]
        let started = std::time::Instant::now();
        #[cfg(feature = "diagnostics")]
        crate::regions::why(from, to, crate::regions::Why::Unwatched);
        self.copy(from, to);
        #[cfg(feature = "diagnostics")]
        crate::copystat::whole(from, to - from, started.elapsed().as_micros() as u64);
        to - from
    }

    /// Copies the pages of `[from, to)` written after their last copy
    /// (`written`: last writes by page, in page order; `now`: this
    /// asking), whole pages within the buffer.
    fn copy_stale(
        &self,
        from: usize,
        to: usize,
        now: u64,
        written: &[(usize, u64)],
        marks: Option<&[(usize, u64)]>,
    ) -> usize {
        let base = self.start as usize / PAGE;
        let mut copied = self.copied.lock().unwrap_or_else(|e| e.into_inner());
        let mut verified_guard =
            marks.map(|_| self.verified.lock().unwrap_or_else(|e| e.into_inner()));
        let pages = base..base + copied.len();
        let mut chunks = marks
            .zip(verified_guard.as_deref_mut())
            .map(|(m, v)| cold_skip::Chunks::new(v, pages, m));
        let mut writes = written.iter().peekable();
        let (mut bytes, mut run): (usize, Option<usize>) = (0, None);
        let (start, end) = (self.start as usize, (self.start + self.len) as usize);
        let last = (to - 1) / PAGE;
        for span in cold_skip::spans(from / PAGE, last) {
            if chunks.as_ref().is_some_and(|c| c.unchanged(&span)) {
                if let Some(first) = run.take() {
                    bytes += self.copy((first * PAGE).max(from), (span.start * PAGE).min(to));
                }
                continue;
            }
            let mut all_fresh = true;
            for page in span.clone() {
                while writes.peek().is_some_and(|w| w.0 < page) {
                    writes.next();
                }
                let write = match writes.peek() {
                    Some(&&(p, w)) if p == page => {
                        writes.next();
                        w
                    }
                    _ => 0,
                };
                let at = &mut copied[page - base];
                if *at == 0 || write > *at {
                    #[cfg(feature = "diagnostics")]
                    {
                        let (x, y) = ((page * PAGE).max(from), ((page + 1) * PAGE).min(to));
                        crate::regions::why(
                            x,
                            y,
                            if *at == 0 {
                                crate::regions::Why::First
                            } else {
                                crate::regions::Why::Written
                            },
                        );
                        crate::askwhy::said(y - x);
                    }
                    // A page only partly in the range is copied in part: it
                    // stays stale for the rest.
                    if (page * PAGE).max(start) >= from && ((page + 1) * PAGE).min(end) <= to {
                        *at = now;
                    }
                    all_fresh &= cold_skip::fresh(*at, write);
                    run.get_or_insert(page);
                } else {
                    all_fresh &= cold_skip::fresh(*at, write);
                    if let Some(first) = run.take() {
                        bytes += self.copy((first * PAGE).max(from), (page * PAGE).min(to));
                    }
                }
            }
            if let Some(chunks) = chunks.as_mut() {
                chunks.walked(&span, all_fresh);
            }
        }
        // Cut to the range: next to it shaders may be writing the copy.
        if let Some(first) = run {
            bytes += self.copy((first * PAGE).max(from), ((last + 1) * PAGE).min(to));
        }
        bytes
    }

    /// Notes that the copy's bytes may be others than at the last overlay
    /// ([`taken_overlays`]).
    pub(crate) fn bytes_changed(&self) {
        if self.window || self.taken {
            self.changed.store(true, Ordering::Release);
        }
    }

    /// Copies title memory `[from, to)`, cut to the buffer, into the copy.
    fn copy(&self, from: usize, to: usize) -> usize {
        let (start, end) = (self.start as usize, (self.start + self.len) as usize);
        let (from, to) = (from.max(start), to.min(end));
        #[cfg(feature = "diagnostics")]
        if from < to {
            crate::regions::read(from, to);
        }
        // SAFETY: inside the mapping (`from` and `to` are within the buffer).
        let at = unsafe { self.data.add(from - start) };
        if self.window && crate::regions::touches_taken(from, to - from) {
            // Views kept from before ask for nothing anew: noted here too, so
            // that the buffers' bytes go over these at the next submission.
            let mut noted = REFRESHED.lock().unwrap_or_else(|e| e.into_inner());
            note_refreshed(&mut noted, (self.start, self.len), from as u64, to as u64);
            drop(noted);
            crate::host::copy_title(at, from as *const u8, to - from, false);
        } else {
            crate::host::copy_mapped(at, from as *const u8, to - from, false);
        }
        self.bytes_changed();
        self.card_changed(from - start, to - start);
        to - from
    }

    /// At submission, the ranges of title memory a submission's lists read
    /// through views of the engine's size (`crate::rootsize`), in any
    /// order: each is copied whole ([`Shadow::take_exact`]) but where
    /// shaders of a submission not yet copied back may be writing (those
    /// parts are left as [`Shadow::update`] leaves them), and where final
    /// ranges the copy holds lie (`crate::finals`).
    /// Returns the ranges after joining, the bytes copied and the bytes
    /// left alone under shader writes.
    pub(crate) fn take_exact(&self, ranges: &[(usize, usize)]) -> (usize, usize, usize) {
        if self.owned {
            return (0, 0, 0);
        }
        let ranges = self.cut(ranges);
        let (Some(&(from, _)), Some(&(_, to))) = (ranges.first(), ranges.last()) else {
            return (0, 0, 0);
        };
        let busy = self.busy(from, to);
        let free: Vec<(usize, usize)> = ranges
            .iter()
            .flat_map(|&(lo, hi)| outside(lo, hi, busy.clone()))
            .collect();
        let mut copied = 0;
        for &(lo, hi) in &free {
            // Final ranges there (`crate::finals`): taken once per
            // generation, then left alone.
            let once = |a: usize, b: usize| {
                crate::regions::why(a, b, crate::regions::Why::Final);
                self.copy(a, b)
            };
            let plain =
                match crate::finals::refresh(&self.held, lo, hi, crate::finals::Path::BySize, once)
                {
                    Some((plain, bytes)) => {
                        copied += bytes;
                        plain
                    }
                    None => vec![(lo, hi)],
                };
            for (a, b) in plain {
                crate::regions::why(a, b, crate::regions::Why::BySize);
                copied += self.copy(a, b);
            }
        }
        let asked: usize = ranges.iter().map(|r| r.1 - r.0).sum();
        let free_bytes: usize = free.iter().map(|r| r.1 - r.0).sum();
        (ranges.len(), copied, asked - free_bytes)
    }

    /// `ranges` of title memory cut to the buffer, in order, those that
    /// overlap or touch as one.
    fn cut(&self, ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
        let (start, end) = (self.start as usize, (self.start + self.len) as usize);
        joined(
            ranges
                .iter()
                .map(|&(a, b)| (a.max(start), b.min(end)))
                .filter(|r| r.0 < r.1)
                .collect(),
        )
    }

    /// The ranges shaders of a submission not yet copied back may be
    /// writing, cut to title memory `[from, to)`: what a refresh leaves
    /// alone, as [`Shadow::update`] does.
    fn busy(&self, from: usize, to: usize) -> Vec<(usize, usize)> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|&&(a, e)| a < to && e > from)
            .map(|&(a, e)| (a.max(from), e.min(to)))
            .collect()
    }
}

/// Diagnostics. Nothing here changes a copy or counts as a use of it.
#[cfg(feature = "diagnostics")]
impl Shadow {
    /// Where shaders find the copy: "card" (a card side), "mapped" (the
    /// card's memory the CPU maps), "fed" (the graphics heap fed in the
    /// card's memory),
    /// "pcw" and "pcb" (a window, a title buffer's copy, in the PC's
    /// memory).
    pub(crate) fn placement(&self) -> &'static str {
        if self.pieces {
            "pieces"
        } else if self.uploaded.is_some() {
            "uploaded"
        } else if self.fed {
            "fed"
        } else if self.owned {
            "owned"
        } else if self.card.is_some() {
            "card"
        } else if self.mapped {
            "mapped"
        } else if self.window {
            "pcw"
        } else {
            "pcb"
        }
    }
}

struct Entry<S = Arc<Shadow>> {
    end: u64,
    shadow: Option<S>,
    /// A buffer of the write-combined heap the GPU owns (`crate::wcheap`):
    /// its copy is made in the card's memory, never from title memory.
    taken: bool,
    /// Of such a buffer: title memory holds bytes the CPU wrote (initial
    /// data, a write lock closed) that go up to the copy once it is made.
    upload: bool,
    /// A buffer object of `crate::bufobj`, in its class or not: while in
    /// the class its copy is [`Shadow::uploaded_copy`], made at its first
    /// use; once it has left the class, a mirrored copy.
    object: Option<Arc<crate::bufobj::Object>>,
}

/// Title buffers by (start address, resource), with their copy once made.
/// Read by every lookup ([`find`]) of every recording thread; written where
/// an entry is registered, removed or reclassed, or its copy is made or let
/// go.
static BUFFERS: RwLock<BTreeMap<(u64, usize), Entry>> = RwLock::new(BTreeMap::new());

type Buffers = BTreeMap<(u64, usize), Entry>;

fn buffers() -> std::sync::RwLockReadGuard<'static, Buffers> {
    BUFFERS.read().unwrap_or_else(|e| e.into_inner())
}

fn buffers_mut() -> std::sync::RwLockWriteGuard<'static, Buffers> {
    let map = BUFFERS.write().unwrap_or_else(|e| e.into_inner());
    // Under the lock, before anything changes: an answer a thread kept
    // ([`Kept`]) is given no more.
    OPENED.fetch_add(1, Ordering::Release);
    map
}

/// How often the table of title buffers was opened for a change
/// ([`buffers_mut`]).
static OPENED: AtomicU64 = AtomicU64::new(0);

/// An answer of [`lookup`] a thread keeps: while the table is as it was
/// (`opened`), every ask `[address, end)` with `from <= address < until` and
/// `end <= self.end` finds the same buffer, whose copy is `copy`, the fed
/// heap's.
///
/// The answer holds the copy (`copy`, counted on this thread alone): an ask
/// it answers takes a count of the thread's and writes nothing another
/// thread reads ([`Found`]). A copy the table has let go stays with the
/// thread until its next ask no answer meets ([`found`]): at most [`KEPT`]
/// copies, with a thread that asks no more.
///
/// Why the span answers alike ([`holding_span`]): the buffer that holds an
/// ask is the first, going down from the ask's address among the buffers
/// that start at or below it, that ends at or past the ask's end. From
/// `from` to `until` the buffers that start at or below the address are the
/// same ones in the same order, and those passed over before the holder end
/// at or below `from`, so they hold no ask that begins there.
struct Kept {
    opened: u64,
    from: u64,
    until: u64,
    end: u64,
    copy: std::rc::Rc<Arc<Shadow>>,
}

/// A copy [`found`] gives. One a thread's kept answer gives ([`Kept`]) is
/// counted on that thread alone: taking it and letting it go write nothing
/// the other recording threads read, where a count on the copy itself is
/// one line of memory all of them write at every view made and every
/// address looked up. One that lasts for the run (the fed heap's,
/// `crate::heapfeed::copy_holding`; a large buffer's of pieces,
/// `crate::pieces::answer`) is named with no count at all.
/// [`Found::shared`] takes the copy's own count, for what outlives the ask
/// or leaves the thread, [`Found::held`] only where the copy may go.
pub(crate) enum Found {
    Kept(std::rc::Rc<Arc<Shadow>>),
    Shared(Arc<Shadow>),
    Lasting(&'static Arc<Shadow>),
}

/// A copy kept past the ask that found it ([`Found::held`]): counted on
/// itself, or one that lasts for the run, with no count to take and give
/// back.
pub(crate) enum Held {
    Counted(Arc<Shadow>),
    Lasting(&'static Arc<Shadow>),
}

impl std::ops::Deref for Held {
    type Target = Arc<Shadow>;

    fn deref(&self) -> &Arc<Shadow> {
        match self {
            Held::Counted(copy) => copy,
            Held::Lasting(copy) => copy,
        }
    }
}

impl std::ops::Deref for Found {
    type Target = Arc<Shadow>;

    fn deref(&self) -> &Arc<Shadow> {
        match self {
            Found::Kept(copy) => copy,
            Found::Shared(copy) => copy,
            Found::Lasting(copy) => copy,
        }
    }
}

impl Found {
    /// The copy, counted on itself.
    pub(crate) fn shared(self) -> Arc<Shadow> {
        match self {
            Found::Kept(copy) => Arc::clone(&copy),
            Found::Shared(copy) => copy,
            Found::Lasting(copy) => Arc::clone(copy),
        }
    }

    /// The copy, for what keeps it.
    pub(crate) fn held(self) -> Held {
        match self {
            // (The fed heap's, most often the one that lasts.)
            Found::Kept(copy) => match crate::heapfeed::lasting(&copy) {
                Some(fed) => Held::Lasting(fed),
                None => Held::Counted(Arc::clone(&copy)),
            },
            Found::Shared(copy) => Held::Counted(copy),
            Found::Lasting(copy) => Held::Lasting(copy),
        }
    }
}

/// Answers a thread keeps at a time.
const KEPT: usize = 4;

thread_local! {
    /// The thread's kept answers and the place of the next one.
    static KEPT_ANSWERS: std::cell::RefCell<(Vec<Kept>, usize)> = const { std::cell::RefCell::new((Vec::new(), 0)) };
}

/// Asks for the fed heap answered by a kept answer, and by the table
/// (diagnostics builds).
#[cfg(feature = "diagnostics")]
static KEPT_ASKS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// [`OPENED`] at the last report.
#[cfg(feature = "diagnostics")]
static OPENED_SEEN: AtomicU64 = AtomicU64::new(0);

/// The diagnostics report's line of [`KEPT_ASKS`] and [`LOST`].
#[cfg(feature = "diagnostics")]
pub(crate) fn kept_report(frames: f64) {
    let n = |k: usize| KEPT_ASKS[k].swap(0, Ordering::Relaxed) as f64 / frames;
    let opened = OPENED.load(Ordering::Relaxed);
    tracing::debug!(
        "the fed heap's copy found by address per frame: {:.0} by an answer the thread kept, {:.0} by the table \
         of title buffers; the table opened for a change {:.1} times a frame; copies made and let go, another \
         thread's stored first or the buffer changed, {:.2} a frame",
        n(0),
        n(1),
        opened.abs_diff(OPENED_SEEN.swap(opened, Ordering::Relaxed)) as f64 / frames,
        LOST.swap(0, Ordering::Relaxed) as f64 / frames
    );
}

/// `f` of the copy a kept answer of the calling thread gives for `[address,
/// end)`, if one does.
fn kept<R>(address: u64, end: u64, f: impl FnOnce(&std::rc::Rc<Arc<Shadow>>) -> R) -> Option<R> {
    let opened = OPENED.load(Ordering::Acquire);
    KEPT_ANSWERS.with_borrow(|(kept, _)| {
        kept.iter()
            .find(|k| k.opened == opened && k.from <= address && address < k.until && end <= k.end)
            .map(|k| f(&k.copy))
    })
}

/// The calling thread keeps `answer`, and lets go the answers the table's
/// change has ended, with their copies; with none ended and no place free,
/// in the place of the oldest.
fn keep(answer: Kept) {
    KEPT_ANSWERS.with_borrow_mut(|(kept, next)| {
        kept.retain(|k| k.opened == answer.opened);
        if kept.len() < KEPT {
            kept.push(answer);
        } else {
            *next %= KEPT;
            kept[*next] = answer;
            *next = (*next + 1) % KEPT;
        }
    });
}

fn insert_entry<S>(
    map: &mut BTreeMap<(u64, usize), Entry<S>>,
    key: (u64, usize),
    entry: Entry<S>,
    told: &mut u64,
    stale: &mut Vec<S>,
) {
    if let Some(old) = map.insert(key, entry) {
        *told = (*told).max(old.end);
        stale.extend(old.shadow);
    }
}

fn unregister_from<'a, S: 'a>(
    lock: impl FnOnce() -> std::sync::RwLockWriteGuard<'a, BTreeMap<(u64, usize), Entry<S>>>,
    resource: usize,
    start: u64,
    on_change: impl FnOnce(u64, u64),
    retire: impl FnOnce(S),
) {
    let gone = {
        let mut map = lock();
        // Another buffer or a window answers for its range from now on (told
        // under the lock).
        map.remove(&(start, resource)).and_then(|entry| {
            on_change(start, entry.end);
            entry.shadow
        })
    };
    if let Some(shadow) = gone {
        retire(shadow);
    }
}

/// The title released it; lists that still hold its copy keep it alive, and
/// any copy still stored in the table is retired outside `BUFFERS.write()`.
pub(crate) fn unregister(resource: usize, start: u64) {
    unregister_from(
        buffers_mut,
        resource,
        start,
        crate::descriptor::stage::changed,
        crate::host::retire,
    );
}

/// The title buffer holding `address`, as (start, length), without making
/// its copy (diagnostics: which buffer a dropped program's root view names).
#[cfg(feature = "diagnostics")]
pub(crate) fn extent(address: u64) -> Option<(u64, u64)> {
    buffers()
        .range(..=(address, usize::MAX))
        .rev()
        .take(64)
        .find(|(_, e)| e.end > address)
        .map(|(k, e)| (k.0, e.end - k.0))
}

/// The copy of the innermost title buffer holding `[address, address +
/// len)`, made on first use. A `len` of 0 or 1 is an ask without a length
/// (a root view: the caller reads on to the copy's end).
#[track_caller]
pub(crate) fn find(address: u64, len: u64) -> Option<Arc<Shadow>> {
    found(address, len).map(Found::shared)
}

/// [`find`], with the copy as the calling thread has it ([`Found`]): for an
/// ask that uses the copy and lets it go.
#[track_caller]
pub(crate) fn found(address: u64, len: u64) -> Option<Found> {
    let end = address.checked_add(len.max(1))?;
    // A piece's address (`crate::pieces`): its buffer's host copy object.
    if crate::pieces::holds(address, len) {
        return crate::pieces::answer(address);
    }
    // An address of the streaming allocator's arena reaching the card with
    // no piece: answered as any title memory, and counted with its asker.
    #[cfg(feature = "diagnostics")]
    if crate::pager::in_arena(address as usize, 1) {
        crate::pieces::arena_asked(address, std::panic::Location::caller());
    }
    // The fed heap, asked about by the thread before, the table as it was
    // then: the same copy, with no lock taken.
    if let Some(copy) = kept(address, end, std::rc::Rc::clone) {
        #[cfg(feature = "diagnostics")]
        KEPT_ASKS[0].fetch_add(1, Ordering::Relaxed);
        return Some(Found::Kept(copy));
    }
    // Not answered: the answers the table's change has ended go, with
    // their copies, whatever this ask finds.
    let opened = OPENED.load(Ordering::Acquire);
    KEPT_ANSWERS.with_borrow_mut(|(kept, _)| {
        if kept.iter().any(|k| k.opened != opened) {
            kept.retain(|k| k.opened == opened);
        }
    });
    lookup(address, len, end).map(Found::Shared)
}

/// The first 64 KiB of the address space: never mapped on Windows (nor
/// under Wine), and no title memory on the console.
///
/// An ask for title memory there outside any buffer gets no copy, nor an
/// ask outside buffers whose window would begin there (`loose`): the caller
/// then does what it does for memory with no copy (a view is left null, a
/// vertex buffer unbound, an indexed draw dropped), and a root constant
/// buffer or shader resource view there is bound to a buffer of zeros
/// (`crate::draw`, [`zeros`]): what a null view reads. Such an ask would
/// otherwise make the 4 MiB window at 0, whose bytes are whatever the host
/// has from 0x10000 on (on Wine a thread's stack, read through its guard
/// page).
///
/// One run: the window at 0 refreshed 0.4-3.1 times a frame, each time all
/// 4 MiB from 0 (1.6-13 MB a frame, 1-45 ms): only a root shader
/// resource view brings a copy up to date from its address to the copy's
/// end (`crate::draw`'s `root_view`), so that is a root view at address 0.
/// The asks the diagnostics named were at 0 (lengths 0, 1, 32, 80, 96 and
/// 480), at 2 (480) and at 7 (48).
const NULL_PAGE: u64 = 0x1_0000;

/// Asks for a copy of memory in the first 64 KiB outside any buffer since
/// the start.
pub(crate) static NULL_ASKS: AtomicU64 = AtomicU64::new(0);

/// Whether `address` lies in the first 64 KiB, where nothing is mapped.
pub(crate) fn in_null_page(address: u64) -> bool {
    address < NULL_PAGE
}

/// A buffer of zeros of 64 KiB, made once, that nothing writes: what a
/// root view at a null address reads ([`NULL_PAGE`]). Its GPU address,
/// or `None` if it could not be made.
pub(crate) fn zeros() -> Option<u64> {
    zeros_buffer().map(|z| z.1)
}

/// The buffer of [`zeros`] (64 KiB) and its GPU address.
pub(crate) fn zeros_buffer() -> Option<&'static (ID3D12Resource, u64)> {
    static ZEROS: std::sync::OnceLock<Option<(ID3D12Resource, u64)>> = std::sync::OnceLock::new();
    ZEROS
        .get_or_init(|| {
            // A committed resource starts zeroed.
            let (buffer, _) = host()?.shared_buffer(crate::hostmem::Pool::Copies, NULL_PAGE)?;
            crate::host::name(&buffer, || "zeros for views at a null address".into());
            // SAFETY: a live buffer.
            let gpu = unsafe { buffer.GetGPUVirtualAddress() };
            Some((buffer, gpu))
        })
        .as_ref()
}

/// Diagnostics: asks in the first 64 KiB outside any buffer, by where in
/// our code they were made (`std::panic::Location` of the caller of
/// `find`; s1's backtraces had no symbols): the first of each
/// place said with its address and length, then every power of two.
#[cfg(feature = "diagnostics")]
fn say_null_ask(address: u64, len: u64, at: &'static std::panic::Location<'static>) {
    static SAID: Mutex<Vec<(&'static std::panic::Location<'static>, u64)>> = Mutex::new(Vec::new());
    let times = {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        match said.iter_mut().find(|s| s.0 == at) {
            Some(s) => {
                s.1 += 1;
                s.1
            }
            None => {
                said.push((at, 1));
                1
            }
        }
    };
    if !times.is_power_of_two() {
        return;
    }
    tracing::warn!(
        address = format_args!("{address:#x}"),
        len,
        times,
        asked_at = %at,
        "host copy: of title memory asked for in the first 64 KiB, or outside buffers where its window would begin there, \
         none is made"
    );
}

/// The innermost title buffer holding `[address, end)`: as [`lookup`]
/// finds it, among the 64 that start at or below `address`.
fn holding(map: &Buffers, address: u64, end: u64) -> Option<(u64, usize)> {
    map.range(..=(address, usize::MAX))
        .rev()
        .take(64)
        .find(|(_, e)| e.end >= end)
        .map(|(k, _)| *k)
}

/// The outermost registered title buffer of the graphics heap that holds
/// the buffer `key`, as `[start, end)`: the heap's own title buffer (the
/// title's resource over its transient pool, frame heaps and pools), inside
/// which every other buffer of the heap lies. `None` if `key` is not in the
/// graphics heap.
fn heap_buffer(map: &Buffers, key: (u64, usize)) -> Option<(u64, u64)> {
    let end = map.get(&key)?.end;
    if !crate::regions::in_graphics_heap(key.0 as usize, end as usize) {
        return None;
    }
    map.range(..=(key.0, usize::MAX))
        .filter(|(k, e)| {
            e.end >= end && crate::regions::in_graphics_heap(k.0 as usize, e.end as usize)
        })
        .map(|(k, e)| (k.0, e.end))
        .min_by_key(|&(start, end)| (start, std::cmp::Reverse(end)))
}

/// [`holding`], with the span of addresses whose asks ending at or below
/// the holder's end find the same holder while the table is as it is
/// ([`Kept`]): from the start of the first buffer at or below `address`, or
/// the furthest end of the buffers passed over if that is higher, up to the
/// start of the next buffer above `address`.
fn holding_span(map: &Buffers, address: u64, end: u64) -> Option<((u64, usize), u64, u64)> {
    let mut from = None;
    let mut passed = 0;
    for (k, e) in map.range(..=(address, usize::MAX)).rev().take(64) {
        let from = *from.get_or_insert(k.0);
        if e.end >= end {
            let until = map
                .range((
                    std::ops::Bound::Excluded((address, usize::MAX)),
                    std::ops::Bound::Unbounded,
                ))
                .next()
                .map_or(u64::MAX, |(k, _)| k.0);
            return Some((*k, from.max(passed), until));
        }
        passed = passed.max(e.end);
    }
    None
}

/// The bytes from `base` a buffer view described as `[base, base + width)`
/// is found by, the view's elements ending at `read_end`: `width`, or the
/// size of the buffer registered at `base` where the description pads it.
///
/// The title describes the placed views of its vertex and index buffers
/// with the buffer's count x stride rounded up to 16 B
/// (`desc_create_buffer_srv_r16_q` 0x1415E6C70, `desc_create_buffer_srv_raw_q`
/// 0x144EC5A70; `gbuf_create_resource` 0x14006DC20 sizes their API resource
/// so too), while their memory is count x stride, allocated on 16 B, and
/// such a buffer with no API resource is registered with count x stride
/// (`crate::bufobj`). The view's elements end inside count x stride; the 4
/// to 12 bytes past it are the allocation's alignment. Found by the padded
/// width, no registered buffer held the view and the lookup made a window
/// outside buffers over it. So when
/// no registered buffer holds `[base, base + width)`, `width` is the
/// longest buffer at `base` rounded up to 16 B and the view's elements end
/// inside that buffer, the view is that buffer's.
pub(crate) fn view_extent(base: u64, width: u64, read_end: u64) -> u64 {
    if width == 0 || !width.is_multiple_of(16) {
        return width;
    }
    let Some(end) = base.checked_add(width) else {
        return width;
    };
    // (A kept answer: a registered buffer holds it.)
    if kept(base, end, |_| ()).is_some() {
        return width;
    }
    let map = buffers();
    if holding(&map, base, end).is_some() {
        return width;
    }
    let Some((_, entry)) = map
        .range((base, 0)..=(base, usize::MAX))
        .max_by_key(|(_, e)| e.end)
    else {
        return width;
    };
    let len = entry.end - base;
    let padded = len.next_multiple_of(16) == width;
    let inside = read_end <= entry.end;
    #[cfg(feature = "diagnostics")]
    {
        // Another buffer registered in the bytes the cut leaves out: they
        // would not be the allocation's alignment (must be 0).
        let tail_held = map.range((entry.end, 0)..(end, 0)).next().is_some();
        let chain = entry.object.as_ref().map(|o| o.chain());
        drop(map);
        padded::seen(base, len, width, padded, inside, tail_held, chain);
    }
    if padded && inside { len } else { width }
}

/// Diagnostics of [`view_extent`] and of the windows outside buffers in the
/// two heaps.
#[cfg(feature = "diagnostics")]
mod padded;

/// Diagnostics: the frame line of [`view_extent`] and of the windows
/// outside buffers in the two heaps.
#[cfg(feature = "diagnostics")]
pub(crate) fn padded_report(frames: f64) {
    padded::report(frames);
}

/// Diagnostics: the windows outside buffers alive whose lowest ask lies in
/// the two heaps, and their bytes.
#[cfg(feature = "diagnostics")]
fn windows_in_heaps() -> (u64, u64) {
    let loose = LOOSE.lock().unwrap_or_else(|e| e.into_inner());
    loose
        .values()
        .filter(|s| crate::bufobj::counts_miss(s.asked[0].load(Ordering::Relaxed) as usize))
        .fold((0, 0), |(n, bytes), s| (n + 1, bytes + s.len))
}

/// Small copies asked for this frame, by placement ([`SMALL`]).
fn note_small(shadow: &Shadow) {
    if !shadow.owned && !shadow.mapped && shadow.len.next_multiple_of(1 << 16) < CARD_LEAST {
        // Read first: most asks find it noted (a store each time made
        // every binding thread write the copy's line).
        let frame = crate::frame::current();
        if shadow.seen.load(Ordering::Relaxed) != frame
            && shadow.seen.swap(frame, Ordering::Relaxed) != frame
        {
            SMALL[if shadow.card.is_some() { 1 } else { 2 }].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// How [`lookup`] makes a title buffer's copy: decided under the table's
/// read lock, made with no lock held.
enum Plan {
    /// A buffer object in its class (`crate::bufobj`): its copy
    /// ([`Shadow::uploaded_copy`]), to which title memory's bytes go up
    /// ahead of the next submission.
    Uploaded(Arc<crate::bufobj::Object>),
    /// Memory the GPU owns (`crate::regions::owned`): a copy in the card's
    /// memory and nothing else ([`Shadow::owned_copy`]).
    Owned,
    /// The title's graphics heap while it is fed (`crate::heapfeed`): the
    /// fed heap's copy, which the heap's title buffer `[.0, .1)` is made
    /// and filled as if it is not yet ([`fed_for`]).
    Fed(u64, u64),
    /// Any other title memory: a copy of its own ([`mirrored`]).
    Mirrored,
}

/// What [`lookup`] read of a table entry when it decided its [`Plan`]:
/// the copy made is stored only in an entry that is still so.
struct Seen {
    end: u64,
    taken: bool,
    object: Option<Arc<crate::bufobj::Object>>,
    in_class: bool,
}

impl Seen {
    fn of(entry: &Entry) -> Seen {
        Seen {
            end: entry.end,
            taken: entry.taken,
            object: entry.object.clone(),
            in_class: entry.object.as_ref().is_some_and(|o| o.in_class()),
        }
    }

    fn holds(&self, entry: &Entry) -> bool {
        entry.end == self.end
            && entry.taken == self.taken
            && match (&entry.object, &self.object) {
                (None, None) => true,
                (Some(now), Some(then)) => {
                    Arc::ptr_eq(now, then) && now.in_class() == self.in_class
                }
                _ => false,
            }
    }
}

/// Copies [`lookup`] made and let go because another thread stored one
/// first, or the entry changed meanwhile (diagnostics builds, for
/// [`kept_report`]).
#[cfg(feature = "diagnostics")]
static LOST: AtomicU64 = AtomicU64::new(0);

/// [`found`] by the table of title buffers.
///
/// The table's lock protects the table; the host's calls that make a copy
/// are made with no lock of the table held, since every recording thread's
/// find waits for its write lock. So an ask that finds no copy decides what
/// to make under the read lock ([`Plan`], [`Seen`]), makes it with no lock
/// held, and stores it under the write lock with the entry looked up again:
/// if the buffer that holds the ask, its end or its class changed
/// meanwhile, it starts over; if another thread stored a usable copy
/// first, that one is the answer. A copy made and not stored is dropped
/// with the table let go; no submission named it, so it is not retired.
/// What its making counted (the host's account of its memory, the copies
/// alive, the bytes of copies in the card's memory, the small copies) its
/// drop takes back (`impl Drop for Shadow`).
#[track_caller]
fn lookup(address: u64, len: u64, end: u64) -> Option<Arc<Shadow>> {
    // Upload memory made for a copy's first upload ([`first_sends`]),
    // carried to the next try. Declared before the table's guards: what is
    // left of it is dropped after they are let go.
    let mut upload: Option<crate::staging::Made> = None;
    'ask: loop {
        // Most asks find the buffer's copy made and its class as it was:
        // under the read lock, which all recording threads share. Else what
        // to make is decided there.
        let (key, seen, plan) = {
            let map = buffers();
            let Some((key, from, until)) = holding_span(&map, address, end) else {
                return missed(map, address, end, len);
            };
            let entry = &map[&key];
            if let Some(shadow) = &entry.shadow {
                // The fed heap, which is no buffer object's: its copy stands
                // until the table is opened, and the thread keeps the answer
                // (under the read lock: the count is the table's as read).
                if entry.object.is_none() && shadow.fed {
                    #[cfg(feature = "diagnostics")]
                    KEPT_ASKS[1].fetch_add(1, Ordering::Relaxed);
                    keep(Kept {
                        opened: OPENED.load(Ordering::Acquire),
                        from,
                        until,
                        end: entry.end,
                        copy: std::rc::Rc::new(shadow.clone()),
                    });
                }
                match &entry.object {
                    // A buffer object in its class: its copy as made.
                    Some(object) if object.in_class() => return Some(shadow.clone()),
                    // One that left its class: once its uploaded copy is
                    // replaced (below), the mirrored copy.
                    Some(_) if shadow.uploaded.is_some() => {}
                    _ => {
                        note_small(shadow);
                        return Some(shadow.clone());
                    }
                }
            }
            let bytes = entry.end - key.0;
            let plan = match &entry.object {
                // A buffer object in its class: its copy is made at its first
                // use, and title memory's bytes go up to it ahead of the next
                // submission. Once it has left the class: its copy goes (the
                // lists and views holding it keep it) and another is made as
                // for any title buffer.
                Some(object) if object.in_class() => Plan::Uploaded(object.clone()),
                _ if crate::regions::owned(key.0 as usize, bytes as usize) => Plan::Owned,
                // The title's graphics heap, whatever the size: fed in the
                // card's memory, another title buffer inside it sharing its
                // copy. While the card buffer is not yet made, the heap's own
                // title buffer is what is fed, whichever buffer of the heap is
                // asked for first ([`heap_buffer`]).
                _ if crate::regions::in_graphics_heap(key.0 as usize, (key.0 + bytes) as usize)
                    && crate::heapfeed::feeding(key.0, bytes) =>
                {
                    let heap = if crate::heapfeed::on() && !crate::heapfeed::made() {
                        heap_buffer(&map, key)
                    } else {
                        None
                    };
                    let (from, to) = heap.unwrap_or((key.0, key.0 + bytes));
                    Plan::Fed(from, to)
                }
                _ => Plan::Mirrored,
            };
            (key, Seen::of(entry), plan)
        };
        let bytes = seen.end - key.0;
        // Made with no lock held.
        let copy = match plan {
            Plan::Uploaded(object) => Arc::new(Shadow::uploaded_copy(object)?),
            Plan::Owned => Arc::new(Shadow::owned_copy(key.0, bytes, false)?),
            Plan::Fed(from, to) => match fed_for(key.0, bytes, from, to) {
                Some(fed) => fed,
                None => Arc::new(mirrored(key.0, bytes)?),
            },
            Plan::Mirrored => Arc::new(mirrored(key.0, bytes)?),
        };
        // Whether no upload memory could be made for its first upload: it
        // is stored without one.
        let mut no_memory = false;
        // Stored under the write lock, the entry found again.
        loop {
            let mut map = buffers_mut();
            let entry = match holding(&map, address, end) {
                Some(k) if k == key => map.get_mut(&key).filter(|e| seen.holds(e)),
                _ => None,
            };
            let Some(entry) = entry else {
                drop(map);
                lost(copy);
                continue 'ask;
            };
            // An uploaded copy of a buffer object that left its class is
            // replaced; any other copy another thread stored is the answer.
            let stale =
                !seen.in_class && entry.shadow.as_ref().is_some_and(|s| s.uploaded.is_some());
            if !stale && let Some(shadow) = &entry.shadow {
                let shadow = shadow.clone();
                drop(map);
                lost(copy);
                note_small(&shadow);
                return Some(shadow);
            }
            // A taken buffer whose title memory holds bytes the CPU wrote
            // (read here: a close may have said so since the plan) and a
            // buffer object: their bytes go up once, ahead of the next
            // submission, queued before another thread can find the copy
            // ([`first_sends`]).
            let first = copy.uploaded.is_some() || (entry.taken && entry.upload && copy.taken);
            let sends = if first && !no_memory {
                match first_sends(copy.first_upload(), &mut upload) {
                    Ok(sends) => Some(sends),
                    Err(want) => {
                        // Nothing stored: both locks let go while it is made.
                        drop(map);
                        drop(upload.take());
                        match want.make() {
                            Some(made) => upload = Some(made),
                            None => no_memory = true,
                        }
                        continue;
                    }
                }
            } else {
                None
            };
            if let Some(object) = &copy.uploaded {
                object.first_use();
            }
            if let Some(rb) = &copy.readback {
                rb.copy_made(&copy);
            }
            if first && copy.uploaded.is_none() {
                entry.upload = false;
            }
            let old = if stale { entry.shadow.take() } else { None };
            if old.is_some() {
                crate::descriptor::stage::changed(key.0, entry.end);
            }
            entry.shadow = Some(copy.clone());
            drop(map);
            match sends {
                Some((sends, piece)) => {
                    owned_upload_held(sends, piece, &copy, Upload::First, (0, copy.len))
                }
                None if first => no_upload(&copy),
                None => {}
            }
            if let Some(old) = old {
                crate::host::retire(old);
            }
            if copy.card.is_some() {
                CARDED
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(Arc::downgrade(&copy));
            }
            note_small(&copy);
            return Some(copy);
        }
    }
}

/// A copy [`lookup`] made and did not store, let go with no lock of the
/// table held (counted, diagnostics builds). The fed heap's copy is not
/// lost: the feed holds it.
fn lost(copy: Arc<Shadow>) {
    #[cfg(feature = "diagnostics")]
    if !copy.fed {
        LOST.fetch_add(1, Ordering::Relaxed);
    }
    drop(copy);
}

/// The fed heap's copy for the title buffer `[start, start + len)` of the
/// graphics heap, made and filled if it is not yet (`crate::heapfeed`
/// [`fill`](crate::heapfeed::fill)) as the copy of the heap's title buffer
/// `[from, to)`. `None` where the heap is not fed, or the card buffer is
/// made and does not hold the buffer: the buffer then has a copy of its own.
///
/// Made with no lock of the table held, under a lock of its own: it is made
/// once a run, and two threads would each make a card buffer of the heap's
/// size and the upload memory of its first fill.
fn fed_for(start: u64, len: u64, from: u64, to: u64) -> Option<Arc<Shadow>> {
    static MAKING: Mutex<()> = Mutex::new(());
    let making = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    if !crate::heapfeed::feeding(start, len) {
        return None;
    }
    if let Some(fed) = crate::heapfeed::holding(start, len) {
        return Some(fed);
    }
    if crate::heapfeed::made() {
        crate::heapfeed::beside(start, len);
        return None;
    }
    let fed = Shadow::fed_copy(from, to - from).map(Arc::new);
    if let Some(fed) = &fed
        && crate::heapfeed::fill(fed)
    {
        return Some(fed.clone());
    }
    let filled = crate::heapfeed::holding(start, len);
    if filled.is_none() {
        crate::heapfeed::refused(
            start,
            len,
            "its card buffer, or upload memory for its first fill, could not be made",
        );
    }
    // What was made and not filled goes with the lock let go.
    drop(making);
    drop(fed);
    filled
}

/// A mirrored copy of the title buffer `[start, start + len)`: a buffer in
/// the PC's memory of its size on 64 KiB (views ending in the buffer's last
/// 256 bytes fit; shaders write some buffers, so not upload memory), and,
/// for a big one with `cards`, a buffer in the card's memory that shaders
/// see, the one in the PC's memory then the CPU's side ([`card_for`]).
fn mirrored(start: u64, len: u64) -> Option<Shadow> {
    let size = len.next_multiple_of(1 << 16);
    let (buffer, data) = host()?.shared_buffer(crate::hostmem::Pool::Copies, size)?;
    crate::host::name(&buffer, || format!("title buffer {start:#x}+{len:#x}"));
    let (buffer, card) = match card_for(size) {
        Some(on_card) => {
            crate::host::name(&on_card, || {
                format!("title buffer {start:#x}+{len:#x} on the card")
            });
            tracing::debug!(
                start = format_args!("{start:#x}"),
                len,
                "host copy: a buffer's is in the card's memory"
            );
            let card = Card {
                staging: buffer,
                before: Mutex::default(),
                dirty: Mutex::default(),
                sent: Mutex::default(),
                size,
            };
            (on_card, Some(card))
        }
        None => (buffer, None),
    };
    // SAFETY: a live buffer.
    let gpu = unsafe { buffer.GetGPUVirtualAddress() };
    if len >= 16 << 20 {
        tracing::debug!(
            start = format_args!("{start:#x}"),
            len,
            "host copy: a large buffer's made"
        );
    } else {
        tracing::trace!(
            start = format_args!("{start:#x}"),
            len,
            "host copy: a buffer's made"
        );
    }
    let mut shadow = Shadow::new(buffer, data, gpu, start, len);
    // A small one in the PC's memory alone: counted alive until its drop.
    if card.is_none() && size < CARD_LEAST {
        SMALL[0].fetch_add(1, Ordering::Relaxed);
    }
    shadow.card = card;
    Some(shadow)
}

/// An ask that no registered title buffer holds (`map`, the table as the
/// lookup read it, is let go first): no copy in the first 64 KiB, else the
/// window outside buffers ([`loose`]).
#[track_caller]
fn missed<M: std::ops::Deref<Target = Buffers>>(
    map: M,
    address: u64,
    end: u64,
    len: u64,
) -> Option<Arc<Shadow>> {
    // The miss count (`crate::bufobj`): an ask in the two heaps that
    // finds no registered object, and whether it begins inside a
    // registered buffer and ends beyond it.
    #[cfg(feature = "diagnostics")]
    let crossing = crate::bufobj::counts_miss(address as usize).then(|| {
        map.range(..=(address, usize::MAX))
            .rev()
            .take(64)
            .any(|(k, e)| k.0 <= address && e.end > address)
    });
    drop(map);
    // An ask in the first 64 KiB, which nothing maps (one run: a window
    // at 0 refreshed 2.2 times a frame, 15 ms, reaching a thread's
    // stack at 0x10000; a refresh of 0x0+0x20).
    if address < NULL_PAGE {
        #[cfg(feature = "diagnostics")]
        say_null_ask(address, len, std::panic::Location::caller());
        NULL_ASKS.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    #[cfg(feature = "diagnostics")]
    if let Some(crossing) = crossing {
        use crate::bufobj::Miss;
        let what = if crossing {
            Miss::Crossing
        } else {
            Miss::Unknown
        };
        crate::bufobj::missed(
            address as usize,
            (end - address) as usize,
            std::panic::Location::caller(),
            what,
        );
    }
    loose(address, end, len <= 1)
}

/// Titles also use memory outside any buffer object as GPU memory (
/// the title's interface vertices, from its own allocator). Such memory
/// gets copies of the aligned windows it touches.
/// A window nothing names any more is let go ([`let_go_idle`]).
/// shortcut: a window is 4 MiB however little of it is read (the memory
/// line says how much was ever asked for, and how much was ever copied):
/// 803 windows held 3.3 GB in one run's gameplay, and all that was ever
/// asked for in them lay within 1.6 GB; of one run's 3,236 MB of windows,
/// 1,988 MB were ever copied, and 513 of its 782 windows (2,052 MB) were
/// asked for without a length, a root view that reads from its address to
/// the window's end. Cut on a 256 KiB grid, windows of draws that
/// bound different ranges of the same memory each copied their range: 350
/// MB copied per frame against 120 MB, 7,087 write-watch askings against
/// 2,600, and 5,263 windows (4.5 GB) let go in two minutes against 393 in
/// a whole run.
const WINDOW: u64 = 4 << 20;

/// The window (start, bytes) of title memory for an ask of `[address,
/// end)` on a grid of `grid` bytes.
fn window_of(address: u64, end: u64, grid: u64) -> (u64, u64) {
    let start = address & !(grid - 1);
    (start, end.next_multiple_of(grid) - start)
}

/// For the memory line: the bytes of title memory the windows alive lie
/// over (each byte once), beside the windows' own bytes in
/// [`memory`]: the difference is memory that is in more than one window,
/// which is copied once for each.
#[cfg(feature = "diagnostics")]
pub(crate) fn window_cover() -> u64 {
    let loose = LOOSE.lock().unwrap_or_else(|e| e.into_inner());
    cover(loose.keys().copied())
}

/// The bytes `windows` (start, bytes; in order of start) lie over, each
/// byte once.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
fn cover(windows: impl Iterator<Item = (u64, u64)>) -> u64 {
    let (mut covered, mut reached) = (0, 0);
    for (start, bytes) in windows {
        let end = start + bytes;
        if end > reached {
            covered += end - start.max(reached);
            reached = end;
        }
    }
    covered
}

/// An ask through a window that reaches a taken buffer (`crate::wcheap`):
/// there the window's copy holds title memory's bytes, older than the
/// GPU's. The next submission copies the buffer's bytes over them, and each
/// later one ahead of which either side changed ([`taken_overlays`]).
struct Reach {
    window: std::sync::Weak<Shadow>,
    /// The title memory asked about, all asks of the window joined.
    at: u64,
    end: u64,
    /// The frame of the last such ask.
    frame: u64,
}

static REACHING: Mutex<Vec<Reach>> = Mutex::new(Vec::new());

/// Frames without a new ask after which a window is no longer copied into.
const REACH_FRAMES: u64 = 600;

fn reaching(window: &Arc<Shadow>, at: u64, bytes: u64) {
    let (end, frame) = (at.saturating_add(bytes), crate::frame::current());
    let mut all = REACHING.lock().unwrap_or_else(|e| e.into_inner());
    let weak = Arc::downgrade(window);
    match all.iter_mut().find(|r| r.window.ptr_eq(&weak)) {
        Some(r) => {
            // More of the window is asked: that part was never copied over.
            if at < r.at || end > r.end {
                window.bytes_changed();
            }
            (r.at, r.end, r.frame) = (r.at.min(at), r.end.max(end), frame);
        }
        None => {
            window.bytes_changed();
            all.push(Reach {
                window: weak,
                at,
                end,
                frame,
            });
        }
    }
    REACHED.store(true, Ordering::Release);
}

/// Windows whose copies took title memory's bytes over a taken buffer since
/// the last submission looked ([`Shadow::copy`]): the window's (start,
/// bytes), and from where to where, all such copies of it joined.
static REFRESHED: Mutex<Vec<Refreshed>> = Mutex::new(Vec::new());

type Refreshed = ((u64, u64), u64, u64);

fn note_refreshed(noted: &mut Vec<Refreshed>, window: (u64, u64), from: u64, to: u64) {
    match noted.iter_mut().find(|r| r.0 == window) {
        Some(r) => (r.1, r.2) = (r.1.min(from), r.2.max(to)),
        None => noted.push((window, from, to)),
    }
}

/// [`REFRESHED`] taken as asks that reach a taken buffer ([`reaching`]).
/// A window let go since is left out.
fn refreshed_reach() {
    let noted = std::mem::take(&mut *REFRESHED.lock().unwrap_or_else(|e| e.into_inner()));
    for (window, from, to) in noted {
        let shadow = LOOSE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&window)
            .cloned();
        if let Some(shadow) = shadow {
            reaching(&shadow, from, to - from);
        }
    }
}

/// Whether [`REACHING`] holds any window.
static REACHED: AtomicBool = AtomicBool::new(false);

/// Whether a submission has windows to look at: with none, nothing notes
/// which taken buffers its lists name (a window met later is copied over
/// whole at first).
pub(crate) fn windows_reach_taken() -> bool {
    REACHED.load(Ordering::Acquire)
}

/// Taken buffers' bytes copied over windows since the last frame-rate line:
/// copies, bytes, and copies not made as neither side had changed.
pub(crate) static OVERLAID: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Where the taken buffer `[taken, taken + taken_len)` shows in what was
/// asked (`[at, end)`) of the window `[window, window + window_len)`: the
/// offset in the window's copy, the offset in the buffer's, and the bytes.
fn overlay_span(
    (at, end): (u64, u64),
    (window, window_len): (u64, u64),
    (taken, taken_len): (u64, u64),
) -> Option<(u64, u64, u64)> {
    let from = at.max(window).max(taken);
    let to = end
        .min(window.saturating_add(window_len))
        .min(taken.saturating_add(taken_len));
    (from < to).then(|| (from - window, from - taken, to - from))
}

/// One copy from a taken buffer's host copy into a window's.
pub(crate) struct Overlay {
    pub(crate) window: Arc<Shadow>,
    pub(crate) taken: Arc<Shadow>,
    pub(crate) to: u64,
    pub(crate) from: u64,
    pub(crate) len: u64,
}

/// The copies the next submission makes ahead of its lists: those whose
/// window was refreshed, or whose taken buffer the card or an upload may
/// have written, since the last. A taken buffer with no host copy yet has
/// nothing of the GPU's to show.
pub(crate) fn taken_overlays() -> Vec<Overlay> {
    refreshed_reach();
    let now = crate::frame::current();
    let asked: Vec<(Arc<Shadow>, u64, u64, bool)> = {
        let mut all = REACHING.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|r| r.window.strong_count() > 0 && now.saturating_sub(r.frame) <= REACH_FRAMES);
        REACHED.store(!all.is_empty(), Ordering::Release);
        all.iter()
            .filter_map(|r| {
                let window = r.window.upgrade()?;
                // Under the lock, as `reaching` notes a wider ask under it.
                let changed = window.changed.swap(false, Ordering::AcqRel);
                Some((window, r.at, r.end, changed))
            })
            .collect()
    };
    let mut out = Vec::new();
    // Taken buffers looked at, and whether each had changed: one may show
    // in several windows.
    let mut seen: Vec<(u64, bool)> = Vec::new();
    for (window, at, end, window_changed) in asked {
        // Shaders of a submission not landed may be writing the window.
        let writing = window.writes_pending();
        if writing {
            // And once more when they have landed.
            window.bytes_changed();
        }
        let window_changed = window_changed || writing;
        for start in crate::regions::taken_meeting(at as usize, (end - at) as usize) {
            let start = start as u64;
            let taken = buffers()
                .range((start, 0)..=(start, usize::MAX))
                .find_map(|(_, e)| e.shadow.clone().filter(|s| s.taken));
            let Some(taken) = taken else {
                continue;
            };
            let taken_changed = match seen.iter().find(|s| s.0 == taken.id) {
                Some(s) => s.1,
                None => {
                    let changed = taken.changed.swap(false, Ordering::AcqRel);
                    seen.push((taken.id, changed));
                    changed
                }
            };
            if let Some((to, from, len)) =
                overlay_span((at, end), (window.start, window.len), (start, taken.len))
            {
                if !window_changed && !taken_changed {
                    OVERLAID[2].fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                OVERLAID[0].fetch_add(1, Ordering::Relaxed);
                OVERLAID[1].fetch_add(len, Ordering::Relaxed);
                out.push(Overlay {
                    window: window.clone(),
                    taken,
                    to,
                    from,
                    len,
                });
            }
        }
    }
    out
}

/// Copies of title memory outside buffers, by (start, length).
static LOOSE: Mutex<BTreeMap<(u64, u64), Arc<Shadow>>> = Mutex::new(BTreeMap::new());

/// The title memory an ask through a window reads, as (address, bytes):
/// its own range `[address, end)`, or, for an ask without a length (a root
/// view, which reads on to its copy's end), from its address to the
/// window's end.
fn window_reach(address: u64, end: u64, window_end: u64, unsized_ask: bool) -> (u64, u64) {
    let until = if unsized_ask { window_end } else { end };
    (address, until.max(address.saturating_add(1)) - address)
}

#[track_caller]
fn loose(address: u64, end: u64, unsized_ask: bool) -> Option<Arc<Shadow>> {
    let mut map = LOOSE.lock().unwrap_or_else(|e| e.into_inner());
    let (start, len) = window_of(address, end, WINDOW);
    // A window that would begin in the first 64 KiB, for an ask above it
    // ([`NULL_PAGE`]): none either. One run refused every ask below
    // 0x10000 and still had the window at 0 (1.3 refreshes a frame, 5.6 MB,
    // 4.6 ms): an ask at 0x10000 or a little above, outside every buffer,
    // makes the 4 MiB window from 0 all the same. Such asks come from the
    // directory of title memory by address (`crate::memory`), which makes
    // a copy for a 64 KiB page a shader reached by a raw address (the
    // structure builder's stages reached page 0x10000) and asks for the page's start
    // without a length; on Wine 0x10000 holds a thread's stack ("a copy of
    // title memory spans a guard page ... copy=0x0+0x400000 region=0x11000").
    if start < NULL_PAGE {
        drop(map);
        #[cfg(feature = "diagnostics")]
        say_null_ask(address, end - address, std::panic::Location::caller());
        NULL_ASKS.fetch_add(1, Ordering::Relaxed);
        return None;
    }
    // Under the lock, with the handing out: see `let_go_idle`.
    let note = |shadow: &Shadow| {
        crate::host::note_used(&shadow.used);
        shadow.asked[0].fetch_min(address, Ordering::Relaxed);
        shadow.asked[1].fetch_max(end, Ordering::Relaxed);
        if unsized_ask {
            shadow.unsized_asks.fetch_add(1, Ordering::Relaxed);
        }
    };
    if let Some(shadow) = map.get(&(start, len)) {
        // Every ask is checked here as when a window is made: a buffer
        // taken since the window was made may lie in its reach (an ask
        // without a length reads on to the window's end; a sized ask may
        // start below the buffer and run into it).
        let (at, bytes) = window_reach(address, end, start + len, unsized_ask);
        if crate::regions::touches_taken(at as usize, bytes as usize) {
            crate::regions::ask_reaches_taken(
                address as usize,
                bytes as usize,
                start as usize,
                len as usize,
                std::panic::Location::caller(),
            );
            reaching(shadow, at, bytes);
        }
        note(shadow);
        return Some(shadow.clone());
    }
    // Memory the GPU owns: a window of its own in the card's memory, kept
    // for the run. Outside buffers there it shows bytes no buffer's copy
    // shares (said once: no such ask is expected, the title's pool holds
    // buffer and texture objects only).
    if crate::regions::owned(start as usize, len as usize) {
        crate::regions::refused(
            crate::regions::Refused::Window,
            address as usize,
            (end - address) as usize,
        );
        let shadow = Arc::new(Shadow::owned_copy(start, len, true)?);
        note(&shadow);
        map.insert((start, len), shadow.clone());
        crate::descriptor::stage::changed(start, start + len);
        return Some(shadow);
    }
    // Partly over a taken buffer (`crate::wcheap`): mirrored as any window,
    // its bytes there title memory's (counted). That is wrong only for an
    // ask that reads them: an ask inside a buffer gets the buffer's copy
    // (`lookup`), and a view through the window reads its own range alone,
    // so only an ask whose reach meets the taken buffer is said as an error.
    let mut reached = None;
    if crate::regions::touches_taken(start as usize, len as usize) {
        crate::regions::window_over_taken(
            address as usize,
            (end - address) as usize,
            start as usize,
            len as usize,
            std::panic::Location::caller(),
        );
        let (at, bytes) = window_reach(address, end, start + len, unsized_ask);
        if crate::regions::touches_taken(at as usize, bytes as usize) {
            crate::regions::ask_reaches_taken(
                address as usize,
                bytes as usize,
                start as usize,
                len as usize,
                std::panic::Location::caller(),
            );
            reached = Some((at, bytes));
        }
    }
    // Mapped in the card's memory, with room (`WINDOW_MAPPED_MOST`).
    let mapped = window_mapped_for(len);
    let is_mapped = mapped.is_some();
    let (buffer, data) = match mapped {
        Some(made) => made,
        None => host()?.shared_buffer(crate::hostmem::Pool::Copies, len)?,
    };
    crate::host::name(&buffer, || format!("title memory {start:#x}+{len:#x}"));
    // SAFETY: a live buffer.
    let gpu = unsafe { buffer.GetGPUVirtualAddress() };
    tracing::trace!(
        start = format_args!("{start:#x}"),
        len,
        "host copy: of loose memory, made"
    );
    #[cfg(feature = "diagnostics")]
    if crate::bufobj::counts_miss(address as usize) {
        padded::window_made();
    }
    let mut shadow = Shadow::new(buffer, data, gpu, start, len);
    shadow.window = true;
    shadow.mapped = is_mapped;
    let shadow = Arc::new(shadow);
    if let Some((at, bytes)) = reached {
        reaching(&shadow, at, bytes);
    }
    note(&shadow);
    map.insert((start, len), shadow.clone());
    crate::descriptor::stage::changed(start, start + len);
    Some(shadow)
}

/// For device-removed reports: the copy of title memory whose host range
/// starts closest below host GPU address `va`, and where `va` is in it.
pub(crate) fn near(va: u64) -> String {
    let mut all: Vec<(u64, u64, u64)> = buffers()
        .values()
        .filter_map(|e| e.shadow.as_deref().map(|s| (s.gpu, s.start, s.len)))
        .collect();
    all.extend(
        LOOSE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .map(|s| (s.gpu, s.start, s.len)),
    );
    let below = all.iter().filter(|c| c.0 <= va).max();
    let above = all.iter().filter(|c| c.0 > va).min();
    let mut text = match below {
        Some(&(gpu, start, len)) => format!(
            "; the nearest title memory copy below it: {start:#x}+{len:#x} at host {gpu:#x}, offset {:#x}",
            va - gpu
        ),
        None => "; no title memory copy below it".into(),
    };
    if let Some(&(gpu, start, len)) = above {
        text.push_str(&format!(
            "; the nearest above: {start:#x}+{len:#x} at host {gpu:#x} ({} copies in all)",
            all.len()
        ));
    }
    text
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod overlay_span_tests {
    use super::overlay_span;

    #[test]
    fn a_taken_buffer_inside_the_ask_is_copied_to_its_place() {
        // The case of a play log: an ask of 0x1D0000 bytes over a buffer
        // of 0x2FF40 that starts 0x1980 into it.
        let got = overlay_span(
            (0xd6816e680, 0xd6816e680 + 0x1d0000),
            (0xd68000000, 0x400000),
            (0xd68170000, 0x2ff40),
        );
        assert_eq!(got, Some((0x170000, 0, 0x2ff40)));
    }

    #[test]
    fn the_copy_is_cut_to_the_ask_and_the_window() {
        assert_eq!(
            overlay_span((0x1800, 0x2800), (0x1000, 0x10000), (0x1000, 0x1000)),
            Some((0x800, 0x800, 0x800))
        );
        assert_eq!(
            overlay_span((0x1000, 0x9000), (0x1000, 0x2000), (0x2800, 0x1000)),
            Some((0x1800, 0, 0x800))
        );
        assert_eq!(overlay_span((0x1000, 0x2000), (0, 0x10000), (0x2000, 0x100)), None);
    }
}
