use super::super::*;
use super::super::roots::{constants_in_place, direct_bytes};

/// A root SRV of a table's constant view reads in place what the view's raw
/// view in a list read (`raw_at`): its size rounded up to 256 bytes, within
/// the buffer; past those, zeros.
#[test]
fn direct_constants_read_in_place_what_a_list_read() {
    // 16 bytes of view, a shader reading 512: past 256 the list read zeros.
    assert_eq!(constants_in_place(1 << 20, 0, Some(16)), 256);
    assert_eq!(constants_in_place(1 << 20, 4096, Some(300)), 512);
    // The buffer's end comes first.
    assert_eq!(constants_in_place(4096 + 100, 4096, Some(300)), 100);
    assert_eq!(constants_in_place(4096, 8192, Some(300)), 0);
    // The heap view reads on to the buffer's end.
    assert_eq!(constants_in_place(1 << 20, 4096, None), (1 << 20) - 4096);
    assert_eq!(constants_in_place(4096, 8192, None), 0);
}

/// A root SRV of a table's constant entry reads a constant view's bytes, or a
/// buffer view's from its first element as a list's raw read of its slot did,
/// no more than the shader reads; nothing for a view of another kind.
#[test]
fn direct_constants_read_a_buffer_view_at_a_constant_entry_raw() {
    assert_eq!(
        direct_bytes(&View::Constant(0x2000, 512), 48),
        Some((0x2000, 512))
    );
    // A raw view of title memory at 0x10000, from element 4 (16 bytes in), 64 elements.
    let mut desc = [0u32; 16];
    desc[1] = D3D12_SRV_DIMENSION_BUFFER.0 as u32;
    (desc[4], desc[6], desc[8]) = (4, 64, D3D12_BUFFER_SRV_FLAG_RAW.0 as u32);
    desc[10] = 0x10000;
    let mut resource = [0u32; 14];
    resource[0] = 1;
    let view = View::Placed(false, resource, desc);
    assert_eq!(direct_bytes(&view, 48), Some((0x10010, 48)));
    assert_eq!(direct_bytes(&view, 1024), Some((0x10010, 256)));
    assert_eq!(direct_bytes(&View::Sampler([0; 13]), 48), None);
}

/// A root SRV of a table's constant view is resolved once per host list
/// refresh epoch (`HostList::refresh_key`), and again for another list, after
/// the list's reset (a fresh id), or once its refreshes were emptied (a title
/// copy, deferred work: bytes it read may have moved).
#[test]
fn direct_constants_resolve_once_per_host_list() {
    let mut memo = DirectMemo::default();
    let key = (0x2000, 512, 48);
    assert_eq!(memo.get((7, 0), 0, key), None);
    memo.put(key, Some(0xA000), false);
    assert_eq!(memo.get((7, 0), 0, key), Some(Some(0xA000)));
    assert_eq!(memo.get((7, 0), 0, (0x2000, 512, 64)), None);
    memo.put((0x3000, 16, 16), None, false);
    assert_eq!(memo.get((7, 0), 0, (0x3000, 16, 16)), Some(None));
    assert_eq!(memo.get((8, 0), 0, key), None);
    assert_eq!(memo.get((7, 0), 0, key), None);
    // The same list at a new refresh epoch resolves again.
    memo.put(key, Some(0xA000), false);
    assert_eq!(memo.get((7, 1), 0, key), None);
    memo.put(key, Some(0xB000), false);
    assert_eq!(memo.get((7, 1), 0, key), Some(Some(0xB000)));
}

/// A copy on the card is kept until the list writes; what is read in place stays.
#[test]
fn direct_copies_are_made_again_after_a_write() {
    let mut memo = DirectMemo::default();
    let (copy, place) = ((0x2000, 512, 48), (0x3000, 512, 48));
    assert_eq!(memo.get((7, 0), 3, copy), None);
    memo.put(copy, Some(0xA000), true);
    memo.put(place, Some(0xB000), false);
    assert_eq!(memo.get((7, 0), 3, copy), Some(Some(0xA000)));
    assert_eq!(memo.get((7, 0), 4, copy), None);
    assert_eq!(memo.get((7, 0), 4, place), Some(Some(0xB000)));
}

/// Distinct views of a long list do not grow the memo past its cap.
#[test]
fn direct_constants_keep_no_more_than_their_cap() {
    let mut memo = DirectMemo::default();
    for i in 0..100_000u64 {
        let key = (i * 256, 16, 48);
        assert_eq!(memo.get((7, 0), 0, key), None);
        memo.put(key, Some(i), i % 2 == 0);
        assert_eq!(memo.get((7, 0), 0, key), Some(Some(i)));
        assert!(memo.at.len() <= DirectMemo::MOST && memo.copies.len() <= DirectMemo::MOST);
    }
}
