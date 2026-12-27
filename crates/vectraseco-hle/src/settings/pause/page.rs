//! The settings menu as a page of the title's own: its Settings page, with
//! our tabs and rows in it.
//!
//! Our row of the pause menu raises an event that no page of the title's
//! answers to. It is handed on as the one that opens Settings, and while the
//! page is open for us ([`OURS`]) its tabs, rows, texts and defaults are
//! ours: the title draws them, moves among them and plays their sounds as it
//! does for its own, and none of its settings is read or written. Opened from
//! its own row the page is the title's as ever.
//!
//! Build 1.0.2.1 only: every function we hook is compared before any is changed
//! ([`install`]). Where one differs nothing here is used, and the row opens
//! the menu that is drawn over the game (`super::super::look`). How the page
//! works inside is PengVIn's finding (`NOTICE.md`).

mod item;
mod names;
mod words;

use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use vectraseco_loader::{LoadedImage, detour};

use super::super::rows::{self, Here, Id, Kind, Row};
use super::super::{State, menu, recommend, share, state};
use super::{LABEL, title_hash};
use crate::modules::gameinput::{bench, mouse};
use item::{Shape, Want};

// ------------------------------------------------------------ the title's

static BASE: AtomicUsize = AtomicUsize::new(0);

/// The page's program, and its data within: which row has the focus, counted
/// from the tab's first, and whether the page is the one worked now.
const DATA: usize = 0x80;
const FOCUS: usize = 0x1b70;
const PHASE: usize = 0x22;
const WORKED: u8 = 2;

const CLEAR_TABS: usize = 0x0599_9fc0;
const SCREENS: usize = 0x0078_7a40;
const SET_TAB_PLACE: usize = 0x0038_ab60;
const ADD_TAB: usize = 0x023a_5790;
const SELECT_TAB: usize = 0x0239_d1b0;
const READ_ABOUT: usize = 0x0239_b480;
const SECTION: usize = 0x0239_e120;
const GROW: usize = 0x022b_e480;
const COUNT_ROWS: usize = 0x0239_e0a0;
const SET_ROWS: usize = 0x0230_f020;
const TELL_ROWS: usize = 0x05a0_eca0;
const ASK: usize = 0x0235_9940;
const PLAY_SOUND: usize = 0x01d2_8d60;
const SET_VISIBLE: usize = 0x00b8_44a0;
const CALLED: [usize; 14] = [
    CLEAR_TABS,
    SCREENS,
    SET_TAB_PLACE,
    ADD_TAB,
    SELECT_TAB,
    READ_ABOUT,
    SECTION,
    GROW,
    COUNT_ROWS,
    SET_ROWS,
    TELL_ROWS,
    ASK,
    PLAY_SOUND,
    SET_VISIBLE,
];
/// Data: the pointer to what shows the title's questions, and its sounds.
const QUESTIONS: usize = 0x09e2_4df8;
const SOUNDS: usize = 0x0ab4_3450;
/// The table of the title's own row of named values: a check of [`item`]'s layout.
const CHOICE_TABLE: u32 = 0x061c_60a0;
/// The table of a part of the screen that shows a text, and in it the function
/// that gives its text to [`APPLY_TEXT`]: a check of both.
const TEXT_TABLE: u32 = 0x061a_2c90;
const TEXT_SHOWN: u32 = 38 * 8;
const SHOWS_TEXT: u32 = 0x007b_ed20;
const APPLY_TEXT: u32 = 0x01f6_9aa0;

/// The member a tab's place is kept in, and the list with rows and sections.
const TAB_PLACE: u32 = 0xb565_da65;
const LIST: u32 = 0xe4df_46d5;
/// A question's look, and its two answers.
const DARK: u32 = 0x9e28_94f1;
const YES: u32 = 0xbecd_815a;
/// The page's heading.
const HEADING: u32 = 0x7021_d371;

/// The events: our row's, the one that opens Settings, the one that closes
/// the pause menu, and ours for the press of a row (its place in the tab added).
const ROW_EVENT: u32 = title_hash("to_vectra_menu");
const SETTINGS_EVENT: u32 = title_hash("to_settings");
const CLOSE_EVENT: u32 = 0xde14_2807;
const PRESS_EVENT: u32 = 0x5646_0000;
/// What a step of the menu's flow found, and where in the step it is written.
const FOUND_NOT: u32 = 0xff42_0245;
const FOUND: usize = 0x18;
/// The tabs' numbers: this and the tab's place.
const TAB: u32 = 0x5647_0001;

/// The title's function at `$at`, of this signature.
macro_rules! title {
    ($at:expr, fn($($arg:ty),*) $(-> $out:ty)?) => {
        std::mem::transmute::<usize, unsafe extern "system" fn($($arg),*) $(-> $out)?>(BASE.load(Ordering::Acquire) + $at)
    };
}

/// The function a detour displaced, of this signature.
macro_rules! original {
    ($slot:expr, fn($($arg:ty),*) $(-> $out:ty)?) => {
        std::mem::transmute::<usize, unsafe extern "system" fn($($arg),*) $(-> $out)?>($slot.load(Ordering::Acquire))
    };
}

static RAISED: AtomicUsize = AtomicUsize::new(0);
static TABS_MADE: AtomicUsize = AtomicUsize::new(0);
static TAB_FILLED: AtomicUsize = AtomicUsize::new(0);
static UPDATED: AtomicUsize = AtomicUsize::new(0);
static LEFT: AtomicUsize = AtomicUsize::new(0);
static ANSWERED: AtomicUsize = AtomicUsize::new(0);
static RESTORES: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];
static APPLIED: AtomicUsize = AtomicUsize::new(0);
static GIVES_BACK: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static LOOKS_CHANGED: AtomicUsize = AtomicUsize::new(0);

