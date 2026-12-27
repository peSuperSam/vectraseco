//! The page's rows in the title's memory: a switch, a choice among named
//! values and a row that is only pressed, each laid out as the title lays out
//! its own, so that its lists draw and work them.
//!
//! The title holds a row by our pointer, frees it through the row's own
//! function table, reads its members by their offsets, and tells the row what
//! part of the screen shows it (its [`Path`]); a change of a member is then
//! handed to that part. All of it happens on the title's interface thread.
//! The layouts, and which of the title's functions go in the tables, are
//! PengVIn's findings (`NOTICE.md`) but for the choice's.

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use super::BASE;

/// How a row is worked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Shape {
    Switch,
    Choice,
    Press,
}

/// What a row is to show. The texts are `super::words`' numbers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Want {
    pub(super) shape: Shape,
    pub(super) name: u32,
    pub(super) about: u32,
    /// Why it cannot be used, where it cannot.
    pub(super) reason: u32,
    pub(super) usable: bool,
    /// Drawn as one that has an effect.
    pub(super) lit: bool,
    /// The choice's value, by name.
    pub(super) text: u32,
    /// The value's place (a switch's: 0 off, 1 on) and the last one's.
    pub(super) at: i32,
    pub(super) last: i32,
}

#[repr(C)]
struct Head {
    tables: [*const usize; 3],
    priority: u32,
    name: u32,
    about: u32,
    preview: u32,
    reason: u32,
    /// The event the title raises for a press.
    action: u32,
    extra: u32,
    /// What the title's list draws the row with.
    template: u32,
    /// 0 as usual, 1 greyed out.
    state: u8,
    lit: u8,
    usable: u8,
    _pad: [u8; 5],
    /// The title's own setting behind a row of its own: none.
    _setting: [u64; 3],
    format: u32,
    _end: u32,
}

/// Where on the screen a row is shown, as the title tells it.
#[repr(C)]
struct Path {
    steps: *const u32,
    len: usize,
    own: [u32; 48],
    count: i32,
    _pad: u32,
}

#[repr(C)]
struct Link {
    shown: u8,
    _pad: [u8; 7],
    path: Path,
}

#[repr(C)]
struct Switch {
    head: Head,
    changed: *const usize,
    value: u8,
    min: u8,
    max: u8,
    step: u8,
    above_min: u8,
    range: u8,
    _pad: [u8; 2],
    link: Link,
}

#[repr(C)]
struct Choice {
    head: Head,
    changed: *const usize,
    text: u32,
    at: i32,
    min: i32,
    last: i32,
    step: i32,
    _pad: u32,
    link: Link,
}

#[repr(C)]
struct Press {
    head: Head,
}

const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<Head>() == 0x60);
    assert!(offset_of!(Head, priority) == 0x18);
    assert!(offset_of!(Head, action) == 0x2c);
    assert!(offset_of!(Head, state) == 0x38);
    assert!(offset_of!(Head, _setting) == 0x40);
    assert!(offset_of!(Head, format) == 0x58);
    assert!(offset_of!(Path, own) == 0x10);
    assert!(offset_of!(Path, count) == 0xd0);
    assert!(offset_of!(Switch, value) == 0x68);
    assert!(offset_of!(Switch, link) == 0x70);
    assert!(offset_of!(Choice, text) == 0x68);
    assert!(offset_of!(Choice, at) == 0x6c);
    assert!(offset_of!(Choice, step) == 0x78);
    assert!(offset_of!(Choice, link) == 0x80);
};

const DRAWN_SWITCH: u32 = 0x21fd_55a2;
const DRAWN_CHOICE: u32 = 0xcfc5_4ad4;
const DRAWN_PRESS: u32 = 0x19dc_391b;
/// On and off, in the title's words.
const ON_OFF: u32 = 0x471b_54f1;

/// The members of a row, as the title's lists name them.
const LIT: u32 = 0x769b_5cd3;
const USABLE: u32 = 0x654f_7df1;
const VALUE: u32 = 0xf4e5_3011;
const ABOVE_MIN: u32 = 0x3dbc_f2f4;
const RANGE: u32 = 0x3790_f4f2;
const TEXT: u32 = 0x8add_e3cc;

const PUSH_BYTE: usize = 0x0239_eee0;
const PUSH_INT: usize = 0x023a_38e0;

