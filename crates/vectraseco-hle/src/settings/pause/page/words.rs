//! The texts of the page, by the numbers the title asks for them with.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::sync::{Mutex, OnceLock, PoisonError, RwLock};

/// The upper half of our texts' numbers. One in the lower half is given out
/// to each text, and only those given out are answered for: any other number
/// stays the title's.
const OURS: u32 = 0x5645_0000;
/// How many texts there can be.
const MOST: usize = 0x1_0000;

/// Kept for the whole run, as the title may hold on to a text it was given.
static TEXTS: RwLock<Vec<&'static CStr>> = RwLock::new(Vec::new());

/// The number of `text`, the same each time it is asked for.
pub(super) fn number(text: &str) -> u32 {
    static NUMBERS: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    let mut numbers = NUMBERS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(&number) = numbers.get(text) {
        return number;
    }
    let mut texts = TEXTS.write().unwrap_or_else(PoisonError::into_inner);
    if texts.len() >= MOST {
        return 0;
    }
    let number = OURS | texts.len() as u32;
    texts.push(Box::leak(
        CString::new(plain(text))
            .unwrap_or_default()
            .into_boxed_c_str(),
    ));
    numbers.insert(text.to_owned(), number);
    number
}

/// The text of one of our numbers.
pub(super) fn find(number: u32) -> Option<&'static CStr> {
    if number & 0xffff_0000 != OURS {
        return None;
    }
    TEXTS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get((number & 0xffff) as usize)
        .copied()
}

/// Without what the title reads as its marks in a text (`~r~`, `<font>`).
fn plain(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\0' => None,
            '~' => Some('-'),
            '<' => Some('‹'),
            '>' => Some('›'),
            c => Some(c),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_keeps_its_number_and_the_titles_numbers_stay_its_own() {
        let a = number("Resolução: 1920 × 1080");
        assert_eq!(a, number("Resolução: 1920 × 1080"));
        assert_ne!(a, number("another"));
        assert_eq!(
            find(a).map(CStr::to_str),
            Some(Ok("Resolução: 1920 × 1080"))
        );
        assert_eq!(find(OURS | 0xffff), None);
        assert_eq!(find(0x2226_fb22), None);
    }

    #[test]
    fn the_titles_marks_are_taken_out() {
        assert_eq!(plain("C:\\USERS\\A~1 <x>\0"), "C:\\USERS\\A-1 ‹x›");
    }
}
