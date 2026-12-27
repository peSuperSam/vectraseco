//! The Vectra screen: how it looks, and what a press or the mouse does in
//! it. The tabs along the top, the rows of the tab (`super::rows`) on the
//! left, what the row picked does on the right, the buttons at the foot. A
//! question (a reset, a restart, the recommended settings) takes the whole
//! screen ([`Sheet`]).
//!
//! Painted on the processor with GDI (`super::canvas`) into a picture the
//! size of the output only when something changes, and shown over the whole of
//! the game's (`vectraseco_gpu::overlay`), as the game's own settings screen
//! is. The layout is that of a 1920 x 1080 reference in the middle; the ground
//! goes on to the edges of a wider output. Each painting
//! keeps where the things that can be clicked are ([`Painted`]) for the
//! mouse (`super::pointer`).

use std::sync::{Arc, Mutex, PoisonError};

use super::State;
use super::canvas::*;
use super::menu::{self, BACK, CONFIRM, DOWN, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RESET_ALL, RIGHT, UP};
use super::pointer::{At, Event};
use super::rows::{self, Here, Id, Kind, Row, TABS, TEXTS};

/// Where the cursor is in a list: its row by what it is, as rows come and go.
#[derive(Default, Clone, Copy)]
struct Cursor {
    id: Option<Id>,
    at: usize,
    /// The first row shown.
    top: usize,
}

impl Cursor {
    /// The cursor's place in `rows`, brought into view.
    fn settle(&mut self, rows: &[Row]) -> usize {
        let last = rows.len().saturating_sub(1);
        self.at = rows.iter().position(|r| Some(r.id) == self.id).unwrap_or(self.at.min(last));
        self.id = rows.get(self.at).map(|r| r.id);
        self.top = self.top.clamp((self.at + 1).saturating_sub(VISIBLE), self.at).min(rows.len().saturating_sub(VISIBLE));
        self.at
    }

    fn to(&mut self, rows: &[Row], at: usize) {
        self.id = rows.get(at).map(|r| r.id);
        self.settle(rows);
    }
}

/// A question asked before something that cannot be taken back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ask {
    ResetAll,
    ResetKeys,
    Restart,
}

/// A bar being dragged with the mouse: its row and its ends in the picture.
#[derive(Clone, Copy)]
struct Drag {
    id: Id,
    from: f32,
    to: f32,
}

/// Where the player is in the screen.
#[derive(Default)]
pub(super) struct Place {
    tab: usize,
    /// Per tab.
    lists: [Cursor; TABS.len()],
    /// The keys' screen is open, from the Controls tab.
    keys: Option<Cursor>,
    /// Choosing a value of the row from its list: the value the cursor is on.
    choosing: Option<usize>,
    /// A question, and whether its cursor is on yes.
    ask: Option<(Ask, bool)>,
    drag: Option<Drag>,
    /// Where the mouse was last.
    point: (i32, i32),
    /// The last input came from a pad: its buttons are shown at the foot.
    pub(super) pad: bool,
}

