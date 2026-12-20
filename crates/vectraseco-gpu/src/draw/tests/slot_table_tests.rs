use super::super::SlotTable;

/// The empty at a list's end leaves a slot not set or built since the
/// last one, and empties one that was.
#[test]
fn an_empty_skips_a_slot_not_used_since_the_last() {
    let mut s = SlotTable {
        used: true,
        ..Default::default()
    };
    s.built.made = true;
    s.built.words.push(3);
    s.reuse();
    assert!(!s.built.made && s.built.words.is_empty());
    // Untouched since: left as the empty left it.
    s.built.words.push(7);
    s.reuse();
    assert_eq!(s.built.words, [7], "an unused slot's list is not touched");
    // Used again: emptied at the next.
    s.used = true;
    s.reuse();
    assert!(s.built.words.is_empty());
}
