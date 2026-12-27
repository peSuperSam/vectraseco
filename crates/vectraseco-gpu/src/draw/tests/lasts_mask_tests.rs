use super::super::{Built, Counts, LASTS_SHIFT, Lasts, OWED};

#[test]
fn lasts_mask_and_dirty_mask_fold_buffer_and_texture_into_counts() {
    let mut built = Built::default();
    built.words.resize(4, 0);
    built.entries = vec![
        0 | ((Lasts::Counts as u32) << LASTS_SHIFT),
        1 | ((Lasts::List as u32) << LASTS_SHIFT),
        2 | OWED | ((Lasts::Opening as u32) << LASTS_SHIFT),
    ];
    built.owe();
    assert_eq!(built.owed, 1);
    assert!(built.owes(2));
    assert_eq!(
        built.lasts_mask,
        (1 << (Lasts::Counts as u8))
            | (1 << (Lasts::List as u8))
            | (1 << (Lasts::Opening as u8))
    );

    let base = Counts {
        moved: 1,
        buffers: 10,
        textures: 20,
        objects: 30,
    };
    let tex_only = Counts {
        moved: 1,
        buffers: 10,
        textures: 21,
        objects: 30,
    };
    let objects_only = Counts {
        moved: 1,
        buffers: 10,
        textures: 20,
        objects: 31,
    };
    assert_ne!(built.lasts_mask & base.dirty_mask(tex_only), 0);
    assert_ne!(built.lasts_mask & base.dirty_mask(objects_only), 0);
    let unchanged = Counts {
        moved: 1,
        buffers: 10,
        textures: 20,
        objects: 30,
    };
    assert_eq!(built.lasts_mask & base.dirty_mask(unchanged), 0);
}

#[test]
fn ready_for_skips_when_owed_work_is_outside_this_stage() {
    let mut built = Built::default();
    built.words.resize(64, 0);
    built.entries = vec![2 | OWED | ((Lasts::Opening as u32) << LASTS_SHIFT)];
    built.owe();
    let bits = [0u64];
    let named: [Option<super::super::ResourceType>; 0] = [];
    let picks: [u32; 0] = [];
    let reads = super::super::Reads {
        named: &named,
        bits: &bits,
        picks: &picks,
        slot_bits: Some(&[]),
        whole: false,
    };
    assert!(built.ready_for(reads));
    let bits_hit = [1u64 << 2];
    let reads_hit = super::super::Reads {
        named: &named,
        bits: &bits_hit,
        picks: &picks,
        slot_bits: Some(&[]),
        whole: false,
    };
    assert!(!built.ready_for(reads_hit));
}
