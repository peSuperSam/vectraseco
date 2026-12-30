//! Unit tests for `shadow`.

use super::*;

#[test]
fn a_buffer_objects_first_upload_reaches_where_a_view_may_end() {
    for (len, sent) in [(1, 256), (255, 256), (256, 256), (257, 512), (65536, 65536)] {
        assert_eq!(first_upload_len(len, true), sent);
        // Never past the host buffer, which is made on 64 KiB.
        assert!(sent <= len.next_multiple_of(1 << 16));
    }
    // The other copies are made zeroed: only title memory's bytes go up.
    assert_eq!(first_upload_len(257, false), 257);
}

#[test]
fn snapshot_pool_caps_at_kept_and_rejects_oversized_single_buffers() {
    let _drain = std::mem::take(&mut *POOL.lock().unwrap_or_else(|e| e.into_inner()));
    // Single buffer > 64 MiB must be refused, not kept.
    give_back(Vec::with_capacity(SNAPSHOT_POOL_KEPT + 4096));
    assert!(POOL.lock().unwrap_or_else(|e| e.into_inner()).is_empty());

    // Returning 3 * 30 MiB = 90 MiB keeps total <= 64 MiB (at most 2 buffers = 60 MiB).
    for _ in 0..3 {
        give_back(Vec::with_capacity(30 << 20));
    }
    {
        let pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        let total: usize = pool.iter().map(Vec::capacity).sum();
        assert!(
            total <= SNAPSHOT_POOL_KEPT,
            "total {total} exceeded {SNAPSHOT_POOL_KEPT}"
        );
        assert_eq!(pool.len(), 2);
    }

    // Reuse pops a matching buffer.
    let reused = pooled(20 << 20);
    assert!(reused.capacity() >= (20 << 20));
    assert_eq!(POOL.lock().unwrap_or_else(|e| e.into_inner()).len(), 1);
    drop(reused);
    let _drain = std::mem::take(&mut *POOL.lock().unwrap_or_else(|e| e.into_inner()));
}

/// The memory line's count of windows: each copy once, and apart those
/// the sweep cannot let go, by what keeps them.
#[test]
fn windows_are_counted_once_and_by_what_keeps_them() {
    const MIB: u64 = 1 << 20;
    // Copy, bytes, holders of the `Arc`, references on the host buffer.
    let windows = [
        // Held by the table alone, shown by no slot: the sweep's to take.
        (0x1000, 4 * MIB, 1, 1),
        // A list, a pass or a numbering holds it too.
        (0x2000, 4 * MIB, 2, 1),
        // A view slot shows its buffer.
        (0x3000, 8 * MIB, 1, 2),
        // Both.
        (0x4000, 4 * MIB, 3, 5),
        // The first again, under another key.
        (0x1000, 4 * MIB, 1, 1),
    ];
    assert_eq!(
        windows_held(windows.into_iter()),
        [4, 20 * MIB, 2, 8 * MIB, 2, 12 * MIB]
    );
    assert_eq!(windows_held(std::iter::empty()), [0; 6]);
}

/// A window's place and size follow from the ask alone, so the same
/// memory asked for again finds the same window and the table gains no
/// entry: it grows only with the memory the title's asks reach.
#[test]
fn asks_in_one_window_share_its_key() {
    let first = window_of(0x4000_1000, 0x4000_1001, WINDOW);
    assert_eq!(first, (0x4000_0000, WINDOW));
    assert_eq!(window_of(0x403f_ff00, 0x4040_0000, WINDOW), first);
    // An ask that crosses the window's end takes the next one too,
    // under a key of its own.
    assert_eq!(
        window_of(0x403f_ff00, 0x4040_0001, WINDOW),
        (0x4000_0000, 2 * WINDOW)
    );
}