/// What is detoured: where, its whole first instructions, ours, the original's place.
fn detours() -> [(u32, &'static [u8], usize, &'static AtomicUsize); 16] {
    [
        (
            APPLY_TEXT,
            &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28],
            applied as *const () as usize,
            &APPLIED,
        ),
        (
            0x0404_3390,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
            raised as *const () as usize,
            &RAISED,
        ),
        (
            0x023a_5590,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x58],
            make_tabs as *const () as usize,
            &TABS_MADE,
        ),
        (
            0x0239_d470,
            &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
            fill_tab as *const () as usize,
            &TAB_FILLED,
        ),
        (
            0x0235_0ff0,
            &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48],
            updated as *const () as usize,
            &UPDATED,
        ),
        (
            0x0235_0ec0,
            &[0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce],
            left as *const () as usize,
            &LEFT,
        ),
        (
            0x0235_8620,
            &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
            answered as *const () as usize,
            &ANSWERED,
        ),
        // The title's ways back to a default: the row's, then all of them.
        (
            0x023a_70b0,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x58],
            restore::<0> as *const () as usize,
            &RESTORES[0],
        ),
        (
            0x023a_d1c0,
            &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30],
            restore::<1> as *const () as usize,
            &RESTORES[1],
        ),
        (
            0x023a_ccd0,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
            restore::<2> as *const () as usize,
            &RESTORES[2],
        ),
        (
            0x023a_6f10,
            &[0x56, 0x48, 0x83, 0xec, 0x50],
            restore::<3> as *const () as usize,
            &RESTORES[3],
        ),
        (
            0x0239_9be0,
            &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53],
            restore::<4> as *const () as usize,
            &RESTORES[4],
        ),
        (
            0x0239_ab60,
            &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53],
            restore::<5> as *const () as usize,
            &RESTORES[5],
        ),
        // The page's own copies of the title's settings given to its settings
        // manager: the one worked on, then the one from the page's opening.
        (
            0x023a_5a50,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
            give_back::<0> as *const () as usize,
            &GIVES_BACK[0],
        ),
        (
            0x023a_7180,
            &[0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x71, 0x10],
            give_back::<1> as *const () as usize,
            &GIVES_BACK[1],
        ),
        // The step that has the title ask, where the page is left, whether to
        // keep what was changed.
        (
            0x027d_98d0,
            &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
            look_changed as *const () as usize,
            &LOOKS_CHANGED,
        ),
    ]
}

/// Every place is as it is known: the page can be used.
static READY: AtomicBool = AtomicBool::new(false);
/// The title's Settings page is open for us.
static OURS: AtomicBool = AtomicBool::new(false);
/// The title closes the page that was ours.
static LEAVING: AtomicBool = AtomicBool::new(false);

/// Prepares the page. An error leaves the title as it was, or, past the
/// check, with detours that only pass on.
///
/// # Safety
///
/// The image must be the mapped, relocated Series 1.0.2.1 build, and no
/// title thread may run until this returns.
pub(super) unsafe fn install(image: &LoadedImage) -> Result<(), &'static str> {
    for rva in CALLED.into_iter().chain(item::used()) {
        image
            .code_address(rva as u32)
            .map_err(|_| "invalid function")?;
    }
    let choice = image
        .code_address(item::CHOICE_TYPE as u32)
        .map_err(|_| "invalid function")?;
    // SAFETY: the pointer is in the image's data, which nothing changes now.
    if unsafe { image.read_pointer(CHOICE_TABLE + 0x10) }.ok() != Some(choice) {
        return Err("another row of named values");
    }
    let shows = image
        .code_address(SHOWS_TEXT)
        .map_err(|_| "invalid function")?;
    // SAFETY: as above.
    if unsafe { image.read_pointer(TEXT_TABLE + TEXT_SHOWN) }.ok() != Some(shows) {
        return Err("another part that shows a text");
    }
    for (rva, starts, ..) in detours() {
        let at = image.code_address(rva).map_err(|_| "invalid function")?;
        // SAFETY: mapped code, by contract.
        if unsafe { std::slice::from_raw_parts(at as *const u8, starts.len()) } != starts {
            return Err("other code");
        }
    }
    BASE.store(image.base(), Ordering::Release);
    for (rva, starts, ours, original) in detours() {
        let at = image.code_address(rva).map_err(|_| "invalid function")?;
        // SAFETY: the title is stopped, and the displaced bytes are whole
        // instructions that hold no address.
        unsafe { detour(at, starts, &[], ours, original) }
            .map_err(|_| "failed to hook a function")?;
    }
    READY.store(true, Ordering::Release);
    Ok(())
}

/// Whether the title's Settings page is open for us.
pub(super) fn ours() -> bool {
    OURS.load(Ordering::Acquire)
}

// --------------------------------------------------------- tabs and rows

/// A tab: its name, and its rows under their headings. A heading is a message
/// key, or a name that is the same in every language.
type Tab = (&'static str, &'static [(&'static str, &'static [Id])]);

const TABS: &[Tab] = &[
    (
        "vectra.tab.general",
        &[
            ("vectra.group.game", &[Id::Opt("language"), Id::Console]),
            (
                "vectra.group.settings",
                &[Id::Recommend, Id::Export, Id::Import, Id::Restart],
            ),
        ],
    ),
    (
        "vectra.tab.video",
        &[
            (
                "vectra.group.screen",
                &[
                    Id::Start("display_mode"),
                    Id::Opt("resolution"),
                    Id::Opt("frame_rate"),
                    Id::Start("stretch"),
                ],
            ),
            (
                "HDR",
                &[
                    Id::Opt("hdr"),
                    Id::Opt("hdr_paper_white"),
                    Id::Opt("hdr_peak_nits"),
                ],
            ),
            (
                "vectra.group.image",
                &[
                    Id::Opt("gamma"),
                    Id::Opt("exposure"),
                    Id::Opt("motion_blur"),
                    Id::Opt("motion_blur_scale"),
                    Id::Opt("vignette"),
                    Id::Opt("film_grain"),
                    Id::Opt("lens_flares"),
                ],
            ),
            (
                "vectra.group.camera",
                &[Id::Opt("first_person"), Id::FovFoot, Id::FovVehicle],
            ),
        ],
    ),
    (
        "vectra.tab.performance",
        &[
            (
                "vectra.group.image",
                &[
                    Id::Opt("upscaler"),
                    Id::Opt("upscaler_mode"),
                    Id::Opt("upscaler_sharpening"),
                    Id::Opt("scaling_mode"),
                    Id::Opt("texture_detail"),
                ],
            ),
            (
                "vectra.group.frames",
                &[
                    Id::Opt("frame_generation"),
                    Id::Opt("frame_generator"),
                    Id::Opt("limiter_mode"),
                ],
            ),
            (
                "vectra.group.latency",
                &[Id::Opt("reflex"), Id::Opt("antilag2")],
            ),
        ],
    ),
    (
        "vectra.tab.controls",
        &[
            (
                "vectra.group.mouse",
                &[
                    Id::Start("controls"),
                    Id::Start("prompts"),
                    Id::Start("sensitivity"),
                    Id::Start("invert_y"),
                    Id::Start("wheel_invert"),
                    Id::Start("vehicle_auto_center"),
                    Id::KeyboardDriving,
                ],
            ),
            (
                "DualSense",
                &[
                    Id::Triggers,
                    Id::Haptics,
                    Id::Start("haptics_gain"),
                    Id::Start("ds_lightbar"),
                ],
            ),
        ],
    ),
    // (And every key, `groups`.)
    (KEYS, &[(KEYS, &[Id::Profile])]),
    (
        "vectra.tab.interface",
        &[
            ("HUD", &[Id::Opt("hud_scale"), Id::Opt("hud_placement")]),
            (
                "vectra.tab.performance",
                &[
                    Id::Panel,
                    Id::Start("panel_corner"),
                    Id::Start("panel_scale"),
                    Id::Start("panel_opacity"),
                    Id::Start("panel_color"),
                ],
            ),
        ],
    ),
    (
        "vectra.tab.benchmark",
        &[("vectra.tab.benchmark", &[Id::BenchRun, Id::BenchRecord])],
    ),
    (
        "vectra.tab.advanced",
        &[
            (
                "vectra.group.quality",
                &[
                    Id::Opt("visual_quality"),
                    Id::Opt("global_illumination_quality"),
                    Id::Opt("reflection_quality"),
                    Id::Opt("ray_regeneration"),
                    Id::Opt("mirror_quality"),
                    Id::Opt("directional_shadow_quality"),
                    Id::Opt("local_shadow_quality"),
                    Id::Opt("rt_directional_shadows"),
                    Id::Opt("rt_local_shadows"),
                    Id::Opt("particle_quality"),
                    Id::Opt("tree_quality"),
                    Id::Opt("object_detail_distance"),
                    Id::Opt("weather_fix"),
                ],
            ),
            (
                "vectra.group.memory",
                &[
                    Id::Start("stream_budget"),
                    Id::Start("card_budget"),
                    Id::Heap,
                ],
            ),
            (
                "NVIDIA",
                &[
                    Id::Opt("nvapi_cvv"),
                    Id::Start("fg_backend"),
                    Id::Start("mfg_unlocker"),
                ],
            ),
        ],
    ),
];
const KEYS: &str = "vectra.keys.name";