impl Place {
    /// As it is when the screen closes: back from every list and question.
    pub(super) fn leave(&mut self) {
        self.keys = None;
        self.choosing = None;
        self.ask = None;
        self.drag = None;
        *GROUND.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

fn t(key: &str) -> &str {
    vectraseco_core::i18n::text(key)
}

/// The benchmark's tab is the one shown when the screen opens next.
pub(super) fn to_benchmark(s: &mut State) {
    s.menu.look.leave();
    s.menu.look.tab = TABS.iter().position(|tab| tab.1.contains(&Id::BenchRun)).unwrap_or(0);
}

fn cursor(s: &mut State) -> &mut Cursor {
    let look = &mut s.menu.look;
    match look.keys.as_mut() {
        Some(keys) => keys,
        None => &mut look.lists[look.tab],
    }
}

/// The rows shown and which is picked.
fn screen(s: &mut State) -> (Vec<Row>, usize) {
    let here = Here::read(s);
    let rows = if s.menu.look.keys.is_some() { rows::of_keys(s, &here) } else { rows::of_tab(s, &here, s.menu.look.tab) };
    let at = cursor(s).settle(&rows);
    (rows, at)
}

/// The screen's share of a press: `act`, the actions pressed or repeating.
pub(super) fn act_on(s: &mut State, act: u32) {
    s.menu.note = None;
    s.menu.look.drag = None;
    if let Some((ask, yes)) = s.menu.look.ask {
        if act & (LEFT | RIGHT) != 0 {
            s.menu.look.ask = Some((ask, !yes));
        } else if act & CONFIRM != 0 {
            answer(s, ask, yes);
        } else if act & BACK != 0 {
            s.menu.look.ask = None;
        }
        return;
    }
    let (rows, at) = screen(s);
    let Some(row) = rows.get(at) else { return };
    if let Some(k) = s.menu.look.choosing {
        let n = row.values.len().max(1);
        if act & UP != 0 {
            s.menu.look.choosing = Some((k + n - 1) % n);
        } else if act & DOWN != 0 {
            s.menu.look.choosing = Some((k + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.look.choosing = None;
            rows::set(s, row, k);
        } else if act & BACK != 0 {
            s.menu.look.choosing = None;
        }
        return;
    }
    let n = rows.len();
    if act & UP != 0 {
        cursor(s).to(&rows, (at + n - 1) % n);
    } else if act & DOWN != 0 {
        cursor(s).to(&rows, (at + 1) % n);
    } else if act & PREV_PAGE != 0 {
        turn_page(s, TABS.len() - 1);
    } else if act & NEXT_PAGE != 0 {
        turn_page(s, 1);
    } else if act & RESET_ALL != 0 {
        s.menu.look.ask = Some((if s.menu.look.keys.is_some() { Ask::ResetKeys } else { Ask::ResetAll }, false));
    } else if act & RESET != 0 {
        rows::reset(s, row);
    } else if act & (LEFT | RIGHT) != 0 {
        if row.at.is_some() && !matches!(row.kind, Kind::Button | Kind::Key) {
            rows::set(s, row, rows::next(row, act & LEFT != 0));
        }
    } else if act & CONFIRM != 0 {
        activate(s, row);
    } else if act & BACK != 0 {
        back(s);
    }
}

/// Another tab, `by` tabs further on (the keys' screen has none).
fn turn_page(s: &mut State, by: usize) {
    let look = &mut s.menu.look;
    if look.keys.is_none() {
        look.tab = (look.tab + by) % TABS.len();
    }
}

/// One level back; from the list itself, out of the screen.
fn back(s: &mut State) {
    let look = &mut s.menu.look;
    if look.ask.take().is_some() || look.choosing.take().is_some() || look.keys.take().is_some() {
        return;
    }
    menu::close(s);
}

/// Enter, A or a click on a row.
fn activate(s: &mut State, row: &Row) {
    match row.kind {
        Kind::List if row.values.len() > 2 && !row.locked => s.menu.look.choosing = Some(row.at.unwrap_or(0)),
        Kind::Switch | Kind::List => rows::set(s, row, rows::next(row, false)),
        Kind::Bar => {}
        Kind::Key => {
            if let Id::Bind(i) = row.id {
                menu::start_rebind(s, i);
            }
        }
        Kind::Button => press(s, row.id),
    }
}

/// A button's row.
fn press(s: &mut State, id: Id) {
    use crate::modules::gameinput::bench;
    match id {
        Id::Keys => s.menu.look.keys = Some(Cursor::default()),
        Id::Recommend => {
            super::recommend::open(s, false);
        }
        Id::Export => s.menu.note = Some(super::share::export(s)),
        Id::Import => s.menu.note = Some(super::share::start_import(s)),
        Id::Restart => s.menu.look.ask = Some((Ask::Restart, false)),
        Id::BenchRun | Id::BenchRecord => match bench::act(id == Id::BenchRecord) {
            Ok(()) => {
                if menu::from_pause(s) {
                    bench::leave_pause(false);
                }
                menu::close(s);
            }
            Err(why) => s.menu.note = Some(why),
        },
        _ => {}
    }
}

/// A question answered.
fn answer(s: &mut State, ask: Ask, yes: bool) {
    s.menu.look.ask = None;
    if !yes {
        return;
    }
    match ask {
        Ask::ResetAll => {
            rows::reset_all(s);
            s.menu.note = Some(t("vectra.note.reset_done").to_owned());
        }
        Ask::ResetKeys => {
            use crate::modules::gameinput::mouse;
            match mouse::set_profile(mouse::Profile::Classic) {
                Ok(_) => s.menu.note = Some(t("vectra.note.reset_done").to_owned()),
                Err(e) => rows::not_saved(s, &e),
            }
        }
        Ask::Restart => {
            if !super::extra::restart() {
                s.menu.note = Some(t("vectra.note.restart_failed").to_owned());
            }
        }
    }
}

// --------------------------------------------------------------- the mouse

/// What of the screen is where in the picture.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Tab(usize),
    Row(usize),
    /// A list's arrows, on its row.
    Before(usize),
    After(usize),
    /// A bar's track, between these places in the picture.
    Bar(usize, f32, f32),
    /// A value in the list on the right.
    Value(usize),
    /// A button at the foot, by its action.
    Foot(u32),
    /// A button of a question.
    Answer(usize),
}

type Rect = (f32, f32, f32, f32);

/// What the last painting left: the picture's size, what is where (the last
/// that holds a point is on top), and how many lines of a question's text
/// are past its foot.
#[derive(Default)]
struct Painted {
    size: (u32, u32),
    hits: Vec<(Rect, Hit)>,
    more: usize,
}

static PAINTED: Mutex<Painted> = Mutex::new(Painted { size: (0, 0), hits: Vec::new(), more: 0 });

fn painted() -> std::sync::MutexGuard<'static, Painted> {
    PAINTED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the mouse is in the picture, and on what.
fn under(at: At) -> Option<((f32, f32), Option<Hit>)> {
    let painted = painted();
    let point = vectraseco_gpu::planes::in_picture(painted.size, at.client, at.point)?;
    Some((point, hit(&painted.hits, point)))
}

fn hit(hits: &[(Rect, Hit)], (x, y): (f32, f32)) -> Option<Hit> {
    hits.iter().rev().find(|((x0, y0, x1, y1), _)| x >= *x0 && x < *x1 && y >= *y0 && y < *y1).map(|h| h.1)
}

/// The value of a bar with `n` values at `x`, its ends at `from` and `to`.
fn on_track(x: f32, from: f32, to: f32, n: usize) -> usize {
    let part = ((x - from) / (to - from).max(1.0)).clamp(0.0, 1.0);
    (part * n.saturating_sub(1) as f32).round() as usize
}

/// What the mouse did. Whether the screen is to be painted again.
pub(super) fn mouse(s: &mut State, event: Event) -> bool {
    match event {
        Event::Move(at) => {
            if at.point == s.menu.look.point {
                return false;
            }
            s.menu.look.point = at.point;
            let Some(((x, _), hit)) = under(at) else { return false };
            if let Some(drag) = s.menu.look.drag {
                return dragged(s, drag, x);
            }
            hovered(s, hit)
        }
        Event::Down(at) => {
            s.menu.look.pad = false;
            let Some(((x, _), hit)) = under(at) else { return false };
            clicked(s, hit, x);
            true
        }
        Event::Up(_) => {
            s.menu.look.drag = None;
            false
        }
        Event::Back => {
            if s.menu.review.is_some() {
                super::recommend::act_on(s, BACK);
            } else {
                back(s);
            }
            true
        }
        Event::Wheel(up) => {
            wheel(s, up);
            true
        }
    }
}

fn dragged(s: &mut State, drag: Drag, x: f32) -> bool {
    let (rows, _) = screen(s);
    let Some(row) = rows.iter().find(|r| r.id == drag.id) else { return false };
    let to = on_track(x, drag.from, drag.to, row.values.len());
    if row.at == Some(to) {
        return false;
    }
    rows::set(s, row, to);
    true
}

fn hovered(s: &mut State, hit: Option<Hit>) -> bool {
    if let Some(Hit::Answer(k)) = hit {
        if let Some(review) = s.menu.review.as_mut() {
            return review.pick(k);
        }
        return match s.menu.look.ask.as_mut() {
            Some((_, yes)) => std::mem::replace(yes, k == 0) != (k == 0),
            None => false,
        };
    }
    if s.menu.review.is_some() || s.menu.look.ask.is_some() {
        return false;
    }
    if let Some(now) = s.menu.look.choosing {
        return match hit {
            Some(Hit::Value(k)) if k != now => {
                s.menu.look.choosing = Some(k);
                true
            }
            _ => false,
        };
    }
    let Some(Hit::Row(i) | Hit::Before(i) | Hit::After(i) | Hit::Bar(i, ..)) = hit else { return false };
    let (rows, at) = screen(s);
    if i == at || i >= rows.len() {
        return false;
    }
    cursor(s).to(&rows, i);
    true
}

fn clicked(s: &mut State, hit: Option<Hit>, x: f32) {
    let Some(hit) = hit else { return };
    if let Hit::Answer(k) = hit {
        if let Some(review) = s.menu.review.as_mut() {
            review.pick(k);
            super::recommend::act_on(s, CONFIRM);
        } else if let Some((ask, _)) = s.menu.look.ask {
            answer(s, ask, k == 0);
        }
        return;
    }
    if s.menu.review.is_some() || s.menu.look.ask.is_some() {
        return;
    }
    if let Hit::Foot(act) = hit {
        act_on(s, act);
        return;
    }
    s.menu.note = None;
    let choosing = s.menu.look.choosing.take();
    let (rows, at) = screen(s);
    match hit {
        Hit::Value(k) => {
            if let Some(row) = rows.get(at) {
                rows::set(s, row, k);
            }
        }
        // A click beside the open list only closes it.
        _ if choosing.is_some() => {}
        Hit::Tab(tab) => s.menu.look.tab = tab.min(TABS.len() - 1),
        Hit::Row(i) | Hit::Before(i) | Hit::After(i) | Hit::Bar(i, ..) => {
            let Some(row) = rows.get(i) else { return };
            cursor(s).to(&rows, i);
            match hit {
                Hit::Before(_) => rows::set(s, row, rows::next(row, true)),
                Hit::After(_) => rows::set(s, row, rows::next(row, false)),
                Hit::Bar(_, from, to) => {
                    if !row.locked {
                        s.menu.look.drag = Some(Drag { id: row.id, from, to });
                    }
                    rows::set(s, row, on_track(x, from, to, row.values.len()));
                }
                _ => activate(s, row),
            }
        }
        Hit::Foot(_) | Hit::Answer(_) => {}
    }
}

/// The wheel: a question's text, the values being chosen from, or the list.
fn wheel(s: &mut State, up: i32) {
    if s.menu.review.is_some() {
        super::recommend::act_on(s, if up > 0 { UP } else { DOWN });
        return;
    }
    if s.menu.look.ask.is_some() {
        return;
    }
    let (rows, at) = screen(s);
    if let Some(k) = s.menu.look.choosing {
        let last = rows.get(at).map_or(0, |r| r.values.len().saturating_sub(1));
        s.menu.look.choosing = Some(k.saturating_add_signed(-up.signum() as isize).min(last));
        return;
    }
    let c = cursor(s);
    let top = c.top.saturating_add_signed(-(up as isize) * 3).min(rows.len().saturating_sub(VISIBLE));
    c.top = top;
    let at = at.clamp(top, (top + VISIBLE - 1).min(rows.len().saturating_sub(1)));
    c.to(&rows, at);
}

// ---------------------------------------------------------------- the view

/// How a line of a question's text is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tone {
    Plain,
    Strong,
    Dim,
    Warn,
}

pub(super) struct Said {
    pub(super) text: String,
    pub(super) tone: Tone,
    pub(super) indent: bool,
}

/// A question over the whole card.
pub(super) struct Sheet {
    pub(super) title: String,
    pub(super) lines: Vec<Said>,
    /// The first line shown, counted as they are broken to the card's width.
    pub(super) top: usize,
    pub(super) buttons: Vec<String>,
    pub(super) at: usize,
}

/// How far a question's text can be moved down from where it is.
pub(super) fn more_below() -> usize {
    painted().more
}

/// All that a painting needs.
struct View {
    chinese: bool,
    text: f32,
    pad: bool,
    tabs: Vec<String>,
    tab: usize,
    /// The name of the screen shown in place of the tabs.
    heading: Option<String>,
    rows: Vec<Row>,
    at: usize,
    top: usize,
    choosing: Option<usize>,
    /// The key pressed next is the picked row's.
    waiting: bool,
    /// More for the right side, under the row's text.
    aside: Vec<String>,
    /// Said at the foot.
    note: Option<String>,
    buttons: Vec<(String, char, u32)>,
    sheet: Option<Sheet>,
}

fn asked(ask: Ask, yes: bool) -> Sheet {
    let (title, text, go) = match ask {
        Ask::ResetAll => ("vectra.ask.reset.title", "vectra.ask.reset.text", "vectra.ask.reset.yes"),
        Ask::ResetKeys => ("vectra.ask.keys.title", "vectra.ask.keys.text", "vectra.ask.reset.yes"),
        Ask::Restart => ("vectra.ask.restart.title", "vectra.ask.restart.text", "vectra.v.restart"),
    };
    Sheet {
        title: t(title).to_owned(),
        lines: vec![Said { text: t(text).to_owned(), tone: Tone::Plain, indent: false }],
        top: 0,
        buttons: vec![t(go).to_owned(), t("vectra.foot.cancel").to_owned()],
        at: usize::from(!yes),
    }
}

fn view(s: &mut State) -> View {
    let (rows, at) = screen(s);
    let top = cursor(s).top;
    let look = &s.menu.look;
    let waiting = s.menu.rebinding();
    let benchmark = look.keys.is_none() && TABS[look.tab].1.contains(&Id::BenchRun);
    let mut aside = Vec::new();
    if benchmark {
        use crate::modules::gameinput::bench;
        aside.push(bench::summary());
        aside.extend(bench::last());
    }
    let picked = rows.get(at);
    let button = |key: &str, letter: char, act: u32| (t(key).to_owned(), letter, act);
    let mut buttons = Vec::new();
    if look.choosing.is_some() {
        buttons.extend([button("vectra.foot.choose", 'A', CONFIRM), button("vectra.foot.cancel", 'B', BACK)]);
    } else if !waiting {
        if picked.is_some_and(|r| r.kind != Kind::Bar && !r.locked) {
            buttons.push(button("vectra.foot.choose", 'A', CONFIRM));
        }
        if picked.is_some_and(|r| (r.default.is_some() && r.at != r.default && !r.locked) || r.kind == Kind::Key) {
            buttons.push(button("vectra.foot.default", 'X', RESET));
        }
        buttons.push(button("vectra.foot.reset_all", 'Y', RESET_ALL));
        buttons.push(button("vectra.foot.back", 'B', BACK));
    }
    let sheet = match (&s.menu.review, look.ask) {
        (Some(review), _) => Some(review.sheet()),
        (None, Some((ask, yes))) => Some(asked(ask, yes)),
        _ => None,
    };
    View {
        chinese: vectraseco_core::i18n::language().starts_with("zh"),
        text: TEXTS[rows::text_size(s)].2,
        pad: look.pad,
        tabs: TABS.iter().map(|tab| t(tab.0).to_owned()).collect(),
        tab: look.tab,
        heading: look.keys.is_some().then(|| rows::name(Id::Keys)),
        at,
        top,
        choosing: look.choosing,
        waiting,
        aside,
        note: if waiting { Some(t("vectra.note.press_key").to_owned()) } else { s.menu.note.clone() },
        buttons,
        rows,
        sheet,
    }
}

/// Shows the screen as it stands from the next present on. False if it
/// cannot be painted.
pub(super) fn show(s: &mut State) -> bool {
    let v = view(s);
    // A first painting here, small, tells whether GDI paints at all.
    if paint(&v, 320, 180).is_none() {
        return false;
    }
    vectraseco_gpu::overlay::show_painted(Arc::new(move |w, h| {
        let (picture, left) = paint(&v, w, h)?;
        *painted() = left;
        Some((w, h, picture))
    }));
    true
}

// ---------------------------------------------------------------- painting

/// Rows shown at once, and where they are in the reference layout.
const VISIBLE: usize = 13;
const ROW: f32 = 56.0;
const LIST_TOP: f32 = 190.0;
const LIST: (f32, f32) = (56.0, 1130.0);
/// The right side.
const SIDE: (f32, f32) = (1200.0, 1864.0);
const FOOT: f32 = 1026.0;

/// A button's word and its key at the foot, ending at `right`. Where it begins.
#[allow(clippy::too_many_arguments)]
fn foot_button(c: &mut Canvas, geo: Geo, right: f32, mid: f32, word: &str, key: char, pad: bool, px: u32) -> f32 {
    let r = geo.s(17.0) * geo.text;
    let gap = geo.s(14.0) * geo.text;
    let key_w = if pad {
        let cx = right - r;
        c.ring(cx, mid, r - geo.s(1.0), geo.s(2.2), WHITE);
        let k = key.to_string();
        let kf = (HEAD_FACE, geo.px(22.0), 400);
        let kw = c.width(&k, kf);
        c.text(cx - kw / 2.0, mid, &k, kf, WHITE);
        2.0 * r
    } else {
        let word = match key {
            'A' => "ENTER",
            'X' => t("vectra.v.space"),
            'Y' => "F",
            _ => "ESC",
        };
        let key_font = (HEAD_FACE, geo.px(19.0), 400);
        let key_w = c.width(word, key_font) + geo.s(22.0);
        c.outline(right - key_w, mid - r, right, mid + r, geo.s(2.0).max(1.0), WHITE, 1.0);
        c.text(right - key_w + geo.s(11.0), mid, word, key_font, WHITE);
        key_w
    };
    let font = (HEAD_FACE, px, 400);
    let x = right - key_w - gap - c.width(word, font);
    c.text(x, mid, word, font, WHITE);
    x
}

/// The screen's ground as last drawn, for the next painting of the same size.
static GROUND: Mutex<Option<(u32, u32, Vec<u8>)>> = Mutex::new(None);

/// The ground: a gradient over the whole output, with palms at the bottom
/// right, a little darker than it. Nothing of the game shows through.
fn ground(c: &mut Canvas, k: f32, (w, h): (u32, u32)) {
    // (Small ones are only tries, [`show`].)
    let kept = w >= 640;
    let mut last = GROUND.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, _, px)) = last.as_ref().filter(|(lw, lh, _)| kept && (*lw, *lh) == (w, h)) {
        c.px().copy_from_slice(px);
        return;
    }
    for (y, line) in c.px().chunks_exact_mut(w as usize * 4).enumerate() {
        let down = y as f32 / h as f32;
        let (l, r) = (mix_rgb(GROUND_TL, GROUND_BL, down), mix_rgb(GROUND_TR, GROUND_BR, down));
        for (x, px) in line.chunks_exact_mut(4).enumerate() {
            let (r, g, b) = mix_rgb(l, r, x as f32 / w as f32);
            px.copy_from_slice(&[b, g, r, 255]);
        }
    }
    // From the output's own corner, whatever its shape.
    let (right, bottom) = (w as f32 / k, h as f32 / k);
    for (from_right, tall, lean) in [(300.0, 560.0, -46.0), (80.0, 400.0, 30.0), (560.0, 300.0, 24.0)] {
        palm(c, k, (right - from_right, bottom), tall, lean);
    }
    if kept {
        *last = Some((w, h, c.px().to_vec()));
    }
}