#[test]
fn changed_runs_matches_scalar_across_edge_cases_and_fuzz() {
    // Empty, short, and exact-boundary lengths.
    for len in [
        0usize, 1, 7, 8, 15, 31, 32, 33, 63, 64, 65, 95, 96, 128, 257,
    ] {
        let a = vec![0x5Au8; len];
        let b = vec![0x5Au8; len];
        assert_eq!(changed_runs(&a, &b), changed_runs_scalar(&a, &b));

        let c = vec![0xA5u8; len];
        assert_eq!(changed_runs(&a, &c), changed_runs_scalar(&a, &c));
    }

    // Single-byte diff at every offset 0..72 and unaligned sub-slice offsets 0..32.
    let base = vec![0x11u8; 104];
    for start in 0..32 {
        let a = &base[start..start + 72];
        for pos in 0..72 {
            let mut b = a.to_vec();
            b[pos] ^= 0xFF;
            assert_eq!(changed_runs(a, &b), changed_runs_scalar(a, &b));
            assert_eq!(changed_runs(a, &b), vec![(pos, 1)]);
        }
    }

    // Unequal slice lengths: must stop at min(now.len(), was.len()).
    let short = vec![1u8; 40];
    let long = vec![2u8; 96];
    assert_eq!(
        changed_runs(&short, &long),
        changed_runs_scalar(&short, &long)
    );
    assert_eq!(
        changed_runs(&long, &short),
        changed_runs_scalar(&long, &short)
    );

    // Deterministic fuzz across 4 KiB buffers with sparse, dense, and alternating runs.
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for case in 0..64 {
        let len = 4096 - (case % 33);
        let mut a = vec![0u8; len];
        for byte in &mut a {
            *byte = (next() & 0xFF) as u8;
        }
        let mut b = a.clone();
        match case % 4 {
            0 => {
                // Sparse 1..64 byte runs.
                for _ in 0..12 {
                    let off = (next() as usize) % len;
                    let run = 1 + ((next() as usize) % 64).min(len - off);
                    for j in off..off + run {
                        b[j] ^= 1;
                    }
                }
            }
            1 => {
                // Alternating equal/diff every few bytes (float-like pattern).
                for j in (0..len).step_by(4) {
                    b[j] ^= 0x0F;
                    if j + 1 < len {
                        b[j + 1] ^= 0xF0;
                    }
                }
            }
            2 => {
                // Long contiguous diff crossing multiple 32-byte boundaries.
                let off = 17 + (case % 31);
                let end = (len - 19).max(off);
                for j in off..end {
                    b[j] = b[j].wrapping_add(1);
                }
            }
            _ => {
                // Identical buffer (hot unchanged-page fast path).
            }
        }
        assert_eq!(changed_runs(&a, &b), changed_runs_scalar(&a, &b));
    }
}

#[test]
fn whole_due_admits_frame_zero_and_rejects_stale_or_duplicate_frames() {
    let whole_at = AtomicU64::new(0);
    let frames = [0u64, 0, 11, 10, 11, 12];
    let admitted: Vec<bool> = frames
        .iter()
        .map(|&f| advance_whole_stamp(&whole_at, f))
        .collect();
    assert_eq!(admitted, vec![true, false, true, false, false, true]);
    assert_eq!(whole_at.load(Ordering::Relaxed), 13);

    assert!(advance_whole_stamp(&whole_at, u64::MAX - 2));
    assert_eq!(whole_at.load(Ordering::Relaxed), u64::MAX - 1);
    assert!(advance_whole_stamp(&whole_at, u64::MAX - 1));
    assert_eq!(whole_at.load(Ordering::Relaxed), u64::MAX);
    assert!(!advance_whole_stamp(&whole_at, u64::MAX));
    assert!(!advance_whole_stamp(&whole_at, 0));

    let whole_at = AtomicU64::new(0);
    assert!(advance_whole_stamp(&whole_at, u64::MAX));
    assert!(!advance_whole_stamp(&whole_at, u64::MAX - 1));
    assert!(!advance_whole_stamp(&whole_at, u64::MAX));
}

/// A relay's reference takes the card's bytes where their run was
/// stored and keeps its own where it was not, also for a part that
/// starts inside the merged stretch or cuts a failed run.
#[test]
fn a_reference_keeps_its_bytes_where_the_store_failed() {
    let now: Vec<u8> = (0..32).map(|i| 100 + i).collect();
    let mut held = vec![0u8; 32];
    take_stored(&mut held, &now, 0, &[(4, 4), (20, 2)]);
    for (i, &b) in held.iter().enumerate() {
        let failed = (4..8).contains(&i) || (20..22).contains(&i);
        assert_eq!(b, if failed { 0 } else { now[i] }, "byte {i}");
    }
    // A part of the stretch from offset 6 on (offsets 6..16).
    let mut held = vec![0u8; 10];
    take_stored(&mut held, &now[6..16], 6, &[(4, 4), (14, 8)]);
    assert_eq!(held, [0, 0, 108, 109, 110, 111, 112, 113, 0, 0]);
    // Nothing failed: the whole of it.
    let mut held = vec![0u8; 32];
    take_stored(&mut held, &now, 0, &[]);
    assert_eq!(held, now);
}

/// A store into memory that cannot be written says so; one into our
/// own memory says it is whole.
#[test]
fn a_store_into_memory_not_there_is_reported() {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
    };
    let bytes = [7u8; 64];
    // SAFETY: memory of the test's own, reserved and then committed in part.
    unsafe {
        let region = VirtualAlloc(std::ptr::null(), 0x2000, MEM_RESERVE, PAGE_READWRITE);
        assert!(!region.is_null());
        assert!(!VirtualAlloc(region, 0x1000, MEM_COMMIT, PAGE_READWRITE).is_null());
        let at = region.cast::<u8>();
        assert!(crate::host::write_mapped(at, bytes.as_ptr(), 64));
        assert_eq!(std::slice::from_raw_parts(at, 64), &bytes);
        // Across the end of the committed page: its last 32 bytes are
        // written, the reserved page's are not, and it is not whole.
        assert_eq!(
            std::slice::from_raw_parts(at.add(0x1000 - 32), 32),
            &[0u8; 32]
        );
        assert!(!crate::host::write_mapped(
            at.add(0x1000 - 32),
            bytes.as_ptr(),
            64
        ));
        // What lies outside the piece that failed still lands, which
        // `take_stored` rests on.
        assert_eq!(
            std::slice::from_raw_parts(at.add(0x1000 - 32), 32),
            &bytes[..32]
        );
        assert!(!crate::host::write_mapped(
            at.add(0x1000),
            bytes.as_ptr(),
            64
        ));
        assert_ne!(VirtualFree(region, 0, MEM_RELEASE), 0);
    }
}

