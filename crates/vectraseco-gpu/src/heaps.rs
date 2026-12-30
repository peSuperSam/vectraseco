//! Host buffers cut from heaps of ours, for the buffers a frame makes and
//! lets go.
//!
//! A committed buffer is an allocation of the graphics kernel's on
//! Microsoft's runtime (`crate::made`): made and freed every frame by the
//! hundred, they keep the card at paging work. A placed buffer is a piece of
//! a heap that stays: making one maps nothing, and letting it go gives its
//! piece back for the next. vkd3d-proton cuts its buffers so by itself.
//!
//! A piece is whole multiples of 64 KiB, the alignment D3D12 places a
//! buffer on; it is given back when the host destroys the buffer, by a
//! private-data object of the buffer's that the host releases then (as
//! `crate::host`'s `Gone`). The layer lets a buffer go only once the
//! submissions that name it have finished (`crate::host::retire`, a list's
//! reset), so a piece is never taken again while the card may use it.
//!
//! What a piece holds when it is taken again is what the buffer before it
//! held: a committed buffer starts zeroed, a placed one does not. So only
//! buffers whose taker writes every byte it reads later are cut here: upload
//! memory the CPU fills, read-back buffers a copy fills, ray tracing's
//! structures, scratch, decoded inputs, instance arrays and compacted sizes
//! (zeroed by their maker), a list's indirect arguments, and the copies of
//! buffer objects of up to 1 MiB, whose first upload writes all a view may
//! read (`crate::shadow`'s `uploaded_copy`). The other host copies of title
//! memory, which are read where nothing was written, stay committed
//! (the fed graphics heap's is placed over a heap of its own, new and
//! zeroed: `Host::uav_buffer_in_heap`).
//!
//! A piece may also be taken with no buffer in it ([`Tiles`]): the memory
//! that tiles of a reserved buffer are mapped to, ray tracing's structure
//! memory and positions' pool (`crate::sparse`), whose takers write every
//! byte before it is read too.
//!
//! **Heaps go back.** A piece is taken from the fullest heap that has room
//! for it, so that pieces gather in few heaps and the others empty. A heap
//! with every piece free is released, but for one spare of each kind kept
//! empty for the next buffers: made and let go every frame, they would
//! otherwise make and release a heap at the boundary, also while the card's
//! use is past the layer's target, where it stays on a small card. So
//! memory the reserved buffers give back is the card's again, but for one
//! heap. A heap's number stays its own while it lives (pieces name it); a released
//! one's number is taken by the next heap made. Releasing is safe once every
//! piece is free: a buffer's piece is given back when the host destroys the
//! buffer, and a [`Tiles`] only once no tile is mapped to it and no
//! submission may use it.
//!
//! **Small cards.** On a card with under 10 GB ([`crate::cardmem::small_card`])
//! the card's pieces lie in two pools, by their length: those under
//! [`SMALL_MOST`] apart from the others, both in heaps of
//! [`SMALL_CARD_HEAP`]. Together, one 64 KiB tile of ray tracing's holds a
//! whole heap of 128 MiB among streamed geometry's chunks of 4 MiB: 190 to
//! 940 MB lay free so on a card of 8 GB while it was past its budget.
//!
//! **The lock.** `POOLS` protects the table of heaps and their free pieces.
//! The driver call that makes a heap is made with no lock held; the heap is
//! installed under the lock afterwards, its number looked for again there
//! ([`take`]). A heap is released after the lock is let go ([`put_back`]).

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// A heap's size on the card and in the PC's memory, and the largest buffer
/// cut from one (larger ones are committed, as before). Each kind keeps an
/// empty heap (module comment), and the PC's memory has three kinds: at
/// 128 MiB each, 432 of their 577 MB lay free in one session, on a PC with
/// 16 GB.
const CARD_HEAP: u64 = 128 << 20;
const PC_HEAP: u64 = 64 << 20;
const MOST: u64 = 32 << 20;
/// The card's heaps on a small card (module comment), and the length from
/// which a piece is one of the large. Heaps of 4 MiB for the small ones left
/// less free, but `UpdateTileMappings` is a call for each heap
/// (`crate::sparse`), each holding the graphics queue: a frame's tiles would
/// lie in 4 to 16 of them, in place of 1 to 4.
const SMALL_CARD_HEAP: u64 = 32 << 20;
const SMALL_MOST: u64 = 1 << 20;

