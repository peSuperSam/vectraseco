//! Changed panels drawn on a thread of their own. The performance panel
//! changes several times a second and the benchmark's notice once: drawn at
//! the present that first shows the change, each took milliseconds of the
//! thread the frame waits for. Here the present asks for the new picture and
//! goes on copying the one it has, until a later present finds it made.
//!
//! Only for a panel that already stands and was shown a moment ago: the first
//! picture, one after the output changed and one after the panel was hidden
//! are drawn at the present, which has nothing right to show meanwhile.

use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::Picture;

/// A panel not shown for this long is drawn at the present again: what
/// stands may be of long ago.
pub(super) const STALE: Duration = Duration::from_millis(250);

/// A place's picture asked for, and the last one made.
struct Asked<K, P> {
    /// The output the picture being made is for.
    making: Option<K>,
    /// The panel's number and its picture, or none if it does not fit.
    made: Option<(K, u64, Option<P>)>,
}

impl<K: PartialEq + Copy, P> Asked<K, P> {
    const fn new() -> Self {
        Asked {
            making: None,
            made: None,
        }
    }

    /// The picture made for `output` that is newer than the one numbered
    /// `drawn`, taken; one made for another output is let go.
    fn take(&mut self, output: K, drawn: u64) -> Option<(u64, Option<P>)> {
        let (of, number, picture) = self.made.take()?;
        (of == output && number > drawn).then_some((number, picture))
    }

    /// Whether to ask for a picture for `output` now: one at a time.
    fn ask(&mut self, output: K) -> bool {
        if self.making.is_some() {
            return false;
        }
        self.making = Some(output);
        true
    }

    fn finish(&mut self, output: K, made: Option<(u64, Option<P>)>) {
        self.making = None;
        if let Some((number, picture)) = made {
            self.made = Some((output, number, picture));
        }
    }
}

/// What a picture is drawn for: the output's size, its format's number and
/// how the window squeezes it (`copy::Drawn`).
pub(super) type Output = (u32, u32, i32, (u32, u32));

type Made = (Picture, u32);

/// Draws the panel at place `.0` for output `.1` unless it is numbered `.2`:
/// its number, and its picture if it fits.
pub(super) type Draw = fn(usize, Output, u64) -> Option<(u64, Option<Made>)>;

static ASKED: [Mutex<Asked<Output, Made>>; 3] = [const { Mutex::new(Asked::new()) }; 3];

/// The newer picture for the panel at `place`, if one is made; else asks for
/// one with `draw`, on the thread here. `Err` without that thread: the caller
/// draws it itself.
pub(super) fn newer(
    place: usize,
    output: Output,
    drawn: u64,
    draw: Draw,
) -> Result<Option<(u64, Option<Made>)>, ()> {
    let to = thread().ok_or(())?;
    let mut asked = ASKED[place].lock().unwrap_or_else(|e| e.into_inner());
    if let Some(made) = asked.take(output, drawn) {
        return Ok(Some(made));
    }
    if asked.ask(output) {
        let sent = to
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send((place, output, drawn, draw));
        if sent.is_err() {
            asked.finish(output, None);
            return Err(());
        }
    }
    Ok(None)
}

type Job = (usize, Output, u64, Draw);

/// The way to the drawing thread, started at the first ask.
fn thread() -> Option<&'static Mutex<Sender<Job>>> {
    static TO: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    TO.get_or_init(|| {
        let (to, from) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("vectraseco-overlay".into())
            .spawn(move || run(from))
            .ok()
            .map(|_| Mutex::new(to))
    })
    .as_ref()
}

fn run(from: Receiver<Job>) {
    for (place, output, drawn, draw) in from {
        // A drawing that panics leaves the place to be asked for again.
        let made = std::panic::catch_unwind(|| draw(place, output, drawn)).unwrap_or(None);
        ASKED[place]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finish(output, made);
    }
}

#[cfg(test)]
mod tests {
    use super::Asked;

    #[test]
    fn one_picture_is_asked_for_at_a_time_and_taken_once() {
        let mut a = Asked::<u8, &str>::new();
        assert!(a.ask(1));
        assert!(!a.ask(1));
        assert_eq!(a.take(1, 0), None);
        a.finish(1, Some((5, Some("five"))));
        assert_eq!(a.take(1, 4), Some((5, Some("five"))));
        assert_eq!(a.take(1, 4), None);
        assert!(a.ask(1));
    }

    #[test]
    fn a_picture_for_another_output_or_no_newer_is_let_go() {
        let mut a = Asked::<u8, &str>::new();
        a.finish(1, Some((5, Some("five"))));
        assert_eq!(a.take(2, 0), None);
        assert_eq!(a.take(1, 0), None);
        a.finish(1, Some((5, Some("five"))));
        assert_eq!(a.take(1, 5), None);
    }

    #[test]
    fn a_panel_that_does_not_fit_and_one_unchanged_end_the_asking() {
        let mut a = Asked::<u8, &str>::new();
        assert!(a.ask(1));
        a.finish(1, Some((6, None)));
        assert_eq!(a.take(1, 5), Some((6, None)));
        assert!(a.ask(1));
        a.finish(1, None);
        assert_eq!(a.take(1, 6), None);
        assert!(a.ask(1));
    }
}
