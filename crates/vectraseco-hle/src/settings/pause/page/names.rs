//! The names of the values on the screen: the title's part of the screen for
//! a choice writes the place of its value ("2 / 5") and has no use for the
//! name it is given beside it, so the name goes in as the title writes that
//! text.
//!
//! Every text of the title's screens goes through one function, with the part
//! of the screen that shows it. A part belongs to the row whose name is under
//! the same ancestor, no higher than a row is tall ([`Screen::line_of`]). The
//! place is the first of three texts beside each other; the other two are
//! hidden while it shows a name. The function, the numbers of a part's
//! members and this arrangement are PengVIn's findings (`NOTICE.md`).

use std::ffi::CStr;

/// Members of a part of the screen: its parent, its children (how many, and
/// where) and its height.
const PARENT: usize = 0x70;
const COUNT: usize = 0x16c;
const CHILDREN: usize = 0x170;
const HEIGHT: usize = 0x11c;

/// How far up a row is looked for, and the most a row is tall.
const LEVELS: usize = 10;
const TALLEST: f32 = 260.0;
/// More parts than a tab has rows on the screen are of rows long gone.
const MOST: usize = 128;

/// The title's memory, or a test's.
pub(super) trait Memory {
    fn pointer(&self, at: usize) -> Option<usize>;
    fn number(&self, at: usize) -> Option<u32>;
    /// Whether the part shows a text.
    fn is_text(&self, node: usize) -> bool;
}

/// The parts of the screen that show our rows.
#[derive(Debug)]
pub(super) struct Screen {
    /// The parts with a row's name, and the name.
    titles: Vec<(usize, &'static CStr)>,
    /// The parts with a value, the row's name and what was written there.
    values: Vec<(usize, &'static CStr, &'static CStr)>,
    /// The texts beside a value's, which are not shown.
    hidden: Vec<usize>,
}

impl Screen {
    pub(super) const fn new() -> Screen {
        Screen {
            titles: Vec::new(),
            values: Vec::new(),
            hidden: Vec::new(),
        }
    }

    /// Forgets every part. The ones that are to be shown again are returned.
    #[must_use]
    pub(super) fn clear(&mut self) -> Vec<usize> {
        self.titles.clear();
        self.clear_values()
    }

    /// Forgets the values written, for another tab's rows. The names stay: a
    /// part that already has its name is not given it again.
    #[must_use]
    pub(super) fn clear_values(&mut self) -> Vec<usize> {
        self.values.clear();
        std::mem::take(&mut self.hidden)
    }

    /// The title writes `text` on `node`: what to write there, where that is
    /// a value of ours. `names` are the rows' names, `value` the name of a
    /// row's value at a place, counted from 0.
    pub(super) fn write(
        &mut self,
        memory: &impl Memory,
        node: usize,
        text: &CStr,
        names: &[&'static CStr],
        value: impl Fn(usize, usize) -> Option<&'static CStr>,
    ) -> Option<&'static CStr> {
        let text = text.to_bytes().trim_ascii();
        // (The title uses its parts again for other rows.)
        self.titles.retain(|t| t.0 != node);
        self.values.retain(|v| v.0 != node);
        if let Some(&name) = names.iter().find(|n| n.to_bytes().trim_ascii() == text) {
            keep(&mut self.titles, (node, name));
            return None;
        }
        let place = place(text)?.checked_sub(1)?;
        beside(memory, node)?;
        let line = self.line_of(memory, node, names)?;
        let name = value(line, place)?;
        keep(&mut self.values, (node, names[line], name));
        Some(name)
    }

    /// The row a part of the screen belongs to, by its place in `names`.
    fn line_of(&self, memory: &impl Memory, node: usize, names: &[&CStr]) -> Option<usize> {
        // (Two rows of one name cannot be told apart.)
        let only = |name: &CStr| {
            let mut at = (0..names.len()).filter(|&k| names[k] == name);
            at.next().filter(|_| at.next().is_none())
        };
        let titles: Vec<(Vec<usize>, Option<usize>)> = self
            .titles
            .iter()
            .filter(|t| names.contains(&t.1) && memory.is_text(t.0))
            .map(|&(node, name)| (above(memory, node).collect(), only(name)))
            .collect();
        for part in above(memory, node) {
            let mut lines = titles
                .iter()
                .filter(|t| t.0.contains(&part))
                .map(|t| t.1);
            if let Some(line) = lines.next() {
                return line.filter(|_| lines.all(|l| l == line));
            }
        }
        None
    }

