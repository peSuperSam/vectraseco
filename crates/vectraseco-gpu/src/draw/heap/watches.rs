//! The watched memory ranges of the heap pass ([`super::Picks`]) in order,
//! so that a pass finds those a change meets without a look at every one.
//!
//! The ranges overlap, and one long range among short ones would make a
//! search by start alone look far back for every change. They are kept apart
//! by length: in the map of a length class no range is as long as the class's
//! bound, so those that reach a change begin at most that far before it.

use std::collections::{BTreeMap, BTreeSet};

/// Lengths below 2^0, 2^1, ... 2^64.
const CLASSES: usize = 65;

/// Searches (changes times classes) past this share of the ranges: to go
/// through every range beside the changes costs less (measured: a search
/// takes the time of some 16 steps of the walk).
const WALK_FROM: usize = 16;

pub(in crate::draw) struct Watches {
    /// By length class, (start, end) → the slots that watch the range.
    classes: [BTreeMap<(u64, u64), BTreeSet<u32>>; CLASSES],
    /// The ranges in all of them.
    len: usize,
}

impl Default for Watches {
    fn default() -> Watches {
        Watches {
            classes: [const { BTreeMap::new() }; CLASSES],
            len: 0,
        }
    }
}

fn class((start, end): (u64, u64)) -> usize {
    (u64::BITS - end.saturating_sub(start).leading_zeros()) as usize
}

/// The longest a range of `class` is.
fn longest(class: usize) -> u64 {
    match class {
        0 => 0,
        _ => u64::MAX >> (64 - class),
    }
}

impl Watches {
    pub(super) fn insert(&mut self, watch: (u64, u64), slot: u32) {
        let slots = self.classes[class(watch)].entry(watch).or_default();
        self.len += usize::from(slots.is_empty());
        slots.insert(slot);
    }

    pub(super) fn remove(&mut self, watch: (u64, u64), slot: u32) {
        let ranges = &mut self.classes[class(watch)];
        if let Some(slots) = ranges.get_mut(&watch) {
            slots.remove(&slot);
            if slots.is_empty() {
                ranges.remove(&watch);
                self.len -= 1;
            }
        }
    }

    #[cfg(test)]
    pub(in crate::draw) fn is_empty(&self) -> bool {
        self.len == 0 && self.classes.iter().all(BTreeMap::is_empty)
    }