/// A tab's rows, by heading.
fn groups(tab: usize) -> Vec<(&'static str, Vec<Id>)> {
    let (name, groups) = TABS[tab];
    let mut groups: Vec<_> = groups
        .iter()
        .map(|&(heading, ids)| (heading, ids.to_vec()))
        .collect();
    if name == KEYS {
        groups[0].1.extend((0..mouse::CONTROLS.len()).map(Id::Bind));
    }
    groups
}

/// A row as the title has it.
struct Line {
    id: Id,
    item: usize,
    want: Want,
    /// The row's value at each place of the title's: those this PC can have.
    places: Vec<usize>,
    /// The name of the value at each of those places.
    values: Vec<&'static CStr>,
}

struct Page {
    /// The tab open now.
    tab: Option<usize>,
    lines: Vec<Line>,
    /// What the last press or change has to say, under the row it was on.
    note: Option<(Id, String)>,
    /// The row that had the focus at the last look.
    focus: usize,
}

static PAGE: Mutex<Page> = Mutex::new(Page {
    tab: None,
    lines: Vec::new(),
    note: None,
    focus: 0,
});

/// Never held over a call of the title's, which may call back.
fn page() -> MutexGuard<'static, Page> {
    PAGE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The title's rows of the open tab.
fn items() -> Vec<(usize, Shape)> {
    page()
        .lines
        .iter()
        .map(|l| (l.item, l.want.shape))
        .collect()
}

fn t(key: &str) -> &str {
    vectraseco_core::i18n::text(key)
}

/// The places of a row's values that can be chosen, and the one it has.
fn places(row: &Row) -> Vec<usize> {
    (0..row.values.len())
        .filter(|&k| row.at == Some(k) || !row.is_blocked(k))
        .collect()
}

/// What is said of a row beside the list.
fn explained(row: &Row, note: Option<&str>, waiting: bool) -> String {
    if waiting {
        return t("vectra.note.press_key").to_owned();
    }
    let mut said: Vec<String> = note.map(str::to_owned).into_iter().collect();
    said.push(row.about.clone());
    // (Also said here, should the list show no more than a number.)
    if matches!(row.kind, Kind::List | Kind::Bar)
        && let Some(now) = row.at.and_then(|at| row.values.get(at))
    {
        said.push(vectraseco_core::i18n::format("vectra.now_is", &[&now]));
    }
    if row.locked {
        return said.join("\n");
    }
    if matches!(row.id, Id::BenchRun | Id::BenchRecord) {
        said.push(bench::summary());
        said.extend(bench::last());
    }
    if let Some(default) = row.default.and_then(|d| row.values.get(d)) {
        said.push(vectraseco_core::i18n::format(
            "vectra.default_is",
            &[&default],
        ));
    }
    if row.unavailable {
        said.push(t("vectra.note.unavailable").to_owned());
    } else {
        let not_here: Vec<&str> = (0..row.values.len())
            .filter(|&k| row.is_blocked(k))
            .map(|k| row.values[k].as_str())
            .collect();
        if !not_here.is_empty() {
            said.push(vectraseco_core::i18n::format(
                "vectra.note.not_here",
                &[&not_here.join(", ")],
            ));
        }
    }
    if row.restarts {
        said.push(t("vectra.note.restarts").to_owned());
    }
    said.join("\n")
}

/// A row as the title is to show it.
fn wanted(row: &Row, note: Option<&str>, waiting: bool) -> (Want, Vec<usize>) {
    let mut places = places(row);
    let pressed = matches!(row.kind, Kind::Button | Kind::Key);
    // (A value that is none of those offered has a place of its own.)
    let none = row.at.is_none() && !pressed;
    if none {
        places.insert(0, usize::MAX);
    }
    let at = if none {
        0
    } else {
        places.iter().position(|&k| Some(k) == row.at).unwrap_or(0)
    };
    let usable = pressed || (!row.locked && places.len() > 1);
    let shape = match row.kind {
        Kind::Button => Shape::Press,
        Kind::Switch if places == [0, 1] => Shape::Switch,
        _ => Shape::Choice,
    };
    let text = match row.kind {
        Kind::Key if waiting => "…",
        _ => places
            .get(at)
            .and_then(|&k| row.values.get(k))
            .map_or("–", String::as_str),
    };
    let reason = match () {
        () if usable => 0,
        () if row.locked => words::number(t("vectra.note.locked")),
        () => words::number(t("vectra.note.unavailable")),
    };
    let want = Want {
        shape,
        name: words::number(&row.name),
        about: words::number(&explained(row, note, waiting)),
        reason,
        usable,
        lit: usable && !row.dim,
        text: if shape == Shape::Choice {
            words::number(text)
        } else {
            0
        },
        at: at as i32,
        last: places.len().saturating_sub(1) as i32,
    };
    (want, places)
}

/// A row as it stands: what it is, what to show and its values' places and
/// names.
type Read = (Id, Want, Vec<usize>, Vec<&'static CStr>);

/// The names a choice shows in place of its values' numbers.
fn value_names(row: &Row, want: &Want, places: &[usize]) -> Vec<&'static CStr> {
    let name = |number: u32| words::find(number).unwrap_or(c"");
    match row.kind {
        _ if want.shape != Shape::Choice => Vec::new(),
        // (A key's row has one place, which shows the key or the wait.)
        Kind::Key => vec![name(want.text)],
        _ => places
            .iter()
            .map(|&k| name(words::number(row.values.get(k).map_or("–", String::as_str))))
            .collect(),
    }
}

