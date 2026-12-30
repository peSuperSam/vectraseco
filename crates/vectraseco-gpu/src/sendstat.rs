//! How much of what goes up whole at a write lock's close had to go up
//! (diagnostics builds).
//!
//! A buffer object (`crate::bufobj`) or a taken buffer (`crate::wcheap`)
//! goes up from title memory whole each time the title closes a write lock
//! on it. Counted here, over those uploads: the bytes the lock asked for, and
//! the bytes in blocks of [`BLOCK`] that are other than the ones the buffer's
//! last upload took. What a shader wrote to the copy between two uploads is
//! not seen: a block the title left alone counts as the same.
//!
//! A big buffer object's upload takes only the part written since the one
//! before (`crate::shadow`'s `part_to_send`). [`holds`] checks that rule: what
//! its copy then holds against title memory.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use crate::watch::PAGE;

/// The bytes compared together.
const BLOCK: usize = 4096;
/// The buffers named in the report, by the bytes they sent.
const NAMED: usize = 12;
/// The size classes of the report: up to this many bytes, and larger.
const CLASSES: [usize; 4] = [4 << 10, 64 << 10, 512 << 10, 2 << 20];

/// What some uploads took.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Tally {
    sends: u64,
    bytes: u64,
    /// The bytes that went up of them.
    up: u64,
    /// Uploads at a close, whose lock is known, and their bytes; of these the
    /// bytes in the lock.
    closes: u64,
    close_bytes: u64,
    locked: u64,
    /// Uploads after another of the same buffer, and their bytes; of these
    /// the bytes in blocks that changed, and from the first such block to
    /// the last.
    again: u64,
    again_bytes: u64,
    changed: u64,
    span: u64,
    /// Of `again`, the uploads with no block changed.
    same: u64,
}

impl Tally {
    fn add(&mut self, o: &Tally) {
        self.sends += o.sends;
        self.bytes += o.bytes;
        self.up += o.up;
        self.closes += o.closes;
        self.close_bytes += o.close_bytes;
        self.locked += o.locked;
        self.again += o.again;
        self.again_bytes += o.again_bytes;
        self.changed += o.changed;
        self.span += o.span;
        self.same += o.same;
    }

    fn line(&self, frames: f64) -> String {
        let mb = |n: u64| n as f64 / 1e6 / frames;
        let part = |n: u64, of: u64| 100.0 * n as f64 / of.max(1) as f64;
        format!(
            "{:.1} uploads, {:.2} MB, {:.2} MB of it sent; the locks asked for {:.0}% of the bytes ({:.1} known); after \
             another {:.1}, {:.2} MB: changed {:.0}%, first to last change {:.0}%, nothing changed \
             in {:.1}",
            self.sends as f64 / frames,
            mb(self.bytes),
            mb(self.up),
            part(self.locked, self.close_bytes),
            self.closes as f64 / frames,
            self.again as f64 / frames,
            mb(self.again_bytes),
            part(self.changed, self.again_bytes),
            part(self.span, self.again_bytes),
            self.same as f64 / frames,
        )
    }
}

/// A buffer seen going up.
struct Buffer {
    len: usize,
    /// A sum of each block as it last went up.
    blocks: Vec<u64>,
    since: Tally,
}

static BUFFERS: Mutex<Option<HashMap<usize, Buffer>>> = Mutex::new(None);

fn buffers() -> MutexGuard<'static, Option<HashMap<usize, Buffer>>> {
    BUFFERS.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// The lock this thread is closing: its pointer and size.
    static CLOSING: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
}

/// While it lives, this thread's uploads are the close of a lock.
pub(crate) struct Closing;

impl Drop for Closing {
    fn drop(&mut self) {
        CLOSING.set(None);
    }
}

/// The title closes a write lock on `size` bytes at `ptr`.
pub(crate) fn closing(ptr: usize, size: usize) -> Closing {
    CLOSING.set(Some((ptr, size)));
    Closing
}

fn sum(block: &[u8]) -> u64 {
    let (words, rest) = block.as_chunks::<8>();
    let mix = |h: u64, w: u64| (h ^ w).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
    let h = words
        .iter()
        .fold(block.len() as u64, |h, w| mix(h, u64::from_le_bytes(*w)));
    rest.iter().fold(h, |h, &b| mix(h, u64::from(b)))
}

