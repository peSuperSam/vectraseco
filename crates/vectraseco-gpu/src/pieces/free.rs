//! The free units of a large buffer of pieces, with an index that finds the
//! first run long enough without a walk over the shorter ones before it.
//!
//! First fit keeps the pieces low in the buffer, but releases leave thousands
//! of short runs there, and a walk from the start met them all at every
//! making. The index is a tree of maxima: a leaf holds the longest run that
//! starts in its [`BLOCK`] units, a node the longer of its two children. The
//! leftmost leaf with room is read from the root down, and only the runs of
//! that one block are walked. The run found is the one the walk finds.

use std::collections::BTreeMap;

/// The units whose runs one leaf of the index stands for.
const BLOCK: u32 = 256;

pub(super) struct FreeUnits {
    /// First unit → units, apart.
    runs: BTreeMap<u32, u32>,
    /// The tree, root at 1, the leaves in the upper half.
    longest: Vec<u32>,
}

impl FreeUnits {
    /// `units` units, all free.
    pub(super) fn new(units: u32) -> FreeUnits {
        let leaves = units.div_ceil(BLOCK).max(1).next_power_of_two() as usize;
        let mut free = FreeUnits {
            runs: BTreeMap::new(),
            longest: vec![0; 2 * leaves],
        };
        if units != 0 {
            free.insert(0, units);
        }
        free
    }

    /// `n` units (at least one) from the first free run that has them.
    pub(super) fn take(&mut self, n: u32) -> Option<u32> {
        let (first, len) = self.first_with(n)?;
        self.remove(first, len);
        if len > n {
            self.insert(first + n, len - n);
        }
        Some(first)
    }

    /// Units `[first, first + n)` free again, joined with their neighbours.
    pub(super) fn give(&mut self, mut first: u32, mut n: u32) {
        if let Some((&a, &len)) = self.runs.range(..first).next_back()
            && a + len == first
        {
            self.remove(a, len);
            first = a;
            n += len;
        }
        if let Some(&len) = self.runs.get(&(first + n)) {
            self.remove(first + n, len);
            n += len;
        }
        self.insert(first, n);
    }

    /// The first run of at least `n` units: its first unit and its length.
    fn first_with(&self, n: u32) -> Option<(u32, u32)> {
        if self.longest[1] < n.max(1) {
            return None;
        }
        let leaves = self.longest.len() / 2;
        let mut node = 1;
        while node < leaves {
            node *= 2;
            if self.longest[node] < n.max(1) {
                node += 1;
            }
        }
        self.block((node - leaves) as u32)
            .find(|&(_, len)| len >= n)
    }

    /// The runs that start in block `b`.
    fn block(&self, b: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.runs
            .range(b * BLOCK..(b + 1) * BLOCK)
            .map(|(&first, &len)| (first, len))
    }

    fn insert(&mut self, first: u32, len: u32) {
        self.runs.insert(first, len);
        let leaf = self.longest.len() / 2 + (first / BLOCK) as usize;
        if self.longest[leaf] < len {
            self.set(leaf, len);
        }
    }

    fn remove(&mut self, first: u32, len: u32) {
        self.runs.remove(&first);
        let b = first / BLOCK;
        let leaf = self.longest.len() / 2 + b as usize;
        if self.longest[leaf] == len {
            let left = self.block(b).map(|(_, len)| len).max().unwrap_or(0);
            self.set(leaf, left);
        }
    }