/// The piece a buffer of `size` bytes takes (whole 64 KiB steps); `None`
/// where it is larger than [`MOST`] (the caller commits it).
fn piece_len(size: u64) -> Option<u64> {
    let len = size.max(1).next_multiple_of(STEP);
    (len <= MOST).then_some(len)
}
/// What a buffer is placed on (`D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT`).
const STEP: u64 = 64 << 10;

/// Where a buffer's memory is and how it is reached.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    /// The card's memory; shaders may write it.
    Card = 0,
    /// Upload memory, mapped for writing.
    Upload = 1,
    /// Read-back memory.
    ReadBack = 2,
    /// System memory the CPU maps (write-back) and shaders read and write
    /// (`Host::shared_buffer`'s).
    Shared = 3,
}

impl Kind {
    /// Where its heaps lie, for `crate::hostmem`.
    fn place(self) -> crate::hostmem::Place {
        if self == Kind::Card {
            crate::hostmem::Place::Card
        } else {
            crate::hostmem::Place::Pc
        }
    }

    /// The pool a piece of `len` bytes is cut from, by its place in
    /// [`POOLS`], and the size of that pool's heaps; on a `small` card the
    /// card's pieces are in two (module comment).
    fn pool_of(self, len: u64, small: bool) -> (usize, u64) {
        match self {
            Kind::Card if small && len < SMALL_MOST => (CARD_SMALL, SMALL_CARD_HEAP),
            Kind::Card if small => (Kind::Card as usize, SMALL_CARD_HEAP),
            Kind::Card => (Kind::Card as usize, CARD_HEAP),
            _ => (self as usize, PC_HEAP),
        }
    }
}

/// The place in [`POOLS`] of a small card's small pieces, behind the kinds'.
const CARD_SMALL: usize = 4;

struct Heap {
    heap: ID3D12Heap,
    size: u64,
    free: Free,
}

impl Heap {
    fn empty(&self) -> bool {
        self.free.empty(self.size)
    }
}

/// A heap's free pieces, apart from the heap (no device needed to test them).
struct Free {
    /// Offset to length, none touching another.
    pieces: BTreeMap<u64, u64>,
    /// Their bytes.
    bytes: u64,
}

impl Free {
    /// A new heap of `size` bytes whose first piece, `len` bytes at 0, is taken.
    fn first_taken(size: u64, len: u64) -> Free {
        let mut pieces = BTreeMap::new();
        if size > len {
            pieces.insert(len, size - len);
        }
        Free {
            pieces,
            bytes: size - len,
        }
    }

    /// The first free piece at least `len` long: its offset and length.
    fn fit(&self, len: u64) -> Option<(u64, u64)> {
        self.pieces
            .iter()
            .find(|&(_, &n)| n >= len)
            .map(|(&at, &n)| (at, n))
    }

    /// `len` bytes taken from the front of the free piece of `n` at `at` ([`Free::fit`]'s).
    fn take(&mut self, at: u64, n: u64, len: u64) {
        self.pieces.remove(&at);
        if n > len {
            self.pieces.insert(at + len, n - len);
        }
        self.bytes -= len;
    }

