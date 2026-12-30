//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`vectraseco_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, each shown and hidden on
//! its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! A panel is opaque. It is drawn into pixels on the processor once per
//! change of its content, into an upload buffer of its own, and each
//! present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`), on either path a picture reaches the swap chain
//! by (`Host::present`, and frame generation's own presents). With none
//! shown, the present reads one flag and nothing else is done; nothing runs
//! on the recording threads. A panel of the corner or the top that changes
//! while it shows is drawn on a thread beside the present's ([`ahead`]).

mod ahead;
mod font;
mod painted;
pub mod panels;
pub mod perf;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The colour of a span of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value fixed elsewhere (by the environment).
    Fixed,
    /// "Takes effect at once".
    Now,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
}

/// What a row is, which sets its height and its background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Band {
    Plain,
    /// The panel's title row.
    Title,
    /// The row the cursor is on.
    Selected,
    /// A thin row with a line across.
    Rule,
    /// A bar graph across the row, oldest bar first, the newest against
    /// the right margin: each bar's height (255 the row's) and colour.
    /// Its spans are not drawn. The second list is the heights of the
    /// faint reference lines behind the bars, on the same scale.
    Bars(Vec<(u8, Tone)>, Vec<u8>),
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// A thin bar across the row, `thick` pixels high before scaling, a
    /// pixel below the row's top: a dim track, the parts laid on it from
    /// the left (each's length in 65,535ths of the track, and its colour),
    /// and a light mark across the row's height at `mark` (the same
    /// scale). The row is three pixels higher than the bar. Its spans are
    /// not drawn.
    Meter {
        parts: Vec<(u16, [u8; 3])>,
        mark: Option<u16>,
        thick: u8,
    },
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub column: u16,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub band: Band,
    pub spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide (what is
/// past the edge is cut).
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
}

/// The columns kept clear between a row's left text and a value held
/// against its right edge, by [`Panel::fit`].
const FIT_GAP: u16 = 2;

impl Panel {
    /// Widens the panel to what its rows need, at least `least` columns, and
    /// moves every span held against the right edge (its last column the
    /// edge's) out with it. A row needs a span that ends past the edge, and
    /// a value at the edge [`FIT_GAP`] columns clear of the text before it.
    /// The panels lay their values against a width their English labels fit
    /// in; translated labels run longer ("não nomeada por nenhum pool" is 27
    /// columns of a 30-column panel), and a fixed width drew them under their
    /// values. A head row's first span takes two columns a character.
    pub fn fit(mut self, least: u16) -> Self {
        let edge = self.columns;
        let width = |row: &Row, i: usize| {
            let big = if row.band == Band::Head && i == 0 {
                2
            } else {
                1
            };
            vectraseco_core::i18n::display_width(&row.spans[i].text) as u16 * big
        };
        let mut wanted = edge.max(least);
        for row in &self.rows {
            if matches!(row.band, Band::Bars(..) | Band::Meter { .. } | Band::Rule) {
                continue;
            }
            let mut spans: Vec<(u16, u16)> = (0..row.spans.len())
                .map(|i| (row.spans[i].column, row.spans[i].column + width(row, i)))
                .collect();
            spans.sort_unstable();
            let mut reach = 0u16;
            for (start, end) in spans {
                if end == edge && start > 0 && reach > 0 {
                    // Moved out by what it lacks, it ends that far past the edge.
                    wanted = wanted.max(edge + (reach + FIT_GAP).saturating_sub(start));
                } else {
                    wanted = wanted.max(end);
                }
                reach = reach.max(end);
            }
        }
        let moved = wanted - edge;
        if moved > 0 {
            for row in &mut self.rows {
                for i in 0..row.spans.len() {
                    if row.spans[i].column + width(row, i) == edge && row.spans[i].column > 0 {
                        row.spans[i].column += moved;
                    }
                }
            }
        }
        self.columns = wanted;
        self
    }
}

/// A place a panel is drawn at, each with a panel of its own: the middle
/// of the output (the menu's, [`show`]), its top left corner
/// ([`show_in_corner`]) and the middle of its top ([`show_at_top`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
}

const PLACES: [Place; 3] = [Place::Middle, Place::Corner, Place::Top];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
struct Slot {
    shown: AtomicBool,
    panel: Mutex<Option<(u64, Content)>>,
}

/// Paints a picture for an output `width` x `height`: its size and its
/// pixels (RGBA in display values, rows top to bottom; the alpha is how
/// solid each pixel is over the frame), or none if it does not fit.
pub type Painter =
    std::sync::Arc<dyn Fn(u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)> + Send + Sync>;

/// What a place shows: a panel of text, or a picture painted by its owner.
#[derive(Clone)]
enum Content {
    Panel(Panel),
    Painted(Painter),
}

static SLOTS: [Slot; 3] = [const {
    Slot {
        shown: AtomicBool::new(false),
        panel: Mutex::new(None),
    }
}; 3];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: Panel) {
    put_content(place, Content::Panel(panel));
}

/// When the middle place last went from hidden to shown.
static OPENED: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const OPENING: std::time::Duration = std::time::Duration::from_millis(180);

/// The shift to the left, in pixels, and the strength of the middle panel
/// `since` it opened, on an output `width` wide: eased to 0 and 1.
fn opening(since: std::time::Duration, width: u32) -> (u32, f32) {
    let t = (since.as_secs_f32() / OPENING.as_secs_f32()).min(1.0);
    let eased = 1.0 - (1.0 - t).powi(3);
    (((1.0 - eased) * 0.04 * width as f32).round() as u32, eased)
}

#[cfg(test)]
#[test]
fn the_menu_slides_in_and_settles() {
    assert_eq!(opening(std::time::Duration::ZERO, 1920), (77, 0.0));
    assert_eq!(opening(OPENING, 1920), (0, 1.0));
    assert_eq!(opening(OPENING * 9, 1920), (0, 1.0));
}

