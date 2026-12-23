//! Which title slots the registry may know, asked without its lock
//! (`super::forget_shown`). Most slots made again or made null never showed
//! a texture of the registry, and each took the lock to find that out.

use std::collections::hash_map::Entry;
use std::sync::atomic::{AtomicU16, Ordering};

/// The filter helps only while most buckets are empty. With 10,000 slots in
/// tables of 24 spread over a heap, 74 % of 32,768 buckets (64 KiB) are,
/// 29 % of 8,192 and 1 % of 2,048.
const BITS: u32 = 15;

/// How many entries of the [`Counted`] maps that share it have their slot in
/// each bucket, and how many [`Claim`]s.
///
/// A count is raised before its entry is in a map and lowered after it is
/// out, so it is never below the entries there are. That alone does not say
/// what a thread inside the registry's lock is about to do: it may have
/// taken the slot's old entry out and not put the new one in. Whoever may do
/// that claims the slot before it takes the lock. So a bucket read as 0
/// without the lock says that no slot of the bucket is in a map, and that no
/// thread that may note one has the lock.
pub(super) struct Filter([AtomicU16; 1 << BITS]);

/// The slot at `handle` is about to be noted, or what is known of it changed
/// in more than one step, by a thread that is yet to take the registry's
/// lock: until this is dropped, after the last of it, the bucket of the slot
/// does not read 0 ([`Filter::claim`]).
pub(super) struct Claim<'a> {
    filter: &'a Filter,
    handle: u64,
}

impl Claim<'_> {
    pub(super) fn handle(&self) -> u64 {
        self.handle
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.filter.change(self.handle, one_less);
    }
}

/// A bucket that reached the top no longer says how many there are: it
/// stays, and its slots are looked up under the lock from then on.
const fn one_more(count: u16) -> u16 {
    count.saturating_add(1)
}

/// (From 0, which no removal can find: the count is wrong, and what may be
/// in the maps must not be missed, so the bucket stays in use.)
const fn one_less(count: u16) -> u16 {
    match count {
        0 | u16::MAX => u16::MAX,
        n => n - 1,
    }
}

const fn bucket(handle: u64) -> usize {
    (handle.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (u64::BITS - BITS)) as usize
}

impl Filter {
    pub(super) const fn new() -> Self {
        Self([const { AtomicU16::new(0) }; 1 << BITS])
    }

    /// Whether the slot at `handle` may be in a map, or come to one under a
    /// lock taken already: never no for one that is or does.
    ///
    /// Every change of a count is a read-modify-write, so a 0 read here
    /// comes after all that led to it: the entries counted before are out
    /// and the claims before are over, and a claim this does not see is made
    /// after, its lock not taken yet.
    pub(super) fn may_have(&self, handle: u64) -> bool {
        self.0[bucket(handle)].load(Ordering::Acquire) != 0
    }

    /// To be called before the registry's lock is taken.
    pub(super) fn claim(&self, handle: u64) -> Claim<'_> {
        self.change(handle, one_more);
        Claim {
            filter: self,
            handle,
        }
    }

    /// (Claims come and go without the registry's lock: no plain store.)
    fn change(&self, handle: u64, next: fn(u16) -> u16) {
        let _ = self.0[bucket(handle)]
            .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |n| Some(next(n)));
    }

    /// Whether the buckets hold what the entries of the two maps add up to.
    #[cfg(test)]
    pub(super) fn matches<V, W>(&self, a: &Counted<V>, b: &Counted<W>) -> bool {
        let mut counts = vec![0u16; self.0.len()];
        for handle in a.map.keys().chain(b.map.keys()) {
            counts[bucket(*handle)] += 1;
        }
        self.0
            .iter()
            .zip(&counts)
            .all(|(have, want)| have.load(Ordering::Relaxed) == *want)
    }

    /// Another slot of the bucket of `handle`.
    #[cfg(test)]
    pub(super) fn neighbour(handle: u64) -> u64 {
        (1..)
            .map(|i| handle + 32 * i)
            .find(|other| bucket(*other) == bucket(handle))
            .unwrap()
    }
}

/// A map by title slot that keeps its [`Filter`] in step: the map itself
/// changes only here, so no change can be left uncounted.
pub(super) struct Counted<V> {
    map: crate::host::FastMap<u64, V>,
    filter: &'static Filter,
}

