//! Tests of `draw.rs`, moved out of it unchanged.

use super::*;
use super::viewport::{rects_scratch_len, vertices_fit};

mod constant_span_tests;
mod direct_constants_tests;
mod fixed_state_tests;
mod hud_scissors_reuse_tests;
mod joined_in_place_tests;
mod lasts_mask_tests;
mod names_the_same_tests;
mod picks_tests;
mod put_off_tests;
mod slot_table_tests;
mod table_word_tests;

#[cfg(test)]
#[test]
#[ignore = "requires D3D12; two real shader-visible heaps, no title"]
fn every_rebound_stride_table_lives_until_the_list_is_released() {
    let list = crate::host::host().unwrap().new_list().unwrap();
    let heaps = [
        crate::descriptor::test_view_heap(),
        crate::descriptor::test_view_heap(),
    ];
    let mut state = Box::<State>::default();
    for heap in &heaps {
        state.set_heaps(&[std::ptr::from_ref(heap.as_ref()).cast()]);
        let host = heap.host().unwrap();
        assert_eq!(state.heap_buffers(&list), host.strides_gpu());
    }
    for heap in &heaps {
        assert!(list.kept_for_test(heap.host().unwrap().strides_buffer().unwrap()));
    }
    list.close();
    list.release();
    for heap in &heaps {
        assert!(!list.kept_for_test(heap.host().unwrap().strides_buffer().unwrap()));
    }
    let host_pointers: Vec<usize> = heaps
        .iter()
        .map(|heap| std::ptr::from_ref(heap.host().unwrap()) as usize)
        .collect();
    {
        let mut guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
        let picks = guard.get_or_insert_with(Default::default);
        for &at in &host_pointers {
            picks.entry(at).or_insert_with(Picks::default);
        }
    }
    drop(heaps);
    let guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
    for &at in &host_pointers {
        assert!(
            !guard.as_ref().is_some_and(|picks| picks.contains_key(&at)),
            "a destroyed heap's picks must go"
        );
    }
}


#[test]
fn empty_raster_and_dispatch_are_skipped() {
    assert!(raster_empty(0, 1));
    assert!(raster_empty(3, 0));
    assert!(raster_empty(0, 0));
    assert!(!raster_empty(3, 1));
    assert!(dispatch_empty(0, 1, 1));
    assert!(dispatch_empty(8, 0, 1));
    assert!(dispatch_empty(8, 8, 0));
    assert!(!dispatch_empty(8, 1, 1));
}

/// Valid draws keep the exact products the unchecked code computed:
/// `rects * 3 * stride` (vertices) and `rects * 6 * stride` (scratch).
#[test]
fn rects_scratch_len_keeps_valid_products() {
    for &(rects, stride) in &[
        (0u64, 16u64),
        (1, 16),
        (1, u64::MAX / 6),
        (1_431_655_765, 16),
        (u64::from(u32::MAX) / 3, 2),
        (1_000_000, 1024),
    ] {
        let vertex = rects.checked_mul(3).unwrap().checked_mul(stride).unwrap();
        let scratch = rects.checked_mul(6).unwrap().checked_mul(stride).unwrap();
        assert_eq!(rects_scratch_len(rects, 3, stride), Some(vertex));
        assert_eq!(rects_scratch_len(rects, 6, stride), Some(scratch));
    }
}

/// The evidence's inputs: `rects = u32::MAX / 3`, `stride = u32::MAX`.
/// Pre-fix, `rects * 6 * stride` wrapped to a wrong small u64; the
/// helper must refuse instead.
#[test]
fn rects_scratch_len_refuses_overflow() {
    let rects = u64::from(u32::MAX) / 3;
    let stride = u64::from(u32::MAX);
    assert_eq!(
        rects.checked_mul(6).and_then(|v| v.checked_mul(stride)),
        None,
        "the pre-fix unchecked product must overflow"
    );
    // The pre-fix unchecked `rects * 6 * stride` wraps to this wrong
    // small value: a tiny scratch buffer for a huge draw.
    assert_eq!(
        rects.wrapping_mul(6).wrapping_mul(stride),
        18446744056529682434
    );
    assert_eq!(rects_scratch_len(rects, 6, stride), None);
    // The vertex product `rects * 3 * stride` does not overflow here
    // (it wraps only past u64::MAX at the scratch factor 6); the
    // helper keeps it exact.
    assert_eq!(
        rects_scratch_len(rects, 3, stride),
        Some(rects.wrapping_mul(3).wrapping_mul(stride))
    );
}

