//! A count every recording thread adds to at each draw.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

/// How many threads count apart; past it two share a part.
const PARTS: usize = 16;

/// One part, alone on its cache lines.
#[repr(align(128))]
struct Part(AtomicU64);

/// A count in parts, a thread's additions to its own: threads that count at
/// every draw do not take the count's memory from each other. The total is
/// exact.
pub(crate) struct Tally([Part; PARTS]);

thread_local! {
    /// The part this thread counts in; none before its first count.
    static MINE: Cell<Option<usize>> = const { Cell::new(None) };
}

fn mine() -> usize {
    static THREADS: AtomicUsize = AtomicUsize::new(0);
    MINE.with(|m| {
        m.get().unwrap_or_else(|| {
            let part = THREADS.fetch_add(1, Relaxed) % PARTS;
            m.set(Some(part));
            part
        })
    })
}

impl Tally {
    pub(crate) const fn new() -> Tally {
        Tally([const { Part(AtomicU64::new(0)) }; PARTS])
    }

    pub(crate) fn one(&self) {
        self.0[mine()].0.fetch_add(1, Relaxed);
    }

    pub(crate) fn total(&self) -> u64 {
        self.0.iter().map(|p| p.0.load(Relaxed)).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_is_what_every_thread_counted() {
        static COUNT: Tally = Tally::new();
        std::thread::scope(|s| {
            for _ in 0..PARTS + 3 {
                s.spawn(|| (0..1_000).for_each(|_| COUNT.one()));
            }
        });
        assert_eq!(COUNT.total(), (PARTS as u64 + 3) * 1_000);
    }
}
