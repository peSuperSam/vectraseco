//! The watched memory ranges of the heap pass ([`super::Picks`]), and which
//! of them a pass's changes meet.
//!
//! A pass has some 80,000 ranges, one a slot, and changes enough that a
//! search for each costs more than a look at every range. The ranges lie in
//! one list in no order, so the look goes through memory in a row, and most
//! are told off by a mark for the block of memory they lie in, from a table
//! small enough to stay beside the processor. (In ordered maps, as they were,
//! each step was a wait for memory: a millisecond a frame.)

use super::meets;

/// The blocks of memory marked: 64 KiB.
const BLOCK: u32 = 16;
/// The marks, a bit each (8 KiB in all); blocks this many apart share one.
const MARKS: usize = 1 << 16;
/// A range over more blocks than this is compared with the changes at once.
const MOST_BLOCKS: u64 = 4;

struct Watch {
    start: u64,
    end: u64,
    slot: u32,
}

pub(in crate::draw) struct Watches {
    all: Vec<Watch>,
    /// By slot, its place in `all`.
    at: crate::host::FastMap<u32, u32>,
    /// All clear between looks.
    marks: Box<[u64]>,
}

impl Default for Watches {
    fn default() -> Watches {
        Watches {
            all: Vec::new(),
            at: Default::default(),
            marks: vec![0; MARKS / 64].into(),
        }
    }
}

/// The first and last block of `[start, end)`; of an empty range, its
/// start's.
fn blocks(start: u64, end: u64) -> (u64, u64) {
    let last = end.max(start.saturating_add(1)) - 1;
    (start >> BLOCK, last >> BLOCK)
}

/// The word and the bit of a block's mark.
fn mark(block: u64) -> (usize, u64) {
    let at = block as usize % MARKS;
    (at / 64, 1 << (at % 64))
}

impl Watches {
    /// `slot`, which watches nothing yet, watches `[start, end)`.
    pub(super) fn insert(&mut self, (start, end): (u64, u64), slot: u32) {
        let was = self.at.insert(slot, self.all.len() as u32);
        debug_assert!(was.is_none(), "slot {slot} watches two ranges");
        self.all.push(Watch { start, end, slot });
    }

    /// `slot` watches nothing any more.
    pub(super) fn remove(&mut self, slot: u32) {
        let Some(at) = self.at.remove(&slot) else {
            return;
        };
        self.all.swap_remove(at as usize);
        if let Some(moved) = self.all.get(at as usize) {
            self.at.insert(moved.slot, at);
        }
    }

    #[cfg(test)]
    pub(in crate::draw) fn is_empty(&self) -> bool {
        self.all.is_empty() && self.at.is_empty()
    }