#[cfg(test)]
mod window_reach_tests {
    use super::{note_refreshed, window_reach};
    use crate::regions::{take, touches_taken, untake};

    /// Whether an ask through a window would be said as reading a taken
    /// buffer, as `loose` decides it.
    fn reaches_taken(address: u64, end: u64, window_end: u64, unsized_ask: bool) -> bool {
        let (at, bytes) = window_reach(address, end, window_end, unsized_ask);
        touches_taken(at as usize, bytes as usize)
    }

    #[test]
    fn a_sized_ask_reads_its_own_range() {
        assert_eq!(
            window_reach(0x1000, 0x1800, 0x40_0000, false),
            (0x1000, 0x800)
        );
    }

    #[test]
    fn an_unsized_ask_reads_to_the_window_end() {
        assert_eq!(
            window_reach(0x1000, 0x1001, 0x40_0000, true),
            (0x1000, 0x40_0000 - 0x1000)
        );
    }

    #[test]
    fn an_empty_ask_still_reads_a_byte() {
        assert_eq!(window_reach(0x1000, 0x1000, 0x40_0000, false), (0x1000, 1));
    }

    /// The first case a play run said as an error: a 2 KiB view through a
    /// 4 MiB window that holds a taken buffer 6.9 KB below it. Placed far
    /// from other tests' addresses.
    #[test]
    fn a_view_beside_a_taken_buffer_does_not_reach_it() {
        const BASE: u64 = 0x7e00_0000_0000;
        let (window, window_end) = (BASE + 0x15cc0_0000, BASE + 0x15cc0_0000 + 0x40_0000);
        let taken = BASE + 0x15cc2_b980;
        assert!(take(taken as usize, 0x158));
        // The window as a whole meets the taken buffer.
        assert!(touches_taken(
            window as usize,
            (window_end - window) as usize
        ));
        // The view does not: it reads 0x15cc2d5d0+2048.
        let view = BASE + 0x15cc2_d5d0;
        assert!(!reaches_taken(view, view + 2048, window_end, false));
        // A view over the taken buffer's end does.
        assert!(reaches_taken(
            taken + 0x100,
            taken + 0x200,
            window_end,
            false
        ));
        // An unsized ask below the buffer reads on into it; one above does not.
        assert!(reaches_taken(taken - 0x40, taken - 0x3f, window_end, true));
        assert!(!reaches_taken(view, view + 1, window_end, true));
        assert!(untake(taken as usize));
    }

    /// A sized ask through a window made before a buffer in it was taken,
    /// starting below the buffer and running into it, reaches it: a
    /// reused window checks it as a new one does.
    #[test]
    fn a_sized_ask_into_a_buffer_taken_later_reaches_it() {
        const BASE: u64 = 0x7e00_0100_0000;
        let window_end = BASE + 0x40_0000;
        let ask = BASE + 0x1000;
        assert!(!reaches_taken(ask, ask + 0x200, window_end, false));
        let taken = ask + 0x100;
        assert!(take(taken as usize, 0x100));
        assert!(reaches_taken(ask, ask + 0x200, window_end, false));
        // One that ends below the buffer does not.
        assert!(!reaches_taken(ask, ask + 0x100, window_end, false));
        assert!(untake(taken as usize));
    }

    /// What copies over taken buffers note until the next submission: one
    /// range for each window, all of its copies joined.
    #[test]
    fn a_windows_refreshes_are_noted_as_one_range() {
        let (one, other) = ((0x40_0000, 0x40_0000), (0x80_0000, 0x40_0000));
        let mut noted = Vec::new();
        note_refreshed(&mut noted, one, 0x41_0000, 0x42_0000);
        note_refreshed(&mut noted, other, 0x80_0000, 0x80_1000);
        note_refreshed(&mut noted, one, 0x40_8000, 0x41_8000);
        note_refreshed(&mut noted, one, 0x43_0000, 0x43_1000);
        assert_eq!(
            noted,
            [(one, 0x40_8000, 0x43_1000), (other, 0x80_0000, 0x80_1000)]
        );
    }
}

#[cfg(test)]
mod grid_start_tests {
    use super::{LEAD, grid_start};

    const LINE: u64 = 1 << 16;