fn put_content(place: Place, panel: Content) {
    let slot = &SLOTS[place as usize];
    if place as usize == Place::Middle as usize && !slot.shown.load(Ordering::Acquire) {
        *OPENED.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    }
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    *slot.panel.lock().unwrap_or_else(|e| e.into_inner()) = Some((number, panel));
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    slot.shown.store(true, Ordering::Release);
    SHOWN.store(true, Ordering::Release);
}

fn take_away(place: Place) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    SLOTS[place as usize].shown.store(false, Ordering::Release);
    SHOWN.store(
        SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)),
        Ordering::Release,
    );
}

/// Shows `panel` in the middle from the next present on, in place of the
/// one shown there.
pub fn show(panel: Panel) {
    put(Place::Middle, panel);
}

/// Shows in the middle, from the next present on, the picture `painter`
/// paints for the output (called again on each show and output change).
pub fn show_painted(painter: Painter) {
    put_content(Place::Middle, Content::Painted(painter));
}

/// Shows no panel in the middle from the next present on.
pub fn hide() {
    take_away(Place::Middle);
}

/// Shows in the corner, from the next present on, the picture `painter` paints.
pub(crate) fn show_painted_in_corner(painter: Painter) {
    put_content(Place::Corner, Content::Painted(painter));
}

/// Shows `panel` in the top left corner from the next present on, in place
/// of the one shown there.
pub(crate) fn show_in_corner(panel: Panel) {
    put(Place::Corner, panel);
}

/// Shows no panel in the corner from the next present on.
pub(crate) fn hide_corner() {
    take_away(Place::Corner);
}

/// Shows `panel` in the middle of the top from the next present on, in
/// place of the one shown there.
pub(crate) fn show_at_top(panel: Panel) {
    put(Place::Top, panel);
}

/// Shows in the middle of the top, from the next present on, the picture
/// `painter` paints for the output.
pub(crate) fn show_painted_at_top(painter: Painter) {
    put_content(Place::Top, Content::Painted(painter));
}

/// State passed to [`show_progress`].
pub use painted::progress::Progress;

/// Paints and shows the modern translucent pipeline progress card at the top centre.
pub(crate) fn show_progress(progress: Progress) {
    let painter: Painter = std::sync::Arc::new(move |_w, h| {
        let canvas = painted::paint_progress(&progress, h);
        (canvas.w > 0 && canvas.h > 0).then(|| (canvas.w, canvas.h, painted::straight_rgba(&canvas.px)))
    });
    show_painted_at_top(painter);
}

/// Shows no panel at the top from the next present on.
pub(crate) fn hide_top() {
    take_away(Place::Top);
}

/// Shows a notice of two lines in the middle of the top, where the pipelines' progress
/// shows, from the next present on: `title` and under it `detail` (the benchmark's,
/// `vectraseco-hle`'s `gameinput::bench`), on as many lines as it needs: a panel wider than
/// the picture is not drawn.
pub fn show_notice(title: &str, detail: &str) {
    let detail = in_lines(detail, NOTICE_MOST);
    let longest = detail.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let columns = (title.chars().count().max(longest) as u16 + 2).max(24);
    let line = |text: &str, tone| Row {
        band: Band::Plain,
        spans: vec![Span {
            column: 1,
            text: text.to_owned(),
            tone,
        }],
    };
    show_at_top(Panel {
        columns,
        rows: std::iter::once(line(title, Tone::Heading))
            .chain(detail.iter().map(|l| line(l, Tone::Dim)))
            .collect(),
    });
}

/// The longest line of a notice's second text.
const NOTICE_MOST: usize = 70;

/// `text` in lines of at most `most` characters, broken at spaces, and
/// inside a word (a path) only where it is longer than a line.
fn in_lines(text: &str, most: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let (mut line, mut used) = (String::new(), 0);
    for word in text.split_whitespace() {
        let letters: Vec<char> = word.chars().collect();
        for (k, part) in letters.chunks(most).enumerate() {
            let space = usize::from(k == 0 && used > 0);
            if used + space + part.len() > most {
                lines.push(std::mem::take(&mut line));
                used = 0;
            } else if space == 1 {
                line.push(' ');
                used += 1;
            }
            line.extend(part);
            used += part.len();
        }
    }
    lines.push(line);
    lines
}

/// Takes the notice of [`show_notice`] away.
pub fn hide_notice() {
    hide_top();
}

/// Whether a panel is to be drawn.
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// A cell of the grid before scaling: the smoothed glyph (10 x 18) and a
/// pixel of space on either side and below it.
const CELL_W: u32 = 12;
const GLYPH_H: u32 = 18;
/// Rows' heights before scaling, and the panel's margin.
const ROW_H: u32 = 26;
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;
const MARGIN: u32 = 20;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
    /// The background's colour at its corners and how solid it is, for a
    /// panel that is blended over the frame: else the menu's own, solid.
    ground: Option<([[f32; 3]; 4], f32)>,
}

impl Look {
    /// The settings menu's, at a whole scale.
    fn menu(scale: u32) -> Look {
        Look {
            scale: scale as f32,
            margin: MARGIN,
            row: ROW_H,
            border: true,
            ground: None,
        }
    }

    /// The corner panel's: closer set, with no line around it.
    fn corner(scale: f32) -> Look {
        Look {
            scale,
            margin: 12,
            row: 22,
            border: false,
            ground: None,
        }
    }

    /// A length before scaling, in the picture's pixels.
    fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

const BACKGROUND: [u8; 3] = [11, 7, 20];
const BORDER: [u8; 3] = [66, 46, 98];
const TITLE_BAND: [u8; 3] = [33, 21, 56];
const SELECTED_BAND: [u8; 3] = [74, 30, 58];
const RULE: [u8; 3] = [46, 34, 74];
const GRID: [u8; 3] = [112, 92, 146];
const MARK: [u8; 3] = [250, 244, 248];

fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Heading => [250, 244, 248],
        Tone::Text => [222, 208, 232],
        Tone::Dim => [138, 120, 160],
        Tone::Value => [255, 184, 108],
        Tone::Fixed => [255, 130, 175],
        Tone::Now => [46, 230, 166],
        Tone::Later => [255, 179, 71],
        Tone::Rgb(colour) => colour,
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(..) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Plain | Band::Selected => look.row,
    }
}