/// The rows of a tab as they stand, by heading.
fn read(
    s: &State,
    tab: usize,
    note: Option<&(Id, String)>,
    focus: Option<Id>,
) -> Vec<(&'static str, Vec<Read>)> {
    let here = Here::read(s);
    let waiting = s.menu.rebinding().then_some(focus).flatten();
    groups(tab)
        .into_iter()
        .map(|(heading, ids)| {
            let rows = rows::of_ids(s, &here, &ids);
            let made = rows.iter().map(|row| {
                let note = note.filter(|n| n.0 == row.id).map(|n| n.1.as_str());
                let (want, places) = wanted(row, note, waiting == Some(row.id));
                let values = value_names(row, &want, &places);
                (row.id, want, places, values)
            });
            (heading, made.collect())
        })
        .collect()
}

/// A text of ours, or the page's heading while it is ours.
pub(super) fn text(number: u32) -> Option<*const c_char> {
    let text: &CStr = match words::find(number) {
        Some(text) => text,
        None if number == HEADING && ours() => LABEL,
        None => return None,
    };
    Some(text.as_ptr())
}

// ------------------------------------------------- the title's calls to us

/// The pause menu's flow, as it raised our row's event.
static FLOW: AtomicUsize = AtomicUsize::new(0);
/// When the title last looked at the page: one that it no longer does takes
/// no press, however it was left.
static LOOKED: Mutex<Option<Instant>> = Mutex::new(None);
const LOOKS_WITHIN: Duration = Duration::from_millis(500);

fn looked() -> MutexGuard<'static, Option<Instant>> {
    LOOKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Set while the title answers to the event we hand on.
static OPENING: AtomicBool = AtomicBool::new(false);
/// Something the rows show may have changed.
static STALE: AtomicBool = AtomicBool::new(false);
/// The row with the focus takes a press, and it was pressed.
static TAKES_PRESS: AtomicBool = AtomicBool::new(false);
static PRESSED: AtomicBool = AtomicBool::new(false);
/// A default was asked for: that of the row, or every one.
static RESTORE: AtomicU32 = AtomicU32::new(0);
const RESTORE_ROW: u32 = 1;
const RESTORE_ALL: u32 = 2;

/// Something the page shows may have changed: it is read again.
pub(in super::super) fn stale() {
    STALE.store(true, Ordering::Release);
}

/// Takes a press of the confirm button that is for a row of ours, which the
/// title has no answer to; it is then not to see it. Called by the input.
pub(in super::super) fn takes_press() -> bool {
    let takes = ours()
        && TAKES_PRESS.load(Ordering::Acquire)
        && ASKED.load(Ordering::Acquire) == 0
        && looked().is_some_and(|at| at.elapsed() < LOOKS_WITHIN);
    if takes {
        PRESSED.store(true, Ordering::Release);
    }
    takes
}

/// An event raised in a flow of the title's; whether something answered to it.
unsafe extern "system" fn raised(flow: usize, event: u32) -> u8 {
    // SAFETY: the function the detour displaced, called as the title would.
    let pass = |event: u32| unsafe { original!(RAISED, fn(usize, u32) -> u8)(flow, event) };
    if event == ROW_EVENT && READY.load(Ordering::Acquire) {
        FLOW.store(flow, Ordering::Release);
        entered();
        OPENING.store(true, Ordering::Release);
        let took = pass(SETTINGS_EVENT);
        OPENING.store(false, Ordering::Release);
        if took != 0 {
            menu::ask_no_more();
            tracing::info!("pause menu: the Vectra page is opened");
            return took;
        }
        OURS.store(false, Ordering::Release);
        tracing::warn!("pause menu: the title's Settings page did not open; the drawn menu does");
    } else if event == SETTINGS_EVENT && !OPENING.load(Ordering::Acquire) {
        // Its own row: the page is the title's, whatever became of ours.
        OURS.store(false, Ordering::Release);
    } else if event & 0xffff_0000 == PRESS_EVENT && ours() {
        PRESSED.store(true, Ordering::Release);
        return 1;
    }
    pass(event)
}

fn entered() {
    clear();
    if let Some(s) = state().as_mut() {
        s.menu.note = None;
    }
    OURS.store(true, Ordering::Release);
}

/// Forgets the rows, which are the title's to free, and what was asked for.
fn clear() {
    let mut page = page();
    page.tab = None;
    page.lines.clear();
    page.note = None;
    page.focus = 0;
    drop(page);
    let shown = screen().clear();
    set_visible(&shown, true);
    for flag in [&STALE, &TAKES_PRESS, &PRESSED] {
        flag.store(false, Ordering::Release);
    }
    RESTORE.store(0, Ordering::Release);
    ANSWER.store(0, Ordering::Release);
    ASKED.store(0, Ordering::Release);
}

/// The title fills its row of tabs.
unsafe extern "system" fn make_tabs(data: usize) {
    if !ours() {
        // SAFETY: the function the detour displaced, called as the title would.
        return unsafe { original!(TABS_MADE, fn(usize))(data) };
    }
    // SAFETY: the calls the title's own function begins with, with the
    // members of the live page it passes, then one for each tab of ours.
    unsafe {
        title!(CLEAR_TABS, fn(usize))(data + 0xed8);
        let screens = title!(SCREENS, fn() -> usize)();
        title!(SET_TAB_PLACE, fn(usize, i32, usize, usize, *const u32))(
            data + 0x1b6c,
            -1,
            screens,
            data + 0xe00,
            &TAB_PLACE,
        );
        for (k, (name, _)) in TABS.iter().enumerate() {
            let (tab, name) = (TAB + k as u32, words::number(t(name)));
            title!(ADD_TAB, fn(usize, *const u32, u32, u32, u32))(data, &tab, name, name, LIST);
        }
    }
}

#[repr(C)]
struct Section {
    room: u32,
    count: u32,
    rows: *mut usize,
    name: u32,
    order: u32,
    seen: u8,
    _pad: [u8; 7],
}