    /// The view's first byte lies a whole number of elements into the
    /// buffer from `from`, and inside the copy.
    fn on_grid(offset: u64, element: u64, from: u64) -> bool {
        let at = LEAD + offset;
        from != LEAD && from % LINE == 0 && from <= at && (at - from) % element == 0
    }

    /// The two views two play runs left null: 12-byte elements in the
    /// copy's first line, 8 and 4 bytes past an element.
    #[test]
    fn first_line_views_get_a_buffer_from_below_the_copy() {
        for offset in [30_032, 8_656] {
            let from = grid_start(offset, 12, LEAD).expect("a line below the copy");
            assert!(from < LEAD, "offset {offset}: from {from:#x}");
            assert!(on_grid(offset, 12, from), "offset {offset}");
        }
    }

    /// Without the lines below, as before, they had none.
    #[test]
    fn without_a_lead_first_line_views_have_none() {
        assert_eq!(grid_start(30_032, 12, 0), None);
        assert_eq!(grid_start(8_656, 12, 0), None);
    }

    /// Views past the first lines keep the buffer above the copy's start
    /// they had before (one line up for 4 past an element, two for 8).
    #[test]
    fn later_views_keep_their_line_above() {
        let four_past = 3 * LINE + 4 * 12 + 4 - (3 * LINE) % 12;
        let from = grid_start(four_past, 12, LEAD).unwrap();
        assert!(from > LEAD && on_grid(four_past, 12, from));
        assert_eq!(grid_start(four_past, 12, 0).map(|f| f + LEAD), Some(from));
    }

    /// Every dword of the copy's first lines is reached for 12-byte elements.
    #[test]
    fn every_dword_in_the_first_lines_is_reached() {
        for offset in (0..2 * LINE).step_by(4) {
            if offset % 12 == 0 {
                continue;
            }
            let from = grid_start(offset, 12, LEAD).unwrap_or_else(|| panic!("offset {offset}"));
            assert!(on_grid(offset, 12, from), "offset {offset}");
        }
    }

    #[test]
    fn no_element_no_grid() {
        assert_eq!(grid_start(100, 0, LEAD), None);
    }
}

#[cfg(test)]
mod retire_tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, RwLock};

    use super::{Entry, insert_entry, unregister_from};

    struct TrackDrop(Arc<AtomicBool>);

    impl Drop for TrackDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    fn test_entry(end: u64, shadow: Option<TrackDrop>) -> Entry<TrackDrop> {
        Entry {
            end,
            shadow,
            taken: false,
            upload: false,
            object: None,
        }
    }

    #[test]
    fn unregister_retires_shadow_after_releasing_buffers_lock() {
        let dropped = Arc::new(AtomicBool::new(false));
        let table = RwLock::new(BTreeMap::from([(
            (0x1000, 0x2000),
            test_entry(0x1400, Some(TrackDrop(Arc::clone(&dropped)))),
        )]));

        let mut changed_range = None;
        let mut retired = None;
        unregister_from(
            || table.write().unwrap(),
            0x2000,
            0x1000,
            |start, end| {
                assert!(
                    table.try_read().is_err(),
                    "stage::changed must still run while BUFFERS write lock is held"
                );
                assert!(
                    !dropped.load(Ordering::SeqCst),
                    "shadow must not drop under BUFFERS write lock"
                );
                changed_range = Some((start, end));
            },
            |shadow| {
                assert!(
                    table.try_write().is_ok(),
                    "BUFFERS write lock must be released before retiring shadow"
                );
                assert!(
                    !dropped.load(Ordering::SeqCst),
                    "shadow must reach retire alive"
                );
                retired = Some(shadow);
            },
        );

        assert_eq!(changed_range, Some((0x1000, 0x1400)));
        assert!(retired.is_some());
        assert!(table.read().unwrap().is_empty());
        assert!(!dropped.load(Ordering::SeqCst));
        drop(retired);
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn insert_entry_collects_replaced_shadow_for_retirement() {
        let dropped = Arc::new(AtomicBool::new(false));
        let mut map = BTreeMap::from([(
            (0x4000, 0x5000),
            test_entry(0x4800, Some(TrackDrop(Arc::clone(&dropped)))),
        )]);
        let mut told = 0x4400;
        let mut stale = Vec::new();

        insert_entry(
            &mut map,
            (0x4000, 0x5000),
            test_entry(0x4400, None),
            &mut told,
            &mut stale,
        );

        assert_eq!(told, 0x4800);
        assert_eq!(stale.len(), 1);
        assert!(
            !dropped.load(Ordering::SeqCst),
            "replaced shadow must not drop inline under BUFFERS.write()"
        );
        drop(stale);
        assert!(dropped.load(Ordering::SeqCst));
    }
}