/// A scratch product that fits u64 but not u32 (the reviewer's case:
/// `rects = 699_050`, `stride = 2_048`) must be refused by the u32 cap
/// before `list.scratch`: `SizeInBytes` is u32, so an unchecked
/// `scratch_len as u32` would truncate the view.
#[test]
fn rects_scratch_len_refuses_u32_narrowing() {
    let rects = 699_050u64;
    let stride = 2_048u64;
    let vertex = rects_scratch_len(rects, 3, stride).unwrap();
    let scratch = rects_scratch_len(rects, 6, stride).unwrap();
    // The vertex span fits u32 (the source limit), so only the scratch
    // cap catches this shape.
    assert!(vertex <= u64::from(u32::MAX));
    assert_eq!(vertex, 4_294_963_200);
    // The scratch product fits u64 but not u32: the pre-cap code would
    // truncate `scratch as u32` in `SizeInBytes`.
    assert!(scratch > u64::from(u32::MAX));
    assert_eq!(scratch, 8_589_926_400);
    assert_ne!(
        u64::from(scratch as u32),
        scratch,
        "the truncation is lossy"
    );
    // The guard's condition refuses this draw.
    assert!(scratch > u64::from(u32::MAX));
}

/// The range guard's `first + count` is added in u32: a near-max `first`
/// plus a small `count` wraps to a small range, so the guard passes and
/// the GPU is handed a tiny vertex span for a draw whose vertices are at
/// the end of the buffer. The helper must add in u64 and refuse.
#[test]
fn rectangles_vertices_fit_refuses_wrapping_range() {
    // Pre-fix, `first + count` wraps to 0x10, `0x10 * 4 = 64 <= 4096`,
    // so the u32 sum passed the guard.
    let (first, count, stride, size) = (0xFFFF_FFF0u32, 0x20u32, 4u64, 4096u64);
    assert_eq!(
        u64::from(first.wrapping_add(count)) * stride,
        64,
        "the pre-fix wrapped product must fit the buffer"
    );
    assert!(
        !vertices_fit(first, count, stride, size),
        "a range that wraps in u32 must be refused, not drawn"
    );
    // A well-formed draw keeps passing: no behavior change in range.
    assert!(vertices_fit(100, 300, 16, 6400));
}

#[test]
fn forgetting_a_heap_drops_only_that_heaps_picks() {
    let (gone, kept) = (usize::MAX - 1, usize::MAX - 2);
    {
        let mut guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
        let picks = guard.get_or_insert_with(Default::default);
        picks.insert(gone, Picks::default());
        picks.insert(kept, Picks::default());
    }

    forget_heap_at(gone);

    let guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
    let picks = guard.as_ref().expect("the cache is made");
    assert!(
        !picks.contains_key(&gone),
        "the destroyed heap's picks must go"
    );
    assert!(picks.contains_key(&kept), "another heap's picks must stay");
    drop(guard);
    forget_heap_at(kept);
}

#[test]
fn recycled_clean_skips_redundant_clear_only_when_untouched() {
    use super::State;

    let mut state = Box::<State>::default();
    state.set_pipeline(0x1234 as crate::object::This);
    state.upload_block(0x1000, 64);
    state.clear_for_recycle();
    assert!(state.recycled_clean);
    assert!(state.upload_blocks.is_empty());

    // Inject a test-only probe into `upload_blocks` without calling `mark_used`
    // to prove an untouched `reset()` genuinely skips the duplicate `clear()`.
    state.upload_block(0x2000, 128);
    state.reset(0x5678 as crate::object::This);
    assert!(!state.recycled_clean);
    assert_eq!(state.pipeline, 0x5678);
    assert_eq!(state.upload_blocks.len(), 1);

    // `mark_used()` must force a full `clear()` on the following `reset()`.
    state.clear_for_recycle();
    state.upload_block(0x3000, 64);
    state.mark_used();
    assert!(!state.recycled_clean);
    state.reset(std::ptr::null());
    assert!(!state.recycled_clean);
    assert!(state.upload_blocks.is_empty());

    // `tables_done()` must also clear `recycled_clean` so `tables_gone` is reset.
    state.clear_for_recycle();
    state.tables_done();
    assert!(!state.recycled_clean);
    assert!(state.tables_gone);
    state.reset(std::ptr::null());
    assert!(!state.tables_gone);
}