/// The title fills the list of a tab.
unsafe extern "system" fn fill_tab(list: usize, tab: *const u32) {
    // SAFETY: the function the detour displaced, called as the title would.
    let pass = |tab: *const u32| unsafe { original!(TAB_FILLED, fn(usize, *const u32))(list, tab) };
    if !ours() {
        return pass(tab);
    }
    // SAFETY: the title passes a tab's number, or nothing.
    let number = if tab.is_null() { 0 } else { unsafe { *tab } };
    let same = {
        let mut page = page();
        let now = number
            .checked_sub(TAB)
            .map(|k| k as usize)
            .filter(|&k| k < TABS.len());
        page.lines.clear();
        page.note = None;
        page.focus = 0;
        std::mem::replace(&mut page.tab, now) == now
    };
    if !same {
        let shown = screen().clear_values();
        set_visible(&shown, true);
    }
    // For no tab the title frees the rows there are and adds none.
    pass(&0);
    let Some(k) = number
        .checked_sub(TAB)
        .map(|k| k as usize)
        .filter(|&k| k < TABS.len())
    else {
        return;
    };
    let Some(made) = state().as_ref().map(|s| read(s, k, None, None)) else {
        return;
    };
    // SAFETY: the title's functions as its own filling of a tab calls them,
    // on the live list it passes. The rows are given to it.
    unsafe {
        ((list + 0x22c) as *mut u32).write_volatile(number);
        for (g, (heading, rows)) in made.into_iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            let key = [words::number(t(heading)), 100 - g as u32];
            let section =
                title!(SECTION, fn(usize, *const u32) -> *mut Section)(list, key.as_ptr());
            for (n, (id, want, places, values)) in rows.into_iter().enumerate() {
                let action = PRESS_EVENT | page().lines.len() as u32;
                let item = item::make(&want, action, 1000 - n as u32);
                page().lines.push(Line {
                    id,
                    item,
                    want,
                    places,
                    values,
                });
                let count = (*section).count;
                if count >= (*section).room {
                    title!(GROW, fn(*mut Section, u32))(section, count + (count / 2).max(1));
                }
                if (*section).rows.is_null() || count >= (*section).room {
                    // No room was made: the row is never the title's, and stays unused.
                    page().lines.pop();
                    continue;
                }
                (*section).rows.add(count as usize).write(item);
                (*section).count = count + 1;
            }
        }
        let mut seen = 0u32;
        let all = title!(COUNT_ROWS, fn(usize, *mut u32) -> u32)(list, &mut seen);
        title!(SET_ROWS, fn(usize, u32))(list, if all >= 2 { all - 1 } else { all });
        title!(TELL_ROWS, fn(usize, u32, u32))(list + 0x228, seen, 0);
    }
    if !same {
        SETTLED.store(0, Ordering::Release);
    }
    SINCE_MOVED.store(0, Ordering::Release);
}

/// Looks at the page since its tab was opened.
static SETTLED: AtomicU32 = AtomicU32::new(0);

/// The title's own look at its page, once for each picture.
unsafe extern "system" fn updated(program: usize) {
    // SAFETY: the function the detour displaced, called as the title would.
    unsafe { original!(UPDATED, fn(usize))(program) };
    if !ours() {
        return;
    }
    *looked() = Some(Instant::now());
    let data = program + DATA;
    // SAFETY: members of the live page the title passes.
    let (focus, phase) = unsafe {
        (
            *((data + FOCUS) as *const u32) as usize,
            *((program + PHASE) as *const u8),
        )
    };
    let line = {
        let mut page = page();
        if std::mem::replace(&mut page.focus, focus) != focus {
            // The list moves, and uses its parts again for other rows.
            SINCE_MOVED.store(0, Ordering::Release);
            if page.note.take().is_some() {
                stale();
            }
        }
        page.lines.get(focus).map(|l| (l.id, l.want))
    };
    let pressed = line.filter(|(id, want)| {
        want.usable && (want.shape == Shape::Press || matches!(id, Id::Bind(_)))
    });
    TAKES_PRESS.store(pressed.is_some() && phase == WORKED, Ordering::Release);
    match ANSWER.swap(0, Ordering::AcqRel) {
        0 => {}
        answer => settle(answer == 1),
    }
    match RESTORE.swap(0, Ordering::AcqRel) {
        RESTORE_ROW => {
            if let Some((id, _)) = line {
                with_row(id, rows::reset);
            }
        }
        RESTORE_ALL => ask_restore(),
        _ => {}
    }
    if PRESSED.swap(false, Ordering::AcqRel)
        && let Some((id, _)) = pressed
    {
        click();
        press(id);
    }
    if STALE.swap(false, Ordering::AcqRel) {
        // SAFETY: on the title's interface thread, with its live page.
        unsafe { refresh(data) };
    }
    name_values();
    if SETTLED.fetch_add(1, Ordering::Relaxed) == 60 {
        say_shown();
    }
}

/// For the log: how many rows of each shape the title shows of the open tab.
fn say_shown() {
    let items = items();
    let count = |shape: Shape| {
        let all: Vec<_> = items.iter().filter(|i| i.1 == shape).collect();
        // SAFETY: the rows of the open tab, on the title's interface thread.
        format!(
            "{} of {}",
            all.iter()
                .filter(|i| unsafe { item::is_shown(i.0, shape) })
                .count(),
            all.len()
        )
    };
    let tab = page().tab.map_or("", |k| TABS[k].0);
    let (names, values) = screen().counts();
    tracing::info!(
        tab,
        switches = count(Shape::Switch),
        choices = count(Shape::Choice),
        names,
        values,
        "Vectra page: rows shown"
    );
}

// ------------------------------------------------- the names of the values

/// The parts of the screen that show our rows. Never held over a call of the
/// title's.
static SCREEN: Mutex<names::Screen> = Mutex::new(names::Screen::new());

fn screen() -> MutexGuard<'static, names::Screen> {
    SCREEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Looks at the page since its list last changed or moved.
static SINCE_MOVED: AtomicU32 = AtomicU32::new(0);
/// A value is being written again: the change is ours, not the player's.
static WRITING: AtomicBool = AtomicBool::new(false);

/// The title's memory, read so that a wrong address is no fault.
struct Live;

impl names::Memory for Live {
    fn pointer(&self, at: usize) -> Option<usize> {
        super::icon::peek(at)
    }
    fn number(&self, at: usize) -> Option<u32> {
        super::icon::peek(at)
    }
    fn is_text(&self, node: usize) -> bool {
        self.pointer(node) == Some(BASE.load(Ordering::Acquire) + TEXT_TABLE as usize)
    }
}

/// The title gives a part of its screen the text it is to show.
unsafe extern "system" fn applied(node: usize, context: usize, text: *const c_char, flag: u32) {
    let name = if ours() && !text.is_null() {
        // SAFETY: the title passes a text that ends.
        let text = unsafe { CStr::from_ptr(text) };
        named(node, text)
    } else {
        None
    };
    // SAFETY: the function the detour displaced, called as the title would,
    // with its own text or one of ours, which is kept for the whole run.
    unsafe {
        original!(APPLIED, fn(usize, usize, *const c_char, u32))(
            node,
            context,
            name.map_or(text, CStr::as_ptr),
            flag,
        )
    }
}