/// Where the first row starts before scaling: a title row against the
/// border, any other a margin below it.
fn top(panel: &Panel, look: &Look) -> u32 {
    if panel.rows.first().is_some_and(|r| r.band == Band::Title) {
        1
    } else {
        look.margin
    }
}

/// The panel's size in pixels before scaling.
fn size(panel: &Panel, look: &Look) -> (u32, u32) {
    let width = 2 * look.margin + u32::from(panel.columns) * CELL_W;
    let height = top(panel, look)
        + look.margin
        + panel
            .rows
            .iter()
            .map(|r| row_height(&r.band, look))
            .sum::<u32>();
    (width, height)
}

/// The largest whole scale at which the menu's panel fits the output, from
/// one for each 1080 rows of it; 0 if it does not fit at 1.
fn scale(panel: &Panel, width: u32, height: u32) -> u32 {
    let (w, h) = size(panel, &Look::menu(1));
    let mut s = (height / 1080).max(1);
    while s > 0 && (w * s > width || h * s > height) {
        s -= 1;
    }
    s
}

/// A panel drawn: `width` x `height` pixels, RGB, rows top to bottom.
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 3]>,
    /// A painted picture's own pixels with their alpha: blended over the
    /// frame where the pass for it can be made (`blend`).
    pub(crate) rgba: Option<Vec<[u8; 4]>>,
}

/// Draws `panel` as `look` has it. An edge is its place before scaling
/// times the look's scale, rounded to a pixel. A glyph's pixels are laid
/// over the picture by how much of each of the picture's they cover, so
/// text keeps its shape at a scale that is not whole; at a whole scale
/// every pixel is covered wholly or not at all.
fn raster(panel: &Panel, look: Look) -> Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let mut pixels = match look.ground {
        Some((colour, _)) => (0..width * height)
            .map(|i| {
                let fx = (i % width) as f32 / width.max(2).saturating_sub(1) as f32;
                let fy = (i / width) as f32 / height.max(2).saturating_sub(1) as f32;
                std::array::from_fn(|n| {
                    let top = colour[0][n] + (colour[1][n] - colour[0][n]) * fx;
                    let bottom = colour[2][n] + (colour[3][n] - colour[2][n]) * fx;
                    (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8
                })
            })
            .collect(),
        None => vec![BACKGROUND; (width * height) as usize],
    };
    // How solid each pixel is over the frame: the ground as chosen, what is
    // drawn on it wholly.
    let solid = look.ground.map_or(1.0, |(_, s)| s.clamp(0.0, 1.0));
    let mut solidity = vec![(solid * 255.0).round() as u8; pixels.len()];
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 3]| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            let row = (y * width) as usize;
            if x0 < x1 {
                pixels[row + x0 as usize..row + x1 as usize].fill(colour);
                solidity[row + x0 as usize..row + x1 as usize].fill(255);
            }
        }
    };
    if look.border {
        fill(0, 0, width, one, BORDER);
        fill(0, height - one, width, height, BORDER);
        fill(0, 0, one, height, BORDER);
        fill(width - one, 0, width, height, BORDER);
    }
    let mut y = top(panel, &look);
    // Text, drawn once the bands are down: column, top before scaling, the
    // glyphs' size (1, or 2 for a head row's first span), text, colour.
    let mut texts: Vec<(u32, u32, u32, &str, [u8; 3])> = Vec::new();
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => fill(one, y0, width - one, y1, TITLE_BAND),
            Band::Selected => fill(
                px(look.margin / 2),
                y0,
                width - px(look.margin / 2),
                y1,
                SELECTED_BAND,
            ),
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(
                    px(look.margin),
                    line,
                    width - px(look.margin),
                    line + one,
                    RULE,
                );
            }
            Band::Bars(bars, lines) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, RULE);
                for &high in lines {
                    let at = px(base - u32::from(high) * (rh - 2) / 255);
                    fill(px(left), at, px(right), at + one, GRID);
                }
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), tone(tone_of));
                    x += 3;
                }
                y += rh;
                continue;
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                fill(left, top, right, bottom, RULE);
                let along =
                    |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    fill(along(at), top, along(next), bottom, colour);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    fill(x, y0, x + one, y1, MARK);
                }
                y += rh;
                continue;
            }
            Band::Plain | Band::Head => {}
        }
        // Glyphs sit in the middle of their row. In a head row the first
        // span's are twice the size and the others stand on its baseline (a
        // glyph's is 14 of its 18 rows down).
        let head = row.band == Band::Head;
        let first = y + rh.saturating_sub(GLYPH_H * if head { 2 } else { 1 }) / 2;
        for (n, span) in row.spans.iter().enumerate() {
            let (big, at) = match (head, n) {
                (true, 0) => (2, first),
                (true, _) => (1, first + 14),
                (false, _) => (1, first),
            };
            texts.push((
                u32::from(span.column),
                at,
                big,
                span.text.as_str(),
                tone(span.tone),
            ));
        }
        y += rh;
    }
    let is_zh_tw = vectraseco_core::i18n::language() == "zh-TW";
    for (column, top, big, text, colour) in texts {
        let mut col = column;
        for c in text.chars() {
            let cw = vectraseco_core::i18n::char_width(c) as u32 * big;
            if col + cw > u32::from(panel.columns) {
                break;
            }
            if c == ' ' {
                col += cw;
                continue;
            }
            if c.is_ascii() {
                let glyph = font::glyph(c);
                let left = look.margin + col * CELL_W + big;
                // The picture's pixels for one of the glyph's.
                let k = look.scale * big as f32;
                let (x0, y0) = (px(left), px(top));
                let x1 = px(left + glyph[0].len() as u32 * big).min(width);
                let y1 = px(top + GLYPH_H * big).min(height);
                for y in y0..y1 {
                    let (v0, v1) = ((y - y0) as f32 / k, (y + 1 - y0) as f32 / k);
                    for x in x0..x1 {
                        let (u0, u1) = ((x - x0) as f32 / k, (x + 1 - x0) as f32 / k);
                        let mut cover = 0.0f32;
                        for gy in (v0 as usize)..glyph.len().min(v1.ceil() as usize) {
                            let tall = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                            for gx in (u0 as usize)..glyph[gy].len().min(u1.ceil() as usize) {
                                if glyph[gy][gx] {
                                    cover += tall * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                                }
                            }
                        }
                        let cover = (cover / ((u1 - u0) * (v1 - v0))).clamp(0.0, 1.0);
                        if cover > 0.0 {
                            let at = (y * width + x) as usize;
                            let under = pixels[at];
                            pixels[at] = std::array::from_fn(|n| {
                                (f32::from(under[n])
                                    + (f32::from(colour[n]) - f32::from(under[n])) * cover)
                                    .round() as u8
                            });
                            let was = f32::from(solidity[at]);
                            solidity[at] = (was + (255.0 - was) * cover).round() as u8;
                        }
                    }
                }
            } else {
                let left = look.margin + col * CELL_W;
                let (x0, y0) = (px(left), px(top));
                let cell_w_px = px(cw * CELL_W).max(1);
                let cell_h_px = px(GLYPH_H * big).max(1);
                if let Some(mask) = font::rasterize_unicode(c, cell_w_px, cell_h_px, is_zh_tw) {
                    let x1 = (x0 + cell_w_px).min(width);
                    let y1 = (y0 + cell_h_px).min(height);
                    for y in y0..y1 {
                        let my = (y - y0) as usize;
                        for x in x0..x1 {
                            let mx = (x - x0) as usize;
                            let alpha = mask[my * cell_w_px as usize + mx];
                            if alpha > 0 {
                                let cover = f32::from(alpha) / 255.0;
                                let at = (y * width + x) as usize;
                                let under = pixels[at];
                                pixels[at] = std::array::from_fn(|n| {
                                    (f32::from(under[n])
                                        + (f32::from(colour[n]) - f32::from(under[n])) * cover)
                                        .round() as u8
                                });
                                let was = f32::from(solidity[at]);
                                solidity[at] = (was + (255.0 - was) * cover).round() as u8;
                            }
                        }
                    }
                }
            }
            col += cw;
        }
    }
    Picture {
        width,
        height,
        rgba: look.ground.map(|_| {
            pixels
                .iter()
                .zip(&solidity)
                .map(|(&[r, g, b], &a)| [r, g, b, a])
                .collect()
        }),
        pixels,
    }
}

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    pub(crate) fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
pub(crate) unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    let linear = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let v = [half(linear(r)), half(linear(g)), half(linear(b)), half(1.0)];
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

