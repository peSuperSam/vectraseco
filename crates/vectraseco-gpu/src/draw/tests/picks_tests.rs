use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::super::{Picked, Picks, admit_heap_pass_frame};

fn snap_sorted(picks: &Picks<u32>) -> Vec<(u32, u64, u64)> {
    let mut out: Vec<(u32, u64, u64)> = picks
        .published_spans()
        .iter()
        .map(|(s, from, to)| (**s, *from, *to))
        .collect();
    out.sort_unstable();
    out
}

fn expected_from_slots(picks: &Picks<u32>) -> Vec<(u32, u64, u64)> {
    let mut by_id: std::collections::BTreeMap<u32, (u64, u64)> = Default::default();
    for picked in picks.slots.values() {
        if let Some((shadow, from, to)) = &picked.copy {
            by_id
                .entry(**shadow)
                .and_modify(|(min_f, max_t)| {
                    *min_f = (*min_f).min(*from);
                    *max_t = (*max_t).max(*to);
                })
                .or_insert((*from, *to));
        }
    }
    by_id.into_iter().map(|(id, (f, t))| (id, f, t)).collect()
}

#[test]
fn picks_cached_spans_skip_rebuild_on_unchanged_and_interior_updates() {
    let mut picks = Picks::<u32>::default();
    let a = Arc::new(1u32);
    let b = Arc::new(2u32);

    picks.update(
        0,
        Some(Picked {
            copy: Some((a.clone(), 100, 500)),
            watch: (100, 500),
            entry: Some(10),
        }),
    );
    picks.update(
        1,
        Some(Picked {
            copy: Some((a.clone(), 200, 400)),
            watch: (200, 400),
            entry: Some(11),
        }),
    );
    picks.update(
        2,
        Some(Picked {
            copy: Some((b.clone(), 0, 64)),
            watch: (0, 64),
            entry: None,
        }),
    );

    let first = picks.published_spans();
    assert_eq!(snap_sorted(&picks), expected_from_slots(&picks));
    assert_eq!(snap_sorted(&picks), vec![(1, 100, 500), (2, 0, 64)]);

    // Identical update is a complete no-op and keeps the exact same Arc.
    picks.update(
        0,
        Some(Picked {
            copy: Some((a.clone(), 100, 500)),
            watch: (100, 500),
            entry: Some(10),
        }),
    );
    picks.update(99, None);
    let second = picks.published_spans();
    assert!(Arc::ptr_eq(&first, &second));

    // Interior range change inside [100, 500) does not invalidate the cached snapshot.
    picks.update(
        1,
        Some(Picked {
            copy: Some((a.clone(), 250, 350)),
            watch: (250, 350),
            entry: Some(11),
        }),
    );
    let third = picks.published_spans();
    assert!(Arc::ptr_eq(&first, &third));
    assert_eq!(snap_sorted(&picks), expected_from_slots(&picks));

    // Expanding the outer bound invalidates and updates the snapshot.
    picks.update(
        1,
        Some(Picked {
            copy: Some((a.clone(), 50, 600)),
            watch: (50, 600),
            entry: Some(11),
        }),
    );
    let fourth = picks.published_spans();
    assert!(!Arc::ptr_eq(&first, &fourth));
    assert_eq!(snap_sorted(&picks), expected_from_slots(&picks));
    assert_eq!(snap_sorted(&picks), vec![(1, 50, 600), (2, 0, 64)]);

    // Removing the outer-bound slot shrinks the span back to slot 0's [100, 500).
    picks.update(1, None);
    assert_eq!(snap_sorted(&picks), expected_from_slots(&picks));
    assert_eq!(snap_sorted(&picks), vec![(1, 100, 500), (2, 0, 64)]);

    // Removing the last slot of copy `b` removes `b` from the snapshot.
    picks.update(2, None);
    assert_eq!(snap_sorted(&picks), expected_from_slots(&picks));
    assert_eq!(snap_sorted(&picks), vec![(1, 100, 500)]);
    assert_eq!(picks.views, 1);

    // Removing the last remaining slot yields an empty snapshot.
    picks.update(0, None);
    assert_eq!(snap_sorted(&picks), Vec::<(u32, u64, u64)>::new());
    assert_eq!(picks.views, 0);
    assert!(picks.by_entry.is_empty());
    assert!(picks.by_watch.is_empty());
}

