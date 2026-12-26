//! The mouse in the Vectra screen: the window's messages while it is open
//! ([`message`], on the window's thread, without the settings' lock) are
//! kept, and the next poll of the input takes them ([`take`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

/// What the mouse did, where in the window's client area of what size.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Event {
    Move(At),
    Down(At),
    Up(At),
    /// The right button: back.
    Back,
    /// Turned up by this many notches (down: below 0).
    Wheel(i32),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct At {
    pub(super) point: (i32, i32),
    pub(super) client: (i32, i32),
}

static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());
/// More than a poll ever leaves: the title has stopped polling.
const MOST: usize = 256;

/// Notes an event; moves in a row count as the last one.
fn note(event: Event) {
    let mut events = EVENTS.lock().unwrap_or_else(PoisonError::into_inner);
    if matches!(event, Event::Move(_)) && matches!(events.last(), Some(Event::Move(_))) {
        events.pop();
    }
    if events.len() < MOST {
        events.push(event);
    }
}

/// What the mouse did since the last call.
pub(super) fn take() -> Vec<Event> {
    std::mem::take(&mut *EVENTS.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The arrow was made to show for the screen: the title hides it with a pad.
static SHOWN: AtomicBool = AtomicBool::new(false);

/// A message of the title's window while the screen is open. True for one
/// that is ours alone (the title and Windows are not given it).
#[cfg(windows)]
pub(crate) fn message(hwnd: windows_sys::Win32::Foundation::HWND, message: u32, wparam: usize, lparam: isize) -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    let at = || {
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: a plain query of the window the message is for.
        unsafe { wm::GetClientRect(hwnd, &mut rc) };
        // (Signed: a captured drag goes past the window's edges.)
        let point = (i32::from(lparam as u16 as i16), i32::from((lparam >> 16) as u16 as i16));
        At { point, client: (rc.right - rc.left, rc.bottom - rc.top) }
    };
    match message {
        wm::WM_SETCURSOR if lparam as u16 == wm::HTCLIENT as u16 => {
            // SAFETY: the system's own arrow; the display count is this thread's, raised to
            // where the arrow shows and put back by `closed`.
            unsafe {
                wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW));
                if !SHOWN.swap(true, Ordering::AcqRel) && wm::ShowCursor(1) > 0 {
                    // It showed already.
                    wm::ShowCursor(0);
                    SHOWN.store(false, Ordering::Release);
                }
            }
            true
        }
        wm::WM_MOUSEMOVE => {
            note(Event::Move(at()));
            true
        }
        wm::WM_LBUTTONDOWN | wm::WM_LBUTTONDBLCLK => {
            note(Event::Down(at()));
            true
        }
        wm::WM_LBUTTONUP => {
            note(Event::Up(at()));
            true
        }
        wm::WM_RBUTTONUP => {
            note(Event::Back);
            true
        }
        wm::WM_RBUTTONDOWN => true,
        wm::WM_MOUSEWHEEL => {
            let turned = i32::from((wparam >> 16) as u16 as i16);
            note(Event::Wheel(if turned.abs() < 120 { turned.signum() } else { turned / 120 }));
            true
        }
        _ => false,
    }
}

/// A message of the title's window with the screen closed: the arrow is put
/// back to how the title had it.
#[cfg(windows)]
pub(crate) fn closed() {
    if SHOWN.load(Ordering::Acquire) && SHOWN.swap(false, Ordering::AcqRel) {
        // SAFETY: takes back the one count `message` raised.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowCursor(0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_in_a_row_are_one_and_a_press_keeps_its_place() {
        take();
        let at = |x| At { point: (x, 0), client: (100, 100) };
        for event in [Event::Move(at(1)), Event::Move(at(2)), Event::Down(at(2)), Event::Move(at(3)), Event::Up(at(3))] {
            note(event);
        }
        assert_eq!(take(), [Event::Move(at(2)), Event::Down(at(2)), Event::Move(at(3)), Event::Up(at(3))]);
        assert!(take().is_empty());
    }
}