#[cfg(test)]
mod idle_sweep_tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use super::{batch_shadow_chunks, let_go_idle_from};

    #[derive(Default)]
    struct MockCard {
        len: u64,
    }

    #[test]
    fn let_go_idle_empty_skips_memory_queries_and_retirement() {
        let loose = Mutex::new(BTreeMap::<_, Arc<MockCard>>::new());
        let carded = Mutex::new(Vec::new());
        let mut queried = false;
        let_go_idle_from(
            &loose,
            &carded,
            || {
                queried = true;
                |_| true
            },
            |_| panic!("empty sweep retired a window"),
        );
        assert!(!queried);
        assert!(carded.lock().unwrap().is_empty());
    }

    #[test]
    fn let_go_idle_prunes_dead_cards_without_evictions() {
        let live = Arc::new(MockCard::default());
        let dead = Arc::new(MockCard::default());
        let loose = Mutex::new(BTreeMap::from([((1, 1), live.clone())]));
        let carded = Mutex::new(vec![Arc::downgrade(&dead), Arc::downgrade(&live)]);
        drop(dead);

        let_go_idle_from(
            &loose,
            &carded,
            || {
                assert!(loose.try_lock().is_ok(), "memory query held the map lock");
                |_| true
            },
            |_| panic!("a second owner still holds the window"),
        );

        assert!(Arc::ptr_eq(&loose.lock().unwrap()[&(1, 1)], &live));
        let cards = carded.lock().unwrap();
        assert_eq!(cards.len(), 1);
        assert!(cards[0].ptr_eq(&Arc::downgrade(&live)));
    }

    #[test]
    fn let_go_idle_batches_evictions_and_keeps_oversized_windows_whole() {
        const MIB: u64 = 1024 * 1024;
        let mut map = BTreeMap::new();
        for (i, size) in [4, 12, 8, 20, 4].into_iter().enumerate() {
            let len = size * MIB;
            map.insert((i as u64, len), Arc::new(MockCard { len }));
        }
        let loose = Mutex::new(map);
        let carded = Mutex::new(Vec::new());
        let mut batches = Vec::new();
        let_go_idle_from(
            &loose,
            &carded,
            || |_| true,
            |gone| {
                assert!(loose.try_lock().unwrap().is_empty());
                batch_shadow_chunks(
                    gone,
                    |s| s.len,
                    |bytes, batch| {
                        batches
                            .push((bytes, batch.iter().map(|s| s.len / MIB).collect::<Vec<_>>()));
                    },
                );
            },
        );
        assert_eq!(
            batches,
            [
                (16 << 20, vec![4, 12]),
                (8 << 20, vec![8]),
                (20 << 20, vec![20]),
                (4 << 20, vec![4]),
            ]
        );
    }
}

#[cfg(test)]
mod workers_characterization_tests {
    use super::*;

    #[test]
    fn first_and_last_difference_find_the_ends_within_the_common_length() {
        let a = vec![3u8; 100];
        assert_eq!(first_difference(&a, &a), None);
        assert_eq!(last_difference(&a, &a), None);
        assert_eq!(first_difference(&[], &[]), None);
        assert_eq!(last_difference(&[], &[1]), None);
        for at in [0, 1, 31, 32, 33, 63, 64, 95, 96, 99] {
            let mut b = a.clone();
            b[at] = 9;
            assert_eq!(first_difference(&a, &b), Some(at), "first at {at}");
            assert_eq!(last_difference(&a, &b), Some(at), "last at {at}");
            assert_eq!(first_difference(&b, &a), Some(at));
            assert_eq!(last_difference(&b, &a), Some(at));
        }
        let mut b = a.clone();
        b[4] = 9;
        b[70] = 9;
        b[98] = 9;
        assert_eq!(first_difference(&a, &b), Some(4));
        assert_eq!(last_difference(&a, &b), Some(98));
        // Only the common length counts.
        assert_eq!(first_difference(&a[..50], &b), Some(4));
        assert_eq!(last_difference(&a[..50], &b), Some(4));
        assert_eq!(first_difference(&a[..4], &b), None);
        assert_eq!(last_difference(&a, &b[..70]), Some(4));
    }

    #[test]
    fn wide_run_runs_every_job_before_it_returns() {
        for n in [0usize, 1, 2, 5, 33] {
            let done = Arc::new(AtomicU64::new(0));
            let jobs: Vec<Box<dyn FnOnce() + Send>> = (0..n)
                .map(|_| {
                    let done = done.clone();
                    Box::new(move || {
                        done.fetch_add(1, Ordering::SeqCst);
                    }) as Box<dyn FnOnce() + Send>
                })
                .collect();
            wide_run(jobs);
            assert_eq!(done.load(Ordering::SeqCst), n as u64, "{n} jobs");
        }
    }

    fn scan(
        a: &[u8],
        b: &[u8],
        start: usize,
        from: usize,
        to: usize,
    ) -> (usize, usize, usize, usize, usize) {
        (a.as_ptr() as usize, b.as_ptr() as usize, start, from, to)
    }