    /// Leaf `node` is `len` now: its parents follow, up to the first one
    /// that stays as it was.
    fn set(&mut self, mut node: usize, len: u32) {
        self.longest[node] = len;
        while node > 1 {
            node /= 2;
            let longer = self.longest[2 * node].max(self.longest[2 * node + 1]);
            if self.longest[node] == longer {
                break;
            }
            self.longest[node] = longer;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BLOCK, FreeUnits};
    use std::collections::BTreeMap;

    /// The walk the index stands in for.
    fn walk(free: &mut BTreeMap<u32, u32>, n: u32) -> Option<u32> {
        let (&first, &len) = free.iter().find(|&(_, &len)| len >= n)?;
        free.remove(&first);
        if len > n {
            free.insert(first + n, len - n);
        }
        Some(first)
    }

    fn give(free: &mut BTreeMap<u32, u32>, mut first: u32, mut n: u32) {
        if let Some((&a, &len)) = free.range(..first).next_back()
            && a + len == first
        {
            free.remove(&a);
            first = a;
            n += len;
        }
        if let Some(len) = free.remove(&(first + n)) {
            n += len;
        }
        free.insert(first, n);
    }

    fn check_index(free: &FreeUnits) {
        let leaves = free.longest.len() / 2;
        for b in 0..leaves {
            let longest = free.block(b as u32).map(|(_, len)| len).max().unwrap_or(0);
            assert_eq!(free.longest[leaves + b], longest, "block {b}");
        }
        for node in 1..leaves {
            assert_eq!(
                free.longest[node],
                free.longest[2 * node].max(free.longest[2 * node + 1])
            );
        }
    }

    struct Random(u64);
    impl Random {
        fn below(&mut self, n: u32) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 32) as u32 % n
        }
    }

    #[test]
    fn takes_the_run_a_walk_from_the_start_takes() {
        for (seed, units) in [
            (1, 1),
            (2, BLOCK),
            (3, BLOCK * 5 + 7),
            (4, 40_000),
            (5, 1_044_480),
        ] {
            let mut random = Random(0x9E37_79B9_7F4A_7C15 ^ seed);
            let mut free = FreeUnits::new(units);
            let mut walked = BTreeMap::from([(0, units)]);
            let mut held: Vec<(u32, u32)> = Vec::new();
            for step in 0..20_000 {
                if held.is_empty() || random.below(100) < 55 {
                    let most = [4, 40, 600, units][random.below(4) as usize].min(units);
                    let n = 1 + random.below(most);
                    let first = free.take(n);
                    assert_eq!(first, walk(&mut walked, n), "seed {seed} step {step}");
                    held.extend(first.map(|first| (first, n)));
                } else {
                    let (first, n) = held.swap_remove(random.below(held.len() as u32) as usize);
                    free.give(first, n);
                    give(&mut walked, first, n);
                }
                if step % 500 == 0 {
                    assert_eq!(free.runs, walked);
                    check_index(&free);
                }
            }
            for (first, n) in held {
                free.give(first, n);
            }
            assert_eq!(free.runs, BTreeMap::from([(0, units)]));
            check_index(&free);
        }
    }

    #[test]
    fn a_full_buffer_has_no_run() {
        let mut free = FreeUnits::new(BLOCK * 3);
        assert_eq!(free.take(BLOCK * 3 + 1), None);
        assert_eq!(free.take(BLOCK * 3), Some(0));
        assert_eq!(free.take(1), None);
        free.give(BLOCK * 2, 1);
        assert_eq!(free.take(2), None);
        assert_eq!(free.take(1), Some(BLOCK * 2));
    }

    /// `cargo test --release -p vectraseco-gpu --lib -- --ignored --nocapture index_against_walk`
    #[test]
    #[ignore = "a measurement"]
    fn index_against_walk() {
        const UNITS: u32 = 1_044_480;
        let mut random = Random(7);
        let mut free = FreeUnits::new(UNITS);
        let mut walked = BTreeMap::from([(0, UNITS)]);
        let mut held = Vec::new();
        let (mut index, mut walk_time) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
        let mut taken = 0_u32;
        for step in 0..400_000_u32 {
            // Most pieces are small, some large, as in the game.
            let most = [4, 16, 64, 256, 2048][random.below(5) as usize];
            let n = 1 + random.below(most);
            let at = std::time::Instant::now();
            let a = free.take(n);
            let between = std::time::Instant::now();
            let b = walk(&mut walked, n);
            if step >= 200_000 {
                index += between - at;
                walk_time += between.elapsed();
                taken += 1;
            }
            assert_eq!(a, b);
            held.extend(a.map(|a| (a, n)));
            while held.len() > 5_000 || (a.is_none() && !held.is_empty()) {
                let (first, n) = held.swap_remove(random.below(held.len() as u32) as usize);
                free.give(first, n);
                give(&mut walked, first, n);
                if held.len() <= 5_000 {
                    break;
                }
            }
        }
        println!(
            "{} free runs; a take: index {:?}, walk {:?}",
            walked.len(),
            index / taken,
            walk_time / taken
        );
    }
}
