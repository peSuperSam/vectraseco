use std::collections::BTreeMap;

use super::collect_slots_showing;

#[test]
fn collects_distinct_slots_across_addresses_and_skips_duplicates() {
    let mut by_address: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    by_address.insert(0x1000, vec![11, 12]);
    by_address.insert(0x2000, vec![12, 13]);
    by_address.insert(0x3000, vec![14]);

    // Duplicate address 0x1000 and shared slot 12 are each emitted once,
    // preserving first-seen order; missing address 0x9999 is ignored.
    let slots = collect_slots_showing(&[0x1000, 0x9999, 0x2000, 0x1000], &by_address);
    assert_eq!(slots, vec![11, 12, 13]);
    assert!(collect_slots_showing(&[], &by_address).is_empty());
}

#[test]
fn texevent_threads_and_sharding_are_deterministic_and_bounded() {
    assert_eq!(super::texevent_threads_for(16, None), 2);
    assert_eq!(super::texevent_threads_for(18, None), 4);
    assert_eq!(super::texevent_threads_for(6, None), 2);
    assert_eq!(super::texevent_threads_for(2, None), 1);
    assert_eq!(super::texevent_threads_for(16, Some("0")), 1);
    assert_eq!(super::texevent_threads_for(16, Some("32")), 8);
    assert_eq!(super::texevent_threads_for(16, Some("3")), 3);
    assert_eq!(super::texevent_shard_for(0x1234_5000, 1), 0);
    let s1 = super::texevent_shard_for(0x1234_5000, 4);
    assert_eq!(s1, super::texevent_shard_for(0x1234_5000, 4));
    assert!(s1 < 4);
}

/// A placed view whose description names `address` in words 10 and 11.
fn placed_view(unordered: bool, first_word: u32, address: u64) -> crate::descriptor::View {
    let mut desc = [0u32; 16];
    desc[10] = address as u32;
    desc[11] = (address >> 32) as u32;
    let mut resource = [0u32; 14];
    resource[0] = first_word;
    crate::descriptor::View::Placed(unordered, resource, desc)
}

#[test]
fn takes_a_shader_view_of_memory_where_no_object_lies() {
    // Words 10 and 11 give a 64-bit address; no object was created there.
    assert!(super::takes(&placed_view(false, 2, 0x1_2345_6000)));
    assert!(super::takes(&placed_view(false, 0, 0x7000_0000)));
}

#[test]
fn takes_leaves_unordered_buffer_and_non_placed_views_out() {
    assert!(!super::takes(&placed_view(true, 2, 0x1_2345_6000)));
    assert!(!super::takes(&placed_view(
        false,
        super::BUFFER,
        0x1_2345_6000
    )));
    assert!(!super::takes(&crate::descriptor::View::Constant(
        0x1_2345_6000,
        0
    )));
}

#[test]
fn takes_a_mip_handle_even_where_an_object_could_lie() {
    // A handle has the bit no address has; its view is the registry's.
    let handle = crate::mips::HANDLE | 5;
    assert!(crate::mips::is_handle(handle));
    assert!(super::takes(&placed_view(false, 2, handle)));
    assert!(!super::takes(&placed_view(true, 2, handle)));
}

#[test]
fn take_finds_nothing_waiting_in_an_empty_queue() {
    // No event queued an upload, a slot to make, or a slot to unbind: the
    // drain has nothing to put ahead of the lists and the queue stays empty.
    assert!(super::take().is_none());
    assert!(super::take().is_none());
    assert!(super::take_objects(0).is_empty());
}

#[test]
fn a_null_texture_object_is_neither_told_nor_served() {
    let null: crate::object::This = std::ptr::null();
    assert!(!super::object_told(null));
    #[cfg(feature = "diagnostics")]
    assert!(!super::serves(null));
}

/// A registry of its own with the filter that counts its slots.
fn counted() -> (super::Registry, &'static super::shown::Filter) {
    let filter = Box::leak(Box::new(super::shown::Filter::new()));
    (super::Registry::counted(filter), filter)
}

fn unmade() -> std::sync::Arc<super::Hosted> {
    std::sync::Arc::new(super::Hosted::unmade_for_test())
}