/// Where each leaf of a palm goes, in degrees from the right, and how long it is.
const PALM_LEAVES: [(f32, f32); 9] =
    [(8.0, 250.0), (34.0, 262.0), (60.0, 235.0), (88.0, 205.0), (117.0, 225.0), (146.0, 262.0), (172.0, 250.0), (-20.0, 190.0), (200.0, 185.0)];

/// A palm standing at `(x, bottom)`, `tall` high, its head `lean` aside, in
/// reference pixels from the output's top left corner.
fn palm(c: &mut Canvas, k: f32, (x, bottom): (f32, f32), tall: f32, lean: f32) {
    let ink = GROUND_PALM;
    let size = tall / 560.0;
    let at = |(x, y): (f32, f32)| (x * k, y * k);
    let head = (x + lean, bottom - tall);
    // The trunk, thinner towards the head.
    let trunk = |t: f32| (x + lean * t * t, bottom - tall * t);
    for i in 0..24 {
        let t = i as f32 / 24.0;
        c.line(at(trunk(t)), at(trunk(t + 1.0 / 24.0)), (24.0 - 12.0 * t) * size * k, ink);
    }
    // The leaves: each an arc out of the head that bends down, a blade at either side of it all along.
    for (degrees, long) in PALM_LEAVES {
        let long = long * size;
        let (up, out) = degrees.to_radians().sin_cos();
        let arc = |t: f32| (head.0 + out * long * t, head.1 - up * long * t + 0.62 * long * t * t);
        let unit = |(x, y): (f32, f32)| {
            let far = x.hypot(y).max(1e-3);
            (x / far, y / far)
        };
        const BLADES: usize = 30;
        for i in 0..BLADES {
            let (t, next) = (i as f32 / BLADES as f32, (i + 1) as f32 / BLADES as f32);
            let (a, b) = (arc(t), arc(next));
            c.line(at(a), at(b), (7.0 - 5.5 * t) * size * k, ink);
            let (dx, dy) = unit((b.0 - a.0, b.1 - a.1));
            let blade = long * 0.36 * (std::f32::consts::PI * (0.12 + 0.8 * next)).sin();
            let (sin, cos) = 0.85f32.sin_cos();
            for side in [-sin, sin] {
                let (x, y) = unit((dx * cos - dy * side, dx * side + dy * cos + 0.45));
                let mid = (b.0 + x * blade * 0.6, b.1 + y * blade * 0.6);
                let tip = (mid.0 + x * blade * 0.4, mid.1 + (y * 0.4 + 0.12) * blade);
                c.line(at(b), at(mid), 4.6 * size * k, ink);
                c.line(at(mid), at(tip), 2.4 * size * k, ink);
            }
        }
    }
}