/// The panel to draw at `place`: its number, its picture and the look it
/// was drawn with (`look_of` gives it, or none if the panel does not fit),
/// unless it is the one numbered `drawn`. Drawn outside the place's lock,
/// which [`show`] takes.
fn picture(
    place: Place,
    drawn: u64,
    output: (u32, u32),
    squeeze_by: (f32, f32),
    draw: impl FnOnce(&Panel) -> Option<(Picture, u32)>,
) -> Option<(u64, Picture, u32)> {
    let (number, panel) = {
        let panel = SLOTS[place as usize]
            .panel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (number, panel) = panel.as_ref()?;
        if *number == drawn {
            return None;
        }
        (*number, panel.clone())
    };
    match panel {
        Content::Panel(panel) => {
            let (picture, inset) = draw(&panel)?;
            Some((number, picture, inset))
        }
        Content::Painted(paint) => {
            let (width, height, pixels) = paint(output.0, output.1)?;
            if width == 0 || height == 0 || pixels.len() != (width * height) as usize {
                return None;
            }
            let rgb = pixels.iter().map(|&[r, g, b, _]| [r, g, b]).collect();
            let picture = Picture {
                width,
                height,
                pixels: rgb,
                rgba: Some(pixels),
            };
            Some((number, squeeze(picture, squeeze_by.0, squeeze_by.1), 0))
        }
    }
}

/// `picture` made `fx` as wide and `fy` as high, each pixel the mean of what it covers:
/// the window stretches the swap chain's buffer to another shape (a monitor wider than
/// 16:9), and the title's picture is drawn narrower to make up for it
/// (`planes::aspect_viewport`); so is a panel, or the window would stretch it.
fn squeeze(picture: Picture, fx: f32, fy: f32) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let nw = ((w as f32 * fx).round() as usize).clamp(1, w.max(1));
    let nh = ((h as f32 * fy).round() as usize).clamp(1, h.max(1));
    if nw == w && nh == h {
        return picture;
    }
    // Each of `to` taking the mean of the `from` it covers, along one axis.
    fn weights(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
        let step = from as f32 / to as f32;
        (0..to)
            .map(|i| {
                let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
                (a.floor() as usize..(b.ceil() as usize).min(from))
                    .map(|j| (j, ((j + 1) as f32).min(b) - (j as f32).max(a)))
                    .filter(|&(_, wt)| wt > 0.0)
                    .map(|(j, wt)| (j, wt / step))
                    .collect()
            })
            .collect()
    }
    // The pixels of `N` channels, `w` x `h`, made `nw` x `nh`.
    fn resample<const N: usize>(
        from: &[[u8; N]],
        (w, h): (usize, usize),
        (nw, nh): (usize, usize),
    ) -> Vec<[u8; N]> {
        let (wx, wy) = (weights(w, nw), weights(h, nh));
        let mut across = vec![[0f32; N]; nw * h];
        for y in 0..h {
            for (x, taps) in wx.iter().enumerate() {
                let mut sum = [0f32; N];
                for &(j, wt) in taps {
                    let p = from[y * w + j];
                    for n in 0..N {
                        sum[n] += f32::from(p[n]) * wt;
                    }
                }
                across[y * nw + x] = sum;
            }
        }
        let mut pixels = vec![[0u8; N]; nw * nh];
        for (y, taps) in wy.iter().enumerate() {
            for x in 0..nw {
                let mut sum = [0f32; N];
                for &(j, wt) in taps {
                    let p = across[j * nw + x];
                    for n in 0..N {
                        sum[n] += p[n] * wt;
                    }
                }
                pixels[y * nw + x] = sum.map(|v| v.round().clamp(0.0, 255.0) as u8);
            }
        }
        pixels
    }
    let rgba = picture
        .rgba
        .as_deref()
        .map(|p| resample(p, (w, h), (nw, nh)));
    let pixels = match &rgba {
        Some(rgba) => rgba.iter().map(|&[r, g, b, _]| [r, g, b]).collect(),
        None => resample(&picture.pixels, (w, h), (nw, nh)),
    };
    Picture {
        width: nw as u32,
        height: nh as u32,
        pixels,
        rgba,
    }
}