    /// Whether the row's value is written somewhere as `name`.
    pub(super) fn has(&self, row: &CStr, value: &CStr) -> bool {
        self.values.iter().any(|v| v.1 == row && v.2 == value)
    }

    /// The parts to hide now, and those to show again.
    pub(super) fn totals(&mut self, memory: &impl Memory) -> (Vec<usize>, Vec<usize>) {
        let hide: Vec<usize> = self
            .values
            .iter()
            .filter_map(|v| beside(memory, v.0))
            .flatten()
            .collect();
        let before = std::mem::replace(&mut self.hidden, hide.clone());
        let show = before.into_iter().filter(|n| !hide.contains(n)).collect();
        (hide, show)
    }

    /// How many names are known and how many values are written, for the log.
    pub(super) fn counts(&self) -> (usize, usize) {
        (self.titles.len(), self.values.len())
    }
}

/// Adds a part, and lets the oldest go where there are too many.
fn keep<T>(parts: &mut Vec<T>, part: T) {
    if parts.len() >= MOST {
        parts.remove(0);
    }
    parts.push(part);
}

/// A value's place, as the title writes it.
fn place(text: &[u8]) -> Option<usize> {
    if text.is_empty() || text.len() > 3 || !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(text).ok()?.parse().ok()
}

/// The parts a part is in, up to the tallest a row can be.
fn above(memory: &impl Memory, node: usize) -> impl Iterator<Item = usize> {
    std::iter::successors(Some(node), |&n| {
        memory
            .pointer(n + PARENT)
            .filter(|&p| p >= 0x1_0000 && p != n)
    })
    .skip(1)
    .take(LEVELS)
    .take_while(|&n| {
        // One without a size is not laid out yet: too early to say.
        memory
            .number(n + HEIGHT)
            .map(f32::from_bits)
            .is_some_and(|tall| tall > 0.0 && tall <= TALLEST)
    })
}

/// The two texts after a place's: where `node` is the first of three texts
/// beside each other.
fn beside(memory: &impl Memory, node: usize) -> Option<[usize; 2]> {
    if !memory.is_text(node) {
        return None;
    }
    let parent = memory.pointer(node + PARENT).filter(|&p| p >= 0x1_0000)?;
    if memory.number(parent + COUNT)? < 3 {
        return None;
    }
    let list = memory.pointer(parent + CHILDREN)?;
    let part = |k: usize| memory.pointer(list + k * 8).filter(|&n| memory.is_text(n));
    if part(0)? != node {
        return None;
    }
    Some([part(1)?, part(2)?])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A screen of parts: each with its parent, its height and whether it
    /// shows a text.
    #[derive(Default)]
    struct Fake {
        words: HashMap<usize, usize>,
        texts: Vec<usize>,
    }

    impl Memory for Fake {
        fn pointer(&self, at: usize) -> Option<usize> {
            self.words.get(&at).copied()
        }
        fn number(&self, at: usize) -> Option<u32> {
            self.words.get(&at).map(|&w| w as u32)
        }
        fn is_text(&self, node: usize) -> bool {
            self.texts.contains(&node)
        }
    }

    impl Fake {
        fn part(&mut self, node: usize, parent: usize, tall: f32) {
            self.words.insert(node + PARENT, parent);
            self.words.insert(node + HEIGHT, tall.to_bits() as usize);
            let list = parent + 0x800;
            let count = self.words.get(&(parent + COUNT)).copied().unwrap_or(0);
            self.words.insert(parent + CHILDREN, list);
            self.words.insert(list + count * 8, node);
            self.words.insert(parent + COUNT, count + 1);
        }
        fn text(&mut self, node: usize, parent: usize) {
            self.part(node, parent, 40.0);
            self.texts.push(node);
        }
    }

    const LIST: usize = 0x10_0000;
    const fn row(k: usize) -> usize {
        0x20_0000 + k * 0x1_0000
    }
    const NAME: usize = 0x1000;
    const BOX: usize = 0x3000;
    const PLACE: usize = 0x4000;
    const STROKE: usize = 0x6000;
    const TOTAL: usize = 0x8000;
    const NAMES: [&CStr; 2] = [c"Upscaler", c"Mode"];
    const VALUES: [[&CStr; 3]; 2] = [[c"Off", c"DLSS", c"FSR 4"], [c"Native", c"Quality", c"Fast"]];

    /// Two rows in a list, each with its name, and its value in a box.
    fn screen() -> Fake {
        let mut fake = Fake::default();
        fake.part(LIST, 0x8_0000, 900.0);
        for k in 0..2 {
            fake.part(row(k), LIST, 120.0);
            fake.text(row(k) + NAME, row(k));
            fake.part(row(k) + BOX, row(k), 60.0);
            for at in [PLACE, STROKE, TOTAL] {
                fake.text(row(k) + at, row(k) + BOX);
            }
        }
        fake
    }

    fn write(screen: &mut Screen, fake: &Fake, node: usize, text: &CStr) -> Option<&'static CStr> {
        screen.write(fake, node, text, &NAMES, |line, place| {
            VALUES[line].get(place).copied()
        })
    }

