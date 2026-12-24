//! A sorted table kept in parts, of which only those with a changed name are made again.

/// Entries of one part at most. A changed name costs the reading of its part's entries; a part
/// costs whoever takes the whole table one count.
pub(super) const PART: usize = 32;

/// The parts of a table sorted by name, in order: each has the names from its own first to the
/// next part's (the first part from 0, the last to the end), so every name lies in one part.
pub(super) struct Parts<P>(Vec<(u64, P)>);

impl<P> Parts<P> {
    /// No part: every name is new to the first [`refresh`](Parts::refresh).
    pub(super) const fn new() -> Parts<P> {
        Parts(Vec::new())
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &P> {
        self.0.iter().map(|(_, p)| p)
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    /// Makes the parts anew that `changed` (sorted here) names something of, those next to each
    /// other together; the others stay as they are. `make` gives the parts of the names from its
    /// first argument up to its second (`None`: to the end) as they are now, each with its first
    /// name; none where there is no name (the part before then has that range too). The parts
    /// replaced are returned, for the caller to drop where it may.
    pub(super) fn refresh(
        &mut self,
        changed: &mut Vec<u64>,
        mut make: impl FnMut(u64, Option<u64>) -> Vec<(u64, P)>,
    ) -> Vec<P> {
        if self.0.is_empty() {
            self.0 = make(0, None);
            self.begin_at_zero();
            return Vec::new();
        }
        changed.sort_unstable();
        let mut left = changed.as_slice();
        let mut replaced = Vec::new();
        let mut parts = Vec::with_capacity(self.0.len() + 4);
        // Changed parts next to each other are made in one go; `run` is the first one's name.
        let mut run = None;
        let mut again = |parts: &mut Vec<(u64, P)>, from: u64, to: Option<u64>| {
            let mut made = make(from, to);
            if let Some(first) = made.first_mut() {
                first.0 = from;
            }
            parts.append(&mut made);
        };
        let mut old = std::mem::take(&mut self.0).into_iter().peekable();
        while let Some((from, part)) = old.next() {
            let here = old.peek().map_or(left.len(), |&(next, _)| {
                left.partition_point(|&name| name < next)
            });
            left = &left[here..];
            if here > 0 {
                run.get_or_insert(from);
                replaced.push(part);
                continue;
            }
            if let Some(run) = run.take() {
                again(&mut parts, run, Some(from));
            }
            parts.push((from, part));
        }
        if let Some(run) = run {
            again(&mut parts, run, None);
        }
        self.0 = parts;
        self.begin_at_zero();
        replaced
    }

    /// The first part has every name below its own first too.
    fn begin_at_zero(&mut self) {
        if let Some(first) = self.0.first_mut() {
            first.0 = 0;
        }
    }
}

impl<P> IntoIterator for Parts<P> {
    type Item = P;
    type IntoIter = std::iter::Map<std::vec::IntoIter<(u64, P)>, fn((u64, P)) -> P>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter().map(|(_, p)| p)
    }
}

/// `entries` (in the order of their names) cut into parts of [`PART`] at most, near each other
/// in size and, where there is more than one, with room for a few names more.
pub(super) fn cut<E>(entries: &[E]) -> impl Iterator<Item = &[E]> {
    let pieces = if entries.len() <= PART {
        1
    } else {
        entries.len().div_ceil(PART * 3 / 4)
    };
    entries.chunks(entries.len().div_ceil(pieces).max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    /// A part as the tests make it: the names and values.
    type Part = Vec<(u64, u32)>;

    fn made(map: &BTreeMap<u64, u32>, from: u64, to: Option<u64>) -> Vec<(u64, Part)> {
        let entries: Vec<(u64, u32)> = map
            .range(from..)
            .take_while(|e| to.is_none_or(|to| *e.0 < to))
            .map(|(&a, &v)| (a, v))
            .collect();
        cut(&entries).map(|p| (p[0].0, p.to_vec())).collect()
    }

    fn whole(parts: &Parts<Part>) -> Vec<(u64, u32)> {
        parts.iter().flatten().copied().collect()
    }

    /// A small generator (xorshift), so a failure repeats.
    fn next(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn cut_keeps_order_and_size() {
        for n in 0..500usize {
            let entries: Vec<usize> = (0..n).collect();
            let parts: Vec<&[usize]> = cut(&entries).collect();
            assert_eq!(parts.concat(), entries);
            assert!(parts.iter().all(|p| !p.is_empty() && p.len() <= PART));
        }
    }

    #[test]
    fn refreshed_parts_equal_the_whole_table_after_any_change() {
        let mut seed = 0x9E37_79B9_7F4A_7C15;
        for round in 0..40 {
            let mut map = BTreeMap::new();
            let mut parts = Parts::new();
            let mut changed = Vec::new();
            // Names close together, far apart, and at both ends of the range.
            let spread = [64u64, 4_000, 1 << 40, u64::MAX][round % 4];
            for step in 0..200u32 {
                for _ in 0..next(&mut seed) % 40 {
                    let name = next(&mut seed) % spread;
                    if next(&mut seed).is_multiple_of(3) {
                        map.remove(&name);
                    } else {
                        map.insert(name, step);
                    }
                    changed.push(name);
                }
                if step == 120 {
                    changed.extend(map.keys().copied());
                    map.clear();
                }
                parts.refresh(&mut changed, |from, to| made(&map, from, to));
                changed.clear();
                assert_eq!(
                    whole(&parts),
                    map.iter().map(|(&a, &v)| (a, v)).collect::<Vec<_>>()
                );
                assert!(parts.iter().all(|p| p.len() <= PART));
            }
        }
    }

    #[test]
    fn changed_neighbours_are_made_together() {
        let map: BTreeMap<u64, u32> = (0..1_000).map(|k| (k * 256, 0)).collect();
        let mut parts = Parts::new();
        parts.refresh(&mut Vec::new(), |from, to| made(&map, from, to));
        let mut calls = Vec::new();
        let mut refresh = |mut names: Vec<u64>| {
            calls.clear();
            parts.refresh(&mut names, |from, to| {
                calls.push((from, to));
                made(&map, from, to)
            });
            calls.len()
        };
        assert_eq!(refresh(map.keys().copied().collect()), 1);
        assert_eq!(refresh((0..100).map(|k| k * 256).collect()), 1);
        assert_eq!(refresh(vec![0, 500 * 256, 999 * 256]), 3);
        assert_eq!(refresh(Vec::new()), 0);
    }

    #[test]
    fn a_change_leaves_the_other_parts_as_they_are() {
        let map: BTreeMap<u64, u32> = (0..1_000).map(|k| (k * 256, 0)).collect();
        let make = |from: u64, to: Option<u64>| -> Vec<(u64, Arc<Part>)> {
            made(&map, from, to)
                .into_iter()
                .map(|(a, p)| (a, Arc::new(p)))
                .collect()
        };
        let mut parts = Parts::new();
        parts.refresh(&mut Vec::new(), make);
        let before: Vec<Arc<Part>> = parts.iter().cloned().collect();
        assert!(before.len() > 20);
        assert!(parts.refresh(&mut Vec::new(), make).is_empty());
        let replaced = parts.refresh(&mut vec![500 * 256, 500 * 256 + 1], make);
        assert_eq!(replaced.len(), 1);
        let same = parts
            .iter()
            .zip(&before)
            .filter(|(now, was)| Arc::ptr_eq(now, was))
            .count();
        assert_eq!(same, before.len() - 1);
    }
}