/// What to write in place of `text` on `node`, where it is a value's number.
fn named(node: usize, text: &CStr) -> Option<&'static CStr> {
    // (Never waited for: the title may write a text inside a call of ours.)
    let page = PAGE.try_lock().ok()?;
    let mut screen = SCREEN.try_lock().ok()?;
    let rows: Vec<&'static CStr> = page
        .lines
        .iter()
        .map(|l| words::find(l.want.name).unwrap_or(c""))
        .collect();
    screen.write(&Live, node, text, &rows, |line, place| {
        page.lines.get(line)?.values.get(place).copied()
    })
}

/// Shows or hides parts of the screen that show a text.
fn set_visible(parts: &[usize], visible: bool) {
    for &node in parts {
        // (What was there may since be something else.)
        if names::Memory::is_text(&Live, node) {
            // SAFETY: the title's setter, with a live part that shows a text,
            // on its interface thread. It does nothing where nothing changes.
            unsafe { title!(SET_VISIBLE, fn(usize, u8))(node, visible.into()) };
        }
    }
}

/// Once for each picture: has the title write again the values it has not
/// written by name, and hides what stands beside those it has.
fn name_values() {
    // A part that had the same number is not written again by itself, and the
    // parts have no size at the first looks.
    if matches!(SINCE_MOVED.fetch_add(1, Ordering::Relaxed), 4 | 16 | 45) {
        let missing: Vec<usize> = {
            let page = page();
            let screen = screen();
            page.lines
                .iter()
                .filter(|l| l.want.shape == Shape::Choice)
                .filter(|l| {
                    let row = words::find(l.want.name).unwrap_or(c"");
                    usize::try_from(l.want.at)
                        .ok()
                        .and_then(|at| l.values.get(at))
                        .is_some_and(|value| !screen.has(row, value))
                })
                .map(|l| l.item)
                .collect()
        };
        WRITING.store(true, Ordering::Release);
        for item in missing {
            // SAFETY: the choices of the open tab, on the interface thread.
            unsafe { item::write_again(item) };
        }
        WRITING.store(false, Ordering::Release);
    }
    let (hide, show) = screen().totals(&Live);
    set_visible(&show, true);
    set_visible(&hide, false);
}

/// Shows the open tab's rows as they stand now.
///
/// # Safety
///
/// On the title's interface thread, with its live page's data.
unsafe fn refresh(data: usize) {
    let (tab, note, focus) = {
        let page = page();
        let Some(tab) = page.tab else { return };
        (
            tab,
            page.note.clone(),
            page.lines.get(page.focus).map(|l| l.id),
        )
    };
    let (made, note) = {
        let mut guard = state();
        let Some(s) = guard.as_mut() else { return };
        // (What a change has to say belongs to the row it was made on.)
        let note = focus.zip(s.menu.note.take()).or(note);
        (read(s, tab, note.as_ref(), focus), note)
    };
    let made: Vec<_> = made.into_iter().flat_map(|g| g.1).collect();
    let mut updates = Vec::new();
    let mut reread = false;
    let same = {
        let mut page = page();
        page.note = note;
        let focus = page.focus;
        let same =
            page.lines.len() == made.len()
                && page.lines.iter().zip(&made).all(|(l, m)| {
                    l.id == m.0 && l.want.shape == m.1.shape && l.want.name == m.1.name
                });
        if same {
            for (n, (line, (_, want, places, values))) in
                page.lines.iter_mut().zip(made).enumerate()
            {
                line.places = places;
                line.values = values;
                // (A choice's value is the title's to change too: always told.)
                let before = std::mem::replace(&mut line.want, want);
                reread |= n == focus
                    && (before.about, before.reason, before.usable)
                        != (want.about, want.reason, want.usable);
                updates.push((line.item, want, PRESS_EVENT | n as u32));
            }
        }
        same
    };
    // SAFETY: by contract; the lines are the open tab's, whose rows the title
    // frees only through [`fill_tab`] and [`left`], on this thread.
    unsafe {
        if !same {
            title!(SELECT_TAB, fn(usize))(data);
            return;
        }
        for (item, want, action) in updates {
            item::update(item, &want, action);
        }
        if reread {
            title!(READ_ABOUT, fn(usize))(data);
        }
    }
}

/// The player gave the row `item` the value at the title's place `to`.
fn changed(item: usize, to: i32) {
    if !ours() || WRITING.load(Ordering::Acquire) {
        return;
    }
    stale();
    let line = {
        let page = page();
        let line = page.lines.iter().find(|l| l.item == item);
        line.and_then(|l| Some((l.id, *l.places.get(usize::try_from(to).ok()?)?)))
    };
    if let Some((id, place)) = line.filter(|l| l.1 != usize::MAX && !matches!(l.0, Id::Bind(_))) {
        with_row(id, |s, row| rows::set(s, row, place));
    }
}

/// Does something with a row as it stands, and shows what came of it.
fn with_row(id: Id, act: impl FnOnce(&mut State, &Row)) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let here = Here::read(s);
    if let Some(row) = rows::of_ids(s, &here, &[id]).first() {
        act(s, row);
    }
    stale();
}

/// The page is left.
unsafe extern "system" fn left(program: usize) {
    let was_ours = OURS.swap(false, Ordering::AcqRel);
    if was_ours {
        clear();
        if let Some(s) = state().as_mut() {
            menu::page_left(s);
        }
        tracing::info!("pause menu: the Vectra page is left");
    }
    LEAVING.store(was_ours, Ordering::Release);
    // SAFETY: the function the detour displaced, called as the title would.
    unsafe { original!(LEFT, fn(usize))(program) };
    LEAVING.store(false, Ordering::Release);
}

/// The menu's flow looks whether a setting was changed on the page that is
/// left, and by what is found goes on to a question or out. Our rows act at
/// once and are in our file, so on our page there is nothing to ask: the
/// question would promise to undo what [`give_back`] keeps.
unsafe extern "system" fn look_changed(step: usize) {
    // SAFETY: the function the detour displaced, called as the title would.
    unsafe { original!(LOOKS_CHANGED, fn(usize))(step) };
    if ours() {
        // SAFETY: the live step the title passes, whose result it just wrote.
        unsafe { ((step + FOUND) as *mut u32).write(FOUND_NOT) };
    }
}

/// The page gives the title's settings manager one of its two copies of the
/// settings, where it is left or a question of its own is answered. Both are
/// from the page's opening while it is ours, as no row of the title's was
/// there to change them: they would undo what our rows changed since, which
/// is in force and in the file, by one more frame reset.
unsafe extern "system" fn give_back<const N: usize>(data: usize) {
    if ours() || LEAVING.load(Ordering::Acquire) {
        tracing::info!(
            leaving = LEAVING.load(Ordering::Acquire),
            copy = ["worked on", "from the opening"][N],
            "Vectra page: the title's older settings are not put back"
        );
        return;
    }
    // SAFETY: the function the detour displaced, called as the title would.
    unsafe { original!(GIVES_BACK[N], fn(usize))(data) };
}