    #[test]
    fn find_pieces_reports_the_differing_pieces_cut_at_title_page_multiples() {
        let len = 3 * PIECE + 100;
        let a = vec![7u8; len];
        let mut b = a.clone();
        b[5] = 1;
        b[2 * PIECE + 9] = 1;
        b[3 * PIECE + 50] = 1;
        let found = find_pieces(vec![scan(&a, &b, 0, 0, len), scan(&a, &b, 0, 10, PIECE + 3)]);
        assert_eq!(
            found,
            vec![
                vec![(0, PIECE), (2 * PIECE, PIECE), (3 * PIECE, 100)],
                vec![]
            ]
        );
        // The cut follows the title address: this copy starts 100 bytes into
        // a page.
        let found = find_pieces(vec![scan(&a, &b, 100, 0, len)]);
        assert_eq!(
            found,
            vec![vec![
                (0, PIECE - 100),
                (2 * PIECE - 100, PIECE),
                (3 * PIECE - 100, 200)
            ]]
        );
        assert_eq!(find_pieces(vec![scan(&a, &b, 0, 0, 0)]), vec![vec![]]);
        assert_eq!(find_pieces(Vec::new()), Vec::<Vec<(usize, usize)>>::new());
    }
}

#[cfg(test)]
mod uploads_characterization_tests {
    use super::uploads::{Asked, part_to_send};
    use super::*;

    // Addresses no other test registers a buffer at.
    const BASE: u64 = 0x6f10_0000_0000;

    #[test]
    fn a_registered_buffer_meets_exactly_the_bytes_it_covers() {
        let (resource, start) = (0x51, BASE);
        insert(resource, start, 100, Registered::Mirrored);
        assert!(meets_registered(start as usize, 1));
        assert!(meets_registered(start as usize + 99, 1));
        assert!(meets_registered(start as usize + 50, 400));
        assert!(!meets_registered(start as usize + 100, 1));
        assert!(!meets_registered(start as usize - 5, 5));
        assert!(meets_registered(start as usize - 5, 6));
        // An empty ask still reads one byte.
        assert!(meets_registered(start as usize, 0));
        // A mirrored buffer is not a taken one: no upload goes up for it.
        assert_eq!(taken_written(start), None);
        assert!(!readback_written(start));
        assert!(!let_go_taken(start));
        unregister(resource, start);
        assert!(!meets_registered(start as usize, 1));
        // Releasing it twice is harmless.
        unregister(resource, start);
    }

    #[test]
    fn a_taken_buffer_waits_for_its_copy_and_is_let_go_once() {
        let start = BASE + 0x1_0000;
        insert(0x52, start, 256, Registered::Taken(false));
        assert!(meets_registered(start as usize + 10, 1));
        // No copy yet: the write waits for it.
        assert_eq!(taken_written(start), Some(false));
        // A taken buffer without a readback copy waits as well.
        assert!(!readback_written(start));
        assert_eq!(taken_written(start + 1), None);
        assert!(let_go_taken(start));
        assert!(!let_go_taken(start));
        assert!(!meets_registered(start as usize, 1));
        assert_eq!(taken_written(start), None);
    }

    #[test]
    fn the_same_key_replaces_its_entry_and_other_keys_stand_beside_it() {
        let start = BASE + 0x2_0000;
        insert(0x53, start, 100, Registered::Mirrored);
        insert(0x53, start, 300, Registered::Mirrored);
        assert!(meets_registered(start as usize + 200, 1));
        insert(0x54, start + 400, 50, Registered::Mirrored);
        assert!(meets_registered(start as usize + 420, 1));
        unregister(0x53, start);
        assert!(!meets_registered(start as usize + 200, 1));
        assert!(meets_registered(start as usize + 420, 1));
        unregister(0x54, start + 400);
        assert!(!meets_registered(start as usize + 420, 1));
    }

    #[test]
    fn an_upload_takes_from_the_first_page_written_since_the_last_to_the_last() {
        const P: u64 = crate::watch::PAGE as u64;
        let (start, len) = (10 * P + 100, 8 * P);
        let asked = |pages: &[(usize, u64)]| Some((9u64, pages.to_vec()));
        let part = |a: Option<Asked>, went| part_to_send(a.as_ref(), went, start, len);
        // No answer, or no asking noted yet: whole.
        assert_eq!(part(None, 5), (0, len));
        assert_eq!(part(asked(&[]), 0), (0, len));
        assert_eq!(part(asked(&[]), 5), (0, 0));
        assert_eq!(part(asked(&[(12, 5), (13, 4)]), 5), (0, 0));
        assert_eq!(part(asked(&[(12, 6)]), 5), (2 * P - 100, 3 * P - 100));
        assert_eq!(
            part(asked(&[(11, 5), (12, 6), (14, 5), (15, 9)]), 5),
            (2 * P - 100, 6 * P - 100)
        );
        // The pages it shares with its neighbours are cut to it.
        assert_eq!(part(asked(&[(10, 6)]), 5), (0, P - 100));
        assert_eq!(part(asked(&[(18, 6)]), 5), (8 * P - 100, len));
    }