impl<V> std::ops::Deref for Counted<V> {
    type Target = crate::host::FastMap<u64, V>;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl<V> Counted<V> {
    pub(super) fn new(filter: &'static Filter) -> Self {
        Self {
            map: Default::default(),
            filter,
        }
    }

    pub(super) fn insert(&mut self, handle: u64, value: V) {
        // Counted before it is there. One in its place is one entry still,
        // and the count does not read 0 meanwhile.
        self.filter.change(handle, one_more);
        if self.map.insert(handle, value).is_some() {
            self.filter.change(handle, one_less);
        }
    }

    /// The entry of `handle`, to write over: one entry before and after.
    pub(super) fn get_mut(&mut self, handle: u64) -> Option<&mut V> {
        self.map.get_mut(&handle)
    }

    pub(super) fn remove(&mut self, handle: &u64) -> Option<V> {
        let old = self.map.remove(handle);
        if old.is_some() {
            self.filter.change(*handle, one_less);
        }
        old
    }

    /// Moves the entry of `handle`, if there is one, into `to`, as `made` of
    /// it. The bucket never reads 0 meanwhile, as it would between a removal
    /// and an insertion: a slot torn down at that moment would not be looked
    /// up and would stay in `to`.
    pub(super) fn hand_over<W>(
        &mut self,
        handle: u64,
        to: &mut Counted<W>,
        made: impl FnOnce(V) -> W,
    ) {
        debug_assert!(std::ptr::eq(self.filter, to.filter));
        let Some(value) = self.map.remove(&handle) else {
            return;
        };
        match to.map.entry(handle) {
            // One entry left `self` and one came to `to`.
            Entry::Vacant(at) => {
                at.insert(made(value));
            }
            // Two entries of the slot are one now.
            Entry::Occupied(mut at) => {
                at.insert(made(value));
                self.filter.change(handle, one_less);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_at_either_end_never_says_the_slot_is_absent() {
        assert_eq!(
            (one_more(0), one_more(1), one_less(2), one_less(1)),
            (1, 2, 1, 0)
        );
        // Full: it stays, however many leave after.
        assert_eq!(one_more(u16::MAX - 1), u16::MAX);
        assert_eq!(
            (one_more(u16::MAX), one_less(u16::MAX)),
            (u16::MAX, u16::MAX)
        );
        // One too many taken out: in use for good, and not 0 after the next.
        assert_eq!((one_less(0), one_more(one_less(0))), (u16::MAX, u16::MAX));
    }

    #[test]
    fn a_claim_keeps_its_bucket_in_use_until_it_is_dropped() {
        let filter = Filter::new();
        let claim = filter.claim(0x1_0000_0040);
        assert_eq!(claim.handle(), 0x1_0000_0040);
        assert!(filter.may_have(0x1_0000_0040));
        drop(claim);
        assert!(!filter.may_have(0x1_0000_0040));
    }

    /// A release holds the registry's lock but not the slot's: a slot torn
    /// down beside it must not read as absent at any moment of the move.
    #[test]
    fn a_slot_handed_over_is_never_seen_absent_without_the_lock() {
        use std::sync::atomic::AtomicBool;
        let filter: &'static Filter = Box::leak(Box::new(Filter::new()));
        let (mut a, mut b) = (Counted::new(filter), Counted::new(filter));
        let slot = 0x1_0000_0040u64;
        a.insert(slot, 1u32);
        let (reading, done) = (std::sync::Barrier::new(2), AtomicBool::new(false));
        std::thread::scope(|s| {
            let reader = s.spawn(|| {
                reading.wait();
                let mut absent = 0u64;
                while !done.load(Ordering::Relaxed) {
                    absent += u64::from(!filter.may_have(slot));
                }
                absent
            });
            reading.wait();
            for _ in 0..200_000 {
                a.hand_over(slot, &mut b, |v| v);
                b.hand_over(slot, &mut a, |v| v);
            }
            done.store(true, Ordering::Relaxed);
            assert_eq!(reader.join().unwrap(), 0);
        });
        assert!(a.contains_key(&slot) && filter.matches(&a, &b));
    }
}