/// A row's control at the right of the list, its middle at `mid`. `label_end`
/// is where the row's name ends.
fn control(c: &mut Canvas, geo: Geo, v: &View, i: usize, mid: f32, label_end: f32, hits: &mut Vec<(Rect, Hit)>) {
    let row = &v.rows[i];
    let picked = i == v.at;
    let ink = if picked { INK } else if row.dim || row.locked { DIM } else { WHITE };
    let font = (BODY_FACE, geo.px(24.0), if picked { 600 } else { 400 });
    let end = geo.x(LIST.1 - 24.0);
    let half = geo.s(ROW / 2.0);
    // (A button has one value: its word.)
    let at = row.at.or((row.kind == Kind::Button).then_some(0));
    let value = at.and_then(|at| row.values.get(at)).map_or("–", String::as_str);
    if row.locked {
        // A closed lock, then the value.
        let (cx, w) = (end - geo.s(10.0), geo.s(9.0));
        c.ring(cx, mid - geo.s(4.0), geo.s(6.0), geo.s(2.4), ink);
        c.rect(cx - w, mid - geo.s(2.0), cx + w, mid + geo.s(11.0), ink, 1.0, true);
        let value = c.fitted(value, font, end - geo.s(80.0) - label_end);
        c.text_right(end - geo.s(36.0), mid, &value, font, ink);
        return;
    }
    match row.kind {
        Kind::Switch => {
            let on = row.at == Some(1);
            let (wd, ht) = (geo.s(61.0), geo.s(28.0));
            let x = end - wd;
            let track = match (on, picked) {
                (true, true) => INK,
                (true, false) => AMBER,
                (false, true) => (0x7A, 0x32, 0x5A),
                (false, false) => (0x46, 0x36, 0x66),
            };
            c.capsule(x, mid - ht / 2.0, wd, ht, track);
            let cx = if on { x + wd - ht / 2.0 } else { x + ht / 2.0 };
            c.disc(cx, mid, ht / 2.0 - geo.s(3.0), IVORY);
            c.text_right(x - geo.s(20.0), mid, value, font, ink);
        }
        Kind::List => {
            let (arrow, size) = (geo.s(8.0), geo.s(17.0));
            let right = end - geo.s(34.0);
            let value = c.fitted(value, font, right - geo.s(80.0) - label_end);
            let left = right - c.width(&value, font);
            c.text(left, mid, &value, font, ink);
            c.chevron(end - arrow, mid, size, true, ink);
            c.chevron(left - geo.s(26.0), mid, size, false, ink);
            hits.push(((left - geo.s(50.0), mid - half, left - geo.s(6.0), mid + half), Hit::Before(i)));
            hits.push(((right + geo.s(6.0), mid - half, end + geo.s(24.0), mid + half), Hit::After(i)));
        }
        Kind::Bar => {
            // (What stands after a dot is said on the right.)
            let value = value.split(" · ").next().unwrap_or(value);
            c.text_right(end, mid, value, font, ink);
            let to = end - geo.s(120.0) * geo.text.max(1.0);
            let from = (to - geo.s(300.0)).max(label_end + geo.s(40.0)).min(to - geo.s(80.0));
            let at = row.at.unwrap_or(0) as f32 / row.values.len().saturating_sub(1).max(1) as f32;
            let knob = from + (to - from) * at;
            let t = geo.s(6.0);
            let (rest, done) = if picked { ((0xB8, 0x4A, 0x74), INK) } else { ((0x46, 0x36, 0x66), if row.dim { DIM } else { AMBER }) };
            c.capsule(from, mid - t / 2.0, to - from, t, rest);
            c.capsule(from, mid - t / 2.0, (knob - from).max(t), t, done);
            if let Some(default) = row.default {
                let x = from + (to - from) * default as f32 / row.values.len().saturating_sub(1).max(1) as f32;
                c.rect(x - geo.s(1.0), mid - geo.s(9.0), x + geo.s(1.0), mid + geo.s(9.0), ink, 0.8, true);
            }
            c.disc(knob, mid, geo.s(10.0), if picked { INK } else { IVORY });
            hits.push(((from - geo.s(14.0), mid - half, to + geo.s(14.0), mid + half), Hit::Bar(i, from, to)));
        }
        Kind::Button | Kind::Key => {
            let waiting = picked && v.waiting;
            let word = if waiting { "…" } else { value };
            let word = c.fitted(word, font, end - geo.s(90.0) - label_end);
            let wd = (c.width(&word, font) + geo.s(44.0)).max(geo.s(120.0));
            let ht = geo.s(20.0);
            c.outline(end - wd, mid - ht, end, mid + ht, geo.s(2.0).max(1.0), ink, if picked { 1.0 } else { 0.6 });
            let x = end - wd / 2.0 - c.width(&word, font) / 2.0;
            c.text(x, mid, &word, font, ink);
        }
    }
}