/// The title puts settings of its own back to their defaults, which it is not
/// to do from our page: our rows are what the player means.
unsafe extern "system" fn restore<const N: usize>(what: usize) {
    if !ours() {
        // SAFETY: the function the detour displaced, called as the title would.
        return unsafe { original!(RESTORES[N], fn(usize))(what) };
    }
    match N {
        0 => RESTORE.store(RESTORE_ROW, Ordering::Release),
        // (One setting of the title's, whose number means nothing here.)
        5 => {}
        _ => RESTORE.store(RESTORE_ALL, Ordering::Release),
    }
}

// ------------------------------------------------------------ the presses

/// The title's sound of a press, which it does not play for one it never saw.
fn click() {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's function with the arguments its pause menu gives
    // it, on its interface thread.
    unsafe {
        title!(PLAY_SOUND, fn(usize, u32, u32, u32, u8, f32) -> usize)(
            base + SOUNDS,
            0x5daf_dc72,
            0xa200_24d0,
            0,
            0,
            6.0,
        );
    }
}

fn press(id: Id) {
    stale();
    if matches!(id, Id::BenchRun | Id::BenchRecord) {
        match bench::act(id == Id::BenchRecord) {
            Ok(()) => bench::leave_pause(close_pause()),
            Err(why) => say(why),
        }
        return;
    }
    let question = {
        let mut guard = state();
        let Some(s) = guard.as_mut() else { return };
        match id {
            Id::Bind(i) => {
                menu::start_rebind(s, i);
                None
            }
            Id::Export => {
                s.menu.note = Some(share::export(s));
                None
            }
            Id::Import => {
                s.menu.note = Some(share::start_import(s));
                None
            }
            Id::Restart => Some(Question::Restart),
            Id::Recommend => {
                recommend::open(s, false);
                match s.menu.review.as_ref().map(recommend::Review::brief) {
                    Some((text, true)) => Some(Question::Recommend(text)),
                    // Nothing to apply: only said.
                    Some((text, false)) => {
                        s.menu.review = None;
                        s.menu.note = Some(text);
                        None
                    }
                    None => None,
                }
            }
            _ => None,
        }
    };
    if let Some(question) = question {
        ask(question);
    }
}

fn say(note: String) {
    if let Some(s) = state().as_mut() {
        s.menu.note = Some(note);
    }
    stale();
}

/// Closes the title's pause menu, as Back in it does. Whether it took it.
fn close_pause() -> bool {
    let flow = FLOW.load(Ordering::Acquire);
    // SAFETY: the function the detour displaced, with the flow the page was
    // opened from, which lives while the pause menu does.
    flow != 0 && unsafe { original!(RAISED, fn(usize, u32) -> u8)(flow, CLOSE_EVENT) } != 0
}

// ---------------------------------------------------------- the questions

#[derive(Clone, PartialEq, Eq, Debug)]
enum Question {
    RestoreAll,
    RestoreKeys,
    Restart,
    /// With the changes there would be.
    Recommend(String),
}

static QUESTION: Mutex<Option<Question>> = Mutex::new(None);
/// The number the title gave our question while it is on the screen.
static ASKED: AtomicUsize = AtomicUsize::new(0);
/// Its answer: 1 yes, 2 no.
static ANSWER: AtomicU32 = AtomicU32::new(0);

fn ask_restore() {
    let keys = page().tab.is_some_and(|k| TABS[k].0 == KEYS);
    ask(if keys {
        Question::RestoreKeys
    } else {
        Question::RestoreAll
    });
}

/// Asks with the title's own question over the page.
fn ask(question: Question) {
    if ASKED.load(Ordering::Acquire) != 0 {
        return;
    }
    let (title, text, yes) = match &question {
        Question::RestoreAll => (
            "vectra.ask.reset.title",
            t("vectra.ask.reset.text"),
            "vectra.ask.reset.yes",
        ),
        Question::RestoreKeys => (
            "vectra.ask.keys.title",
            t("vectra.ask.keys.text"),
            "vectra.ask.reset.yes",
        ),
        Question::Restart => (
            "vectra.ask.restart.title",
            t("vectra.ask.restart.text"),
            "vectra.v.restart",
        ),
        Question::Recommend(text) => ("recommend.title", text.as_str(), "recommend.button.apply"),
    };
    let (title, text, yes) = (
        words::number(t(title)),
        words::number(text),
        words::number(t(yes)),
    );
    let no = words::number(t("vectra.foot.cancel"));
    // The five buttons' names, and which of them are to be held.
    let buttons = [yes, no, 0, 0, 0, 0u32];
    // SAFETY: the title's pointer to what shows its questions, and its
    // function with it, on its interface thread.
    let number = unsafe {
        let shows = *((BASE.load(Ordering::Acquire) + QUESTIONS) as *const usize);
        if shows == 0 {
            0
        } else {
            title!(ASK, fn(usize, u32, u32, *const u32, u32) -> usize)(
                shows,
                title,
                text,
                buttons.as_ptr(),
                DARK,
            )
        }
    };
    if number == 0 {
        tracing::warn!(?question, "Vectra page: the title asks nothing now");
        if let Some(s) = state().as_mut() {
            s.menu.review = None;
        }
        return;
    }
    *QUESTION.lock().unwrap_or_else(PoisonError::into_inner) = Some(question);
    ASKED.store(number, Ordering::Release);
}

/// A question of the title's is answered, ours among them.
unsafe extern "system" fn answered(shows: usize, answer: usize) {
    let asked = ASKED.load(Ordering::Acquire);
    // SAFETY: the title passes a live answer: which question, and what with.
    let (number, with) = unsafe {
        (
            *((answer + 0x08) as *const usize),
            *((answer + 0x10) as *const u32),
        )
    };
    // SAFETY: the function the detour displaced, called as the title would.
    unsafe { original!(ANSWERED, fn(usize, usize))(shows, answer) };
    if asked != 0 && asked == number {
        // Acted on at the page's next look, once the title is done with it.
        ANSWER.store(if with == YES { 1 } else { 2 }, Ordering::Release);
        ASKED.store(0, Ordering::Release);
    }
}