/// What the upload of `sums` (the blocks of `len` bytes at `start`) took,
/// `last` the sums of the buffer's upload before it.
fn judge(
    start: usize,
    len: usize,
    lock: Option<(usize, usize)>,
    sums: &[u64],
    last: Option<&[u64]>,
) -> Tally {
    let mut t = Tally {
        sends: 1,
        bytes: len as u64,
        ..Tally::default()
    };
    if let Some((ptr, size)) = lock {
        let from = ptr.clamp(start, start + len);
        let to = ptr.saturating_add(size).clamp(from, start + len);
        t.closes = 1;
        t.close_bytes = len as u64;
        t.locked = (to - from) as u64;
    }
    if let Some(last) = last {
        t.again = 1;
        t.again_bytes = len as u64;
        let bytes = |k: usize| BLOCK.min(len - k * BLOCK) as u64;
        let (mut first, mut end) = (None, 0);
        for k in (0..sums.len()).filter(|&k| last.get(k) != Some(&sums[k])) {
            t.changed += bytes(k);
            first.get_or_insert(k * BLOCK);
            end = k * BLOCK + bytes(k) as usize;
        }
        t.span = (end - first.unwrap_or(0)) as u64;
        t.same = u64::from(first.is_none());
    }
    t
}

/// The copies' bytes as the uploads leave them, by the buffer's start: the
/// copy's number, and the bytes.
static COPIES: Mutex<Option<HashMap<usize, (u64, Vec<u8>)>>> = Mutex::new(None);
/// Uploads checked, and those that left a page out.
static CHECKED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Copy `copy` of the buffer at `start` gets `part` of `bytes`, the buffer's
/// now, by the asking `went`: it then holds all of `bytes`, but for pages
/// written since that asking, which the next upload takes. Called in the
/// order of the uploads. Whether it does.
pub(crate) fn holds(
    copy: u64,
    start: usize,
    bytes: &[u8],
    part: (usize, usize),
    went: u64,
) -> bool {
    let mut all = COPIES.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    let (of, held) = all.entry(start).or_default();
    if *of != copy || held.len() != bytes.len() {
        if part != (0, bytes.len()) {
            // Its first upload was not seen here.
            return true;
        }
        (*of, *held) = (copy, bytes.to_vec());
        return true;
    }
    held[part.0..part.1].copy_from_slice(&bytes[part.0..part.1]);
    CHECKED[0].fetch_add(1, Relaxed);
    if held == bytes {
        return true;
    }
    // Asked after `bytes` was read: a write it shows is in the answer.
    let since = crate::watch::writes_fresh(start, start + bytes.len());
    let missed = (0..bytes.len()).step_by(BLOCK).find(|&at| {
        let to = (at + BLOCK).min(bytes.len());
        held[at..to] != bytes[at..to]
            && !since.as_ref().is_some_and(|(_, pages)| {
                let of = (start + at) / PAGE..=(start + to - 1) / PAGE;
                pages.iter().any(|(p, w)| of.contains(p) && *w > went)
            })
    });
    let Some(at) = missed else {
        return true;
    };
    if CHECKED[1].fetch_add(1, Relaxed) < 8 {
        tracing::error!(
            start = format_args!("{start:#x}"),
            len = bytes.len(),
            at,
            part = ?part,
            "part uploads: an upload left out a page the title wrote (the first 8 are said)"
        );
    }
    held.copy_from_slice(bytes);
    false
}

/// `bytes`, the whole of the buffer at `start`, were due; `up` of them went
/// up.
pub(crate) fn sent(start: usize, bytes: &[u8], up: u64) {
    let sums: Vec<u64> = bytes.chunks(BLOCK).map(sum).collect();
    let len = bytes.len();
    let mut all = buffers();
    let all = all.get_or_insert_default();
    // Another buffer at the address has another length, mostly; one of the
    // same length counts as the one before.
    let known = all.get(&start).filter(|b| b.len == len);
    let mut t = judge(
        start,
        len,
        CLOSING.get(),
        &sums,
        known.map(|b| &b.blocks[..]),
    );
    t.up = up;
    let buffer = all.entry(start).or_insert_with(|| Buffer {
        len,
        blocks: Vec::new(),
        since: Tally::default(),
    });
    buffer.len = len;
    buffer.blocks = sums;
    buffer.since.add(&t);
}