/// As `hold` notes a slot made.
fn show(
    r: &mut super::Registry,
    filter: &super::shown::Filter,
    slot: u64,
    address: u64,
    hosted: &std::sync::Arc<super::Hosted>,
) {
    let found = super::Found {
        texture: Ok((hosted.clone(), [0; 10])),
        miss: None,
        clamped: false,
    };
    r.show(&filter.claim(slot), &placed_view(false, 0, address), &found);
}

#[test]
fn the_filter_counts_each_way_a_slot_comes_and_goes() {
    let (mut r, filter) = counted();
    let (slot, a, b) = (0x1_0000_0040u64, unmade(), unmade());
    let matches = |r: &super::Registry| filter.matches(&r.by_handle, &r.lingering);

    assert!(!filter.may_have(slot));
    show(&mut r, filter, slot, 4096, &a);
    assert!(filter.may_have(slot) && matches(&r));
    // Made again at another address: one entry still.
    show(&mut r, filter, slot, 8192, &b);
    assert!(filter.may_have(slot) && matches(&r));
    // Made of a record with no texture; torn down again.
    let none = super::Found::none(super::Miss::Other, None);
    r.show(&filter.claim(slot), &placed_view(false, 0, 0), &none);
    assert!(!filter.may_have(slot) && matches(&r));
    r.forget_slot(slot);
    assert!(!filter.may_have(slot) && matches(&r));

    // Released: it lingers and is still found, until it is torn down or
    // made again.
    show(&mut r, filter, slot, 4096, &a);
    assert_eq!(r.release_slots(4096, 4097).len(), 1);
    assert!(r.by_handle.is_empty() && r.lingering.contains_key(&slot));
    assert!(filter.may_have(slot) && matches(&r));
    show(&mut r, filter, slot, 8192, &b);
    assert!(filter.may_have(slot) && r.lingering.is_empty() && matches(&r));
    r.release_slots(0, u64::MAX);
    r.forget_slot(slot);
    assert!(!filter.may_have(slot) && matches(&r));
}

#[test]
fn the_filter_agrees_with_the_maps_after_any_order_of_changes() {
    let (mut r, filter) = counted();
    let textures = [unmade(), unmade(), unmade()];
    let first = 0x1_0000_0040u64;
    let slots: Vec<u64> = (0..24)
        .map(|i| first + 32 * i)
        .chain((0..4).map(|i| super::shown::Filter::neighbour(first + 32 * i)))
        .collect();
    let mut x = 0x5EED_1234_ABCD_0003u64;
    let mut next = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    for _ in 0..4_000 {
        let (slot, texture) = (slots[next(slots.len())], &textures[next(3)]);
        let address = 4096 * (1 + next(4) as u64);
        match next(5) {
            0..=2 => show(&mut r, filter, slot, address, texture),
            // As `unshown` and `not_shown` do: not asked, not known.
            3 if filter.may_have(slot) => r.forget_slot(slot),
            3 => assert!(!r.by_handle.contains_key(&slot) && !r.lingering.contains_key(&slot)),
            _ => drop(r.release_slots(address, address + 4096)),
        }
        assert!(filter.matches(&r.by_handle, &r.lingering));
    }
    for slot in slots {
        r.forget_slot(slot);
    }
    assert!(r.by_address.is_empty() && filter.matches(&r.by_handle, &r.lingering));
}

/// A slot made again at its address is written over where it is; its
/// address still names it, and a release finds the newer texture.
#[test]
fn a_slot_made_again_at_its_address_shows_the_newer_texture() {
    let (mut r, filter) = counted();
    let (slot, other, a, b) = (0x1_0000_0040u64, 0x1_0000_0060u64, unmade(), unmade());
    show(&mut r, filter, slot, 4096, &a);
    show(&mut r, filter, other, 4096, &a);
    show(&mut r, filter, slot, 4096, &b);
    assert_eq!(r.by_address.get(&4096), Some(&vec![slot, other]));
    assert!(std::sync::Arc::ptr_eq(
        &r.by_handle.get(&slot).unwrap().hosted,
        &b
    ));
    assert!(filter.matches(&r.by_handle, &r.lingering));
    let released = r.release_slots(4096, 4097);
    assert_eq!(released.len(), 2);
    assert!(released[0].0 == slot && std::sync::Arc::ptr_eq(&released[0].1, &b));
    assert!(released[1].0 == other && std::sync::Arc::ptr_eq(&released[1].1, &a));
    // A record with no texture there takes it out of both maps.
    show(&mut r, filter, slot, 4096, &a);
    let none = super::Found::none(super::Miss::Other, None);
    r.show(&filter.claim(slot), &placed_view(false, 0, 4096), &none);
    assert!(r.by_address.is_empty() && !r.by_handle.contains_key(&slot));
    r.forget_slot(other);
    assert!(!filter.may_have(slot) && filter.matches(&r.by_handle, &r.lingering));
}

