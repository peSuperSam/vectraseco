use super::super::{
    Built, Counts, Entry, LASTS_SHIFT, Lasts, OWED, Own, PENDING, Reads, ResourceType,
    names_the_same, put_off, walked,
};
use crate::tablefill::{CLASS_SHIFT, INDEX};

/// A list of entries at `slots` of a table of `count`, all put off.
fn all_put_off(count: usize, slots: &[u32]) -> Built {
    let mut built = Built {
        entries: slots
            .iter()
            .map(|&k| put_off(k | 1 << CLASS_SHIFT))
            .collect(),
        words: vec![7; count],
        at: vec![0; count],
        ..Built::default()
    };
    for (i, &k) in slots.iter().enumerate() {
        built.at[k as usize] = i as u16 + 1;
    }
    built.owe();
    built
}

/// Bits and names of a stage that names `ks`.
fn naming(ks: &[u32]) -> (Vec<Option<ResourceType>>, Vec<u64>) {
    let n = ks.iter().max().map_or(0, |&k| k as usize + 1);
    let mut named = vec![None; n];
    let mut bits = vec![0u64; n.div_ceil(64)];
    for &k in ks {
        named[k as usize] = Some(ResourceType::Srv);
        bits[k as usize / 64] |= 1 << (k % 64);
    }
    (named, bits)
}

fn needed(built: &Built, ks: &[u32], picks: &[u32], whole: bool) -> Vec<u16> {
    let (named, bits) = naming(ks);
    let reads = Reads {
        named: &named,
        bits: &bits,
        picks,
        slot_bits: Some(&[]),
        whole,
    };
    let mut out = vec![99];
    built.put_off_needed(reads, &mut out);
    // A standing bind may skip the list only where it needs none of them.
    assert_eq!(
        built.ready_for(reads),
        out.is_empty() && !built.owing_met(&bits, picks)
    );
    out
}

impl Built {
    fn owing_met(&self, bits: &[u64], picks: &[u32]) -> bool {
        self.owing.iter().zip(bits).any(|(o, b)| o & b != 0) || picks.iter().any(|&k| self.owes(k))
    }
}

fn found(word: u32, owed: bool, own: Own) -> Entry {
    Entry {
        word,
        owed,
        lasts: Lasts::List,
        own,
    }
}

#[test]
fn an_entry_put_off_is_owed_and_no_count_changes_it() {
    let built = all_put_off(4, &[0, 2]);
    assert_eq!((built.owed, built.pending), (2, 2));
    assert!(built.owes(0) && !built.owes(1) && built.owes(2));
    let (was, now) = (
        Counts::default(),
        Counts {
            moved: 0,
            buffers: 1,
            textures: 1,
            objects: 1,
        },
    );
    assert_eq!(built.lasts_mask & was.dirty_mask(now), 0);
    // Its index and class stay, so a list can be built from this one.
    let layout = [1 << CLASS_SHIFT, 2 | 1 << CLASS_SHIFT];
    assert!(names_the_same(&layout, &built.entries, 2));
}

#[test]
fn only_the_entries_a_stage_reads_are_needed() {
    let built = all_put_off(130, &[0, 3, 64, 129]);
    assert_eq!(needed(&built, &[1, 2], &[], false), [] as [u16; 0]);
    assert_eq!(needed(&built, &[3, 64], &[], false), [1, 2]);
    // Selected beside the named ones, once each.
    assert_eq!(needed(&built, &[3], &[3, 5, 129], false), [1, 3]);
    // A stage that may read any entry needs them all.
    assert_eq!(needed(&built, &[], &[], true), [0, 1, 2, 3]);
}