/// How much narrower (or lower) a panel is drawn on an output `width` x `height`, so that
/// the window's stretch gives it back its shape, in 4096ths: `(4096, 4096)` when the
/// window has the buffer's shape.
fn squeeze_of(width: u32, height: u32) -> (u32, u32) {
    match crate::planes::aspect_viewport([width, height]) {
        Some(vp) if width > 0 && height > 0 => (
            ((vp.Width / width as f32) * 4096.0)
                .round()
                .clamp(256.0, 4096.0) as u32,
            ((vp.Height / height as f32) * 4096.0)
                .round()
                .clamp(256.0, 4096.0) as u32,
        ),
        _ => (4096, 4096),
    }
}

pub(crate) use copy::{prepare, record, PreparedPanels};

/// A painted picture blended over the back buffer by each pixel's alpha:
/// one triangle whose pixel shader reads the picture from an upload
/// buffer (after the see-through pass).
mod blend {
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::s;

    use crate::host::{Host, transition};

    const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=10, b0), SRV(t0)"
cbuffer Set : register(b0) { uint left; uint top; uint pitch; uint linear_light; uint wide; uint high; uint pq; float paper_white; uint shift; float strength; };
ByteAddressBuffer picture : register(t0);
static const float PQ_M1 = 0.1593017578125, PQ_M2 = 78.84375;
static const float PQ_C1 = 0.8359375, PQ_C2 = 18.8515625, PQ_C3 = 18.6875;
static const float3x3 BT709_TO_BT2020 = {
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953,
};
[RootSignature(RS)]
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4.0 - 1.0, float(i >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
[RootSignature(RS)]
float4 shade(float4 at : SV_Position) : SV_Target {
    // Kept inside the picture: helper lanes past its edge must not read
    // outside the buffer (a root view has no bounds check).
    uint2 p = uint2(clamp(int2(at.xy) - int2(int(left) - int(shift), int(top)), int2(0, 0), int2(wide, high) - 1));
    uint word = picture.Load(p.y * pitch + p.x * 4);
    float4 c = float4(word & 255, (word >> 8) & 255, (word >> 16) & 255, word >> 24) / 255.0;
    if (linear_light != 0) {
        float3 lo = c.rgb / 12.92;
        float3 hi = pow((c.rgb + 0.055) / 1.055, 2.4);
        c.rgb = lerp(hi, lo, step(c.rgb, 0.04045));
    }
    if (pq != 0) {
        c.rgb = mul(BT709_TO_BT2020, pow(c.rgb, 2.2)) * (paper_white / 10000.0);
        float3 q = pow(saturate(c.rgb), PQ_M1);
        c.rgb = pow((PQ_C1 + PQ_C2 * q) / (1 + PQ_C3 * q), PQ_M2);
    }
    c.a *= strength;
    return c;
}
"#;

    struct Pass {
        root: ID3D12RootSignature,
        vs: Vec<u8>,
        ps: Vec<u8>,
        made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
    }
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Pass {}
    // SAFETY: as above.
    unsafe impl Sync for Pass {}

    fn pass(host: &Host) -> Option<&'static Pass> {
        static PASS: OnceLock<Option<Pass>> = OnceLock::new();
        PASS.get_or_init(|| {
            let made = || -> windows::core::Result<Pass> {
                let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
                let ps = crate::host::compile(SOURCE, s!("shade"), s!("ps_5_1"))?;
                // SAFETY: the root signature is inside the pixel shader.
                let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, &ps[..])? };
                Ok(Pass { root, vs, ps, made: Mutex::default() })
            };
            made().inspect_err(|e| tracing::warn!(error = %e, "overlay: no blend pass, the menu is drawn solid")).ok()
        })
        .as_ref()
    }

    fn pipeline(host: &Host, pass: &Pass, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let mut made = pass.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, p)) = made.iter().find(|m| m.0 == format.0) {
            return p.clone();
        }
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE {
            pShaderBytecode: bytes.as_ptr().cast(),
            BytecodeLength: bytes.len(),
        };
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D12_BLEND_SRC_ALPHA,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ZERO,
            DestBlendAlpha: D3D12_BLEND_ONE,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: 0x7,
            ..Default::default()
        };
        let mut formats = [DXGI_FORMAT(0); 8];
        formats[0] = format;
        // SAFETY: the description points at live data and never releases its pointer.
        let p = unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&pass.root),
                VS: code(&pass.vs[..]),
                PS: code(&pass.ps[..]),
                BlendState: blend,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: formats,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            host.device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
        }
        .inspect_err(|e| tracing::warn!(error = %e, format = format.0, "overlay: no blend pipeline for this format"))
        .ok();
        made.push((format.0, p.clone()));
        p
    }

    fn takes(format: DXGI_FORMAT) -> bool {
        [
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_FORMAT_R10G10B10A2_UNORM,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
        ]
        .contains(&format)
    }

    /// Whether a picture can be blended over a back buffer of `format`.
    pub(super) fn ready(host: &Host, format: DXGI_FORMAT) -> bool {
        takes(format) && pass(host).is_some_and(|p| pipeline(host, p, format).is_some())
    }

    /// Records `picture` (RGBA rows `pitch` bytes apart, `size` pixels)
    /// blended over `back` (a copy destination, left so) at `at`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        (width, height): (u32, u32),
        picture: &ID3D12Resource,
        pitch: u32,
        at: (u32, u32),
        size: (u32, u32),
        (shift, strength): (u32, f32),
    ) -> bool {
        if !takes(format) || at.0 >= width || at.1 >= height {
            return false;
        }
        let Some(pass) = pass(host) else { return false };
        let Some(pipeline) = pipeline(host, pass, format) else {
            return false;
        };
        let rtv = host.rtv(0, Some(back), None);
        let linear = u32::from(format == DXGI_FORMAT_R16G16B16A16_FLOAT);
        let pq = u32::from(format == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active());
        let words = [
            at.0,
            at.1,
            pitch,
            linear,
            size.0.max(1),
            size.1.max(1),
            pq,
            crate::hdr::paper_white().to_bits(),
            shift,
            strength.to_bits(),
        ];
        let rect = RECT {
            left: at.0 as i32,
            top: at.1 as i32,
            right: (at.0 + size.0).saturating_sub(shift).min(width) as i32,
            bottom: (at.1 + size.1).min(height) as i32,
        };
        // SAFETY: an open list; live resources; the pass lives as long as the process.
        unsafe {
            list.ResourceBarrier(&[transition(
                back,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )]);
            list.SetGraphicsRootSignature(&pass.root);
            list.SetPipelineState(&pipeline);
            list.SetGraphicsRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            list.SetGraphicsRootShaderResourceView(1, picture.GetGPUVirtualAddress());
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[rect]);
            list.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4),
            );
            list.DrawInstanced(3, 1, 0, 0);
            list.ResourceBarrier(&[transition(
                back,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
        }
        true
    }
}