    /// Writers close locks on one buffer of write-watched memory while
    /// others ask of the same pages (and so take the kernel's marks): after
    /// all of them the copy holds the buffer's bytes.
    #[test]
    fn parts_sent_by_many_threads_leave_the_copy_whole() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        const MEM_WRITE_WATCH: u32 = 0x20_0000;
        const P: usize = crate::watch::PAGE;
        const PAGES: usize = 24;
        // A buffer off the pages' grid, with neighbours on both sides.
        let (skew, len) = (4096 + 48, (PAGES - 2) * P);
        // SAFETY: memory of this test's own, given back below.
        let base = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                PAGES * P,
                MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH,
                PAGE_READWRITE,
            )
        } as usize;
        assert_ne!(base, 0);
        let start = base + skew;
        let cell = |at: usize| {
            // SAFETY: inside the allocation, on 8 bytes, shared as atomics.
            unsafe { &*((start + at) as *const AtomicU64) }
        };
        let copy: Mutex<Vec<u64>> = Mutex::new(vec![0; len / 8]);
        let went = AtomicU64::new(0);
        let small = AtomicU64::new(0);
        // Closes, and finds in the copy the `mine` its thread wrote before.
        let close = |mine: [(usize, u64); 3]| {
            let asked = crate::watch::writes_fresh(start, start + len);
            assert!(asked.is_some());
            let mut copy = copy.lock().unwrap();
            let was = went.load(Ordering::Relaxed);
            let (from, to) = part_to_send(asked.as_ref(), was, start as u64, len as u64);
            for at in (from as usize..to as usize).step_by(8) {
                copy[at / 8] = cell(at).load(Ordering::Acquire);
            }
            for (word, value) in mine {
                assert_eq!(copy[word], value, "a write before the close is not sent");
            }
            small.fetch_add(u64::from(to - from < len as u64), Ordering::Relaxed);
            went.store(was.max(asked.unwrap().0), Ordering::Relaxed);
        };
        std::thread::scope(|s| {
            for t in 0..4u64 {
                let (close, cell) = (&close, &cell);
                s.spawn(move || {
                    let mut dice = 0x9e37_79b9_7f4a_7c15u64.wrapping_mul(t + 1);
                    for i in 0..400u64 {
                        // One place each, so that none is written twice.
                        let mine = std::array::from_fn(|k| {
                            dice ^= dice << 13;
                            dice ^= dice >> 7;
                            dice ^= dice << 17;
                            // Each thread has words of its own.
                            let third = len / 96;
                            let word = (k * third + dice as usize % third) * 4 + t as usize;
                            let value = i << 8 | (t + 1);
                            cell(word * 8).store(value, Ordering::Release);
                            (word, value)
                        });
                        close(mine);
                    }
                });
            }
            // Other copies' askings over the same pages.
            for _ in 0..2 {
                s.spawn(|| {
                    for _ in 0..800 {
                        crate::watch::writes_fresh(base, base + PAGES * P);
                        std::thread::yield_now();
                    }
                });
            }
        });
        let copy = copy.into_inner().unwrap();
        let wrong = (0..len / 8).filter(|&w| copy[w] != cell(w * 8).load(Ordering::Relaxed));
        assert_eq!(wrong.count(), 0);
        assert!(small.load(Ordering::Relaxed) > 0, "every upload was whole");
        // SAFETY: the allocation above, no longer used.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    /// An asking ahead that covers a buffer does not answer for writes
    /// after it: a close's asking is made anew.
    #[test]
    fn a_fresh_asking_sees_a_write_made_after_one_ahead() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        const P: usize = crate::watch::PAGE;
        // SAFETY: memory of this test's own, given back below.
        unsafe {
            let kind = MEM_RESERVE | MEM_COMMIT;
            let base =
                VirtualAlloc(std::ptr::null(), 4 * P, kind | 0x20_0000, PAGE_READWRITE) as usize;
            assert_ne!(base, 0);
            ((base + P) as *mut u8).write_volatile(1);
            let (first, pages) = crate::watch::writes_fresh(base, base + 4 * P).unwrap();
            assert_eq!(pages, [(base / P + 1, first)]);
            crate::watch::ask_ahead(&[(base, base + P), (base + 2 * P, base + 4 * P)]);
            ((base + 3 * P) as *mut u8).write_volatile(1);
            let (then, pages) = crate::watch::writes_fresh(base, base + 4 * P).unwrap();
            crate::watch::ask_ahead_done();
            assert!(then > first);
            assert_eq!(pages, [(base / P + 1, first), (base / P + 3, then)]);
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
            // Memory that is not write-watched: no answer.
            let plain = VirtualAlloc(std::ptr::null(), P, kind, PAGE_READWRITE) as usize;
            assert_eq!(crate::watch::writes_fresh(plain, plain + P), None);
            VirtualFree(plain as *mut _, 0, MEM_RELEASE);
        }
    }

    #[test]
    fn no_uploads_wait_when_none_were_made() {
        assert!(owned_sends(1).is_empty());
        assert!(!owned_sends_waiting());
        trim_uploads(0, 0);
        assert!(owned_sends(2).is_empty());
    }
}