    /// Adds to `out` the slots whose range one of `changes` meets. `changes`:
    /// apart and in order ([`super::joined`]).
    pub(super) fn meeting(&mut self, changes: &[(u64, u64)], out: &mut Vec<u32>) {
        for &(from, to) in changes {
            let (first, last) = blocks(from, to);
            if last - first >= MARKS as u64 {
                self.marks.fill(u64::MAX);
                break;
            }
            for block in first..=last {
                let (word, bit) = mark(block);
                self.marks[word] |= bit;
            }
        }
        for watch in &self.all {
            let (first, last) = blocks(watch.start, watch.end);
            let marked = |block| {
                let (word, bit) = mark(block);
                self.marks[word] & bit != 0
            };
            // Both ends always: most ranges lie in one block or two, and
            // which it is the processor cannot guess.
            let near = marked(first)
                | marked(last)
                | (last - first > 1
                    && (last - first >= MOST_BLOCKS || (first + 1..last).any(marked)));
            if near && meets(changes, (watch.start, watch.end)) {
                out.push(watch.slot);
            }
        }
        self.marks.fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::super::joined;
    use super::*;
    use std::collections::BTreeMap;

    fn numbers(mut state: u64) -> impl FnMut(u64) -> u64 {
        move |below| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 32) % below
        }
    }

    /// The slots a look at every range finds.
    fn walked(all: &BTreeMap<u32, (u64, u64)>, changes: &[(u64, u64)]) -> Vec<u32> {
        all.iter()
            .filter(|(_, watch)| meets(changes, **watch))
            .map(|(&slot, _)| slot)
            .collect()
    }

    #[test]
    fn finds_what_a_look_at_every_range_finds() {
        // Bytes apart and blocks apart; ranges and changes of none to many
        // blocks.
        for (seed, scale) in [(0x1234_5678_9abc_def0, 1), (77, 1 << 9), (5, 1 << 14)] {
            let mut next = numbers(seed);
            let mut watches = Watches::default();
            let mut all = BTreeMap::new();
            for step in 0..6_000 {
                let slot = next(500) as u32;
                let long = 1 << next(14);
                let start = next(1 << 14) * scale;
                let watch = (start, start + next(long) * scale);
                watches.remove(slot);
                all.remove(&slot);
                if next(3) > 0 {
                    all.insert(slot, watch);
                    watches.insert(watch, slot);
                }
                if step % 5 == 0 {
                    let count = if step % 10 == 0 { 3 } else { 400 };
                    let changes = (0..next(count))
                        .map(|_| {
                            let start = next(1 << 14) * scale;
                            (start, start + next(300) * scale)
                        })
                        .collect();
                    let changes = joined(changes);
                    let mut found = Vec::new();
                    watches.meeting(&changes, &mut found);
                    found.sort_unstable();
                    assert_eq!(found, walked(&all, &changes), "{changes:?}");
                }
            }
            for slot in all.into_keys() {
                watches.remove(slot);
            }
            assert!(watches.is_empty());
        }
    }

    #[test]
    fn finds_ranges_at_the_ends_of_the_address_space_and_of_a_change() {
        let mut watches = Watches::default();
        watches.insert((0, u64::MAX), 1);
        watches.insert((0, 8), 2);
        watches.insert((8, 16), 3);
        watches.insert((16, 24), 4);
        watches.insert((u64::MAX - 1, u64::MAX), 5);
        // Over the end of a block.
        watches.insert((0x2_fff0, 0x3_0010), 6);
        let mut met = |changes: &[(u64, u64)]| {
            let mut out = Vec::new();
            watches.meeting(changes, &mut out);
            out.sort_unstable();
            out
        };
        assert_eq!(met(&[(8, 16)]), [1, 3]);
        assert_eq!(met(&[(7, 9)]), [1, 2, 3]);
        assert_eq!(met(&[(0, 1), (23, 24)]), [1, 2, 4]);
        assert_eq!(met(&[(u64::MAX - 1, u64::MAX)]), [1, 5]);
        assert_eq!(met(&[(0x3_0000, 0x3_0001)]), [1, 6]);
        assert_eq!(met(&[(0x3_0010, 0x3_0011)]), [1]);
        assert_eq!(met(&[(0, u64::MAX)]), [1, 2, 3, 4, 5, 6]);
        assert_eq!(met(&[]), []);
    }

    #[ignore = "microbenchmark"]
    #[test]
    fn bench_the_look_against_ordered_maps() {
        let mut next = numbers(7);
        let mut watches = Watches::default();
        // As they were: ranges in order, each with its slots.
        let mut map: BTreeMap<(u64, u64), std::collections::BTreeSet<u32>> = BTreeMap::new();
        for slot in 0..80_000 {
            let start = next(1 << 30) * 4;
            let watch = (start, start + (64 << next(12)));
            watches.insert(watch, slot);
            map.entry(watch).or_default().insert(slot);
        }
        // What a frame does between two passes: other memory, more than the
        // processor keeps.
        let mut other = vec![1u64; 128 << 17];
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for count in [1, 10, 100, 300, 1_000, 5_000] {
            let changes = joined(
                (0..count)
                    .map(|_| next(1 << 30) * 4)
                    .map(|a| (a, a + 4096))
                    .collect(),
            );
            let (mut walk, mut look) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
            for _ in 0..20 {
                a.clear();
                b.clear();
                other.iter_mut().for_each(|x| *x = x.wrapping_mul(3));
                let start = std::time::Instant::now();
                let mut rest = &changes[..];
                for (&(start, end), slots) in &map {
                    while let [(_, to), later @ ..] = rest
                        && *to <= start
                    {
                        rest = later;
                    }
                    let Some(&(from, _)) = rest.first() else {
                        break;
                    };
                    if from < end {
                        a.extend(slots.iter().copied());
                    }
                }
                walk += start.elapsed();
                other.iter_mut().for_each(|x| *x = x.wrapping_mul(3));
                let start = std::time::Instant::now();
                watches.meeting(&changes, &mut b);
                look += start.elapsed();
            }
            assert_eq!(a.len(), b.len());
            println!(
                "{count} changes, {} slots: ordered {:?}, the look {:?}",
                a.len(),
                walk / 20,
                look / 20
            );
        }
        std::hint::black_box(&other);
    }
}