/// The copy of the drawn panel into the back buffer (D3D12).
mod copy {
    use std::sync::Mutex;

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{
        Look, PLACES, Panel, Picture, Place, SLOTS, Texel, encode, picture, raster, scale, size,
        squeeze, squeeze_of,
    };

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format, for one output, and the number of the panel in
    /// it. A changed panel is drawn into a new buffer; the one before lives
    /// on with the lists that copy from it.
    struct Drawn {
        output: (u32, u32, i32, (u32, u32)),
        buffer: Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
        number: u64,
        /// How far the picture stands in from the output's edges (the
        /// corner's panel).
        inset: u32,
        /// The buffer holds RGBA blended over the frame, not a texture copied.
        blend: bool,
        /// When it was last prepared for a present.
        shown: Option<std::time::Instant>,
    }

    /// Between the corner's panel and the output's edges, before scaling.
    const CORNER_INSET: u32 = 16;

    /// The scale the corner's panel is drawn at: the monitor's scale for
    /// text (its DPI over 96) times how much the picture is stretched into
    /// the window, so that the panel is as large on the screen as the
    /// system's setting asks of text. At 96 DPI it is 3/4: the font's lines
    /// are 18 pixels, a little above the system's own text. In eighths, so
    /// that the panel's edges fall the same from one drawing to the next.
    fn corner_scale(back_height: u32) -> f32 {
        const AT_96_DPI: f32 = 0.75;
        let (dpi, client_height) = crate::host::shown_dpi().unwrap_or((96, back_height));
        let stretch = if client_height > 0 {
            back_height as f32 / client_height as f32
        } else {
            1.0
        };
        ((dpi as f32 / 96.0 * AT_96_DPI * stretch * 8.0).round() / 8.0).clamp(0.5, 4.0)
    }

    static DRAWN: [Mutex<Option<Drawn>>; 3] = [const { Mutex::new(None) }; 3];

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    #[derive(Clone)]
    struct PanelCopy {
        buffer: ID3D12Resource,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
        offset: (u32, u32),
        blend: bool,
        /// The middle place's: it slides in.
        middle: bool,
    }

    /// Panels for one output, with their upload buffers kept alive until AMD's
    /// swap chain has presented (FSR FG proxy).
    #[derive(Clone)]
    pub(crate) struct PreparedPanels(Vec<PanelCopy>);

    impl PartialEq for PreparedPanels {
        fn eq(&self, other: &Self) -> bool {
            self.0.len() == other.0.len()
                && self.0.iter().zip(&other.0).all(|(a, b)| {
                    a.buffer == b.buffer && a.offset == b.offset && a.blend == b.blend
                })
        }
    }

    impl PreparedPanels {
        pub(crate) fn record(
            &self,
            host: &crate::host::Host,
            list: &ID3D12GraphicsCommandList,
            back: &ID3D12Resource,
            format: DXGI_FORMAT,
            width: u32,
            height: u32,
        ) {
            for panel in &self.0 {
                record_copy(host, list, back, format, width, height, panel);
            }
        }
    }