    /// A piece free again: joined with the free pieces beside it.
    fn give_back(&mut self, mut at: u64, mut len: u64) {
        self.bytes += len;
        if let Some((&before, &n)) = self.pieces.range(..at).next_back()
            && before + n == at
        {
            self.pieces.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = self.pieces.get(&(at + len)) {
            self.pieces.remove(&(at + len));
            len += n;
        }
        self.pieces.insert(at, len);
    }

    /// Every piece of a heap of `size` bytes is free.
    fn empty(&self, size: u64) -> bool {
        self.bytes == size
    }
}

#[derive(Default)]
struct Pool {
    /// By number; `None`: released, the number free for the next heap made.
    heaps: Vec<Option<Heap>>,
    /// Said once: no more heaps of this kind can be made.
    refused: bool,
}
// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Pool {}

static POOLS: Mutex<[Pool; 5]> = Mutex::new([
    Pool {
        heaps: Vec::new(),
        refused: false,
    },
    Pool {
        heaps: Vec::new(),
        refused: false,
    },
    Pool {
        heaps: Vec::new(),
        refused: false,
    },
    Pool {
        heaps: Vec::new(),
        refused: false,
    },
    Pool {
        heaps: Vec::new(),
        refused: false,
    },
]);

/// Buffers placed, buffers given back, pieces lost (a buffer that took no
/// private data), heaps released.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

fn pools() -> std::sync::MutexGuard<'static, [Pool; 5]> {
    POOLS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a piece lies: its pool's place in [`POOLS`], the heap's number there
/// and the offset. Kept with the piece, so that it goes back where it came from.
#[derive(Clone, Copy)]
struct Spot {
    pool: usize,
    number: usize,
    at: u64,
}

/// A piece of `len` bytes of a heap of `kind`: the heap and the piece's spot. Taken from the fullest heap with a free piece that long (module
/// comment, "Heaps go back"), first fit within it; a heap is made when none
/// has room.
///
/// `POOLS` protects the table only: the heap is made with no lock held, so
/// that a creation (a driver call of up to 128 MiB) never holds up the buffers the
/// host gives back ([`put_back`]) or another take that finds room. The made
/// heap is then installed under the lock, in a free number looked for again
/// (one may have been released meanwhile), with its first piece cut from it.
/// A heap is in `POOLS` only once installed, so nothing cuts from it or
/// releases it before. Two takes short of room at once make a heap each; one
/// that empties goes by the rule for empty heaps, as any other.
#[track_caller]
fn take(device: &ID3D12Device, kind: Kind, len: u64) -> Option<(ID3D12Heap, Spot)> {
    // Asked before the lock: it may look at the system.
    let small = kind == Kind::Card && crate::cardmem::small_card();
    let (place, size) = kind.pool_of(len, small);
    {
        let mut pools = pools();
        let pool = &mut pools[place];
        let fullest = pool
            .heaps
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let h = h.as_ref()?;
                let (at, n) = h.free.fit(len)?;
                Some((h.free.bytes, i, at, n))
            })
            .min_by_key(|&(free, ..)| free);
        if let Some((_, i, at, n)) = fullest
            && let Some(h) = pool.heaps[i].as_mut()
        {
            h.free.take(at, n, len);
            let spot = Spot {
                pool: place,
                number: i,
                at,
            };
            return Some((h.heap.clone(), spot));
        }
        if pool.refused {
            return None;
        }
    }
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: size,
        Properties: match kind {
            Kind::Card => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            Kind::Upload => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_UPLOAD,
                ..Default::default()
            },
            Kind::ReadBack => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_READBACK,
                ..Default::default()
            },
            Kind::Shared => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = unsafe { device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.ok().and(heap) else {
        let mut pools = pools();
        let pool = &mut pools[place];
        if !pool.refused {
            pool.refused = true;
            tracing::warn!(
                kind = kind as usize,
                "no heap for placed buffers: buffers of this kind are committed from now on"
            );
        }
        return None;
    };
    crate::made::at("heap of placed buffers", size);
    crate::hostmem::heap_of_pieces(kind.place(), size);
    crate::residency::set_heap(
        device,
        &heap,
        if kind == Kind::Card {
            crate::residency::Priority::Critical
        } else {
            crate::residency::Priority::Low
        },
    );
    crate::host::name(&heap, || "a heap of placed buffers".into());
    let made = Heap {
        heap: heap.clone(),
        size,
        free: Free::first_taken(size, len),
    };
    let mut pools = pools();
    let pool = &mut pools[place];
    let number = match pool.heaps.iter().position(Option::is_none) {
        Some(i) => {
            pool.heaps[i] = Some(made);
            i
        }
        None => {
            pool.heaps.push(Some(made));
            pool.heaps.len() - 1
        }
    };
    let spot = Spot {
        pool: place,
        number,
        at: 0,
    };
    Some((heap, spot))
}