#[test]
fn picks_cached_spans_match_recomputation_across_churn() {
    let mut picks = Picks::<u32>::default();
    let copies: Vec<Arc<u32>> = (0..8u32).map(Arc::new).collect();
    let mut state: u64 = 0x1234_5678_9abc_def0;
    let mut next = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        state >> 32
    };

    for _ in 0..2_000 {
        let slot = (next() % 64) as u32;
        let op = next() % 5;
        let now = if op == 0 {
            None
        } else if op == 1 {
            Some(Picked {
                copy: None,
                watch: (0x1000, 0x2000),
                entry: Some(slot % 16),
            })
        } else {
            let c = &copies[(next() % copies.len() as u64) as usize];
            let from = (next() % 16) * 64;
            let len = ((next() % 16) + 1) * 64;
            Some(Picked {
                copy: Some((c.clone(), from, from + len)),
                watch: (from, from + len),
                entry: (next() % 2 == 0).then_some(slot % 16),
            })
        };
        picks.update(slot, now);
        assert_eq!(snap_sorted(&picks), expected_from_slots(&picks));
        assert_eq!(picks.spans.len(), picks.published.len());
        for (key, span) in &picks.spans {
            assert_eq!(Arc::as_ptr(&picks.published[span.at].0) as usize, *key);
        }
    }
}

#[test]
fn invalidating_spans_releases_the_cache_reference_but_preserves_active_readers() {
    let mut picks = Picks::<u32>::default();
    let copy = Arc::new(1);
    let weak = Arc::downgrade(&copy);
    picks.update(
        0,
        Some(Picked {
            copy: Some((copy, 10, 20)),
            watch: (10, 20),
            entry: None,
        }),
    );

    let reader = picks.published_spans();
    picks.update(0, None);
    assert_eq!(*reader[0].0, 1);
    drop(reader);
    assert_eq!(
        weak.strong_count(),
        0,
        "the invalidated cache still owns the removed copy"
    );
}

#[test]
fn heap_pass_frame_gate_rejects_out_of_order_and_duplicate_frames() {
    let gate = AtomicU64::new(0);
    let frames = [0u64, 0, 11, 10, 11, 12];
    let admitted: Vec<bool> = frames
        .iter()
        .map(|&f| admit_heap_pass_frame(&gate, f))
        .collect();
    assert_eq!(admitted, vec![true, false, true, false, false, true]);
    assert_eq!(gate.load(Ordering::Relaxed), 13);

    assert!(admit_heap_pass_frame(&gate, u64::MAX - 2));
    assert_eq!(gate.load(Ordering::Acquire), u64::MAX - 1);
    assert!(admit_heap_pass_frame(&gate, u64::MAX - 1));
    assert_eq!(gate.load(Ordering::Acquire), u64::MAX);
    assert!(!admit_heap_pass_frame(&gate, u64::MAX));
    assert!(!admit_heap_pass_frame(&gate, 0));
}

#[test]
fn heap_pass_fast_path_and_gate_agree_at_saturation() {
    let gate = AtomicU64::new(0);
    let fast_path = |frame: u64| gate.load(Ordering::Acquire) >= frame.saturating_add(1);

    assert!(!fast_path(u64::MAX - 2));
    assert!(admit_heap_pass_frame(&gate, u64::MAX - 2));
    assert!(fast_path(u64::MAX - 2));

    // Both recorders miss the fast path. By the time the earlier frame
    // acquires the mutex, the later frame has already been admitted.
    assert!(!fast_path(u64::MAX - 1));
    assert!(!fast_path(u64::MAX));
    assert!(admit_heap_pass_frame(&gate, u64::MAX));
    assert!(!admit_heap_pass_frame(&gate, u64::MAX - 1));

    assert!(fast_path(u64::MAX - 2));
    assert!(fast_path(u64::MAX - 1));
    assert!(fast_path(u64::MAX));
}

#[test]
fn picked_same_and_unheard_check_slot_fields() {
    let a1 = Arc::new(1u32);
    let a2 = Arc::new(1u32);
    let base = Picked {
        copy: Some((a1.clone(), 100, 200)),
        watch: (0x1000, 0x2000),
        entry: Some(7),
    };
    let identical = Picked {
        copy: Some((a1.clone(), 100, 200)),
        watch: (0x1000, 0x2000),
        entry: Some(7),
    };
    let diff_entry = Picked {
        copy: Some((a1.clone(), 100, 200)),
        watch: (0x1000, 0x2000),
        entry: Some(8),
    };
    let diff_watch = Picked {
        copy: Some((a1.clone(), 100, 200)),
        watch: (0x1000, 0x3000),
        entry: Some(7),
    };
    let diff_arc = Picked {
        copy: Some((a2, 100, 200)),
        watch: (0x1000, 0x2000),
        entry: Some(7),
    };
    let diff_range = Picked {
        copy: Some((a1.clone(), 100, 256)),
        watch: (0x1000, 0x2000),
        entry: Some(7),
    };
    let no_copy = Picked {
        copy: None,
        watch: (0x1000, 0x2000),
        entry: Some(7),
    };

    assert!(base.same(&identical));
    assert!(!base.same(&diff_entry));
    assert!(!base.same(&diff_watch));
    assert!(!base.same(&diff_arc));
    assert!(!base.same(&diff_range));
    assert!(!base.same(&no_copy));

    let mut picks = Picks::<u32>::default();
    picks.update(3, Some(base));

    #[cfg(feature = "diagnostics")]
    {
        assert_eq!(
            Picks::unheard(picks.slots.get(&3), true, Some(&identical)),
            None
        );
        assert_eq!(
            Picks::unheard(picks.slots.get(&3), true, Some(&diff_arc)),
            Some(3)
        );
        assert_eq!(
            Picks::unheard(picks.slots.get(&3), true, Some(&diff_range)),
            Some(4)
        );
        assert_eq!(
            Picks::unheard(picks.slots.get(&3), true, Some(&no_copy)),
            Some(1)
        );
        assert_eq!(Picks::unheard(picks.slots.get(&3), false, None), Some(0));
        assert_eq!(Picks::unheard(None, true, Some(&identical)), Some(2));
    }

    let snap = picks.published_spans();
    picks.update(3, Some(identical));
    assert!(Arc::ptr_eq(&snap, &picks.published_spans()));
    picks.update(3, Some(diff_entry));
    assert!(!picks.by_entry.contains(&(7, 3)));
    assert!(picks.by_entry.contains(&(8, 3)));
    let snap = picks.published_spans();
    picks.update(3, Some(diff_range));
    assert!(!Arc::ptr_eq(&snap, &picks.published_spans()));
}

