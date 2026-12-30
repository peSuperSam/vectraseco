//! Diagnostics builds: how often the store of inflated pieces
//! ([`super::inflated`]) serves the same piece, how soon again, and what
//! part of its reads a cache in memory of a given size would have spared.
//! Printed with the storage's report ([`super::stats`]).

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Instant;

/// The caches tried: so many MB of packed pieces, the longest unused going
/// first.
const CACHES_MB: [u64; 5] = [64, 128, 256, 512, 1024];
/// A piece came again within so many seconds.
const WITHIN: [f32; 5] = [1.0, 5.0, 30.0, 120.0, f32::INFINITY];

/// Pieces kept by their last use, up to `room` packed bytes.
#[derive(Default)]
struct Cache {
    room: u64,
    held: u64,
    next: u64,
    /// By piece: its last use, and its packed bytes.
    pieces: HashMap<u64, (u64, u64)>,
    by_use: BTreeMap<u64, u64>,
}

impl Cache {
    fn new(room: u64) -> Cache {
        Cache {
            room,
            ..Cache::default()
        }
    }

    /// The piece is asked for: whether it was there. It is after.
    fn ask(&mut self, piece: u64, packed: u64) -> bool {
        self.next += 1;
        let before = self.pieces.insert(piece, (self.next, packed));
        self.by_use.insert(self.next, piece);
        self.held += packed;
        if let Some((used, was)) = before {
            self.by_use.remove(&used);
            self.held -= was;
        }
        while self.held > self.room
            && let Some((_, old)) = self.by_use.pop_first()
        {
            self.held -= self.pieces.remove(&old).map_or(0, |p| p.1);
        }
        before.is_some()
    }
}

/// Counts and bytes since the last line, or since the start.
#[derive(Clone, Copy, Default)]
struct Tally {
    pieces: u64,
    packed: u64,
    unpacked: u64,
    /// Unpacked bytes seen for the first time.
    first: u64,
    /// Unpacked bytes that came again, by [`WITHIN`].
    again: [u64; WITHIN.len()],
    /// Packed and unpacked bytes each of [`CACHES_MB`] had.
    had: [[u64; 2]; CACHES_MB.len()],
}

struct Counts {
    seen: HashMap<u64, Instant>,
    caches: [Cache; CACHES_MB.len()],
    now: Tally,
    all: Tally,
}

impl Counts {
    fn new() -> Counts {
        Counts {
            seen: HashMap::new(),
            caches: CACHES_MB.map(|mb| Cache::new(mb << 20)),
            now: Tally::default(),
            all: Tally::default(),
        }
    }

    fn served(&mut self, piece: u64, packed: u64, unpacked: u64, at: Instant) {
        let since = self
            .seen
            .insert(piece, at)
            .map(|before| at.duration_since(before).as_secs_f32());
        let had = self.caches.each_mut().map(|c| c.ask(piece, packed));
        for t in [&mut self.now, &mut self.all] {
            t.pieces += 1;
            t.packed += packed;
            t.unpacked += unpacked;
            match since {
                None => t.first += unpacked,
                Some(s) => {
                    t.again[WITHIN
                        .iter()
                        .position(|&w| s < w)
                        .unwrap_or(WITHIN.len() - 1)] += unpacked
                }
            }
            for (sum, _) in t.had.iter_mut().zip(had).filter(|(_, had)| *had) {
                sum[0] += packed;
                sum[1] += unpacked;
            }
        }
    }
}

static COUNTS: Mutex<Option<Counts>> = Mutex::new(None);

/// The store served `piece` (a hash of its key).
pub(super) fn served(piece: u64, packed: u32, unpacked: u32) {
    let mut counts = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    let counts = counts.get_or_insert_with(Counts::new);
    counts.served(piece, packed.into(), unpacked.into(), Instant::now());
}

fn line(t: &Tally) -> String {
    let mb = |b: u64| b as f64 / 1e6;
    let part = |b: u64, of: u64| 100.0 * b as f64 / of.max(1) as f64;
    let within = WITHIN.iter().zip(t.again).map(|(w, b)| {
        let name = if w.is_finite() {
            format!("within {w} s")
        } else {
            "later".to_owned()
        };
        format!("{name} {:.0}%", part(b, t.unpacked))
    });
    let caches = CACHES_MB.iter().zip(t.had).map(|(mb, had)| {
        format!(
            "{mb} MB {:.0}% ({:.0}% unpacked)",
            part(had[0], t.packed),
            part(had[1], t.unpacked)
        )
    });
    format!(
        "{} pieces, {:.1} MB read, {:.1} MB unpacked: for the first time {:.0}%, again {}; \
         packed pieces kept in memory would have spared of the reads: {}",
        t.pieces,
        mb(t.packed),
        mb(t.unpacked),
        part(t.first, t.unpacked),
        within.collect::<Vec<_>>().join(", "),
        caches.collect::<Vec<_>>().join(", "),
    )
}

pub(super) fn report() {
    let mut counts = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(counts) = counts.as_mut() else {
        return;
    };
    let now = std::mem::take(&mut counts.now);
    let (all, known) = (counts.all, counts.seen.len());
    tracing::debug!(
        "inflated pieces read again, since the last line: {}",
        line(&now)
    );
    tracing::debug!(
        "inflated pieces read again, since the start ({known} pieces known): {}",
        line(&all)
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_cache_keeps_the_pieces_used_last() {
        let mut cache = Cache::new(100);
        assert!(![1, 2].map(|p| cache.ask(p, 40)).contains(&true));
        assert!(cache.ask(1, 40));
        // 2 is the one unused longest: it goes.
        assert!(!cache.ask(3, 40));
        assert!(cache.ask(1, 40));
        assert!(!cache.ask(2, 40));
        // One larger than the whole cache is not kept, and empties it.
        assert!(!cache.ask(9, 200));
        assert!(!cache.ask(9, 200));
        assert_eq!(
            (cache.held, cache.pieces.len(), cache.by_use.len()),
            (0, 0, 0)
        );
    }

    #[test]
    fn a_piece_counts_as_new_once_and_then_by_how_soon_it_came_again() {
        let mut counts = Counts::new();
        let start = Instant::now();
        let mut at =
            |s: f32, piece| counts.served(piece, 10, 30, start + Duration::from_secs_f32(s));
        at(0.0, 1);
        at(0.5, 1);
        at(4.5, 1);
        at(4.5, 2);
        at(400.0, 1);
        let t = counts.all;
        assert_eq!((t.pieces, t.packed, t.unpacked, t.first), (5, 50, 150, 60));
        assert_eq!(t.again, [30, 30, 0, 0, 30]);
        assert_eq!(t.had, [[30, 90]; CACHES_MB.len()]);
        assert!(line(&t).contains("for the first time 40%, again within 1 s 20%"));
    }
}