/// Gives a placed buffer's piece back ([`put_back`]), counted.
fn give(spot: Spot, len: u64) {
    put_back(spot, len);
    COUNT[1].fetch_add(1, Ordering::Relaxed);
}

/// A piece free again: joined with the free pieces beside it. A heap it
/// leaves empty is released unless it is its pool's spare (module comment,
/// "Heaps go back").
fn put_back(spot: Spot, len: u64) {
    let Spot {
        pool: place,
        number: heap,
        at,
    } = spot;
    let released = {
        let mut pools = pools();
        let pool = &mut pools[place];
        let Some(Some(h)) = pool.heaps.get_mut(heap) else {
            return;
        };
        h.free.give_back(at, len);
        let other_empty = || {
            pool.heaps
                .iter()
                .enumerate()
                .any(|(i, h)| i != heap && h.as_ref().is_some_and(Heap::empty))
        };
        if pool.heaps[heap].as_ref().is_some_and(Heap::empty) && other_empty() {
            pool.heaps[heap].take()
        } else {
            None
        }
    };
    // Dropped outside the lock: the host's release of the heap.
    if let Some(h) = released {
        let place = if place == Kind::Card as usize || place == CARD_SMALL {
            crate::hostmem::Place::Card
        } else {
            crate::hostmem::Place::Pc
        };
        crate::hostmem::heap_of_pieces_gone(place, h.size);
        COUNT[3].fetch_add(1, Ordering::Relaxed);
        drop(h);
    }
}

/// The piece a placed buffer lies in, given back when the host destroys the
/// buffer: private data of the buffer, a minimal COM object (its first
/// field the table of `IUnknown`'s three methods). Its bytes are counted in
/// `pool` (`crate::hostmem`) while it is taken.
#[repr(C)]
struct Piece {
    methods: &'static Methods,
    refs: AtomicU32,
    pool: crate::hostmem::Pool,
    kind: Kind,
    spot: Spot,
    len: u64,
}

#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static METHODS: Methods = Methods {
    query: Piece::query,
    add_ref: Piece::add_ref,
    release: Piece::release,
};

/// The key of a [`Piece`] in a buffer's private data.
const KEY: GUID = GUID::from_u128(0x8f3a_2c51_6d0b_4e7a_9c14_5b2e_71d8_a6f3);

impl Piece {
    unsafe extern "system" fn query(
        this: *mut c_void,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Piece`.
        unsafe {
            if !iid.is_null() && *iid == IUnknown::IID {
                Piece::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        unsafe { &*this.cast::<Piece>() }
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Piece`.
        let left = unsafe { &*this.cast::<Piece>() }
            .refs
            .fetch_sub(1, Ordering::AcqRel)
            - 1;
        if left == 0 {
            // SAFETY: the last reference: made by `Box::into_raw` in `buffer`.
            let piece = unsafe { Box::from_raw(this.cast::<Piece>()) };
            crate::hostmem::piece_back(piece.pool, piece.kind.place(), piece.len);
            give(piece.spot, piece.len);
        }
        left
    }
}