/// Does what the question was about, or not.
fn settle(yes: bool) {
    let Some(question) = QUESTION
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        return;
    };
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    match question {
        Question::Recommend(_) => {
            if yes && let Some(review) = s.menu.review.as_mut() {
                review.pick(0);
                recommend::act_on(s, menu::CONFIRM);
            }
            s.menu.review = None;
        }
        _ if !yes => {}
        Question::RestoreAll => {
            rows::reset_all(s);
            s.menu.note = Some(t("vectra.note.reset_done").to_owned());
        }
        Question::RestoreKeys => match mouse::set_profile(mouse::Profile::Classic) {
            Ok(_) => s.menu.note = Some(t("vectra.note.reset_done").to_owned()),
            Err(e) => rows::not_saved(s, &e),
        },
        Question::Restart => {
            if !super::super::extra::restart() {
                s.menu.note = Some(t("vectra.note.restart_failed").to_owned());
            }
        }
    }
    stale();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page has every row of the drawn menu once, but for the size of the
    /// drawn menu's text and the way to the keys, which have a tab here.
    #[test]
    fn every_row_of_the_menu_is_on_the_page_once() {
        let mut here: Vec<String> = TABS
            .iter()
            .flat_map(|t| t.1.iter().flat_map(|g| g.1))
            .map(|id| format!("{id:?}"))
            .collect();
        let mut there: Vec<String> = rows::TABS
            .iter()
            .flat_map(|t| t.1)
            .filter(|id| !matches!(id, Id::Text | Id::Keys))
            .chain([&Id::Profile])
            .map(|id| format!("{id:?}"))
            .collect();
        here.sort();
        there.sort();
        assert_eq!(here, there);
    }

    #[test]
    fn every_tab_and_heading_has_a_text() {
        for key in TABS
            .iter()
            .flat_map(|t| std::iter::once(t.0).chain(t.1.iter().map(|g| g.0)))
        {
            assert_eq!(
                key.contains('.'),
                vectraseco_core::i18n::lookup(key).is_some(),
                "{key}"
            );
        }
    }

    /// The title's own page asks as before; ours never does. One test with
    /// what is given back, as both set whose page it is.
    fn only_the_titles_own_page_asks() {
        const CHANGED: u32 = 0xebd1_9c80;
        extern "system" fn found_changed(step: usize) {
            // SAFETY: the step below.
            unsafe { ((step + FOUND) as *mut u32).write(CHANGED) };
        }
        LOOKS_CHANGED.store(found_changed as *const () as usize, Ordering::Release);
        let mut step = [0u32; 8];
        let mut look = || {
            // SAFETY: the displaced function is the one above, the step ours.
            unsafe { look_changed(step.as_mut_ptr() as usize) };
            step[FOUND / 4]
        };
        assert_eq!(look(), CHANGED, "the title's page");
        OURS.store(true, Ordering::Release);
        assert_eq!(look(), FOUND_NOT, "ours");
        OURS.store(false, Ordering::Release);
        assert_eq!(look(), CHANGED, "the title's page again");
    }

    /// What stands in for the title's undo passes on for its own page only.
    #[test]
    fn older_settings_go_back_only_on_the_titles_own_page() {
        static GIVEN: AtomicUsize = AtomicUsize::new(0);
        extern "system" fn given(data: usize) {
            GIVEN.fetch_add(data, Ordering::Relaxed);
        }
        GIVES_BACK[0].store(given as *const () as usize, Ordering::Release);
        // SAFETY: the displaced function is the one above.
        let give = || unsafe { give_back::<0>(1) };
        give();
        assert_eq!(GIVEN.load(Ordering::Relaxed), 1, "the title's page");
        OURS.store(true, Ordering::Release);
        give();
        OURS.store(false, Ordering::Release);
        LEAVING.store(true, Ordering::Release);
        give();
        LEAVING.store(false, Ordering::Release);
        assert_eq!(GIVEN.load(Ordering::Relaxed), 1, "ours, open and closing");
        give();
        assert_eq!(GIVEN.load(Ordering::Relaxed), 2, "the title's page again");
        only_the_titles_own_page_asks();
    }

    #[test]
    fn the_events_are_the_titles() {
        assert_eq!(SETTINGS_EVENT, 0x0fd0_408d);
        assert_ne!(ROW_EVENT & 0xffff_0000, PRESS_EVENT);
    }

    #[test]
    fn a_value_this_pc_cannot_have_is_left_out_and_named() {
        let mut row = Row::sample("Upscaler", Kind::List, &["Off", "DLSS", "FSR"]);
        row.blocked = vec![false, true, false];
        row.at = Some(2);
        let (want, places) = wanted(&row, None, false);
        assert_eq!(places, [0, 2]);
        assert_eq!(
            (want.shape, want.at, want.last, want.usable),
            (Shape::Choice, 1, 1, true)
        );
        assert_eq!(words::find(want.text), Some(c"FSR"));
        let about = words::find(want.about)
            .and_then(|t| t.to_str().ok())
            .unwrap_or_default();
        assert!(about.contains("DLSS"), "{about}");
    }

    #[test]
    fn a_choice_names_the_value_of_each_place_and_says_the_one_now() {
        let mut row = Row::sample("Upscaler", Kind::List, &["Off", "DLSS", "FSR"]);
        row.blocked = vec![false, true, false];
        row.at = Some(2);
        let (want, places) = wanted(&row, None, false);
        assert_eq!(value_names(&row, &want, &places), [c"Off", c"FSR"]);
        let now = vectraseco_core::i18n::format("vectra.now_is", &[&"FSR"]);
        assert!(explained(&row, None, false).contains(&now));
        // A key shows its key; a switch says on or off by itself.
        let key = Row::sample("Run", Kind::Key, &["Shift"]);
        let (want, places) = wanted(&key, None, false);
        assert_eq!(value_names(&key, &want, &places), [c"Shift"]);
        let switch = Row::sample("Mode", Kind::Switch, &["Off", "On"]);
        let (want, places) = wanted(&switch, None, false);
        assert!(value_names(&switch, &want, &places).is_empty());
    }

    #[test]
    fn a_row_fixed_from_outside_cannot_be_used_and_says_why() {
        let mut row = Row::sample("Mode", Kind::Switch, &["Off", "On"]);
        row.locked = true;
        let (want, _) = wanted(&row, None, false);
        assert!(!want.usable && !want.lit);
        assert_eq!(
            words::find(want.reason).and_then(|t| t.to_str().ok()),
            Some(t("vectra.note.locked"))
        );
    }

    #[test]
    fn an_unknown_value_has_a_place_of_its_own() {
        let mut row = Row::sample("Heap", Kind::List, &["512 MB", "1 GB"]);
        row.at = None;
        let (want, places) = wanted(&row, None, false);
        assert_eq!(places, [usize::MAX, 0, 1]);
        assert_eq!((want.at, want.last), (0, 2));
        assert_eq!(words::find(want.text), Some(c"–"));
    }

    #[test]
    fn a_note_and_the_wait_for_a_key_are_told_beside_the_list() {
        let row = Row::sample("Run", Kind::Key, &["Shift"]);
        assert!(explained(&row, Some("Done"), false).starts_with("Done\n"));
        assert_eq!(explained(&row, None, true), t("vectra.note.press_key"));
        let (want, _) = wanted(&row, None, true);
        assert_eq!(
            (want.shape, want.usable, want.last),
            (Shape::Choice, true, 0)
        );
        assert_eq!(words::find(want.text), Some(c"…"));
    }
}