/// The right side: the picked row's name, what it does and its values.
fn aside(c: &mut Canvas, geo: Geo, v: &View, hits: &mut Vec<(Rect, Hit)>) {
    let Some(row) = v.rows.get(v.at) else { return };
    let (x0, x1) = SIDE;
    let room = geo.s(x1 - x0);
    let title = (HEAD_FACE, geo.px(38.0), 400);
    let plain = (BODY_FACE, geo.px(24.0), 400);
    let strong = (BODY_FACE, geo.px(24.0), 600);
    let step = 36.0 * geo.text.max(1.0);
    // Nothing goes past the foot's line.
    let foot = 930.0;
    let mut y = LIST_TOP + 26.0;
    let name = c.fitted(&row.name, title, room);
    c.text(geo.x(x0), geo.y(y), &name, title, WHITE);
    y += 32.0;
    c.gradient(geo.x(x0), geo.y(y), geo.x(x1), geo.y(y) + geo.s(2.0).max(1.0), AMBER, AMBER_BRIGHT);
    y += 44.0;
    let paragraph = |c: &mut Canvas, y: &mut f32, text: &str, font: Font, ink: Rgb| {
        for l in c.wrap(text, font, room) {
            if *y < foot {
                c.text(geo.x(x0), geo.y(*y), &l, font, ink);
            }
            *y += step;
        }
    };
    paragraph(c, &mut y, &row.about, plain, WHITE);
    let value = row.at.and_then(|at| row.values.get(at));
    if row.locked {
        y += 14.0;
        paragraph(c, &mut y, t("vectra.note.locked"), strong, AMBER_BRIGHT);
        return;
    }
    if row.kind == Kind::Bar
        && let Some((_, rest)) = value.and_then(|v| v.split_once(" · "))
    {
        y += 14.0;
        paragraph(c, &mut y, rest, strong, AMBER_BRIGHT);
    }
    if let Some(default) = row.default.and_then(|d| row.values.get(d)).filter(|_| row.kind != Kind::List) {
        y += 14.0;
        let default = default.split(" · ").next().unwrap_or(default);
        paragraph(c, &mut y, &vectraseco_core::i18n::format("vectra.default_is", &[&default]), plain, DIM);
    }
    if row.restarts {
        y += 14.0;
        paragraph(c, &mut y, t("vectra.note.restarts"), if row.pending { strong } else { plain }, if row.pending { AMBER } else { DIM });
    }
    if row.unavailable {
        y += 14.0;
        paragraph(c, &mut y, t("vectra.note.unavailable"), strong, AMBER);
    }
    for text in &v.aside {
        y += 14.0;
        paragraph(c, &mut y, text, plain, WHITE);
    }
    if row.kind != Kind::List || row.values.len() < 2 {
        return;
    }
    // The values: as many as fit, around the one being chosen or else the one in use.
    y += 24.0;
    let line = 42.0 * geo.text.max(1.0);
    let fit = (((foot + 10.0 - y) / line).floor().max(1.0) as usize).min(row.values.len());
    let focus = v.choosing.or(row.at).unwrap_or(0);
    let first = focus.saturating_sub(fit / 2).min(row.values.len() - fit);
    for (n, value) in row.values.iter().enumerate().skip(first).take(fit) {
        let (top, bottom) = (geo.y(y - line / 2.0), geo.y(y + line / 2.0));
        let current = row.at == Some(n);
        if v.choosing == Some(n) {
            c.rect(geo.x(x0), top, geo.x(x1), bottom, WHITE, 0.2, true);
            c.rect(geo.x(x0), top, geo.x(x0 + 6.0), bottom, AMBER, 1.0, true);
        }
        if current {
            c.disc(geo.x(x0 + 22.0), geo.y(y), geo.s(5.0), AMBER);
        }
        let font = if current { strong } else { plain };
        let mark = if row.default == Some(n) { t("vectra.v.default") } else { "" };
        let mark_w = if mark.is_empty() { 0.0 } else { c.width(mark, plain) + geo.s(40.0) };
        let value = c.fitted(value, font, room - geo.s(60.0) - mark_w);
        c.text(geo.x(x0 + 44.0), geo.y(y), &value, font, if row.is_blocked(n) { DIM } else if current { AMBER_BRIGHT } else { WHITE });
        c.text_right(geo.x(x1 - 16.0), geo.y(y), mark, plain, DIM);
        // More past an end of what fits.
        if (n == first && first > 0) || (n + 1 == first + fit && first + fit < row.values.len()) {
            let up = n == first && first > 0;
            let x = geo.x(x1 + 16.0);
            let (tip, base) = (geo.y(y) + geo.s(if up { -5.0 } else { 5.0 }), geo.y(y) + geo.s(if up { 5.0 } else { -5.0 }));
            for side in [-1.0, 1.0] {
                c.line((x + side * geo.s(7.0), base), (x, tip), geo.s(2.4).max(1.0), DIM);
            }
        }
        hits.push(((geo.x(x0), top, geo.x(x1), bottom), Hit::Value(n)));
        y += line;
    }
}