#[ignore = "microbenchmark"]
#[test]
fn bench_published_spans_vs_rebuild() {
    const SLOTS: u32 = 80_000;
    const COPIES: usize = 6_400;
    const PASSES: usize = 100;
    const UNCHANGED_UPDATES: usize = 1_000;

    let copies: Vec<Arc<u32>> = (0..COPIES as u32).map(Arc::new).collect();
    let mut picks = Picks::<u32>::default();
    for slot in 0..SLOTS {
        let copy_idx = (slot as usize) % COPIES;
        let slot_in_copy = u64::from(slot / COPIES as u32);
        let from = slot_in_copy * 256;
        let to = from + 1024;
        let watch_base = (copy_idx as u64) * 0x1_0000;
        picks.update(
            slot,
            Some(Picked {
                copy: Some((copies[copy_idx].clone(), from, to)),
                watch: (watch_base, watch_base + 0x1_0000),
                entry: Some(slot),
            }),
        );
    }
    let _ = picks.published_spans();

    let start_naive = std::time::Instant::now();
    for _ in 0..PASSES {
        let rebuilt: Vec<(Arc<u32>, u64, u64)> = picks
            .spans
            .values()
            .filter_map(|span| {
                Some((
                    picks.published[span.at].0.clone(),
                    *span.from.keys().next()?,
                    *span.to.keys().next_back()?,
                ))
            })
            .collect();
        std::hint::black_box(&rebuilt);
    }
    let naive_spans_us = start_naive.elapsed().as_secs_f64() * 1e6 / PASSES as f64;

    let start_cached = std::time::Instant::now();
    for _ in 0..PASSES {
        let cached = picks.published_spans();
        std::hint::black_box(&cached);
    }
    let cached_spans_us = start_cached.elapsed().as_secs_f64() * 1e6 / PASSES as f64;

    let start_take_put = std::time::Instant::now();
    for _ in 0..PASSES {
        for slot in 0..UNCHANGED_UPDATES as u32 {
            let copy_idx = (slot as usize) % COPIES;
            let slot_in_copy = u64::from(slot / COPIES as u32);
            let from = slot_in_copy * 256;
            let to = from + 1024;
            let watch_base = (copy_idx as u64) * 0x1_0000;
            let took = picks.take(slot);
            std::hint::black_box(&took);
            picks.put(
                slot,
                Picked {
                    copy: Some((copies[copy_idx].clone(), from, to)),
                    watch: (watch_base, watch_base + 0x1_0000),
                    entry: Some(slot),
                },
            );
        }
    }
    let take_put_us = start_take_put.elapsed().as_secs_f64() * 1e6 / PASSES as f64;

    let before_snap = picks.published_spans();
    let start_update_noop = std::time::Instant::now();
    for _ in 0..PASSES {
        for slot in 0..UNCHANGED_UPDATES as u32 {
            let copy_idx = (slot as usize) % COPIES;
            let slot_in_copy = u64::from(slot / COPIES as u32);
            let from = slot_in_copy * 256;
            let to = from + 1024;
            let watch_base = (copy_idx as u64) * 0x1_0000;
            picks.update(
                slot,
                Some(Picked {
                    copy: Some((copies[copy_idx].clone(), from, to)),
                    watch: (watch_base, watch_base + 0x1_0000),
                    entry: Some(slot),
                }),
            );
        }
    }
    let update_noop_us = start_update_noop.elapsed().as_secs_f64() * 1e6 / PASSES as f64;
    assert!(Arc::ptr_eq(&before_snap, &picks.published_spans()));

    println!(
        "bench_published_spans_vs_rebuild (80k slots, 6.4k copies, {PASSES} passes): naive_spans={naive_spans_us:.2} us/pass, cached_spans={cached_spans_us:.2} us/pass, take_put_1k={take_put_us:.2} us/pass, update_noop_1k={update_noop_us:.2} us/pass"
    );
}