/// What the tables point to of the title's, besides [`PUSH_BYTE`] and [`PUSH_INT`].
const SWITCH_TYPE: usize = 0x0238_1810;
pub(super) const CHOICE_TYPE: usize = 0x0238_1ea0;
const PRESS_TYPE: usize = 0x0239_f9b0;
const VALUED: [usize; 5] = [
    0x023a_34a0,
    0x023a_34d0,
    0x023a_3510,
    0x023a_3530,
    0x022f_bba0,
];
const PLAIN: [usize; 6] = [
    0x0239_ef20,
    0x0239_ee10,
    0x0239_ee40,
    0x0018_ab70,
    0x0224_d620,
    0x0000_4380,
];
const SECOND: [usize; 4] = [0x0239_eca0, 0x0042_6320, 0x0001_cef0, 0x0239_ecb0];
const THIRD: [usize; 7] = [
    0x0239_eb80,
    0x0222_1120,
    0x0239_eb90,
    0x0222_1120,
    0x0000_4810,
    0x0000_4380,
    0x0000_4810,
];

/// Every function of the title's that the rows use.
pub(super) fn used() -> impl Iterator<Item = usize> {
    [PUSH_BYTE, PUSH_INT, SWITCH_TYPE, CHOICE_TYPE, PRESS_TYPE]
        .into_iter()
        .chain(VALUED)
        .chain(PLAIN)
        .chain(SECOND)
        .chain(THIRD)
}

struct Tables {
    switch: [usize; 10],
    choice: [usize; 10],
    press: [usize; 10],
    second: [usize; 5],
    third: [usize; 8],
    switch_changed: [usize; 2],
    choice_changed: [usize; 2],
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let base = BASE.load(Ordering::Acquire);
        let title = |rva: usize| base + rva;
        let kept = stays as *const () as usize;
        let seen = visible as *const () as usize;
        let valued = |free: usize, kind: usize, bind: usize| {
            let [ask, is, name, five, six] = VALUED.map(title);
            [
                free,
                ask,
                title(kind),
                is,
                name,
                five,
                six,
                nothing as *const () as usize,
                seen,
                bind,
            ]
        };
        let [ask, is, name, five, six, seven] = PLAIN.map(title);
        let [a, b, c, d] = SECOND.map(title);
        let [e, f, g, h, i, j, k] = THIRD.map(title);
        Tables {
            switch: valued(
                free::<Switch> as *const () as usize,
                SWITCH_TYPE,
                bind_switch as *const () as usize,
            ),
            choice: valued(
                free::<Choice> as *const () as usize,
                CHOICE_TYPE,
                bind_choice as *const () as usize,
            ),
            press: [
                free::<Press> as *const () as usize,
                ask,
                title(PRESS_TYPE),
                is,
                name,
                five,
                six,
                seven,
                seen,
                bind_press as *const () as usize,
            ],
            second: [kept, a, b, c, d],
            third: [kept, e, f, g, h, i, j, k],
            switch_changed: [kept, switch_changed as *const () as usize],
            choice_changed: [kept, choice_changed as *const () as usize],
        }
    })
}

unsafe extern "system" fn stays(this: usize, _: u32) -> usize {
    this
}

unsafe extern "system" fn nothing(_: usize) {}

unsafe extern "system" fn visible(_: usize) -> u8 {
    1
}

/// The row's destructor, which frees it when asked to.
unsafe extern "system" fn free<T>(this: *mut T, flags: u32) -> *mut T {
    if flags & 1 != 0 && !this.is_null() {
        // SAFETY: every row is a box of `T` that [`make`] gave away, and the
        // title destroys it once.
        drop(unsafe { Box::from_raw(this) });
    }
    this
}

fn push_byte(member: *mut u8, to: u8, path: usize, name: u32) {
    let at = BASE.load(Ordering::Acquire) + PUSH_BYTE;
    // SAFETY: the title's function: it writes a member that is another, and
    // hands it to the part of the screen at `path`. Both are alive.
    unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut u8, u8, usize, u32)>(at)(
            member, to, path, name,
        )
    }
}

fn push_int(member: *mut i32, to: i32, path: usize, name: u32) {
    let at = BASE.load(Ordering::Acquire) + PUSH_INT;
    // SAFETY: as in [`push_byte`].
    unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut i32, i32, usize, u32)>(at)(
            member, to, path, name,
        )
    }
}

impl Link {
    const NONE: Link = Link {
        shown: 0,
        _pad: [0; 7],
        path: Path {
            steps: std::ptr::null(),
            len: 0,
            own: [0; 48],
            count: 0,
            _pad: 0,
        },
    };