/// The question, over the whole screen. How many of its lines are past the foot.
fn sheet(c: &mut Canvas, geo: Geo, sheet: &Sheet, hits: &mut Vec<(Rect, Hit)>) -> usize {
    let (x0, x1) = (160.0, 1760.0);
    let title = (HEAD_FACE, geo.px(56.0), 400);
    let mut y = 120.0;
    for l in c.wrap(&sheet.title, title, geo.s(x1 - x0)) {
        c.text(geo.x(x0), geo.y(y), &l, title, WHITE);
        y += 64.0 * geo.text;
    }
    c.gradient(geo.x(x0), geo.y(y - 14.0), geo.x(x1), geo.y(y - 14.0) + geo.s(2.0).max(1.0), AMBER, AMBER_BRIGHT);
    y += 40.0;
    let step = 40.0 * geo.text;
    let mut lines = Vec::new();
    for said in &sheet.lines {
        let (ink, weight) = match said.tone {
            Tone::Plain => (WHITE, 400),
            Tone::Strong => (AMBER_BRIGHT, 600),
            Tone::Dim => (DIM, 400),
            Tone::Warn => (AMBER, 400),
        };
        let font = (BODY_FACE, geo.px(26.0), weight);
        let x = x0 + if said.indent { 36.0 } else { 0.0 };
        if said.text.is_empty() {
            lines.push((x, String::new(), font, ink));
        }
        lines.extend(c.wrap(&said.text, font, geo.s(x1 - x - 40.0)).into_iter().map(|l| (x, l, font, ink)));
    }
    let bottom = 890.0;
    let fit = (((bottom - y) / step).floor() as usize).max(1);
    let most = lines.len().saturating_sub(fit);
    let top = sheet.top.min(most);
    if most > 0 {
        let (from, to) = (geo.y(y - step / 2.0), geo.y(bottom));
        let at = from + (to - from) * top as f32 / lines.len() as f32;
        c.rect(geo.x(x1 - 6.0), at, geo.x(x1), at + (to - from) * fit as f32 / lines.len() as f32, WHITE, 0.35, true);
    }
    for (x, text, font, ink) in lines.iter().skip(top).take(fit) {
        c.text(geo.x(*x), geo.y(y), text, *font, *ink);
        y += step;
    }
    let mut x = geo.x(x0);
    let mid = geo.y(970.0);
    let half = geo.s(28.0);
    let font = (HEAD_FACE, geo.px(30.0), 400);
    for (n, word) in sheet.buttons.iter().enumerate() {
        let wd = (c.width(word, font) + geo.s(64.0)).max(geo.s(200.0));
        let picked = n == sheet.at;
        if picked {
            c.gradient(x, mid - half, x + wd, mid + half, AMBER, AMBER_BRIGHT);
        } else {
            c.outline(x, mid - half, x + wd, mid + half, geo.s(2.0).max(1.0), WHITE, 0.6);
        }
        let from = x + wd / 2.0 - c.width(word, font) / 2.0;
        c.text(from, mid, word, font, if picked { INK } else { WHITE });
        hits.push(((x, mid - half, x + wd, mid + half), Hit::Answer(n)));
        x += wd + geo.s(24.0);
    }
    most - top
}