    /// Prepares the shown panels without recording copies. AMD's present
    /// callback composites the same snapshot on real and generated frames.
    pub(crate) fn prepare(
        host: &crate::host::Host,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<PreparedPanels> {
        let texel = texel(format)?;
        let panels: Vec<PanelCopy> = PLACES
            .iter()
            .filter(|&&place| {
                SLOTS[place as usize]
                    .shown
                    .load(std::sync::atomic::Ordering::Acquire)
            })
            .filter_map(|&place| prepare_one(host, format, texel, width, height, place))
            .collect();
        (!panels.is_empty()).then_some(PreparedPanels(panels))
    }

    /// Records into `list` the copies of the panels shown into `back` (in
    /// the copy-destination state, `width` x `height` of `format`), drawing
    /// a panel first if it changed. Returns the buffers copied from, which
    /// the caller keeps until the list has run; `None` if nothing was
    /// recorded.
    pub(crate) fn record(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Vec<ID3D12Resource>> {
        let panels = prepare(host, format, width, height)?;
        panels.record(host, list, back, format, width, height);
        Some(panels.0.into_iter().map(|p| p.buffer).collect())
    }

    /// The number of the panel at `place` now.
    fn standing(place: Place) -> Option<u64> {
        SLOTS[place as usize]
            .panel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|p| p.0)
    }

    /// `panel` drawn as `place` has it on an output `width` x `height`, and
    /// how far it stands in from the edges; none if it does not fit.
    fn drawn_as(
        place: Place,
        panel: &Panel,
        width: u32,
        height: u32,
        (fx, fy): (f32, f32),
    ) -> Option<(Picture, u32)> {
        let (picture, inset) = match place {
            Place::Middle => {
                let s = scale(panel, width, height);
                (s > 0).then_some(())?;
                (raster(panel, Look::menu(s)), 0)
            }
            Place::Corner | Place::Top => {
                let mut look = Look::corner(corner_scale(height));
                if matches!(place, Place::Corner) {
                    // The colour, how solid and how large, as chosen in the menu.
                    look.scale *= super::panels::scale();
                    look.ground = Some((
                        super::panels::background(),
                        0.9 * super::panels::opacity(),
                    ));
                }
                let (w, h) = size(panel, &look);
                (look.px(w + 2 * CORNER_INSET) <= width
                    && look.px(h + 2 * CORNER_INSET) <= height)
                    .then_some(())?;
                (raster(panel, look), look.px(CORNER_INSET))
            }
        };
        Some((squeeze(picture, fx, fy), inset))
    }

    /// The panel at place `place` drawn for `output`, if it is not the one
    /// numbered `drawn` ([`super::ahead::Draw`]).
    fn draw_for(
        place: usize,
        (width, height, _, sq): super::ahead::Output,
        drawn: u64,
    ) -> Option<(u64, Option<(Picture, u32)>)> {
        let place = PLACES[place];
        let by = (sq.0 as f32 / 4096.0, sq.1 as f32 / 4096.0);
        let number = standing(place).filter(|&number| number != drawn)?;
        let made = picture(place, drawn, (width, height), by, |panel| {
            drawn_as(place, panel, width, height, by)
        });
        Some(made.map_or((number, None), |(number, picture, inset)| {
            (number, Some((picture, inset)))
        }))
    }

    fn prepare_one(
        host: &crate::host::Host,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
    ) -> Option<PanelCopy> {
        let mut drawn = DRAWN[place as usize]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let sq = squeeze_of(width, height);
        let output = (width, height, format.0, sq);
        if drawn.as_ref().is_some_and(|d| d.output != output) {
            *drawn = None;
        }
        let d = drawn.get_or_insert_with(|| Drawn {
            output,
            buffer: None,
            number: 0,
            inset: 0,
            blend: false,
            shown: None,
        });
        let (fx, fy) = (sq.0 as f32 / 4096.0, sq.1 as f32 / 4096.0);
        let recent = d
            .shown
            .replace(std::time::Instant::now())
            .is_some_and(|at| at.elapsed() < super::ahead::STALE);
        // One that stands goes on until its next is drawn beside (`ahead`).
        let aside = d.buffer.is_some()
            && recent
            && place != Place::Middle
            && standing(place) != Some(d.number);
        let made = if aside {
            super::ahead::newer(place as usize, output, d.number, draw_for)
        } else {
            Err(())
        };
        let made = match made {
            Ok(Some((number, None))) => {
                // It does not fit: the one before stands, as when drawn here.
                d.number = number;
                None
            }
            Ok(Some((number, Some((picture, inset))))) => Some((number, picture, inset)),
            Ok(None) => None,
            Err(()) => picture(place, d.number, (width, height), (fx, fy), |panel| {
                drawn_as(place, panel, width, height, (fx, fy))
            }),
        };
        if let Some((number, picture, inset)) = made {
            if let Some(rgba) = picture
                .rgba
                .as_ref()
                .filter(|_| super::blend::ready(host, format))
            {
                let pitch = u64::from(picture.width) * 4;
                let (resource, data) = host.upload_buffer(
                    crate::hostmem::Pool::Upload,
                    pitch * u64::from(picture.height),
                )?;
                // SAFETY: the new buffer, mapped, holds the picture's rows; nothing reads it yet.
                unsafe {
                    std::ptr::copy_nonoverlapping(rgba.as_ptr().cast::<u8>(), data, rgba.len() * 4)
                };
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: picture.width,
                        Height: picture.height,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                };
                d.buffer = Some((resource, footprint));
                d.number = number;
                d.inset = 0;
                d.blend = true;
            } else {
                d.blend = false;
                let pitch = (picture.width as u64 * texel.bytes() as u64)
                    .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
                let (resource, data) = host.upload_buffer(
                    crate::hostmem::Pool::Upload,
                    pitch * u64::from(picture.height),
                )?;
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: picture.width,
                        Height: picture.height,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                };
                // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
                // picture's rows, and nothing reads it yet.
                unsafe { encode(&picture, texel, data, pitch as usize) };
                d.buffer = Some((resource, footprint));
                d.number = number;
                d.inset = inset;
            }
        }
        panel_copy(d, width, height, place)
    }

    fn panel_copy(d: &Drawn, width: u32, height: u32, place: Place) -> Option<PanelCopy> {
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        let offset = if d.blend {
            if f.Width > width || f.Height > height {
                return None;
            }
            match place {
                Place::Corner => super::panels::place(
                    (f.Width, f.Height),
                    (width, height),
                    (14 * height).div_ceil(941),
                ),
                Place::Top => (
                    (width - f.Width) / 2,
                    (24 * height).div_ceil(941),
                ),
                _ => ((width - f.Width) / 2, (height - f.Height) / 2),
            }
        } else {
            let inset = d.inset;
            if f.Width + inset > width || f.Height + inset > height {
                return None;
            }
            match place {
                Place::Middle => ((width - f.Width) / 2, (height - f.Height) / 2),
                Place::Corner => super::panels::place((f.Width, f.Height), (width, height), inset),
                Place::Top => ((width - f.Width) / 2, inset),
            }
        };
        Some(PanelCopy {
            buffer: buffer.clone(),
            footprint: *footprint,
            offset,
            blend: d.blend,
            middle: matches!(place, Place::Middle),
        })
    }

    fn record_copy(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
        panel: &PanelCopy,
    ) {
        let f = panel.footprint.Footprint;
        if panel.blend {
            let entry = match *super::OPENED.lock().unwrap_or_else(|e| e.into_inner()) {
                Some(at) if panel.middle => super::opening(at.elapsed(), width),
                _ => (0, 1.0),
            };
            super::blend::draw(
                host,
                list,
                back,
                format,
                (width, height),
                &panel.buffer,
                f.RowPitch,
                panel.offset,
                (f.Width, f.Height),
                entry,
            );
            return;
        }
        let (x, y) = panel.offset;
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&panel.buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: panel.footprint,
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        // SAFETY: an open list; the back buffer is a copy destination and
        // holds the footprint at (x, y); the caller keeps the buffer until
        // the list has run.
        unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::{Band, Panel, Row, Span, Tone};

    #[test]
    fn a_notice_goes_on_in_a_new_line_and_loses_no_letter() {
        let lines = |text| super::in_lines(text, 8);
        assert_eq!(lines(""), [""]);
        assert_eq!(lines("one two"), ["one two"]);
        assert_eq!(lines("four four"), ["four", "four"]);
        assert_eq!(
            lines("in C:\\a\\long\\path.txt now"),
            ["in", "C:\\a\\lon", "g\\path.t", "xt now"]
        );
        assert_eq!(lines("12345678 9"), ["12345678", "9"]);
        assert_eq!(lines("média é ã"), ["média é", "ã"]);
    }

    fn row(spans: &[(u16, &str)]) -> Row {
        Row {
            band: Band::Plain,
            spans: spans
                .iter()
                .map(|&(column, text)| Span {
                    column,
                    text: text.into(),
                    tone: Tone::Text,
                })
                .collect(),
        }
    }

    /// The medium panel over a grey picture, in `VSECO_PANEL_PICTURES` (nothing without it).
    #[test]
    fn panel_picture() {
        let Some(dir) = vectraseco_core::env::var_os("VSECO_PANEL_PICTURES") else {
            return;
        };
        let text = |column, text: &str, tone| Span { column, text: text.into(), tone };
        let line = |spans| Row { band: Band::Plain, spans };
        let panel = Panel {
            columns: 30,
            rows: vec![
                Row { band: Band::Head, spans: vec![text(0, "58", Tone::Heading), text(5, "fps", Tone::Dim), text(23, "17.2 ms", Tone::Value)] },
                Row { band: Band::Bars((0..120).map(|i| (90 + (i * 37 % 60) as u8, Tone::Value)).collect(), vec![106, 213]), spans: Vec::new() },
                line(vec![text(0, "1% low", Tone::Dim), text(14, "44 fps 22.7 ms", Tone::Value)]),
                line(vec![text(0, "VRAM", Tone::Dim), text(12, "5.1 / 6.0 / 7.2 GB", Tone::Value)]),
                line(vec![text(8, "em uso / alvo / limite", Tone::Dim)]),
            ],
        };
        let mut look = super::Look::corner(1.5);
        look.ground = Some((super::panels::background(), 0.45));
        let picture = super::raster(&panel, look);
        let mut out = format!("P6 {} {} 255\n", picture.width, picture.height).into_bytes();
        for [r, g, b, a] in picture.rgba.expect("blended") {
            for (c, under) in [(r, 120u32), (g, 130), (b, 150)] {
                out.push(((u32::from(c) * u32::from(a) + under * (255 - u32::from(a))) / 255) as u8);
            }
        }
        std::fs::write(std::path::Path::new(&dir).join("medium.ppm"), out).expect("written");
    }

    fn columns(row: &Row) -> Vec<u16> {
        row.spans.iter().map(|s| s.column).collect()
    }

    #[test]
    fn a_panel_whose_labels_fit_keeps_its_width() {
        let panel = Panel {
            columns: 30,
            rows: vec![row(&[(0, "named by no pool"), (24, "504 MB")])],
        }
        .fit(0);
        assert_eq!(panel.columns, 30);
        assert_eq!(columns(&panel.rows[0]), [0, 24]);
    }

    #[test]
    fn a_long_label_widens_the_panel_and_moves_its_value_out() {
        let panel = Panel {
            columns: 30,
            rows: vec![
                row(&[(0, "não nomeada por nenhum pool"), (24, "504 MB")]),
                row(&[(0, "RAM"), (24, "6.3 GB")]),
            ],
        }
        .fit(0);
        // 27 columns of label, two clear, six of value.
        assert_eq!(panel.columns, 35);
        assert_eq!(columns(&panel.rows[0]), [0, 29]);
        assert_eq!(columns(&panel.rows[1]), [0, 29]);
    }

    #[test]
    fn a_title_past_the_edge_widens_the_panel() {
        let panel = Panel {
            columns: 40,
            rows: vec![row(&[
                (0, "Carregando cache de pipelines"),
                (27, "46016 / 84251"),
            ])],
        }
        .fit(0);
        assert_eq!(panel.columns, 44);
        assert_eq!(columns(&panel.rows[0]), [0, 31]);
    }

    #[test]
    fn the_width_does_not_fall_under_the_least_asked() {
        let panel = Panel {
            columns: 30,
            rows: vec![row(&[(0, "RAM"), (24, "6.3 GB")])],
        }
        .fit(33);
        assert_eq!(panel.columns, 33);
        assert_eq!(columns(&panel.rows[0]), [0, 27]);
    }

    #[test]
    fn a_head_rows_large_figure_counts_twice() {
        let head = Row {
            band: Band::Head,
            spans: vec![
                Span {
                    column: 0,
                    text: "144".into(),
                    tone: Tone::Heading,
                },
                Span {
                    column: 7,
                    text: "(288)".into(),
                    tone: Tone::Text,
                },
                Span {
                    column: 13,
                    text: "fps".into(),
                    tone: Tone::Dim,
                },
                Span {
                    column: 23,
                    text: "6.9 ms".into(),
                    tone: Tone::Value,
                },
            ],
        };
        let panel = Panel {
            columns: 29,
            rows: vec![head],
        }
        .fit(0);
        assert_eq!(panel.columns, 29);
    }
}
