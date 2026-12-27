//! The part of an announcement done with the feed's lock let go.
//!
//! Under the lock an announcement only takes its place: where its bytes go
//! (the small writes' memory or a piece of upload memory) and, for a copy,
//! where it stands in the queue. The bytes are taken after the lock is let
//! go, by the same thread and before the announcement returns ([`Later`]).
//! So the other threads that announce wait for the taking of a place, not
//! for the copying of bytes.
//!
//! The rule that a later copy holds later bytes stands: a thread takes its
//! bytes only once it has its place, so the bytes of the last place that
//! covers an address were read after every announcement of it before that
//! place. A copy with an earlier place may hold bytes as new as those; the
//! one after it goes over them.
//!
//! What reads the bytes waits until they are there ([`Flight`]): the join
//! of small writes for those of its batch, and a submission for all the
//! copies it takes. Neither waits for a place taken later: a batch, and the
//! copies of a submission, are closed under the lock first. A thread that
//! copies waits for nobody, so there is no ring of waits.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use super::{CoalescedBlock, MAX_SPAN_BYTES, SCRATCH_CAP, SmallWrite, assemble_block, take};

/// Copies under way that somebody may have to wait for.
pub(super) struct Flight {
    going: AtomicU32,
    /// The threads that sleep until `going` is 0.
    asleep: AtomicU32,
    lock: Mutex<()>,
    landed: Condvar,
}

impl Flight {
    pub(super) const fn new() -> Self {
        Self {
            going: AtomicU32::new(0),
            asleep: AtomicU32::new(0),
            lock: Mutex::new(()),
            landed: Condvar::new(),
        }
    }

    /// One more copy, under the feed's lock.
    fn begin(&self) {
        self.going.fetch_add(1, Ordering::Relaxed);
    }

    /// A copy is done. (A locked instruction, which also sends out what
    /// the thread wrote to write-combined memory.)
    fn land(&self) {
        if self.going.fetch_sub(1, Ordering::SeqCst) == 1 && self.asleep.load(Ordering::SeqCst) != 0
        {
            drop(self.lock.lock().unwrap_or_else(PoisonError::into_inner));
            self.landed.notify_all();
        }
    }

    /// Until every copy begun so far is done. The caller has seen to it
    /// that no more begin.
    pub(super) fn wait(&self) {
        // Most copies take less than putting a thread to sleep does.
        for _ in 0..200 {
            if self.going.load(Ordering::Acquire) == 0 {
                return;
            }
            std::hint::spin_loop();
        }
        self.asleep.fetch_add(1, Ordering::SeqCst);
        let mut guard = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
        while self.going.load(Ordering::SeqCst) != 0 {
            guard = self
                .landed
                .wait(guard)
                .unwrap_or_else(PoisonError::into_inner);
        }
        drop(guard);
        self.asleep.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The memory small writes are kept in until they are joined:
/// [`SCRATCH_CAP`] bytes that never move, written with no lock held at the
/// places given under it. Made once and used again for the run ([`SPARE`]),
/// so a thread that has just landed may still look at `flight`.
pub(super) struct Scratch {
    at: usize,
    flight: Flight,
}

/// Small writes not joined yet, and what their join works with.
pub(super) struct Small {
    pub(super) scratch: &'static Scratch,
    /// Bytes of `scratch` given out.
    pub(super) used: usize,
    pub(super) writes: Vec<SmallWrite>,
    pub(super) blocks: Vec<CoalescedBlock>,
    /// Where in upload memory each of `blocks` goes, in their order; as
    /// many as have their place.
    pub(super) places: Vec<usize>,
    buf: Vec<u8>,
}

/// [`Small`]s with nothing in them. As many are made as were ever in use at
/// one time.
static SPARE: Mutex<Vec<Small>> = Mutex::new(Vec::new());

impl Small {
    /// An empty one.
    pub(super) fn spare() -> Small {
        let spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner).pop();
        spare.unwrap_or_else(|| Small {
            scratch: Box::leak(Box::new(Scratch {
                at: vec![0u8; SCRATCH_CAP].leak().as_mut_ptr() as usize,
                flight: Flight::new(),
            })),
            used: 0,
            writes: Vec::new(),
            blocks: Vec::new(),
            places: Vec::new(),
            buf: Vec::new(),
        })
    }

    /// Where a write of `len` bytes goes, under the feed's lock: its offset
    /// in the memory, and its address. `pending_over_cap` was asked.
    pub(super) fn place(&mut self, len: usize) -> (u32, *mut u8) {
        let offset = self.used;
        assert!(offset + len <= SCRATCH_CAP);
        self.used += len;
        (offset as u32, (self.scratch.at + offset) as *mut u8)
    }

    /// The bytes given out, once each of them is there. Under the feed's
    /// lock, or where this is no longer the feed's: no more are given out
    /// meanwhile.
    pub(super) fn bytes(&mut self) -> &mut [u8] {
        self.scratch.flight.wait();
        // SAFETY: `used` bytes of memory kept for the run, written by nobody
        // now (above), and lent out by this owner alone.
        unsafe { std::slice::from_raw_parts_mut(self.scratch.at as *mut u8, self.used) }
    }

    /// Writes the blocks that have their place into upload memory: the
    /// writes, and title memory (the heap's, from `heap_start`) in the gaps
    /// between them.
    pub(super) fn join(&mut self, heap_start: usize) {
        self.scratch.flight.wait();
        // SAFETY: as in `bytes`; only read here.
        let scratch =
            unsafe { std::slice::from_raw_parts(self.scratch.at as *const u8, self.used) };
        for (block, &place) in self.blocks.iter().zip(&self.places) {
            let data = place as *mut u8;
            let block_len = (block.end - block.start) as usize;
            let group = &mut self.writes[block.first..block.first + block.count];
            if !block.has_overlap {
                // Non-overlapping writes are already sorted by `w.at`: stream
                // strictly sequentially into write-combined upload memory.
                let mut cursor = block.start;
                for w in group.iter() {
                    if w.at > cursor {
                        let gap_len = (w.at - cursor) as usize;
                        let dst_off = (cursor - block.start) as usize;
                        // SAFETY: `data` is mapped upload memory of `block_len` bytes,
                        // written sequentially left-to-right.
                        let dst = unsafe { data.add(dst_off) };
                        take(heap_start + cursor as usize, dst, gap_len);
                    }
                    let dst_off = (w.at - block.start) as usize;
                    let from = w.scratch_off as usize;
                    let bytes = &scratch[from..from + w.len as usize];
                    // SAFETY: `data` is mapped upload memory of `block_len` bytes,
                    // written sequentially left-to-right.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            bytes.as_ptr(),
                            data.add(dst_off),
                            bytes.len(),
                        );
                    }
                    cursor = w.at + u64::from(w.len);
                }
            } else {
                assemble_block(
                    block.start,
                    block.end,
                    group,
                    scratch,
                    &mut self.buf,
                    |gap_at, dst| {
                        take(heap_start + gap_at as usize, dst.as_mut_ptr(), dst.len());
                    },
                );
                // SAFETY: `data` is mapped upload memory of `block_len` bytes,
                // written sequentially in one burst.
                unsafe { std::ptr::copy_nonoverlapping(self.buf.as_ptr(), data, block_len) };
            }
        }
    }

    /// Emptied, for the next that wants one.
    pub(super) fn give_back(mut self) {
        self.used = 0;
        self.writes.clear();
        self.blocks.clear();
        self.places.clear();
        if self.buf.capacity() > MAX_SPAN_BYTES as usize {
            self.buf = Vec::new();
        }
        SPARE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(self);
    }
}