    #[test]
    fn a_place_is_written_as_the_name_of_its_rows_value() {
        let fake = screen();
        let mut screen = Screen::new();
        // Too early: no name of the row is known.
        assert_eq!(write(&mut screen, &fake, row(0) + PLACE, c"2"), None);
        for k in 0..2 {
            assert_eq!(write(&mut screen, &fake, row(k) + NAME, NAMES[k]), None);
        }
        for k in 0..2 {
            let name = write(&mut screen, &fake, row(k) + PLACE, c"2");
            assert_eq!(name, Some(VALUES[k][1]));
            assert!(screen.has(NAMES[k], VALUES[k][1]) && !screen.has(NAMES[k], VALUES[k][0]));
        }
        // No place the row lacks, no other text.
        for text in [c"0", c"4", c"2 km"] {
            assert_eq!(write(&mut screen, &fake, row(0) + PLACE, text), None);
        }
        assert_eq!(screen.counts(), (2, 1));
    }

    /// Only the first of the three texts is a place.
    #[test]
    fn the_last_place_is_no_value() {
        let fake = screen();
        let mut screen = Screen::new();
        write(&mut screen, &fake, row(0) + NAME, NAMES[0]);
        assert_eq!(write(&mut screen, &fake, row(0) + TOTAL, c"3"), None);
    }

    /// The row next to it is no row of a value whose own name is not known.
    #[test]
    fn a_value_does_not_take_the_name_of_another_row() {
        let fake = screen();
        let mut screen = Screen::new();
        write(&mut screen, &fake, row(1) + NAME, NAMES[1]);
        assert_eq!(write(&mut screen, &fake, row(0) + PLACE, c"2"), None);
    }

    #[test]
    fn a_part_used_again_for_another_row_is_that_rows() {
        let fake = screen();
        let mut screen = Screen::new();
        write(&mut screen, &fake, row(0) + NAME, NAMES[0]);
        write(&mut screen, &fake, row(0) + PLACE, c"2");
        write(&mut screen, &fake, row(0) + NAME, NAMES[1]);
        let name = write(&mut screen, &fake, row(0) + PLACE, c"2");
        assert_eq!(name, Some(VALUES[1][1]));
        assert!(!screen.has(NAMES[0], VALUES[0][1]));
        // One that is no row of ours any more.
        write(&mut screen, &fake, row(0) + NAME, c"Brightness");
        assert_eq!(write(&mut screen, &fake, row(0) + PLACE, c"2"), None);
    }

    #[test]
    fn the_last_place_is_hidden_beside_a_name_and_shown_again_after() {
        let fake = screen();
        let mut screen = Screen::new();
        write(&mut screen, &fake, row(0) + NAME, NAMES[0]);
        write(&mut screen, &fake, row(0) + PLACE, c"2");
        let beside = vec![row(0) + STROKE, row(0) + TOTAL];
        assert_eq!(screen.totals(&fake), (beside.clone(), vec![]));
        write(&mut screen, &fake, row(0) + PLACE, c"Off");
        assert_eq!(screen.totals(&fake), (vec![], beside.clone()));
        write(&mut screen, &fake, row(0) + PLACE, c"2");
        let _ = screen.totals(&fake);
        assert_eq!(screen.clear(), beside);
        assert_eq!(screen.counts(), (0, 0));
    }

    #[test]
    fn memory_that_cannot_be_read_gives_no_row() {
        let mut screen = Screen::new();
        let none = Fake::default();
        write(&mut screen, &none, row(0) + NAME, NAMES[0]);
        assert_eq!(write(&mut screen, &none, row(0) + PLACE, c"2"), None);
        assert_eq!(screen.totals(&none), (vec![], vec![]));
    }
}
