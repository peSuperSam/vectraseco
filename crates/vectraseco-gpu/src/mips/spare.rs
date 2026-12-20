//! Blocks for transient buffers, kept for the next one of their size.
//!
//! A block is cleared when it is made and not again when it is handed out
//! again: a buffer's bytes are read only once every one of them has landed
//! (`super::landed`), and a request that brings fewer than its destination
//! holds clears the rest itself (`vectraseco_hle` dstorage
//! `into_destination`). Clearing and paging in megabytes for each read was
//! work on the thread that asks for a level, while textures stream in.
//!
//! Sizes are rounded up to a power of two; a block over [`LARGEST`] is made
//! and freed as it is asked for.

use std::alloc::Layout;
use std::sync::{Mutex, PoisonError};

const SMALLEST: usize = 4 << 10;
const LARGEST: usize = 16 << 20;
/// The most bytes kept for later.
const KEPT: usize = 64 << 20;
const CLASSES: usize = (LARGEST / SMALLEST).trailing_zeros() as usize + 1;

struct Spare {
    free: [Vec<usize>; CLASSES],
    bytes: usize,
}

static SPARE: Mutex<Spare> = Mutex::new(Spare::new());

/// The size of the block that holds `len` bytes.
fn size(len: usize) -> usize {
    if len > LARGEST { len } else { len.max(SMALLEST).next_power_of_two() }
}

/// The class of a block's size; none for one that is not kept.
fn class(size: usize) -> Option<usize> {
    (size <= LARGEST).then(|| (size / SMALLEST).trailing_zeros() as usize)
}

impl Spare {
    const fn new() -> Self {
        Self { free: [const { Vec::new() }; CLASSES], bytes: 0 }
    }

    fn take(&mut self, size: usize) -> Option<usize> {
        let at = self.free[class(size)?].pop()?;
        self.bytes -= size;
        Some(at)
    }

    /// Keeps the block; false if it is not to be kept.
    fn keep(&mut self, at: usize, size: usize) -> bool {
        let Some(class) = class(size).filter(|_| self.bytes + size <= KEPT) else {
            return false;
        };
        self.free[class].push(at);
        self.bytes += size;
        true
    }
}

fn layout(size: usize) -> Layout {
    Layout::from_size_align(size, 16).expect("a block's size")
}

/// A block of at least `len` bytes, with what an earlier one left in it.
pub(super) fn take(len: usize) -> *mut u8 {
    let size = size(len);
    let kept = SPARE.lock().unwrap_or_else(PoisonError::into_inner).take(size);
    if let Some(at) = kept {
        return at as *mut u8;
    }
    let layout = layout(size);
    // SAFETY: the size is not 0.
    let at = unsafe { std::alloc::alloc_zeroed(layout) };
    if at.is_null() {
        std::alloc::handle_alloc_error(layout);
    }
    at
}

/// Gives the block back.
///
/// # Safety
/// `at` is [`take`]'s block for the same `len`, given back once and used by
/// nothing any more.
pub(super) unsafe fn give(at: *mut u8, len: usize) {
    let size = size(len);
    if !SPARE.lock().unwrap_or_else(PoisonError::into_inner).keep(at as usize, size) {
        // SAFETY: `take`'s allocation of this size, by the contract.
        unsafe { std::alloc::dealloc(at, layout(size)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_fall_into_classes_and_large_ones_into_none() {
        assert_eq!((size(1), class(size(1))), (4 << 10, Some(0)));
        assert_eq!((size(4097), class(size(4097))), (8 << 10, Some(1)));
        assert_eq!((size(LARGEST), class(size(LARGEST))), (LARGEST, Some(CLASSES - 1)));
        assert_eq!((size(LARGEST + 1), class(size(LARGEST + 1))), (LARGEST + 1, None));
    }

    #[test]
    fn a_kept_block_serves_its_size_only_and_the_limit_holds() {
        let mut s = Spare::new();
        assert!(s.keep(0x1000, 8 << 10));
        assert_eq!(s.take(4 << 10), None);
        assert_eq!(s.take(8 << 10), Some(0x1000));
        assert_eq!((s.take(8 << 10), s.bytes), (None, 0));
        for i in 0..KEPT / LARGEST {
            assert!(s.keep(i + 1, LARGEST));
        }
        assert!(!s.keep(99, SMALLEST), "full");
        assert!(!Spare::new().keep(1, LARGEST + 1), "never kept");
    }
}