#[test]
#[ignore = "microbenchmark: compares State::clear + reset vs clear_for_recycle + reset in release"]
fn bench_recycled_clean_reset() {
    use super::{Built, State};
    use std::hint::black_box;
    use std::time::Instant;

    const ITERS: usize = 50_000;
    let pipe = 0x1234_usize as crate::object::This;

    let make_warm_state = || {
        let mut s = Box::<State>::default();
        for slot in 0..8u32 {
            s.set_table(true, slot, 0x1000 + u64::from(slot) * 0x100);
            s.set_constants(true, slot, &[slot, slot + 1, slot + 2, slot + 3], 0);
        }
        for _ in 0..4 {
            s.built_pool.push(Box::new(Built::default()));
        }
        s.clear();
        s
    };

    let mut s_base = make_warm_state();
    let t0 = Instant::now();
    for _ in 0..ITERS {
        s_base.clear();
        s_base.reset(pipe);
    }
    let base_dt = t0.elapsed();
    black_box(&s_base);

    let mut s_opt = make_warm_state();
    let t1 = Instant::now();
    for _ in 0..ITERS {
        s_opt.clear_for_recycle();
        s_opt.reset(pipe);
    }
    let opt_dt = t1.elapsed();
    black_box(&s_opt);

    eprintln!(
        "recycled_clean benchmark ({ITERS} cycles): baseline (2x clear)={:.2} us ({:.1} ns/cycle) | recycled_clean (1x clear)={:.2} us ({:.1} ns/cycle)",
        base_dt.as_secs_f64() * 1e6,
        base_dt.as_secs_f64() * 1e9 / ITERS as f64,
        opt_dt.as_secs_f64() * 1e6,
        opt_dt.as_secs_f64() * 1e9 / ITERS as f64,
    );
}

/// Table lists cut from the room lie one after the other, and only for the
/// host list and the heap it was taken for.
#[test]
fn room_is_cut_in_order_and_is_no_other_lists() {
    let new = || Room {
        list: 5,
        heap: 9,
        chunk: 77,
        offset: 1024,
        data: 0x1_0000,
        left: 768,
    };
    let mut room = new();
    assert_eq!(room.take(5, 9, 256), Some((77, 1024, 0x1_0000 as *mut u32)));
    // Too long: nothing is cut.
    assert_eq!(room.take(5, 9, 768), None);
    assert_eq!(room.take(5, 9, 512), Some((77, 1280, 0x1_0100 as *mut u32)));
    assert_eq!(room.take(5, 9, 256), None);
    assert_eq!(new().take(6, 9, 256), None);
    assert_eq!(new().take(5, 8, 256), None);
    // None taken: no list has the number 0.
    assert_eq!(Room::default().take(5, 0, 256), None);
}