#[cfg(test)]
mod card_characterization_tests {
    use super::*;

    #[test]
    fn joined_ranges_merge_where_they_overlap_or_touch() {
        assert_eq!(joined(Vec::new()), Vec::new());
        assert_eq!(joined(vec![(4, 8)]), vec![(4, 8)]);
        assert_eq!(joined(vec![(10, 20), (0, 5), (5, 8)]), vec![(0, 8), (10, 20)]);
        assert_eq!(joined(vec![(0, 10), (2, 4), (9, 12)]), vec![(0, 12)]);
        assert_eq!(joined(vec![(0, 1), (2, 3)]), vec![(0, 1), (2, 3)]);
        assert_eq!(joined(vec![(5, 6), (5, 6)]), vec![(5, 6)]);
    }

    #[test]
    fn a_card_span_counts_the_pieces_of_title_memory_that_hold_its_offsets() {
        let span = |start, from, to| card_span_of(start, from, to);
        let one = span(0, 0, 1);
        assert_eq!(
            (one.from, one.to, one.first, one.pieces, one.skew),
            (0, 1, 0, 1, 0)
        );
        assert_eq!(span(0, 0, PIECE).pieces, 1);
        assert_eq!(span(0, 0, PIECE + 1).pieces, 2);
        let skewed = span(100, 0, PIECE);
        assert_eq!((skewed.pieces, skewed.skew), (2, 100));
        let late = span(3 * PIECE + 5, 10, 3 * PIECE);
        assert_eq!((late.from, late.to, late.pieces, late.skew), (10, 196608, 4, 5));
    }

    #[test]
    fn the_pieces_of_a_card_span_tile_its_offsets_cut_at_title_page_multiples() {
        let len = 4 * PIECE;
        let pieces = |start, from, to| {
            let s = card_span_of(start, from, to);
            (0..s.pieces)
                .map(|i| card_piece_of(start, len, &s, i))
                .collect::<Vec<_>>()
        };
        assert_eq!(pieces(0, 0, 1), vec![(0, 1)]);
        assert_eq!(pieces(0, 0, PIECE + 1), vec![(0, PIECE), (PIECE, PIECE + 1)]);
        assert_eq!(pieces(100, 0, PIECE), vec![(0, 65436), (65436, PIECE)]);
        assert_eq!(pieces(PIECE - 1, 0, 2), vec![(0, 1), (1, 2)]);
        assert_eq!(
            pieces(3 * PIECE + 5, 10, 3 * PIECE),
            vec![
                (10, 65531),
                (65531, 131067),
                (131067, 196603),
                (196603, 196608)
            ]
        );
    }

    #[test]
    fn the_hashes_kept_for_a_copy_are_16_bytes_a_piece_and_two_over() {
        assert_eq!(card_hash_bytes(0), 32);
        assert_eq!(card_hash_bytes(PIECE as u64), 48);
        assert_eq!(card_hash_bytes(10 * PIECE as u64 + 1), 192);
    }

    #[test]
    fn a_copy_is_in_the_cards_memory_only_between_the_least_and_the_most_size() {
        assert!(card_for(0).is_none());
        assert!(card_for(CARD_LEAST - 1).is_none());
        assert!(card_for(1 << 30).is_none());
        assert!(card_for(u64::MAX).is_none());
    }

    #[test]
    fn dead_copies_are_dropped_from_the_card_list_and_give_no_ranges() {
        CARDED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(std::sync::Weak::new());
        assert!(card_dirty(1).is_empty());
        assert!(
            CARDED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .all(|w| w.strong_count() > 0)
        );
    }

    #[test]
    fn the_card_counters_are_taken_once_and_the_send_numbers_only_go_up() {
        CARD_STATS[0].store(5, Ordering::Relaxed);
        CARD_STATS[6].store(9, Ordering::Relaxed);
        let first = card_stats();
        assert_eq!((first[0], first[6]), (5, 9));
        let second = card_stats();
        assert_eq!((second[0], second[6]), (0, 0));
        assert_eq!(first.len(), 10);
        preparing(7);
        assert_eq!(PREPARED.load(Ordering::Relaxed), 7);
        RELAY_FETCHED.store(0, Ordering::Relaxed);
        relay_fetched(5);
        relay_fetched(3);
        assert_eq!(RELAY_FETCHED.load(Ordering::Relaxed), 5);
        relay_fetched(8);
        assert_eq!(RELAY_FETCHED.load(Ordering::Relaxed), 8);
    }
}