/// The tabs along the top, with the buttons that turn them at both ends.
fn tabs(c: &mut Canvas, geo: Geo, v: &View, y: f32, hits: &mut Vec<(Rect, Hit)>) {
    let chip = (HEAD_FACE, geo.px(19.0), 700);
    let (before, after) = if v.pad { ("LB", "RB") } else { ("Q", "E") };
    let mid = geo.y(y);
    let key = |c: &mut Canvas, x: f32, name: &str| {
        let wd = (c.width(name, chip) + geo.s(14.0)).max(geo.s(34.0));
        c.rect(x, mid - geo.s(13.0), x + wd, mid + geo.s(13.0), WHITE, 1.0, true);
        let at = x + wd / 2.0 - c.width(name, chip) / 2.0;
        c.text(at, mid, name, chip, INK);
        x + wd
    };
    let start = key(c, geo.x(LIST.0), before) + geo.s(18.0);
    // As large as lets every name in.
    let room = geo.x(SIDE.1) - geo.s(60.0) - start;
    let pad = geo.s(44.0);
    let mut size = 29.0;
    let mut widths: Vec<f32>;
    loop {
        let font = (HEAD_FACE, geo.px(size), 400);
        widths = v.tabs.iter().map(|name| c.width(name, font) + pad).collect();
        if widths.iter().sum::<f32>() <= room || size < 14.0 {
            break;
        }
        size -= 1.0;
    }
    let font = (HEAD_FACE, geo.px(size), 400);
    let mut x = start;
    for (i, (name, wd)) in v.tabs.iter().zip(widths).enumerate() {
        let half = geo.s(26.0);
        let active = i == v.tab;
        if active {
            c.gradient(x, mid - half, x + wd, mid + half, AMBER, AMBER_BRIGHT);
        }
        c.text(x + pad / 2.0, mid, name, font, if active { INK } else { WHITE });
        hits.push(((x, mid - half, x + wd, mid + half), Hit::Tab(i)));
        x += wd;
    }
    key(c, x + geo.s(18.0), after);
}

/// The picture of `v` for an output `w` x `h`, and what is where in it.
fn paint(v: &View, w: u32, h: u32) -> Option<(Vec<[u8; 4]>, Painted)> {
    if w < 64 || h < 36 {
        return None;
    }
    let mut c = Canvas::new(w, h, v.chinese)?;
    let c = &mut c;
    let k = (w as f32 / 1920.0).min(h as f32 / 1080.0);
    let geo = Geo { k, ox: (w as f32 - 1920.0 * k) / 2.0, oy: (h as f32 - 1080.0 * k) / 2.0, text: v.text };
    ground(c, k, (w, h));
    let mut hits = Vec::new();
    let mut more = 0;
    if let Some(question) = &v.sheet {
        more = sheet(c, geo, question, &mut hits);
        return Some(done(c, w, h, hits, more));
    }
    let thin = geo.s(1.5).max(1.0);
    c.text(geo.x(LIST.0), geo.y(56.0), t("vectra.title"), (TITLE_FACE, geo.px(44.0), 700), AMBER_BRIGHT);
    match &v.heading {
        Some(heading) => c.text(geo.x(LIST.0), geo.y(128.0), heading, (HEAD_FACE, geo.px(34.0), 400), WHITE),
        None => tabs(c, geo, v, 128.0, &mut hits),
    }
    c.rect(geo.x(LIST.0), geo.y(166.0), geo.x(SIDE.1), geo.y(166.0) + thin, WHITE, 0.18, false);

    let label = (BODY_FACE, geo.px(24.0), 400);
    for (i, row) in v.rows.iter().enumerate().skip(v.top).take(VISIBLE) {
        let y = LIST_TOP + (i - v.top) as f32 * ROW;
        let (top, bottom, mid) = (geo.y(y), geo.y(y + ROW), geo.y(y + ROW / 2.0));
        let picked = i == v.at;
        hits.push(((geo.x(LIST.0), top, geo.x(LIST.1), bottom), Hit::Row(i)));
        if picked {
            c.gradient(geo.x(LIST.0), top + thin, geo.x(LIST.1), bottom - thin, AMBER, AMBER_BRIGHT);
        } else {
            c.rect(geo.x(LIST.0), bottom - thin, geo.x(LIST.1), bottom, WHITE, 0.1, false);
        }
        if row.pending {
            c.disc(geo.x(LIST.0 + 12.0), mid, geo.s(4.5), if picked { INK } else { AMBER });
        }
        let name = c.fitted(&row.name, label, geo.s(560.0));
        let x = geo.x(LIST.0 + 28.0);
        c.text(x, mid, &name, label, if picked { INK } else if row.dim || row.locked { DIM } else { WHITE });
        let label_end = x + c.width(&name, label);
        control(c, geo, v, i, mid, label_end, &mut hits);
    }
    // More above or below: a thin light bar at the list's right.
    if v.rows.len() > VISIBLE {
        let (top, tall) = (geo.y(LIST_TOP), geo.s(ROW * VISIBLE as f32));
        let part = |n: usize| tall * n as f32 / v.rows.len() as f32;
        c.rect(geo.x(LIST.1 + 12.0), top + part(v.top), geo.x(LIST.1 + 18.0), top + part(v.top + VISIBLE), WHITE, 0.35, true);
    }
    aside(c, geo, v, &mut hits);

    // The foot: what the screen says, and the buttons.
    c.rect(geo.x(LIST.0), geo.y(976.0), geo.x(SIDE.1), geo.y(976.0) + thin, WHITE, 0.18, false);
    let mid = geo.y(FOOT);
    let mut right = geo.x(SIDE.1);
    for (word, key, act) in v.buttons.iter().rev() {
        let left = foot_button(c, geo, right, mid, word, *key, v.pad, geo.px(28.0));
        hits.push(((left - geo.s(10.0), mid - geo.s(28.0), right + geo.s(10.0), mid + geo.s(28.0)), Hit::Foot(*act)));
        right = left - geo.s(36.0);
    }
    if let Some(note) = &v.note {
        let font = (BODY_FACE, geo.px(24.0), 600);
        // Beside the buttons where it fits, else over the line.
        let beside = right - geo.x(LIST.0);
        let (mid, room) = if c.width(note, font) <= beside { (mid, beside) } else { (geo.y(950.0), geo.s(SIDE.1 - LIST.0)) };
        let note = c.fitted(note, font, room);
        c.text(geo.x(LIST.0), mid, &note, font, AMBER_BRIGHT);
    }
    Some(done(c, w, h, hits, more))
}