/// The frame lines, of the uploads since the last report.
pub(crate) fn report(frames: f64) {
    let mut taken: Vec<(usize, usize, Tally)> = Vec::new();
    if let Some(all) = buffers().as_mut() {
        // One that sent nothing since the last report is let go: its next
        // upload counts as a first.
        all.retain(|&start, b| {
            let t = std::mem::take(&mut b.since);
            taken.push((start, b.len, t));
            t.sends > 0
        });
    }
    taken.retain(|b| b.2.sends > 0);
    if taken.is_empty() {
        return;
    }
    tracing::debug!(
        "  part uploads checked since the start: {}, with a page left out {}",
        CHECKED[0].load(Relaxed),
        CHECKED[1].load(Relaxed)
    );
    let mut total = Tally::default();
    let mut classes = [Tally::default(); CLASSES.len() + 1];
    for (_, len, t) in &taken {
        total.add(t);
        classes[CLASSES.partition_point(|most| most < len)].add(t);
    }
    tracing::debug!(
        "  whole uploads of buffers per frame: {}",
        total.line(frames)
    );
    for (k, t) in classes.iter().enumerate().filter(|(_, t)| t.sends > 0) {
        let size = match CLASSES.get(k) {
            Some(most) => format!("up to {} KiB", most >> 10),
            None => "larger".to_owned(),
        };
        tracing::debug!(
            "  whole uploads of buffers per frame, {size}: {}",
            t.line(frames)
        );
    }
    taken.sort_unstable_by_key(|b| std::cmp::Reverse(b.2.bytes));
    for (start, len, t) in taken.iter().take(NAMED) {
        tracing::debug!(
            "  whole uploads of buffers per frame, {start:#x} of {len} bytes: {}",
            t.line(frames)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sums(bytes: &[u8]) -> Vec<u64> {
        bytes.chunks(BLOCK).map(sum).collect()
    }

    #[test]
    fn a_change_counts_its_blocks_and_the_span_between() {
        let len = 5 * BLOCK + 100;
        let mut bytes = vec![7u8; len];
        let before = sums(&bytes);
        assert_eq!(before.len(), 6);
        let t = judge(0x1000, len, None, &before, None);
        assert_eq!((t.sends, t.again, t.closes), (1, 0, 0));
        let t = judge(0x1000, len, None, &before, Some(&before));
        assert_eq!((t.again, t.same, t.changed, t.span), (1, 1, 0, 0));
        // One byte in the second block, and the last of the short one.
        bytes[BLOCK + 5] = 8;
        bytes[len - 1] = 8;
        let t = judge(0x1000, len, None, &sums(&bytes), Some(&before));
        assert_eq!(t.changed, (BLOCK + 100) as u64);
        assert_eq!(t.span, (len - BLOCK) as u64);
        assert_eq!((t.again_bytes, t.same), (len as u64, 0));
    }

    #[test]
    fn a_lock_counts_only_what_of_it_lies_in_the_buffer() {
        let locked = |lock| judge(1000, 500, Some(lock), &[1], None).locked;
        assert_eq!(locked((1000, 500)), 500);
        assert_eq!(locked((1100, 50)), 50);
        assert_eq!(locked((1400, 500)), 100);
        assert_eq!(locked((900, 200)), 100);
        assert_eq!(locked((2000, 10)), 0);
        assert_eq!(locked((1100, usize::MAX)), 400);
    }

    /// A page left out is found; an address no other test uses.
    #[test]
    fn a_page_an_upload_left_out_is_found() {
        const AT: usize = 0x7eed_0000_0000;
        let mut bytes = vec![1u8; 3 * BLOCK];
        assert!(holds(1, AT, &bytes, (0, 3 * BLOCK), 1));
        bytes[0] = 2;
        assert!(holds(1, AT, &bytes, (0, BLOCK), 2));
        assert!(holds(1, AT, &bytes, (0, 0), 3));
        bytes[2 * BLOCK] = 2;
        assert!(!holds(1, AT, &bytes, (0, BLOCK), 4));
        // Another copy at the address starts anew.
        assert!(holds(2, AT, &bytes[..BLOCK], (0, BLOCK), 5));
    }

    #[test]
    fn a_closed_lock_is_that_threads_and_ends_with_its_close() {
        {
            let _closing = closing(16, 32);
            assert_eq!(CLOSING.get(), Some((16, 32)));
            std::thread::spawn(|| assert_eq!(CLOSING.get(), None))
                .join()
                .unwrap();
        }
        assert_eq!(CLOSING.get(), None);
    }

    /// Through the table, at an address no other test uses.
    #[test]
    fn uploads_of_a_buffer_are_held_against_the_one_before() {
        const AT: usize = 0x7eee_0000_0000;
        let mut bytes = vec![1u8; 3 * BLOCK];
        sent(AT, &bytes, bytes.len() as u64);
        bytes[BLOCK] = 2;
        {
            let _closing = closing(AT + BLOCK, BLOCK);
            sent(AT, &bytes, BLOCK as u64);
        }
        sent(AT, &bytes, 0);
        // Another buffer there.
        sent(AT, &bytes[..BLOCK], BLOCK as u64);
        let since = buffers().as_mut().unwrap().remove(&AT).unwrap().since;
        let whole = 3 * BLOCK as u64;
        assert_eq!((since.sends, since.closes, since.again), (4, 1, 2));
        assert_eq!(since.up, whole + 2 * BLOCK as u64);
        assert_eq!((since.close_bytes, since.locked), (whole, BLOCK as u64));
        assert_eq!(
            (since.again_bytes, since.changed),
            (2 * whole, BLOCK as u64)
        );
        assert_eq!(since.same, 1);
        assert!(
            since.line(1.0).contains("changed 17%"),
            "{}",
            since.line(1.0)
        );
    }
}