/// A buffer of `size` bytes of `kind` for `pool`, placed in a heap of ours,
/// starting in `state` with `flags`; `None` where it is too large for one
/// or no heap can be made (the caller makes a committed one, as before).
/// Its bytes are not zeroed.
#[track_caller]
pub(crate) fn buffer(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    size: u64,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
) -> Option<ID3D12Resource> {
    let len = piece_len(size)?;
    let (heap, spot) = take(device, kind, len)?;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a heap of ours and a piece of it nothing else lies in.
    let placed =
        unsafe { device.CreatePlacedResource(&heap, spot.at, &desc, state, None, &mut made) };
    let Some(buffer) = placed.as_ref().ok().and(made) else {
        give(spot, len);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?placed.err(),
                size,
                kind = kind as usize,
                "a buffer could not be placed in a heap of ours: committed instead (said once)"
            );
        });
        return None;
    };
    let piece = Box::into_raw(Box::new(Piece {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        pool,
        kind,
        spot,
        len,
    }));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with.
    let unknown = unsafe { IUnknown::from_raw(piece.cast()) };
    // SAFETY: a plain call on a live buffer; the host takes a reference of
    // its own, and releases it when it destroys the buffer.
    if unsafe { buffer.SetPrivateDataInterface(&KEY, &unknown) }.is_err() {
        // The piece is given back when `unknown` goes, right here: keep it
        // out of the heap instead, so that nothing else is placed in it
        // while this buffer lives.
        std::mem::forget(unknown);
        COUNT[2].fetch_add(1, Ordering::Relaxed);
    }
    // Counted while taken; a lost piece stays counted, as it stays taken.
    crate::hostmem::piece(pool, kind.place(), len);
    COUNT[0].fetch_add(1, Ordering::Relaxed);
    Some(buffer)
}

