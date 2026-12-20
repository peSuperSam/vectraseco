//! Diagnostics: how many of the host textures made have the description of
//! one let go shortly before: what a pool of let-go textures could serve
//! instead of making each anew.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::host::FastMap;

/// Frames after which a let-go texture no longer counts: none would be kept
/// longer.
const FRAMES: u64 = 60;

/// By description, the frames its textures were let go in.
#[derive(Default)]
struct Gone(FastMap<[u32; 14], VecDeque<u64>>);

impl Gone {
    /// Those of `desc` let go at most [`FRAMES`] before `frame`.
    fn of(&mut self, frame: u64, desc: &[u32; 14]) -> Option<&mut VecDeque<u64>> {
        let all = self.0.get_mut(desc)?;
        while all.front().is_some_and(|&at| at + FRAMES < frame) {
            all.pop_front();
        }
        Some(all)
    }

    fn add(&mut self, frame: u64, desc: [u32; 14]) {
        match self.of(frame, &desc) {
            Some(all) => all.push_back(frame),
            None => {
                self.0.insert(desc, VecDeque::from([frame]));
            }
        }
    }

    /// One of `desc` leaves; whether there was one.
    fn take(&mut self, frame: u64, desc: &[u32; 14]) -> bool {
        self.of(frame, desc).and_then(VecDeque::pop_front).is_some()
    }
}

static GONE: Mutex<Option<Gone>> = Mutex::new(None);
/// Textures made, those a let-go one would have served, and their bytes.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn with_gone<R>(f: impl FnOnce(&mut Gone) -> R) -> R {
    let mut g = GONE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_default())
}

/// A host texture of `desc` was let go.
pub(super) fn gone(desc: &[u32; 14]) {
    with_gone(|g| g.add(crate::frame::current(), *desc));
}

/// A host texture of `desc` was made, of `bytes` bytes.
pub(super) fn made(desc: &[u32; 14], bytes: u64) {
    COUNTS[0].fetch_add(1, Relaxed);
    if with_gone(|g| g.take(crate::frame::current(), desc)) {
        COUNTS[1].fetch_add(1, Relaxed);
        COUNTS[2].fetch_add(bytes, Relaxed);
    }
}

/// Since the last call: textures made, those that a let-go one would have
/// served, and their bytes.
pub(super) fn counts() -> [u64; 3] {
    COUNTS.each_ref().map(|c| c.swap(0, Relaxed))
}

#[test]
fn a_texture_let_go_serves_one_of_its_description_for_a_while() {
    let (a, b) = ([1; 14], [2; 14]);
    let mut g = Gone::default();
    g.add(10, a);
    g.add(20, a);
    g.add(30, a);
    assert!(!g.take(30, &b));
    assert!(g.take(30, &a));
    // Of the two left, the older is too old.
    assert!(g.take(21 + FRAMES, &a));
    assert!(!g.take(21 + FRAMES, &a));
}