#[test]
fn an_entry_looked_up_is_put_off_no_more() {
    let mut built = all_put_off(4, &[0, 2, 3]);
    assert!(built.looked_up(1, &found(40, false, Own::None), false));
    built.owe();
    assert_eq!((built.owed, built.pending), (2, 2));
    assert_eq!(built.words, [7, 7, 40, 7]);
    assert_eq!(built.entries[1] & (PENDING | OWED), 0);
    assert_eq!(built.entries[1] & INDEX, 2);
    assert_eq!(needed(&built, &[2], &[], false), [] as [u16; 0]);
    // The null slot found: the list's word was that, nothing to write anew.
    assert!(!built.looked_up(0, &found(7, true, Own::None), false));
    built.owe();
    assert_eq!((built.owed, built.pending), (2, 1));
    // Work owed is another matter: read again, not looked up again.
    assert!(built.owes(0));
    assert_eq!(needed(&built, &[0], &[], false), [] as [u16; 0]);
}

/// A build from the list before walks the bytes' slots along with the
/// entries: a slot out of order there would have a place in the heap view
/// taken for a slot.
#[test]
fn bytes_looked_up_later_stay_in_the_entries_order() {
    // (The entries' order is the layout's, not the slots'.)
    let slots = [5, 1, 4, 0, 3];
    let orders = [[0, 1, 2, 3, 4], [4, 3, 2, 1, 0], [2, 0, 4, 1, 3]];
    for order in orders {
        let mut built = all_put_off(6, &slots);
        for i in order {
            assert!(built.looked_up(i, &found(1 << 31 | i as u32, false, Own::Place), true));
        }
        built.owe();
        assert_eq!(built.bytes, [5, 1, 4, 0, 3]);
        assert_eq!((built.owed, built.pending), (0, 0));
    }
}

#[test]
fn a_walk_over_an_entry_clears_what_it_was_put_off_with() {
    let e = walked(put_off(9 | 2 << CLASS_SHIFT), &found(1, false, Own::View));
    assert_eq!(e & PENDING, 0);
    assert_eq!(e & OWED, 0);
    assert_eq!(e & (INDEX | 3 << CLASS_SHIFT), 9 | 2 << CLASS_SHIFT);
    assert!(Own::of(e) == Own::View);
    // The flags lie apart from each other and from the index and the class.
    let flags = [INDEX, 3 << CLASS_SHIFT, PENDING, 3 << LASTS_SHIFT, OWED];
    assert_eq!(
        flags.iter().map(|f| f.count_ones()).sum::<u32>(),
        flags.iter().fold(0, |a, f| a | f).count_ones()
    );
}

/// What a build saves by not reading the layout again and by counting what
/// is owed as it goes:
/// `cargo test --release -p vectraseco-gpu layout_bench -- --ignored --nocapture`
#[test]
#[ignore]
fn layout_bench() {
    use crate::tablefill::{Described, entries};
    const N: u32 = 24;
    let mut layout = vec![0u32; 6 + N as usize];
    let at = layout.as_mut_ptr().cast::<u8>();
    // SAFETY: inside the layout.
    unsafe {
        at.add(8).cast::<u16>().write_unaligned(N as u16);
        at.add(11).write(N as u8);
    }
    for k in 0..N {
        layout[6 + k as usize] = k << 16;
    }
    let described = || Described::Transient(std::hint::black_box(layout.as_ptr() as u64));
    let mut built = all_put_off(N as usize, &(0..N).collect::<Vec<_>>());
    let (mut read, mut best) = (Vec::new(), [f64::MAX; 2]);
    for _ in 0..200 {
        let from = std::time::Instant::now();
        for _ in 0..1000 {
            read.clear();
            assert_eq!(entries(described(), &mut read), Some(N));
            std::hint::black_box(names_the_same(&read, &built.entries, N as usize));
        }
        best[0] = best[0].min(from.elapsed().as_nanos() as f64 / 1000.0);
        let from = std::time::Instant::now();
        for _ in 0..1000 {
            std::hint::black_box(&mut built).owe();
        }
        best[1] = best[1].min(from.elapsed().as_nanos() as f64 / 1000.0);
    }
    println!(
        "{N} entries: layout read and compared {:.0} ns, a pass for what is owed {:.0} ns",
        best[0], best[1]
    );
}
