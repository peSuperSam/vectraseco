//! Diagnostics: where indirect arguments lie and who writes them
//! (`docs/plans/plano-0.1.4-gpu.md`).
//!
//! Four captures of Route 3 showed 5,500 to 7,400 indirect mesh draws a
//! frame about 0.9 us apart. A first session with these counts found every
//! argument in the card's memory already; outside the game an indirect mesh
//! draw takes 0.4 us from there, 0.5 to 0.6 with state set between, and a
//! direct one 0.05. So the question is which records the CPU wrote: those in
//! the fed graphics heap ([`crate::heapfeed`]) outside the card's own ranges
//! and written by no shader. Such a record could be drawn directly if its
//! bytes are final when the draw is recorded, so each is read then and again
//! at its list's submission ([`Records`]).
//!
//! Nothing here changes what is recorded.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Per block of the fed heap ([`BLOCK`] bytes), the last frame a shader or a
/// copy on the card was declared to write it. A declared range may be wider
/// than what is written; one over [`WIDE`] bytes is only counted.
static WRITTEN: Mutex<Option<HashMap<u64, u64>>> = Mutex::new(None);
static WIDE_WRITES: AtomicU64 = AtomicU64::new(0);
const BLOCK: u64 = 256;
const WIDE: u64 = 1 << 20;
/// A block written longer ago than this many frames is another use of the
/// memory.
const RECENT: u64 = 4;

/// The card may write `[address, address + len)` of the fed heap.
pub(crate) fn written(address: u64, len: u64) {
    if len > WIDE {
        WIDE_WRITES.fetch_add(1, Relaxed);
        return;
    }
    let frame = crate::frame::current();
    let mut all = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    for block in blocks(address, len) {
        all.insert(block, frame);
    }
}

fn blocks(address: u64, len: u64) -> std::ops::Range<u64> {
    address / BLOCK..address.saturating_add(len).div_ceil(BLOCK)
}

fn card_wrote(address: u64, len: u64) -> bool {
    let frame = crate::frame::current();
    let all = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    all.as_ref().is_some_and(|all| {
        blocks(address, len).any(|b| all.get(&b).is_some_and(|&at| at + RECENT >= frame))
    })
}

/// What one kind of indirect execution is told apart by.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Asked {
    kind: u32,
    arguments: &'static str,
    /// The count's place, if there is a count.
    count: Option<&'static str>,
}

#[derive(Clone, Copy, Default)]
struct Sum {
    times: u64,
    /// Those that may run more than one record.
    several: u64,
    /// Of the records read on the CPU: those that draw nothing, and those
    /// that could not be read.
    empty: u64,
    unread: u64,
    /// Those read again at a submission, and of them those with other bytes.
    sent: u64,
    changed: u64,
}

static ASKED: Mutex<Option<HashMap<Asked, Sum>>> = Mutex::new(None);

fn sum(key: Asked, add: impl FnOnce(&mut Sum)) {
    let mut all = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    add(all.get_or_insert_default().entry(key).or_default());
}

/// The longest record read: an indexed draw's five words.
const WORDS: usize = 5;

fn words(kind: u32) -> usize {
    match kind {
        0 => 4,
        1 => 5,
        _ => 3,
    }
}

fn read(address: u64, kind: u32) -> Option<[u32; WORDS]> {
    let mut bytes = [0u8; WORDS * 4];
    let len = words(kind) * 4;
    crate::host::read_title(address as *const u8, &mut bytes[..len]).then(|| {
        std::array::from_fn(|i| u32::from_le_bytes(std::array::from_fn(|b| bytes[i * 4 + b])))
    })
}

/// Whether a record draws or runs nothing: a draw with no vertices or
/// instances, groups of none in a dimension.
fn empty(kind: u32, record: &[u32; WORDS]) -> bool {
    let counts = if kind < 2 { 2 } else { 3 };
    record[..counts].contains(&0)
}

/// The records the CPU wrote that a host list's indirect executions read, as
/// they were when recorded.
#[derive(Default)]
pub(crate) struct Records(Vec<(u64, Asked, [u32; WORDS])>);