#[test]
#[ignore = "requires D3D12 upload buffers"]
fn texture_object_pieces_lie_on_the_placement_and_apart() {
    let lens = [1u64, 1000, 4096, 1_044_480];
    let pieces: Vec<_> = lens
        .iter()
        .map(|&len| super::objects::object_piece(len).expect("upload memory"))
        .collect();
    let mut last: Option<(usize, u64)> = None;
    for (piece, len) in pieces.iter().zip(lens) {
        assert_eq!(piece.offset % super::PLACEMENT, 0);
        let arena = piece.arena.expect("an arena's");
        if let Some((_, end)) = last.filter(|&(at, _)| at == arena) {
            assert!(piece.offset >= end, "pieces of one arena lie apart");
        }
        last = Some((arena, piece.offset + len));
        // SAFETY: the piece's own bytes.
        unsafe { std::ptr::write_bytes(piece.data, 0x5a, len as usize) };
    }
    // Over an arena's largest piece: a buffer of its own.
    let own = super::objects::object_piece(8 << 20).expect("upload memory");
    assert!(own.arena.is_none() && own.offset == 0);
}

#[test]
fn small_tiled_textures_are_put_together_beside_with_the_same_bytes() {
    use vectraseco_formats::texture::{Desc, Dimension, Layout, Swizzle};
    for (swizzle, element_bytes) in [
        (Swizzle::LINEAR, 4),
        (Swizzle::SW_4KB_S, 1),
        (Swizzle::SW_64KB_S, 4),
        (Swizzle::SW_64KB_S, 8),
    ] {
        let (width, height) = (480u32, 272u32);
        let layout = Layout::new(&Desc {
            dimension: Dimension::Tex2d,
            width,
            height,
            depth: 1,
            mips: 1,
            element_bytes,
            block: 1,
            samples: 1,
            swizzle,
        })
        .unwrap();
        let pitch = (width * element_bytes).next_multiple_of(256);
        // The last row stops at its texels, as the host says it.
        let total = u64::from(pitch * (height - 1) + width * element_bytes);
        let whole = (pitch * height) as usize;
        let parts = [crate::texture::Part {
            mip: 0,
            slice: 0,
            footprint: super::D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: super::D3D12_SUBRESOURCE_FOOTPRINT {
                    Width: width,
                    Height: height,
                    Depth: 1,
                    RowPitch: pitch,
                    ..Default::default()
                },
            },
            rows: height,
        }];
        let tiled: Vec<u8> = (0..layout.size).map(|i| (i * 31 + 7) as u8).collect();
        let (mut straight, mut piece) = (vec![0u8; whole], vec![0u8; whole]);
        assert!(crate::texture::detile_into(
            &layout,
            &tiled,
            straight.as_mut_ptr(),
            &parts
        ));
        assert!(super::objects::detile_piece(
            &layout,
            &tiled,
            piece.as_mut_ptr(),
            &parts,
            total
        ));
        let row = (width * element_bytes) as usize;
        for y in 0..height as usize {
            let at = y * pitch as usize;
            assert_eq!(straight[at..at + row], piece[at..at + row]);
        }
    }
    assert!(super::objects::beside(Swizzle::SW_4KB_S, 1, 1 << 20));
    assert!(!super::objects::beside(Swizzle::SW_4KB_S, 8, 1 << 20));
    assert!(!super::objects::beside(Swizzle::LINEAR, 1, 1 << 20));
    assert!(!super::objects::beside(Swizzle::SW_4KB_S, 1, 5 << 20));
}