    /// Where the row is shown, for the title's functions.
    fn at(&mut self) -> Option<usize> {
        self.path.steps = self.path.own.as_ptr();
        (self.shown != 0).then_some(&raw const self.path as usize)
    }

    /// Takes over the place the title gives.
    ///
    /// # Safety
    ///
    /// `from` is a path of the title's, alive for the call.
    unsafe fn take(&mut self, from: usize) {
        if from < 0x1_0000 || from == &raw const self.path as usize {
            return;
        }
        // SAFETY: by contract; at most as many steps are read as it has.
        let (steps, len) = unsafe {
            let from = from as *const Path;
            (
                (&raw const (*from).steps).read(),
                (&raw const (*from).len).read().min(48),
            )
        };
        self.path.own = [0; 48];
        if !steps.is_null() {
            // SAFETY: as above, into our own 48.
            unsafe { std::ptr::copy_nonoverlapping(steps, self.path.own.as_mut_ptr(), len) };
        }
        self.path.len = len;
        self.path.count = len as i32;
        self.shown = 1;
    }
}

/// The link of a row, if its shape has one.
///
/// # Safety
///
/// `item` is a row of ours of that shape, alive.
unsafe fn link<'a>(item: usize, shape: Shape) -> Option<&'a mut Link> {
    // SAFETY: by contract; on the title's interface thread, the only one that
    // touches the rows.
    unsafe {
        match shape {
            Shape::Switch => Some(&mut (*(item as *mut Switch)).link),
            Shape::Choice => Some(&mut (*(item as *mut Choice)).link),
            Shape::Press => None,
        }
    }
}

/// Whether the title shows the row somewhere.
///
/// # Safety
///
/// As for [`link`].
pub(super) unsafe fn is_shown(item: usize, shape: Shape) -> bool {
    // SAFETY: by contract.
    unsafe { link(item, shape) }.is_some_and(|l| l.shown != 0)
}

/// Has the title write a choice's value again: the screen is told the same
/// place as one that changed.
///
/// # Safety
///
/// `item` is a live choice of ours, on the title's interface thread, and
/// nothing else has a hold on it.
pub(super) unsafe fn write_again(item: usize) {
    // SAFETY: by contract.
    unsafe {
        let Some(path) = link(item, Shape::Choice).and_then(Link::at) else {
            return;
        };
        let member = &raw mut (*(item as *mut Choice)).at;
        let at = member.read();
        // (The title pushes only what differs from the member.)
        member.write(if at > 0 { at - 1 } else { at + 1 });
        push_int(member, at, path, VALUE);
    }
}

/// The title shows a row at `path`. It uses the parts of its screen again for
/// other rows as the list moves, so a row that was shown there no longer is.
unsafe fn bound(item: usize, shape: Shape, path: usize) {
    // SAFETY: the title calls with a live row of ours and its live path.
    let Some(mine) = (unsafe { link(item, shape) }) else {
        return;
    };
    unsafe { mine.take(path) };
    let (own, len) = (mine.path.own, mine.path.len);
    if len == 0 {
        return;
    }
    for (other, shape) in super::items() {
        if other != item
            // SAFETY: the rows of the page's open tab, which are alive.
            && let Some(l) = unsafe { link(other, shape) }
            && l.shown != 0
            && l.path.len == len
            && l.path.own == own
        {
            l.shown = 0;
        }
    }
}

impl Head {
    fn new(table: *const usize, w: &Want, template: u32, action: u32) -> Head {
        let t = tables();
        Head {
            tables: [table, t.second.as_ptr(), t.third.as_ptr()],
            priority: 0,
            name: w.name,
            about: w.about,
            preview: 0,
            reason: w.reason,
            action: if w.usable { action } else { 0 },
            extra: 0,
            template,
            state: u8::from(!w.usable),
            lit: u8::from(w.lit),
            usable: u8::from(w.usable),
            _pad: [0; 5],
            _setting: [0; 3],
            format: if w.shape == Shape::Switch { ON_OFF } else { 0 },
            _end: 0,
        }
    }

    fn show(&mut self, usable: bool, lit: bool, at: usize) {
        push_byte(&raw mut self.usable, usable.into(), at, USABLE);
        push_byte(&raw mut self.lit, lit.into(), at, LIT);
    }
}

unsafe extern "system" fn bind_switch(this: *mut Switch, path: usize) {
    // SAFETY: the title's call, with a live row of ours.
    unsafe {
        bound(this as usize, Shape::Switch, path);
        let head = &mut (*this).head;
        head.show(head.usable != 0, head.lit != 0, path);
    }
}