/// One copy counted in a [`Flight`]; it lands when this is dropped.
enum Landing {
    Scratch(&'static Scratch),
    Queued(Arc<Flight>),
}

impl Drop for Landing {
    fn drop(&mut self) {
        match self {
            Landing::Scratch(scratch) => scratch.flight.land(),
            Landing::Queued(flight) => flight.land(),
        }
    }
}

/// Title bytes that have their place and are to be taken.
struct Bytes {
    from: usize,
    to: *mut u8,
    len: usize,
    _landing: Landing,
}

impl Bytes {
    fn take(self) {
        take(self.from, self.to, self.len);
    }
}

/// Small writes whose blocks have their places and are to be joined.
struct Join {
    small: Small,
    heap_start: usize,
    _landing: Landing,
}

/// What one section of the feed's lock left to do ([`Later::run`]).
#[derive(Default)]
pub(super) struct Later {
    /// Most sections leave one.
    first: Option<Bytes>,
    more: Vec<Bytes>,
    joins: Vec<Join>,
}

impl Later {
    fn push(&mut self, bytes: Bytes) {
        match self.first {
            None => self.first = Some(bytes),
            Some(_) => self.more.push(bytes),
        }
    }

    /// `len` title bytes at `from` go to `to`, a place of `small`'s.
    pub(super) fn scratch(&mut self, small: &Small, from: usize, to: *mut u8, len: usize) {
        small.scratch.flight.begin();
        let _landing = Landing::Scratch(small.scratch);
        self.push(Bytes {
            from,
            to,
            len,
            _landing,
        });
    }

    /// `len` title bytes at `from` go to `to`, the upload memory of a copy
    /// queued with those of `flight`.
    pub(super) fn upload(&mut self, flight: &Arc<Flight>, from: usize, to: *mut u8, len: usize) {
        flight.begin();
        let _landing = Landing::Queued(flight.clone());
        self.push(Bytes {
            from,
            to,
            len,
            _landing,
        });
    }

    /// `small` is to be joined into the upload memory of copies queued with
    /// those of `flight`.
    pub(super) fn join(&mut self, flight: &Arc<Flight>, small: Small, heap_start: usize) {
        flight.begin();
        let _landing = Landing::Queued(flight.clone());
        self.joins.push(Join {
            small,
            heap_start,
            _landing,
        });
    }

    /// Takes the bytes. Never waits: also before this thread waits for
    /// others under the feed's lock, since it would wait for its own.
    pub(super) fn take_bytes(&mut self) {
        if let Some(bytes) = self.first.take() {
            bytes.take();
        }
        self.more.drain(..).for_each(Bytes::take);
    }

    /// All of it, with the feed's lock let go: the bytes first, since a join
    /// waits for those of its batch, this thread's among them.
    pub(super) fn run(&mut self) {
        self.take_bytes();
        for Join {
            mut small,
            heap_start,
            _landing,
        } in self.joins.drain(..)
        {
            small.join(heap_start);
            small.give_back();
        }
    }
}
