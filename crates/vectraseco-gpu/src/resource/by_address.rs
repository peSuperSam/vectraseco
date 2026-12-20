//! A table of objects by the address of their memory, in parts with a lock
//! each: every thread that writes a view asks these tables for the address
//! it names ([`super::object_at`]).

use std::sync::{Mutex, MutexGuard};

use crate::host::{FastHash, FastMap};

/// Parts of a table: well above the threads that ask at once.
const PARTS: usize = 64;

/// One part, on cache lines of its own.
#[repr(align(128))]
struct Part<V>(Mutex<FastMap<u64, V>>);

/// The table. An address is always in the same part, so whoever holds the
/// part's lock ([`ByAddress::at`]) holds off every change of what is at
/// that address; nothing is said of the others.
pub(super) struct ByAddress<V>([Part<V>; PARTS]);

impl<V> ByAddress<V> {
    pub(super) const fn new() -> Self {
        Self([const { Part(Mutex::new(FastMap::with_hasher(FastHash::new()))) }; PARTS])
    }

    /// The part `address` is in, locked. Only `address` may be looked up or
    /// changed in it.
    pub(super) fn at(&self, address: u64) -> MutexGuard<'_, FastMap<u64, V>> {
        self.0[part(address)]
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
}

/// Textures lie at multiples of 4 KiB or 64 KiB, many of them in a row.
const fn part(address: u64) -> usize {
    ((address >> 12) ^ (address >> 18) ^ (address >> 24)) as usize % PARTS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbouring_textures_lie_in_different_parts() {
        for step in [4096u64, 65536] {
            let mut held = [0usize; PARTS];
            for i in 0..4096 {
                held[part(0x12_0000_0000 + i * step)] += 1;
            }
            assert!(
                held.iter().all(|&n| (32..=128).contains(&n)),
                "{step}: {held:?}"
            );
        }
    }

    #[test]
    fn an_address_is_found_where_it_was_put_and_only_there() {
        static TABLE: ByAddress<u32> = ByAddress::new();
        let of = |i: u64| 0x12_0000_0000 + i * 4096;
        for i in 0..1000 {
            TABLE.at(of(i)).insert(of(i), i as u32);
        }
        TABLE.at(of(7)).remove(&of(7));
        for i in 0..1000 {
            let want = (i != 7).then_some(i as u32);
            assert_eq!(TABLE.at(of(i)).get(&of(i)).copied(), want);
        }
    }
}