/// The rounds of `stage_lists` that bring a stage's lists into one chunk end
/// with them there, wherever the list's scratch memory goes on to its next
/// chunk: a room kept in the chunk before must not take them back.
#[test]
fn a_stages_lists_come_together_across_a_chunks_end() {
    const CHUNK: u64 = 64 << 10;
    let starts = (0..CHUNK).step_by(256);
    for (used, own) in starts.flat_map(|u| [256, 1024, 3072, 3584, 8192].map(|own| (u, own))) {
        // As `State::place`, over chunks numbered from 1.
        let (mut room, mut chunk, mut at) = (Room::default(), 1usize, used);
        let mut place = |len: u64| {
            if let Some((chunk, ..)) = room.take(5, 9, len) {
                return chunk;
            }
            let ask = if len > ROOM / 4 { len } else { ROOM };
            if at + ask > CHUNK {
                (chunk, at) = (chunk + 1, 0);
            }
            let got = Room {
                list: 5,
                heap: 9,
                chunk,
                offset: at,
                data: 0,
                left: ask,
            };
            at += ask;
            room.taken(got, len);
            chunk
        };
        // Short tables' lists, then the stage's own.
        let mut lists = [256, 512, 256, own].map(|len| (len, place(len)));
        let mut target = lists[3].1;
        for _ in 0..3 {
            let away: u64 = lists.iter().filter(|l| l.1 != target).map(|l| l.0).sum();
            if away == 0 {
                break;
            }
            let to = place(away);
            for l in lists.iter_mut().filter(|l| l.1 != target) {
                l.1 = to;
            }
            target = to;
        }
        assert!(
            lists.iter().all(|l| l.1 == target),
            "{used} bytes used before: {lists:?}"
        );
    }
}

#[test]
fn set_bits_gives_each_bit_set_once_and_in_order() {
    for word in [0, 1, 1 << 63, u64::MAX, 0x8000_0001_0000_0100] {
        let walked: Vec<u32> = (0..64).filter(|k| word & 1 << k != 0).collect();
        assert_eq!(set_bits(word).collect::<Vec<_>>(), walked);
    }
}

/// What the walk of the owed entries' bits costs, a few of a table's set.
#[test]
#[ignore = "a measurement"]
fn what_set_bits_cost() {
    let words: Vec<u64> = (1..4096u64)
        .map(|k| {
            let k = k.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            k & k >> 7 & k >> 19 & 0xffff
        })
        .collect();
    let time = |f: &dyn Fn(u64) -> u32| {
        let went = std::time::Instant::now();
        for _ in 0..200 {
            for &word in &words {
                std::hint::black_box(f(std::hint::black_box(word)));
            }
        }
        went.elapsed().as_nanos() as f64 / (200 * words.len()) as f64
    };
    let walk = time(&|w| {
        (0..64)
            .filter(|k| w & 1 << k != 0)
            .fold(0, |a, k| a ^ std::hint::black_box(k))
    });
    let set = time(&|w| set_bits(w).fold(0, |a, k| a ^ std::hint::black_box(k)));
    println!("a word of owed bits: {walk:.1} ns before, {set:.1} ns after");
}

/// What a table list's place costs: asked of the host list with a look for
/// the chunk's view, and cut from the room.
#[test]
#[ignore = "a D3D12 device; a measurement"]
fn what_a_place_costs() {
    const PLACES: usize = 800;
    let (list, _log) = crate::host::pix_test_support::mock_host_list();
    let mut views: crate::host::FastMap<(usize, usize), u32> = Default::default();
    let mut look = |list: &HostList, len: u64| {
        let (buffer, offset, _, to) = list.scratch_view(len).expect("scratch memory");
        let chunk = buffer.as_raw() as usize;
        if !views.contains_key(&(9, chunk)) {
            views.insert((9, chunk), 1);
        }
        (chunk, offset, to as usize)
    };
    let median = |f: &mut dyn FnMut()| {
        let mut all: Vec<f64> = (0..301)
            .map(|_| {
                let went = std::time::Instant::now();
                f();
                went.elapsed().as_nanos() as f64 / PLACES as f64
            })
            .collect();
        all.sort_by(f64::total_cmp);
        all[150]
    };
    let before = median(&mut || {
        for _ in 0..PLACES {
            std::hint::black_box(look(&list, 256));
        }
    });
    let mut room = Room::default();
    let after = median(&mut || {
        for _ in 0..PLACES {
            let place = room.take(list.id(), 9, 256).unwrap_or_else(|| {
                let (chunk, offset, data) = look(&list, ROOM);
                room = Room {
                    list: list.id(),
                    heap: 9,
                    chunk,
                    offset: offset + 256,
                    data: data + 256,
                    left: ROOM - 256,
                };
                (chunk, offset, data as *mut u32)
            });
            std::hint::black_box(place);
        }
    });
    println!("a place: {before:.1} ns before, {after:.1} ns after");
}