unsafe extern "system" fn bind_choice(this: *mut Choice, path: usize) {
    // SAFETY: as above.
    unsafe {
        bound(this as usize, Shape::Choice, path);
        let head = &mut (*this).head;
        head.show(head.usable != 0, head.lit != 0, path);
    }
}

unsafe extern "system" fn bind_press(this: *mut Press, path: usize) {
    // SAFETY: as above.
    unsafe {
        let head = &mut (*this).head;
        head.show(head.usable != 0, head.lit != 0, path);
    }
}

/// The player changed a switch: called with the row's second half.
unsafe extern "system" fn switch_changed(half: usize) {
    let item = half - 0x60;
    // SAFETY: the title's call, with the half of a live row of ours.
    let on = unsafe { (*(item as *const Switch)).value != 0 };
    super::changed(item, i32::from(on));
}

unsafe extern "system" fn choice_changed(half: usize) {
    let item = half - 0x60;
    // SAFETY: as above.
    let at = unsafe {
        let row = &*(item as *const Choice);
        row.at.clamp(row.min, row.last.max(row.min))
    };
    super::changed(item, at);
}

/// A row for the title, which frees it. `action` is the event of a press.
pub(super) fn make(w: &Want, action: u32, priority: u32) -> usize {
    let t = tables();
    let item = match w.shape {
        Shape::Switch => {
            let on = u8::from(w.at != 0);
            Box::into_raw(Box::new(Switch {
                head: Head::new(t.switch.as_ptr(), w, DRAWN_SWITCH, 0),
                changed: t.switch_changed.as_ptr(),
                value: on,
                min: 0,
                max: 1,
                step: 1,
                above_min: on,
                range: 1,
                _pad: [0; 2],
                link: Link::NONE,
            }))
            .cast::<Head>()
        }
        Shape::Choice => Box::into_raw(Box::new(Choice {
            head: Head::new(t.choice.as_ptr(), w, DRAWN_CHOICE, 0),
            changed: t.choice_changed.as_ptr(),
            text: w.text,
            at: w.at,
            min: 0,
            last: w.last,
            step: 1,
            _pad: 0,
            link: Link::NONE,
        }))
        .cast(),
        Shape::Press => Box::into_raw(Box::new(Press {
            head: Head::new(t.press.as_ptr(), w, DRAWN_PRESS, action),
        }))
        .cast(),
    };
    // SAFETY: just made; each begins with its head.
    unsafe { (*item).priority = priority };
    item as usize
}

/// Shows on a row what `w` has, which is of the row's shape.
///
/// # Safety
///
/// `item` is a live row of ours of that shape, on the title's interface
/// thread, and nothing else has a hold on it.
pub(super) unsafe fn update(item: usize, w: &Want, action: u32) {
    // SAFETY: by contract.
    unsafe {
        let head = item as *mut Head;
        (*head).name = w.name;
        (*head).about = w.about;
        (*head).reason = w.reason;
        (*head).state = u8::from(!w.usable);
        (*head).action = if w.usable && w.shape == Shape::Press {
            action
        } else {
            0
        };
        let at = link(item, w.shape).and_then(Link::at);
        let Some(at) = at else {
            // Nothing shows it: it is read anew once something does.
            (*head).usable = w.usable.into();
            (*head).lit = w.lit.into();
            match w.shape {
                Shape::Switch => {
                    let row = item as *mut Switch;
                    (*row).value = u8::from(w.at != 0);
                    (*row).above_min = (*row).value;
                }
                Shape::Choice => {
                    let row = item as *mut Choice;
                    ((*row).text, (*row).at, (*row).last) = (w.text, w.at, w.last);
                }
                Shape::Press => {}
            }
            return;
        };
        (*head).show(w.usable, w.lit, at);
        match w.shape {
            Shape::Switch => {
                let (row, on) = (item as *mut Switch, u8::from(w.at != 0));
                push_byte(&raw mut (*row).value, on, at, VALUE);
                push_byte(&raw mut (*row).above_min, on, at, ABOVE_MIN);
                push_byte(&raw mut (*row).range, 1, at, RANGE);
            }
            Shape::Choice => {
                let row = item as *mut Choice;
                (*row).last = w.last;
                push_int((&raw mut (*row).text).cast(), w.text as i32, at, TEXT);
                push_int(&raw mut (*row).at, w.at, at, VALUE);
            }
            Shape::Press => {}
        }
    }
}