    /// Adds to `out` the slots of every range that one of `changes` meets,
    /// each range once. `changes`: apart and in order ([`super::joined`]).
    pub(super) fn meeting(&self, changes: &[(u64, u64)], out: &mut Vec<u32>) {
        let held = self.classes.iter().filter(|c| !c.is_empty()).count();
        if changes.len() * held > self.len / WALK_FROM {
            for ranges in &self.classes {
                // Both in order: the first change that ends past the range's
                // start is at or after the one of the range before.
                let mut rest = changes;
                for (&(start, end), slots) in ranges {
                    while let [(_, to), later @ ..] = rest
                        && *to <= start
                    {
                        rest = later;
                    }
                    let Some(&(from, _)) = rest.first() else {
                        break;
                    };
                    if from < end {
                        out.extend(slots.iter().copied());
                    }
                }
            }
            return;
        }
        for (class, ranges) in self.classes.iter().enumerate() {
            if ranges.is_empty() {
                continue;
            }
            // Where the change before ends: a range that begins before it
            // and reaches this change met that one too.
            let mut before = 0;
            for &(from, to) in changes {
                let first = from.saturating_sub(longest(class)).max(before);
                if first < to {
                    for (watch, slots) in ranges.range((first, 0)..(to, 0)) {
                        if watch.1 > from {
                            out.extend(slots.iter().copied());
                        }
                    }
                }
                before = to;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{joined, meets};
    use super::*;

    fn numbers(mut state: u64) -> impl FnMut(u64) -> u64 {
        move |below| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 32) % below
        }
    }

    /// The slots a look at every range finds.
    fn walked(all: &BTreeSet<((u64, u64), u32)>, changes: &[(u64, u64)]) -> Vec<u32> {
        let mut out: Vec<u32> = all
            .iter()
            .filter(|(watch, _)| meets(changes, *watch))
            .map(|&(_, slot)| slot)
            .collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn finds_what_a_look_at_every_range_finds() {
        let mut next = numbers(0x1234_5678_9abc_def0);
        let mut watches = Watches::default();
        let mut all = BTreeSet::new();
        for step in 0..6_000 {
            let slot = next(500) as u32;
            let long = 1 << next(14);
            let start = next(1 << 14);
            let watch = (start, start + next(long));
            if next(3) == 0 {
                let gone = all.iter().nth(next(all.len() as u64 + 1) as usize).copied();
                if let Some((watch, slot)) = gone {
                    all.remove(&(watch, slot));
                    watches.remove(watch, slot);
                }
            } else {
                all.insert((watch, slot));
                watches.insert(watch, slot);
            }
            if step % 5 == 0 {
                // Few changes are searched for, many walked.
                let count = if step % 10 == 0 { 3 } else { 400 };
                let changes = (0..next(count))
                    .map(|_| {
                        let start = next(1 << 14);
                        (start, start + next(300))
                    })
                    .collect();
                let changes = joined(changes);
                let mut found = Vec::new();
                watches.meeting(&changes, &mut found);
                found.sort_unstable();
                assert_eq!(found, walked(&all, &changes), "{changes:?}");
            }
        }
        for (watch, slot) in all {
            watches.remove(watch, slot);
        }
        assert!(watches.is_empty());
    }

    #[test]
    fn finds_ranges_at_the_ends_of_the_address_space_and_of_a_change() {
        let mut watches = Watches::default();
        // Fill, so that the changes below are searched for.
        for i in 0..4_000 {
            watches.insert((0x10_0000 + i * 16, 0x10_0000 + i * 16 + 16), 1000);
        }
        watches.insert((0, u64::MAX), 1);
        watches.insert((0, 8), 2);
        watches.insert((8, 16), 3);
        watches.insert((16, 24), 4);
        watches.insert((u64::MAX - 1, u64::MAX), 5);
        let met = |changes: &[(u64, u64)]| {
            let mut out = Vec::new();
            watches.meeting(changes, &mut out);
            out.sort_unstable();
            out
        };
        assert_eq!(met(&[(8, 16)]), [1, 3]);
        assert_eq!(met(&[(7, 9)]), [1, 2, 3]);
        assert_eq!(met(&[(0, 1), (23, 24)]), [1, 2, 4]);
        assert_eq!(met(&[(u64::MAX - 1, u64::MAX)]), [1, 5]);
        assert_eq!(met(&[]), []);
    }

    #[ignore = "microbenchmark"]
    #[test]
    fn bench_search_vs_walk() {
        let mut next = numbers(7);
        let mut watches = Watches::default();
        let mut map: crate::host::FastMap<(u64, u64), BTreeSet<u32>> = Default::default();
        for slot in 0..80_000 {
            let start = next(1 << 30) * 4;
            let watch = (start, start + (64 << next(12)));
            watches.insert(watch, slot);
            map.entry(watch).or_default().insert(slot);
        }
        for count in [1, 10, 100, 300, 1_000, 5_000] {
            let changes = joined(
                (0..count)
                    .map(|_| next(1 << 30) * 4)
                    .map(|a| (a, a + 4096))
                    .collect(),
            );
            let (mut a, mut b) = (Vec::new(), Vec::new());
            let start = std::time::Instant::now();
            for _ in 0..20 {
                a.clear();
                for (watch, at) in &map {
                    if meets(&changes, *watch) {
                        a.extend(at.iter().copied());
                    }
                }
            }
            let walk = start.elapsed() / 20;
            let start = std::time::Instant::now();
            for _ in 0..20 {
                b.clear();
                watches.meeting(&changes, &mut b);
            }
            let search = start.elapsed() / 20;
            assert_eq!(a.len(), b.len());
            println!(
                "{count} changes, {} slots: every range {walk:?}, ordered {search:?}",
                a.len()
            );
        }
    }
}