/// A piece of a heap of ours with no buffer placed in it: memory that tiles of a reserved
/// resource are mapped to (`crate::sparse`). Counted in its pool (`crate::hostmem`) while it is
/// held, and given back when it is dropped: its holder drops it only once no tile is mapped to
/// it and no submission that may use it is running, so a piece is never another buffer's while
/// the card may reach it through a mapping.
/// A piece that was one buffer's is another's only in a later submission: D3D12 needs no
/// aliasing barrier there ("the synchronization definition of ExecuteCommandLists is equivalent
/// to an aliasing barrier", `CreatePlacedResource`), and a buffer needs no initialization.
pub(crate) struct Tiles {
    heap: ID3D12Heap,
    spot: Spot,
    len: u64,
    kind: Kind,
    pool: crate::hostmem::Pool,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Tiles {}
// SAFETY: as above.
unsafe impl Sync for Tiles {}

impl Tiles {
    /// The heap it lies in.
    pub(crate) fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    pub(crate) fn at(&self) -> u64 {
        self.spot.at
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        crate::hostmem::piece_back(self.pool, self.kind.place(), self.len);
        put_back(self.spot, self.len);
    }
}

/// A piece of `len` bytes (whole 64 KiB tiles, at most the largest piece a buffer is cut from)
/// of a heap of `kind` for `pool`, with no buffer in it; `None` where it is larger or no heap
/// has room and none can be made.
pub(crate) fn tiles(
    device: &ID3D12Device,
    kind: Kind,
    pool: crate::hostmem::Pool,
    len: u64,
) -> Option<Tiles> {
    if len == 0 || !len.is_multiple_of(STEP) || len > MOST {
        return None;
    }
    let (heap, spot) = take(device, kind, len)?;
    crate::hostmem::piece(pool, kind.place(), len);
    Some(Tiles {
        heap,
        spot,
        len,
        kind,
        pool,
    })
}

/// For the line of `crate::made`: buffers placed and given back since the
/// start, pieces lost, heaps held, heaps released since the start.
pub(crate) fn counts() -> [u64; 5] {
    let heaps = pools()
        .iter()
        .map(|p| p.heaps.iter().flatten().count() as u64)
        .sum();
    [
        COUNT[0].load(Ordering::Relaxed),
        COUNT[1].load(Ordering::Relaxed),
        COUNT[2].load(Ordering::Relaxed),
        heaps,
        COUNT[3].load(Ordering::Relaxed),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_is_whole_steps_up_to_the_largest() {
        assert_eq!(piece_len(0), Some(STEP));
        assert_eq!(piece_len(STEP + 1), Some(2 * STEP));
        assert_eq!(piece_len(MOST - 1), Some(MOST));
        assert_eq!(piece_len(MOST), Some(MOST));
        // Larger buffers are committed, not placed.
        assert_eq!(piece_len(MOST + 1), None);
    }

    /// The largest piece fits twice in a heap of any kind, so that one large
    /// buffer does not take a heap to itself; on a small card it fills one,
    /// which goes back with it.
    #[test]
    fn a_heap_of_any_kind_holds_two_of_the_largest_piece() {
        let holds_two = |size: u64, most: u64| {
            let mut free = Free::first_taken(size, most);
            let (at, n) = free.fit(most).expect("room for a second one");
            free.take(at, n, most);
            free.give_back(0, most);
            assert!(!free.empty(size));
            free.give_back(at, most);
            assert!(free.empty(size));
        };
        for kind in [Kind::Card, Kind::Upload, Kind::ReadBack, Kind::Shared] {
            holds_two(kind.pool_of(MOST, false).1, MOST);
        }
        const { assert!(SMALL_CARD_HEAP >= MOST) };
        holds_two(SMALL_CARD_HEAP, SMALL_MOST);
    }

    /// Only a small card's pieces on the card are parted by their length;
    /// everything else is as on any card.
    #[test]
    fn only_a_small_cards_pieces_are_parted_by_length() {
        for len in [STEP, SMALL_MOST - STEP, SMALL_MOST, 4 << 20, MOST] {
            assert_eq!(Kind::Card.pool_of(len, false), (0, CARD_HEAP));
            for kind in [Kind::Upload, Kind::ReadBack, Kind::Shared] {
                assert_eq!(kind.pool_of(len, true), (kind as usize, PC_HEAP));
                assert_eq!(kind.pool_of(len, false), (kind as usize, PC_HEAP));
            }
        }
        let small = (CARD_SMALL, SMALL_CARD_HEAP);
        assert_eq!(Kind::Card.pool_of(STEP, true), small);
        assert_eq!(Kind::Card.pool_of(SMALL_MOST - STEP, true), small);
        for len in [SMALL_MOST, 4 << 20, MOST] {
            assert_eq!(Kind::Card.pool_of(len, true), (0, SMALL_CARD_HEAP));
        }
    }

    /// A heap as large as its largest piece: that piece fills it and
    /// leaves no free piece behind.
    #[test]
    fn a_heap_filled_by_one_piece_is_empty_once_it_is_back() {
        let mut free = Free::first_taken(MOST, MOST);
        assert!(free.pieces.is_empty());
        assert!(!free.empty(MOST));
        assert_eq!(free.fit(STEP), None);
        free.give_back(0, MOST);
        assert!(free.empty(MOST));
        assert_eq!(free.pieces.iter().collect::<Vec<_>>(), [(&0, &MOST)]);
    }

    #[test]
    fn a_heap_is_empty_only_after_its_last_piece_is_back() {
        let mut free = Free::first_taken(PC_HEAP, STEP);
        let mut taken = vec![(0, STEP)];
        for len in [3 * STEP, 8 * STEP, 100 * STEP] {
            let (at, n) = free.fit(len).expect("room");
            free.take(at, n, len);
            taken.push((at, len));
        }
        // The rest of the heap, so that no byte is free.
        let (at, n) = free.fit(STEP).expect("room");
        free.take(at, n, n);
        taken.push((at, n));
        assert_eq!(free.bytes, 0);
        // Back out of order, the last one between two free pieces.
        for &i in &[0, 2, 4, 1] {
            let (at, len) = taken[i];
            free.give_back(at, len);
            assert!(!free.empty(PC_HEAP));
        }
        let (at, len) = taken[3];
        free.give_back(at, len);
        assert!(free.empty(PC_HEAP));
        assert_eq!(free.pieces.iter().collect::<Vec<_>>(), [(&0, &PC_HEAP)]);
    }

    /// What making and releasing an empty heap costs, on this PC, by its
    /// size.
    #[test]
    #[ignore = "microbenchmark"]
    fn bench_making_heaps() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain creation.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.unwrap();
        let device = device.unwrap();
        for (name, kind) in [
            ("card", D3D12_HEAP_TYPE_DEFAULT),
            ("upload", D3D12_HEAP_TYPE_UPLOAD),
            ("read-back", D3D12_HEAP_TYPE_READBACK),
        ] {
            for size in [CARD_HEAP, PC_HEAP, SMALL_CARD_HEAP] {
                let desc = D3D12_HEAP_DESC {
                    SizeInBytes: size,
                    Properties: D3D12_HEAP_PROPERTIES {
                        Type: kind,
                        ..Default::default()
                    },
                    Alignment: 0,
                    Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
                };
                let mut took = [Vec::new(), Vec::new()];
                for _ in 0..21 {
                    let started = std::time::Instant::now();
                    let mut heap: Option<ID3D12Heap> = None;
                    // SAFETY: plain creation.
                    unsafe { device.CreateHeap(&desc, &mut heap) }.unwrap();
                    took[0].push(started.elapsed().as_secs_f64() * 1e3);
                    let started = std::time::Instant::now();
                    drop(heap);
                    took[1].push(started.elapsed().as_secs_f64() * 1e3);
                }
                for t in &mut took {
                    t.sort_by(f64::total_cmp);
                }
                println!(
                    "{name}, {} MB: made in {:.2} ms (worst {:.2}), released in {:.2} (worst {:.2})",
                    size >> 20,
                    took[0][10],
                    took[0][20],
                    took[1][10],
                    took[1][20]
                );
            }
        }
    }

    /// Ray tracing's 64 KiB tiles and streamed geometry's 4 MiB chunks come
    /// and go on this PC's card, as in a log of a card of 8 GB: what stays
    /// free in the heaps, and what the takes cost. `small`: as on a small
    /// card. One of the two a process ([`crate::cardmem::small_card`] is
    /// said once).
    fn pieces_come_and_go(small: bool) {
        if small {
            crate::cardmem::ask(Some(7 << 30));
        }
        let host = crate::host::host().expect("a device");
        assert_eq!(crate::cardmem::small_card(), small);
        let (tile, chunk) = (STEP, 4 << 20);
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        let mut live: [Vec<(Tiles, bool)>; 2] = [Vec::new(), Vec::new()];
        let (mut free, mut took) = (Vec::new(), Vec::new());
        // A step is a second: turnover, long stayers and pace are those that
        // gave the free space of the log minute by minute.
        for step in 0..1_800 {
            // MB in use: ray tracing 390 to 930, geometry 810 to 1,040.
            let wave = (f64::from(step) * 0.0087).sin();
            for (i, (len, mb)) in [(tile, 660.0 + 270.0 * wave), (chunk, 925.0 - 115.0 * wave)]
                .into_iter()
                .enumerate()
            {
                let want = (mb * 1048576.0 / len as f64) as usize;
                // A hundredth goes each step, and what is over; one piece in
                // fifty stays for as long as it can.
                let going = (live[i].len() / 100).max(live[i].len().saturating_sub(want));
                for _ in 0..going {
                    let mut at = random() % live[i].len();
                    for _ in 0..20 {
                        if !live[i][at].1 {
                            break;
                        }
                        at = random() % live[i].len();
                    }
                    live[i].swap_remove(at);
                }
                while live[i].len() < want {
                    let started = std::time::Instant::now();
                    let piece = tiles(
                        &host.device,
                        Kind::Card,
                        crate::hostmem::Pool::RayTracing,
                        len,
                    );
                    if step >= 100 {
                        took.push(started.elapsed().as_secs_f64() * 1e3);
                    }
                    live[i].push((piece.expect("room on the card"), random() % 50 == 0));
                }
            }
            if step >= 100 {
                free.push(crate::hostmem::now().free[crate::hostmem::Place::Card as usize] >> 20);
            }
        }
        // Pieces of a kind lie only among their own on a small card.
        let place = |i: usize| live[i].iter().map(|(t, _)| t.spot.pool).collect::<Vec<_>>();
        let of_tiles = if small { CARD_SMALL } else { 0 };
        assert!(place(0).iter().all(|&p| p == of_tiles) && place(1).iter().all(|&p| p == 0));
        let made = COUNT[3].load(Ordering::Relaxed)
            + pools()
                .iter()
                .map(|p| p.heaps.iter().flatten().count() as u64)
                .sum::<u64>();
        took.sort_by(f64::total_cmp);
        println!(
            "small {small}: free {} MB on average, {} at most; {made} heaps made; {} takes, {:.0} ms in all, median \
             {:.4} ms, worst {:.2}, {} over 1 ms",
            free.iter().sum::<u64>() / free.len() as u64,
            free.iter().max().unwrap(),
            took.len(),
            took.iter().sum::<f64>(),
            took[took.len() / 2],
            took[took.len() - 1],
            took.iter().filter(|&&ms| ms > 1.0).count()
        );
        // All back: a spare heap a pool is what is left.
        drop(live);
        let left = |i: usize| pools()[i].heaps.iter().flatten().count();
        assert!(left(0) <= 1 && left(CARD_SMALL) <= 1);
    }

    #[test]
    #[ignore = "a run of its own on a real card"]
    fn bench_pieces_on_a_small_card() {
        pieces_come_and_go(true);
    }

    #[test]
    #[ignore = "a run of its own on a real card"]
    fn bench_pieces_on_a_large_card() {
        pieces_come_and_go(false);
    }

    /// What bursts of small buffers cost the thread that makes them, on this
    /// PC's card, while others are let go: committed each, and cut here.
    #[test]
    #[ignore = "microbenchmark"]
    fn bench_bursts_of_small_buffers() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain creation.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.unwrap();
        let device = device.unwrap();
        let state = D3D12_RESOURCE_STATE_COMMON;
        let flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let committed = |size: u64| {
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe {
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &crate::poolheap::buffer_desc(size),
                    state,
                    None,
                    &mut made,
                )
            }
            .unwrap();
            made.unwrap()
        };
        let cut = |size: u64| {
            buffer(
                &device,
                Kind::Card,
                crate::hostmem::Pool::Copies,
                size,
                state,
                flags,
            )
            .unwrap()
        };
        let ways: [(&str, &dyn Fn(u64) -> ID3D12Resource); 2] =
            [("committed", &committed), ("cut from a heap", &cut)];
        for (name, make) in ways {
            let mut alive: Vec<ID3D12Resource> = (0..1500).map(|_| make(STEP)).collect();
            let mut seed = 1u64;
            let mut bursts = Vec::new();
            for _ in 0..40 {
                for _ in 0..100 {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let i = (seed >> 33) as usize % alive.len();
                    drop(alive.swap_remove(i));
                }
                let started = std::time::Instant::now();
                alive.extend((0..100).map(|n| make(STEP * (1 + n % 8 / 7))));
                bursts.push(started.elapsed().as_secs_f64() * 1e3);
            }
            bursts.sort_by(f64::total_cmp);
            println!(
                "{name}: 100 buffers, median {:.2} ms, worst {:.2} ms; heaps {:?}",
                bursts[20],
                bursts[39],
                counts()
            );
        }
    }
}