impl Records {
    /// An indirect execution of `kind` recorded: `len` bytes of arguments at
    /// title address `address`, for at most `max` records.
    pub(crate) fn asked(
        &mut self,
        (kind, max): (u32, u32),
        (address, len): (u64, u64),
        arguments: &crate::shadow::Shadow,
        count: Option<&crate::shadow::Shadow>,
    ) {
        let place = match arguments.placement() {
            "fed" if crate::heapfeed::card_owns(address as usize) => {
                "fed, in the card's own ranges"
            }
            "fed" if card_wrote(address, len) => "fed, where shaders write",
            "fed" => "fed, by the CPU",
            other => other,
        };
        let key = Asked {
            kind,
            arguments: place,
            count: count.map(|c| c.placement()),
        };
        let record = (place == "fed, by the CPU" && max <= 1 && count.is_none())
            .then(|| read(address, kind));
        sum(key, |s| {
            s.times += 1;
            s.several += u64::from(max > 1);
            match record {
                Some(Some(r)) => s.empty += u64::from(empty(kind, &r)),
                Some(None) => s.unread += 1,
                None => {}
            }
        });
        if let Some(Some(r)) = record {
            self.0.push((address, key, r));
        }
    }

    /// At the list's submission: each record against its bytes now.
    pub(crate) fn check(&mut self) {
        for (address, key, then) in self.0.drain(..) {
            let same = read(address, key.kind) == Some(then);
            sum(key, |s| {
                s.sent += 1;
                s.changed += u64::from(!same);
            });
        }
    }

    pub(crate) fn reuse(&mut self) {
        self.0.clear();
    }
}

/// The diagnostics report's line, per frame since the last.
pub(crate) fn report(frames: f64) {
    let frames = frames.max(1.0);
    let taken = |n: u64| n as f64 / frames;
    let Some(all) = ASKED.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    let mut rows: Vec<_> = all.into_iter().collect();
    rows.sort_by_key(|(_, s)| std::cmp::Reverse(s.times));
    let mut text = String::new();
    for (a, s) in rows {
        let kind = match a.kind {
            0 => "draw",
            1 => "indexed draw",
            2 => "dispatch",
            10 => "mesh draw",
            _ => "other",
        };
        let _ = write!(
            text,
            "; {kind}, arguments {}, count {}: {:.1} ({:.1} of several records; read on the CPU: {:.1} empty, {:.1} \
             unreadable, {:.1} read again at the submission and {:.2} of them changed)",
            a.arguments,
            a.count.unwrap_or("none"),
            taken(s.times),
            taken(s.several),
            taken(s.empty),
            taken(s.unread),
            taken(s.sent),
            taken(s.changed),
        );
    }
    tracing::info!(
        "indirect executions a frame, by where their arguments lie and who writes them; {:.1} declared writes of the \
         fed heap over 1 MB not looked at{text}",
        taken(WIDE_WRITES.swap(0, Relaxed)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_is_met_by_any_shared_byte() {
        assert_eq!(blocks(256, 256), 1..2);
        assert_eq!(blocks(255, 2), 0..2);
        assert_eq!(blocks(512, 12), 2..3);
    }

    #[test]
    fn a_record_with_a_zero_count_is_empty() {
        assert!(empty(10, &[0, 1, 1, 0, 0]));
        assert!(!empty(10, &[4, 1, 1, 0, 0]));
        // A draw's first vertex may be 0; its instances may not.
        assert!(!empty(0, &[3, 1, 0, 0, 0]));
        assert!(empty(1, &[3, 0, 0, 0, 0]));
    }

    #[test]
    fn a_record_changed_before_the_submission_is_found() {
        let mut memory = [4u32, 1, 1, 0, 0];
        let at = memory.as_mut_ptr();
        let key = Asked {
            kind: 77,
            arguments: "a test",
            count: None,
        };
        let mut records = Records::default();
        let then = read(at as u64, 77).unwrap();
        records.0.push((at as u64, key, then));
        records.0.push((at as u64, key, [9, 1, 1, 0, 0]));
        records.check();
        let all = ASKED.lock().unwrap();
        let s = all.as_ref().unwrap()[&key];
        assert_eq!((s.sent, s.changed), (2, 1));
    }
}