fn done(c: &mut Canvas, w: u32, h: u32, hits: Vec<(Rect, Hit)>, more: usize) -> (Vec<[u8; 4]>, Painted) {
    (c.finish(), Painted { size: (w, h), hits, more })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, kind: Kind, values: &[&str]) -> Row {
        Row::sample(name, kind, values)
    }

    fn sample() -> View {
        View {
            chinese: false,
            text: 1.0,
            pad: false,
            tabs: TABS.iter().map(|tab| t(tab.0).to_owned()).collect(),
            tab: 1,
            heading: None,
            rows: vec![
                row("HDR", Kind::Switch, &["Off", "On"]),
                row("Resolution", Kind::List, &["1920 × 1080", "2560 × 1440", "3840 × 2160"]),
                row("Gamma", Kind::Bar, &["-1", "0", "+1"]),
                row("Keys", Kind::Button, &["Open"]),
            ],
            at: 1,
            top: 0,
            choosing: None,
            waiting: false,
            aside: Vec::new(),
            note: Some("A note".to_owned()),
            buttons: vec![("Back".to_owned(), 'B', BACK)],
            sheet: None,
        }
    }

    #[test]
    fn a_cursor_follows_its_row_when_others_come_and_go() {
        let id = Id::Bind;
        let list = |ids: &[usize]| ids.iter().map(|&i| Row { id: id(i), ..row("x", Kind::Key, &["A"]) }).collect::<Vec<_>>();
        let mut c = Cursor::default();
        let all = list(&(0..30).collect::<Vec<_>>());
        c.to(&all, 20);
        assert_eq!((c.at, c.top), (20, 8));
        // The rows before it went: still on the same one.
        assert_eq!(c.settle(&list(&[19, 20, 21])), 1);
        assert_eq!(c.top, 0);
        // It went itself: the place is kept, within the list.
        assert_eq!(c.settle(&list(&[1])), 0);
        assert_eq!(c.id, Some(id(1)));
    }

    #[test]
    fn fills_the_screen_and_knows_what_is_where() {
        let v = sample();
        let (px, left) = paint(&v, 1920, 1080).expect("painted");
        assert_eq!(px.len(), 1920 * 1080);
        // Nothing of the game shows, at the sides of a wide output neither.
        assert!(px.iter().all(|p| p[3] == 255));
        assert!(paint(&v, 2560, 1080).expect("painted").0.iter().all(|p| p[3] == 255));
        // Painted again from the ground kept, it is the same.
        assert!(paint(&v, 2560, 1080).expect("painted").0 == paint(&v, 2560, 1080).expect("painted").0);
        assert!(paint(&v, 1920, 1080).expect("painted").0 == px);
        for i in 0..4 {
            assert!(left.hits.iter().any(|h| h.1 == Hit::Row(i)), "{i}");
        }
        for wanted in [Hit::Tab(0), Hit::Tab(TABS.len() - 1), Hit::Before(1), Hit::After(1), Hit::Value(2), Hit::Foot(BACK)] {
            let &((x0, y0, x1, y1), _) = left.hits.iter().find(|h| h.1 == wanted).expect("there");
            assert_eq!(hit(&left.hits, ((x0 + x1) / 2.0, (y0 + y1) / 2.0)), Some(wanted));
            assert!(x0 >= 0.0 && x1 <= 1920.0 && y0 >= 0.0 && y1 <= 1080.0, "{wanted:?}");
        }
        // The bar's track goes before its row, and its ends are its values.
        let (_, bar) = left.hits.iter().find(|h| matches!(h.1, Hit::Bar(2, ..))).copied().expect("a bar");
        let Hit::Bar(_, from, to) = bar else { unreachable!() };
        assert_eq!([from, (from + to) / 2.0, to].map(|x| on_track(x, from, to, 3)), [0, 1, 2]);
        assert_eq!((on_track(from - 50.0, from, to, 3), on_track(to + 50.0, from, to, 3)), (0, 2));
    }

    #[test]
    fn a_question_says_how_much_of_it_is_below() {
        let mut v = sample();
        let said = |n: usize| (0..n).map(|i| Said { text: format!("Line {i}"), tone: Tone::Plain, indent: false }).collect();
        let sheet = |lines, top| Sheet { title: "Title".to_owned(), lines, top, buttons: vec!["Yes".to_owned(), "No".to_owned()], at: 1 };
        v.sheet = Some(sheet(said(3), 0));
        let (_, left) = paint(&v, 1920, 1080).expect("painted");
        assert_eq!(left.more, 0);
        assert_eq!(left.hits.iter().map(|h| h.1).collect::<Vec<_>>(), [Hit::Answer(0), Hit::Answer(1)]);
        v.sheet = Some(sheet(said(100), 0));
        let more = paint(&v, 1920, 1080).expect("painted").1.more;
        assert!(more > 50 && more < 100);
        v.sheet = Some(sheet(said(100), more));
        assert_eq!(paint(&v, 1920, 1080).expect("painted").1.more, 0);
    }

    /// Pictures of every tab, of the keys' screen and of a question in the
    /// folder `VSECO_MENU_SHOT` (.ppm files), in the language of `VSECO_LANGUAGE`.
    #[test]
    #[ignore = "writes pictures; run with VSECO_MENU_SHOT"]
    fn look_picture() {
        let Some(folder) = vectraseco_core::env::var_os("VSECO_MENU_SHOT").map(std::path::PathBuf::from) else { return };
        let _held = super::super::test_globals();
        vectraseco_core::i18n::set_language(vectraseco_core::env::var(vectraseco_core::i18n::LANGUAGE).ok().as_deref());
        let mut s = rows::tests::state();
        let shot = |s: &mut State, name: &str| {
            let (px, _) = paint(&view(s), 1920, 1080).expect("painted");
            let mut ppm = b"P6\n1920 1080\n255\n".to_vec();
            for p in px {
                // Over a grey game.
                ppm.extend((0..3).map(|i| mix(0x60, p[i], f32::from(p[3]) / 255.0)));
            }
            std::fs::write(folder.join(format!("{name}.ppm")), ppm).expect("written");
        };
        for tab in 0..TABS.len() {
            s.menu.look.tab = tab;
            shot(&mut s, &format!("tab-{tab}"));
        }
        s.menu.look.keys = Some(Cursor::default());
        shot(&mut s, "keys");
        s.menu.look.ask = Some((Ask::ResetAll, false));
        shot(&mut s, "reset");
    }
}
