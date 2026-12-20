use super::super::{
    PACKED_SHIFT_MASK, PACKED_SLOT_MASK, has_packed_shift, pack_shift_into_word,
    strip_table_word_shift, strip_table_words_shifts, table_word_slot,
};

#[test]
fn pack_table_word_packs_raw_shifts_and_preserves_heap_words() {
    let slot = 0x000A_BCDE;

    // Raw buffer view shifts {0, 4, 8, 12} pack into bits 28..29.
    assert_eq!(pack_shift_into_word(slot, 0), slot);
    assert_eq!(pack_shift_into_word(slot, 4), slot | (1 << 28));
    assert_eq!(pack_shift_into_word(slot, 8), slot | (2 << 28));
    assert_eq!(pack_shift_into_word(slot, 12), slot | (3 << 28));

    for shift in [0u32, 4, 8, 12] {
        let packed = pack_shift_into_word(slot, shift);
        assert_eq!(packed & vectraseco_shader::emit::BYTES_IN_HEAP, 0);
        assert_eq!(packed & (1 << 30), 0);
        assert_eq!(table_word_slot(packed), slot);
        assert_eq!(((packed & PACKED_SHIFT_MASK) >> 28) << 2, shift);
        assert_eq!(pack_shift_into_word(packed, shift), packed);
    }

    // Never pack RTAS SHIFT_STRUCTURE (0x80), shifts > 12, or unaligned shifts.
    for shift in [
        1u32,
        2,
        3,
        5,
        6,
        7,
        9,
        10,
        11,
        13,
        16,
        20,
        vectraseco_shader::emit::SHIFT_STRUCTURE,
        255,
        260,
    ] {
        let packed = pack_shift_into_word(slot, shift);
        assert_eq!(
            packed, slot,
            "unexpected shift bits packed for shift {shift}"
        );
        assert_eq!(packed & PACKED_SHIFT_MASK, 0);
        assert_eq!(table_word_slot(packed), slot);
    }

    // BYTES_IN_HEAP / CONSTANTS_IN_HEAP words must NEVER be altered, even when bits 28..29 are set in units.
    let heap_word = vectraseco_shader::emit::BYTES_IN_HEAP | 0x3234_5678;
    assert_eq!(pack_shift_into_word(heap_word, 0), heap_word);
    assert_eq!(pack_shift_into_word(heap_word, 4), heap_word);
    assert_eq!(pack_shift_into_word(heap_word, 8), heap_word);
    assert_eq!(pack_shift_into_word(heap_word, 12), heap_word);
    assert_eq!(strip_table_word_shift(heap_word), heap_word);

    // Replacement-shader stripping clears bits 28..29 on slots only, leaving BYTES_IN_HEAP intact.
    let mut table = vec![
        pack_shift_into_word(123, 0),
        pack_shift_into_word(456, 4),
        pack_shift_into_word(789, 8),
        pack_shift_into_word(999_999, 12),
        heap_word,
    ];
    assert!(has_packed_shift(&table));
    strip_table_words_shifts(&mut table);
    assert!(!has_packed_shift(&table));
    assert_eq!(table, vec![123, 456, 789, 999_999, heap_word]);
    assert_eq!(table[3] & PACKED_SLOT_MASK, 999_999);
    assert!(!has_packed_shift(&[0, 123, 999_999, heap_word]));
}
