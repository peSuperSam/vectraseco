//! The rows of the Vectra screen: which there are, in what tab, the values
//! each one offers and what choosing one does. How they look is
//! `super::look`'s.
//!
//! Each value is offered once. The default is one of them and is marked:
//! choosing it is the same as putting the option back to its default, so
//! nothing is kept for it. Every row and value is there on every PC: one that
//! this PC cannot have is dim and cannot be chosen, and a row without effect
//! as the other options stand is dim ([`Here`]). An option without a row
//! still counts from the settings file.

use vectraseco_game::settings::{Target, When, size_of};
use vectraseco_gpu::hwinfo::Vendor;

use crate::modules::gameinput::mouse;

use super::extra::{self, STARTS, Store};
use super::recommend::{self, Family};
use super::{Opt, State, menu};

/// A row, by what it sets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Id {
    /// An option of the settings file.
    Opt(&'static str),
    /// The field of view on foot, and in a vehicle, of the view in use.
    FovFoot,
    FovVehicle,
    /// One of [`STARTS`].
    Start(&'static str),
    /// `ds_triggers` and `ds_trigger_strength`.
    Triggers,
    /// `ds_haptics`.
    Haptics,
    /// `perf_overlay` and what shows now.
    Panel,
    KeyboardDriving,
    Console,
    /// The size of this screen's text.
    Text,
    /// NVIDIA's shader heap.
    Heap,
    /// Opens the keys' screen.
    Keys,
    /// The keys' profile, and one key (an index into `mouse::CONTROLS`).
    Profile,
    Bind(usize),
    Recommend,
    Export,
    Import,
    Restart,
    BenchRun,
    BenchRecord,
}

/// What a row is changed with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// Off (its first value) or on.
    Switch,
    List,
    /// Values in order, on a bar.
    Bar,
    /// Does something, or opens another screen.
    Button,
    /// A key, set by pressing it.
    Key,
}

pub(super) struct Row {
    pub(super) id: Id,
    pub(super) kind: Kind,
    pub(super) name: String,
    pub(super) about: String,
    /// Its values in the order shown (a button's word, a key's names: the one).
    pub(super) values: Vec<String>,
    /// What [`set`] takes for each value.
    pub(super) picks: Vec<usize>,
    /// The values this PC cannot have: shown, not chosen (none when empty).
    pub(super) blocked: Vec<bool>,
    /// The value it has, where that is one of them.
    pub(super) at: Option<usize>,
    pub(super) default: Option<usize>,
    /// Fixed from outside (the launcher's command line or environment).
    pub(super) locked: bool,
    /// There, but without effect as the other options stand.
    pub(super) dim: bool,
    /// A change of it waits for the next start.
    pub(super) restarts: bool,
    /// Such a change waits now.
    pub(super) pending: bool,
    /// Chosen, but this PC cannot do it now.
    pub(super) unavailable: bool,
}

impl Row {
    /// Whether this PC cannot have the value at `k`.
    pub(super) fn is_blocked(&self, k: usize) -> bool {
        self.blocked.get(k).copied().unwrap_or(false)
    }
}

#[cfg(test)]
impl Row {
    /// A row for a painting's test.
    pub(super) fn sample(name: &str, kind: Kind, values: &[&str]) -> Row {
        Row {
            id: Id::Text,
            kind,
            name: name.to_owned(),
            about: "What it does.".to_owned(),
            values: values.iter().map(|v| (*v).to_owned()).collect(),
            picks: (0..values.len()).collect(),
            blocked: Vec::new(),
            at: Some(0),
            default: Some(0),
            locked: false,
            dim: false,
            restarts: true,
            pending: true,
            unavailable: false,
        }
    }
}

/// The tabs, by the message key of their names, and their rows.
pub(super) const TABS: &[(&str, &[Id])] = &[
    ("vectra.tab.general", &[Id::Opt("language"), Id::Console, Id::Recommend, Id::Export, Id::Import, Id::Restart]),
    (
        "vectra.tab.video",
        &[
            Id::Start("display_mode"),
            Id::Opt("resolution"),
            Id::Opt("frame_rate"),
            Id::Start("stretch"),
            Id::Opt("hdr"),
            Id::Opt("hdr_paper_white"),
            Id::Opt("hdr_peak_nits"),
            Id::Opt("gamma"),
            Id::Opt("exposure"),
            Id::Opt("motion_blur"),
            Id::Opt("motion_blur_scale"),
            Id::Opt("vignette"),
            Id::Opt("film_grain"),
            Id::Opt("lens_flares"),
            Id::Opt("first_person"),
            Id::FovFoot,
            Id::FovVehicle,
        ],
    ),
    (
        "vectra.tab.performance",
        &[
            Id::Opt("upscaler"),
            Id::Opt("upscaler_mode"),
            Id::Opt("upscaler_sharpening"),
            Id::Opt("scaling_mode"),
            Id::Opt("frame_generation"),
            Id::Opt("frame_generator"),
            Id::Opt("limiter_mode"),
            Id::Opt("reflex"),
            Id::Opt("antilag2"),
            Id::Opt("texture_detail"),
        ],
    ),
    (
        "vectra.tab.controls",
        &[
            Id::Start("controls"),
            Id::Start("prompts"),
            Id::Start("sensitivity"),
            Id::Start("invert_y"),
            Id::Start("wheel_invert"),
            Id::Start("vehicle_auto_center"),
            Id::KeyboardDriving,
            Id::Keys,
            Id::Triggers,
            Id::Haptics,
            Id::Start("haptics_gain"),
            Id::Start("ds_lightbar"),
        ],
    ),
    (
        "vectra.tab.interface",
        &[
            Id::Opt("hud_scale"),
            Id::Opt("hud_placement"),
            Id::Panel,
            Id::Start("panel_corner"),
            Id::Start("panel_scale"),
            Id::Start("panel_opacity"),
            Id::Start("panel_color"),
            Id::Text,
        ],
    ),
    ("vectra.tab.benchmark", &[Id::BenchRun, Id::BenchRecord]),
    (
        "vectra.tab.advanced",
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
            Id::Start("stream_budget"),
            Id::Start("card_budget"),
            Id::Heap,
            Id::Opt("nvapi_cvv"),
            Id::Start("fg_backend"),
            Id::Start("mfg_unlocker"),
        ],
    ),
];

/// The sizes of this screen's text: kept value, message key, scale.
pub(super) const TEXTS: [(&str, &str, f32); 4] =
    [("small", "look.text.small", 1.0), ("medium", "look.text.medium", 1.12), ("large", "look.text.large", 1.25), ("xlarge", "look.text.xlarge", 1.4)];

/// The text size kept in the menu's file (the smallest when none).
pub(super) fn text_size(s: &State) -> usize {
    let kept = menu::value(s, "text");
    TEXTS.iter().position(|t| Some(t.0) == kept.as_deref()).unwrap_or(0)
}

/// Shader heaps in MiB: the driver's own, and those `nv-profile` sets.
const HEAPS: [u32; 3] = [extra::HEAP_DEFAULT, 1024, 2048];

/// What of this PC, and of the options as they stand, decides which rows and
/// values there are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Here {
    pub(super) vendor: Vendor,
    pub(super) dlss: bool,
    pub(super) fsr: bool,
    pub(super) ditto: bool,
    /// The card has DLSS frame generation of its own.
    pub(super) dlss_frames: bool,
    /// The most frames generated to one of the title's.
    pub(super) generated: u32,
    /// A generator answered, or none was asked yet.
    pub(super) offered: bool,
    /// Streamline's files are there.
    pub(super) streamline: bool,
    /// NVIDIA's shader heap was read, and the mapped memory is not there already.
    pub(super) heap: bool,
    pub(super) mapped: bool,
    pub(super) hdr: bool,
    pub(super) bars: bool,
    /// The window is wider than 16:9.
    pub(super) wide: bool,
    /// A PlayStation pad is connected.
    pub(super) dualsense: bool,
    pub(super) haptics: bool,
    pub(super) upscales: bool,
    pub(super) generates: bool,
    pub(super) capped: bool,
    pub(super) blurs: bool,
    pub(super) panel: bool,
    pub(super) first_person: bool,
    /// Anti-Lag 2 goes together with the frame generation in use.
    pub(super) lag_beside: bool,
    /// AMD's denoiser runs here.
    pub(super) denoises: bool,
    /// The visual quality chosen.
    pub(super) quality: u8,
}

/// Four frames shown for one: what a card is taken to do before the generator
/// has said it.
const GENERATED_UNKNOWN: u32 = 5;

impl Here {
    pub(super) fn read(s: &State) -> Here {
        use vectraseco_gpu::{dlss, dlssfg, nvapi, planes, slfg};
        static STREAMLINE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let offered = dlssfg::offered();
        let hw = recommend::hardware();
        let family = recommend::family(hw);
        let on = |key: &str| opt_of(s, key).and_then(value_of).is_some_and(|v| v != 0.0);
        let output = output_size(s);
        let nvidia = hw.vendor == Vendor::Nvidia;
        let dlss_frames = matches!(family, Family::Rtx40 | Family::Rtx50);
        let generates = on("frame_generation");
        Here {
            vendor: hw.vendor,
            dlss: nvidia && dlss::there(dlss::DLSS),
            fsr: dlss::there(dlss::FSR),
            ditto: dlss::there(dlss::DITTO),
            dlss_frames,
            generated: offered.as_ref().map_or(GENERATED_UNKNOWN, |(_, most)| (*most).max(1)),
            offered: offered.is_ok(),
            // (Files on the disk, which do not change while the game runs.)
            streamline: nvidia && *STREAMLINE.get_or_init(|| slfg::find_runtime().is_ok()),
            heap: nvidia && extra::heap().is_some(),
            mapped: nvidia && !nvapi::needless(),
            hdr: on("hdr"),
            bars: planes::window_leaves_bars(output),
            wide: planes::window_is_wide(),
            dualsense: crate::modules::gameinput::playstation_pad_connected(),
            haptics: menu::value(s, "ds_haptics").as_deref() != Some("0"),
            upscales: opt_of(s, "upscaler").and_then(value_of).is_none_or(|v| v != 0.0),
            generates,
            capped: opt_of(s, "frame_rate").and_then(|o| value_of(o).or(o.title)).is_none_or(|v| v != 0.0),
            blurs: opt_of(s, "motion_blur").and_then(|o| value_of(o).or(o.title)).is_none_or(|v| v != 0.0),
            panel: panel(s) != 0,
            first_person: crate::firstperson::on(),
            lag_beside: vectraseco_gpu::antilag::beside_generation(),
            denoises: hw.vendor == Vendor::Amd && vectraseco_gpu::rayregen::offered(),
            quality: opt_of(s, "visual_quality").and_then(value_of).unwrap_or(0.0) as u8,
        }
    }

    /// Whether this PC cannot have what the row sets: another make of card, or
    /// something it needs that is not there.
    fn lacks(&self, id: Id) -> bool {
        match id {
            Id::Opt("reflex") | Id::Start("mfg_unlocker") => self.vendor != Vendor::Nvidia,
            Id::Opt("antilag2") => self.vendor != Vendor::Amd,
            Id::Opt("ray_regeneration") => !self.denoises,
            Id::Opt("nvapi_cvv") => !self.mapped,
            Id::Start("fg_backend") => !self.streamline,
            Id::Heap => !self.heap,
            _ => false,
        }
    }

    /// Whether the row has no effect as the other options, the window and the
    /// pad stand now. It can still be set, for when they change.
    fn idle(&self, id: Id) -> bool {
        match id {
            Id::Opt(key) => match key {
                "hdr_paper_white" | "hdr_peak_nits" => !self.hdr,
                "motion_blur_scale" => !self.blurs,
                "upscaler_mode" | "upscaler_sharpening" | "frame_generation" => !self.upscales,
                "scaling_mode" => self.upscales,
                "frame_generator" => !self.generates,
                "limiter_mode" => !(self.generates && self.capped),
                "antilag2" => self.generates && !self.lag_beside,
                "hud_placement" => !self.wide,
                _ => false,
            },
            Id::Start(key) => match key {
                "stretch" => !self.bars,
                "haptics_gain" => !(self.dualsense && self.haptics),
                "ds_lightbar" => !self.dualsense,
                "panel_corner" | "panel_scale" | "panel_opacity" | "panel_color" => !self.panel,
                _ => false,
            },
            Id::Triggers | Id::Haptics => !self.dualsense,
            _ => false,
        }
    }

    /// Whether a value of an option can be had here.
    fn offers(&self, key: &str, value: f64) -> bool {
        match (key, value as u32) {
            ("upscaler", 1) => self.dlss,
            ("upscaler", 2) => self.fsr,
            ("upscaler" , 3) | ("frame_generator", 4) => self.ditto,
            ("frame_generator", 1) => self.dlss_frames,
            ("frame_generation", n) => n <= self.generated,
            _ => true,
        }
    }
}

fn opt_at(s: &State, key: &str) -> Option<usize> {
    s.opts.iter().position(|o| o.def.key == key)
}

fn opt_of<'a>(s: &'a State, key: &str) -> Option<&'a Opt> {
    opt_at(s, key).map(|o| &s.opts[o])
}

/// The value an option has from the environment or the file, if any.
fn value_of(opt: &Opt) -> Option<f64> {
    match &opt.env {
        Some((_, v)) => Some(*v),
        None => opt.wanted.map(|i| opt.def.choices[i].value),
    }
}

/// The output size chosen (at the next start), else the console's default.
pub(super) fn output_size(s: &State) -> (u32, u32) {
    match opt_of(s, "resolution").and_then(value_of) {
        Some(v) => size_of(v),
        None if crate::console::current() == crate::console::Console::SeriesS => (1920, 1080),
        None => (3840, 2160),
    }
}

fn t(key: &str) -> &str {
    vectraseco_core::i18n::text(key)
}

/// The rows of a tab that have a use here.
pub(super) fn of_tab(s: &State, here: &Here, tab: usize) -> Vec<Row> {
    TABS[tab].1.iter().filter_map(|&id| row(s, here, id)).collect()
}

/// These rows, those of them that have a use here.
pub(super) fn of_ids(s: &State, here: &Here, ids: &[Id]) -> Vec<Row> {
    ids.iter().filter_map(|&id| row(s, here, id)).collect()
}

/// The rows of the keys' screen: the profile, then each action.
pub(super) fn of_keys(s: &State, here: &Here) -> Vec<Row> {
    std::iter::once(Id::Profile)
        .chain((0..mouse::CONTROLS.len()).map(Id::Bind))
        .filter_map(|id| row(s, here, id))
        .collect()
}

/// The option a field-of-view row sets: the one of the view in use.
fn fov_key(here: &Here, vehicle: bool) -> &'static str {
    match (here.first_person, vehicle) {
        (false, false) => "fov_third_on_foot",
        (false, true) => "fov_third_vehicle",
        (true, false) => "fov_first_on_foot",
        (true, true) => "fov_first_vehicle",
    }
}

/// The name of a row in the messages: `vectra.<this>.name` and `.about`.
fn text_key(id: Id) -> &'static str {
    match id {
        Id::Opt("reflex") => "low_latency",
        Id::Opt("antilag2") => "low_latency_amd",
        Id::Opt(key) | Id::Start(key) => key,
        Id::FovFoot => "fov_foot",
        Id::FovVehicle => "fov_vehicle",
        Id::Triggers => "triggers",
        Id::Haptics => "haptics",
        Id::Panel => "panel",
        Id::KeyboardDriving => "keyboard_driving",
        Id::Console => "console",
        Id::Text => "text",
        Id::Heap => "heap",
        Id::Keys => "keys",
        Id::Profile => "profile",
        Id::Bind(i) => mouse::CONTROLS[i].key,
        Id::Recommend => "recommend",
        Id::Export => "export",
        Id::Import => "import",
        Id::Restart => "restart",
        Id::BenchRun => "bench_run",
        Id::BenchRecord => "bench_record",
    }
}

pub(super) fn name(id: Id) -> String {
    match id {
        Id::Bind(i) => t(&format!("vectra.key.{}.name", mouse::CONTROLS[i].key)).to_owned(),
        _ => t(&format!("vectra.{}.name", text_key(id))).to_owned(),
    }
}

fn about(id: Id) -> String {
    match id {
        // The three keys that are held while the mouse moves a stick.
        Id::Bind(i) if matches!(mouse::CONTROLS[i].key, "right_stick_mouse" | "left_stick_drag" | "right_stick_drag") => {
            t("vectra.key.hold.about").to_owned()
        }
        Id::Bind(_) => t("vectra.key.about").to_owned(),
        _ => t(&format!("vectra.{}.about", text_key(id))).to_owned(),
    }
}

/// What a start option's row says beside the list: the Streaming budget also
/// warns while it is `mb` and a card of `card_mb` has no room for that.
fn start_about(id: Id, key: &str, mb: u64, card_mb: u64) -> String {
    let about = about(id);
    if key == "stream_budget" && vectraseco_gpu::pager::past_card(mb << 20, card_mb << 20) {
        format!("{about}\n{}", t("vectra.note.stream_budget"))
    } else {
        about
    }
}

/// The options whose values are numbers from low to high, shown on a bar.
fn on_bar(key: &str) -> bool {
    matches!(
        key,
        "gamma"
            | "exposure"
            | "motion_blur_scale"
            | "upscaler_sharpening"
            | "scaling_mode"
            | "hud_scale"
            | "hdr_paper_white"
            | "fov_third_on_foot"
            | "fov_third_vehicle"
            | "fov_first_on_foot"
            | "fov_first_vehicle"
            | "object_detail_distance"
            | "sensitivity"
            | "haptics_gain"
            | "panel_scale"
            | "panel_opacity"
    )
}

/// The title's gamma that shows as 0.
const GAMMA_MIDDLE: f64 = 15.0;

/// A number as this language writes it.
fn decimal(text: &str) -> String {
    let language = vectraseco_core::i18n::language();
    if language == "en" || language.starts_with("zh") { text.to_owned() } else { text.replace('.', ",") }
}

fn short(v: f64) -> String {
    let t = format!("{v:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn percent(v: f64) -> String {
    format!("{}%", (v * 100.0).round())
}

/// The render scale of a value of the title's `scaling_mode`, from its text ("2/3").
fn ratio(text: &str) -> Option<f64> {
    let (a, b) = text.split_once('/')?;
    Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)
}

/// A value of an option as it is shown: `v` the number, `text` its choice's
/// text (or the number's own).
fn shown(s: &State, opt: &Opt, v: f64, text: &str) -> String {
    let (w, h) = output_size(s);
    match opt.def.key {
        "resolution" => {
            let (w, h) = size_of(v);
            format!("{w} × {h}")
        }
        "frame_rate" if v == 0.0 => t("vectra.v.no_limit").to_owned(),
        "gamma" => signed(v - GAMMA_MIDDLE),
        "exposure" => decimal(&signed(v)),
        "motion_blur_scale" | "upscaler_sharpening" | "hud_scale" | "object_detail_distance" => percent(v),
        "hdr_paper_white" | "hdr_peak_nits" => format!("{} nits", short(v)),
        "scaling_mode" => match ratio(text) {
            Some(r) => format!("{} · {} × {}", percent(r), (f64::from(w) * r).round(), (f64::from(h) * r).round()),
            None => text.to_owned(),
        },
        "upscaler_mode" => {
            let side = |x: u32| ((f64::from(x) * v / 16.0).round() as u32 * 16).max(16);
            format!("{} · {} × {}", super::display_choice(opt.def.target, text), side(w), side(h))
        }
        "upscaler" | "frame_generator" => match text {
            "off" => t("menu.choice.off").to_owned(),
            "dittosr" => "DittoSR".to_owned(),
            "ditto" => "Ditto".to_owned(),
            other => other.to_uppercase(),
        },
        "visual_quality" => t(match text {
            "high" => "vectra.v.quality_high",
            "maximum" => "vectra.v.quality_max",
            _ => "vectra.v.quality_console",
        })
        .to_owned(),
        "hud_placement" => t(if v == 0.0 { "vectra.v.centered" } else { "vectra.v.edges" }).to_owned(),
        key if key.starts_with("fov_") => format!("{}°", short(v)),
        _ => super::display_choice(opt.def.target, text),
    }
}

fn signed(v: f64) -> String {
    if v > 0.0 { format!("+{}", short(v)) } else { short(v) }
}

/// Where a value stands among an option's, low to high; none for one whose
/// values are not numbers in order.
fn rank(key: &str, v: f64, text: &str) -> Option<f64> {
    match key {
        "resolution" => {
            let (w, h) = size_of(v);
            Some(-(f64::from(w) * f64::from(h)))
        }
        "frame_rate" => Some(if v == 0.0 { f64::MAX } else { v }),
        "scaling_mode" => ratio(text),
        _ if on_bar(key) => Some(v),
        _ => None,
    }
}

/// What an option is when nothing is chosen.
enum Unset {
    /// This value.
    Value(f64),
    /// Decided while the title runs.
    Automatic,
    /// The title's own, not seen yet.
    Unknown,
}

fn default_of(here: &Here, opt: &Opt) -> Unset {
    match opt.def.target {
        Target::Field { .. } | Target::OutputSize { .. } => {
            opt.raised(here.quality).or(opt.title).map_or(Unset::Unknown, Unset::Value)
        }
        Target::Upscaler => Unset::Value(if here.dlss { 1.0 } else { 2.0 }),
        Target::FrameGenerator => Unset::Value(if here.dlss_frames { 1.0 } else { 2.0 }),
        Target::UpscalerScale => Unset::Value(0.5),
        Target::HdrPeakNits => Unset::Automatic,
        Target::HdrPaperWhite => Unset::Value(150.0),
        Target::HudScale | Target::Reflex | Target::Vignette | Target::FilmGrain | Target::LensFlares => Unset::Value(1.0),
        // The title's own is about 79: the narrowest offered.
        Target::Fov(_) => Unset::Value(opt.def.choices[0].value),
        Target::Language => {
            let system = vectraseco_core::i18n::system_language();
            opt.def.choices.iter().find(|c| c.text == system).map_or(Unset::Unknown, |c| Unset::Value(c.value))
        }
        Target::Sharpening
        | Target::Exposure
        | Target::HdrOutput
        | Target::HudPlacement
        | Target::AntiLag2
        | Target::FrameGeneration
        | Target::LimiterMode
        | Target::TextureDetail
        | Target::VisualQuality
        | Target::RayRegeneration
        | Target::NvapiCvv
        | Target::FirstPerson
        | Target::WeatherFix => Unset::Value(0.0),
    }
}

/// One value of a row being made.
struct Value {
    /// What [`set`] takes: an option's pick as `menu::pick` counts, a start
    /// option's index.
    pick: usize,
    blocked: bool,
    text: String,
    rank: Option<f64>,
}

fn opt_row(s: &State, here: &Here, id: Id, key: &'static str) -> Option<Row> {
    let opt = opt_of(s, key)?;
    let when = matches!(opt.when(s.live), When::Start(_));
    let mut row = Row {
        id,
        kind: if on_bar(key) { Kind::Bar } else { Kind::List },
        name: name(id),
        about: about(id),
        values: Vec::new(),
        picks: Vec::new(),
        blocked: Vec::new(),
        at: None,
        default: None,
        locked: false,
        dim: false,
        restarts: when,
        pending: when && opt.env.is_none() && opt.wanted != opt.running,
        unavailable: key == "frame_generation" && here.generates && here.upscales && !here.offered,
    };
    if let Some((_, v)) = &opt.env {
        row.values = vec![shown(s, opt, *v, &opt.number(*v))];
        row.picks = vec![0];
        row.at = Some(0);
        row.locked = true;
        row.kind = Kind::List;
        return Some(row);
    }
    let same = |a: f64, b: f64| (a - b).abs() < 1e-4;
    let default = default_of(here, opt);
    let mut values: Vec<Value> = Vec::new();
    let mut found = false;
    for (i, c) in opt.def.choices.iter().enumerate() {
        let is_default = matches!(default, Unset::Value(v) if same(v, c.value));
        found |= is_default;
        let pick = if is_default { 0 } else { i + 1 };
        let blocked = !(is_default || here.offers(key, c.value));
        values.push(Value { pick, blocked, text: shown(s, opt, c.value, c.text), rank: rank(key, c.value, c.text) });
    }
    match default {
        // The title's own value is none of those offered.
        Unset::Value(v) if !found => {
            let text = opt.number(v);
            values.insert(0, Value { pick: 0, blocked: false, text: shown(s, opt, v, &text), rank: rank(key, v, &text) });
        }
        Unset::Automatic => values.insert(0, Value { pick: 0, blocked: false, text: t("menu.choice.auto").to_owned(), rank: None }),
        _ => {}
    }
    if values.iter().all(|v| v.rank.is_some()) {
        values.sort_by(|a, b| a.rank.partial_cmp(&b.rank).unwrap_or(std::cmp::Ordering::Equal));
    }
    let texts: Vec<&str> = opt.def.choices.iter().map(|c| c.text).collect();
    if texts == ["off", "on"] && values.len() == 2 {
        row.kind = Kind::Switch;
    }
    row.default = values.iter().position(|v| v.pick == 0);
    row.at = match opt.wanted {
        // (A value kept that is the default's: the same place.)
        Some(i) => values.iter().position(|v| v.pick == i + 1).or(row.default),
        None => row.default,
    };
    row.blocked = values.iter().map(|v| v.blocked).collect();
    // (Kept from another PC, or by hand.)
    row.unavailable |= row.at.is_some_and(|at| row.is_blocked(at));
    (row.picks, row.values) = values.into_iter().map(|v| (v.pick, v.text)).unzip();
    Some(row)
}

/// The name of a start option's value.
fn start_value(key: &str, value: &str, text: &'static str) -> String {
    match key {
        "sensitivity" => decimal(value),
        "stream_budget" | "card_budget" if !value.is_empty() => {
            let mb: u32 = value.parse().unwrap_or(0);
            // (Round for the player: the streaming's are thousands, the card's binary.)
            format!("{} GB", if mb % 1024 == 0 { mb / 1024 } else { mb / 1000 })
        }
        _ => extra::name(text).to_owned(),
    }
}

fn start_row(s: &State, id: Id, key: &'static str) -> Option<Row> {
    let i = extra::start(key)?;
    let o = &STARTS[i];
    let (now, default) = (extra::current(s, i), extra::default_of(o));
    let mut values: Vec<Value> = o
        .values
        .iter()
        .enumerate()
        .map(|(j, &(value, text))| Value {
            pick: j,
            blocked: false,
            text: start_value(key, value, text),
            rank: on_bar(key).then(|| value.parse().unwrap_or(0.0)),
        })
        .collect();
    if on_bar(key) {
        values.sort_by(|a, b| a.rank.partial_cmp(&b.rank).unwrap_or(std::cmp::Ordering::Equal));
    }
    let switch = o.values.len() == 2 && o.values.iter().all(|v| matches!(v.1, "menu.choice.off" | "menu.choice.on"));
    if switch {
        values.sort_by_key(|v| o.values[v.pick].1 == "menu.choice.on");
    }
    let restarts = extra::needs_restart(key);
    let find = |values: &[Value], pick: usize| values.iter().position(|v| v.pick == pick);
    let locked = extra::fixed(i);
    // (Fixed from outside: what the launch asked for, not what the file has.)
    let mb = if locked { vectraseco_gpu::pager::asked_budget() >> 20 } else { o.values[now].0.parse().unwrap_or(0) };
    Some(Row {
        id,
        kind: if switch {
            Kind::Switch
        } else if on_bar(key) {
            Kind::Bar
        } else {
            Kind::List
        },
        name: name(id),
        about: start_about(id, key, mb, recommend::hardware().vram_mb),
        at: find(&values, now),
        default: find(&values, default),
        picks: values.iter().map(|v| v.pick).collect(),
        blocked: Vec::new(),
        values: values.into_iter().map(|v| v.text).collect(),
        locked,
        dim: false,
        restarts,
        pending: restarts && !locked && o.store == Store::Menu && menu::waits(s, key),
        unavailable: false,
    })
}

/// A row whose values are these and picked by their place.
fn plain(id: Id, kind: Kind, values: Vec<String>, at: usize, default: usize) -> Row {
    Row {
        id,
        kind,
        name: name(id),
        about: about(id),
        picks: (0..values.len()).collect(),
        blocked: Vec::new(),
        values,
        at: Some(at),
        default: Some(default),
        locked: false,
        dim: false,
        restarts: false,
        pending: false,
        unavailable: false,
    }
}

fn off_on() -> Vec<String> {
    vec![t("menu.choice.off").to_owned(), t("menu.choice.on").to_owned()]
}

fn button(id: Id) -> Row {
    let word = match id {
        Id::Keys => "vectra.v.open",
        Id::Recommend => "vectra.v.review",
        Id::Export => "vectra.v.export",
        Id::Import => "vectra.v.choose_file",
        Id::Restart => "vectra.v.restart",
        Id::BenchRecord => "vectra.v.record",
        _ => "vectra.v.start",
    };
    Row { at: None, default: None, ..plain(id, Kind::Button, vec![t(word).to_owned()], 0, 0) }
}

/// The triggers' strengths, `ds_trigger_strength`'s from none to full.
const TRIGGERS: [(&str, &str); 4] =
    [("off", "menu.choice.off"), ("weak", "look.intensity.weak"), ("medium", "look.intensity.medium"), ("strong", "look.intensity.strong")];

/// The panel's size chosen: 0 off, 1 small, 2 medium. What shows now, as F9
/// changes it too.
fn panel(_: &State) -> usize {
    vectraseco_gpu::overlay::perf::size() as usize
}

/// Whether something outside the menu fixes a start option.
fn start_fixed(key: &str) -> bool {
    extra::start(key).is_some_and(extra::fixed)
}

fn row(s: &State, here: &Here, id: Id) -> Option<Row> {
    if id == Id::BenchRecord && !crate::modules::gameinput::bench::can_record() {
        return None;
    }
    let mut row = made(s, here, id)?;
    row.dim |= here.idle(id);
    if here.lacks(id) {
        row.dim = true;
        row.unavailable = true;
        // (What it has now, and the way back to the default, stay.)
        row.blocked = (0..row.values.len()).map(|k| Some(k) != row.at && Some(k) != row.default).collect();
    }
    Some(row)
}

fn made(s: &State, here: &Here, id: Id) -> Option<Row> {
    Some(match id {
        Id::Opt(key) => return opt_row(s, here, id, key),
        Id::FovFoot => return opt_row(s, here, id, fov_key(here, false)),
        Id::FovVehicle => return opt_row(s, here, id, fov_key(here, true)),
        Id::Start(key) => return start_row(s, id, key),
        Id::Triggers => {
            let kept = menu::value(s, "ds_trigger_strength");
            let at = if menu::value(s, "ds_triggers").as_deref() == Some("0") {
                0
            } else {
                TRIGGERS.iter().position(|v| Some(v.0) == kept.as_deref()).unwrap_or(3)
            };
            Row {
                locked: start_fixed("ds_triggers") || start_fixed("ds_trigger_strength"),
                pending: menu::waits(s, "ds_triggers"),
                ..plain(id, Kind::List, TRIGGERS.iter().map(|v| t(v.1).to_owned()).collect(), at, 3)
            }
        }
        Id::Haptics => {
            let restarts = extra::needs_restart("ds_haptics");
            Row {
                locked: start_fixed("ds_haptics"),
                restarts,
                pending: restarts && menu::waits(s, "ds_haptics"),
                ..plain(id, Kind::Switch, off_on(), usize::from(here.haptics), 1)
            }
        }
        Id::Panel => {
            let names = ["menu.choice.off", "look.perf.small", "look.perf.medium"];
            plain(id, Kind::List, names.iter().map(|k| t(k).to_owned()).collect(), panel(s), 0)
        }
        Id::KeyboardDriving => plain(id, Kind::Switch, off_on(), usize::from(mouse::keyboard_driving_wanted()), 1),
        Id::Console => {
            let chosen = menu::series_s(s);
            let running = crate::console::current() == crate::console::Console::SeriesS;
            Row {
                locked: menu::console_fixed(),
                restarts: true,
                pending: !menu::console_fixed() && chosen != running,
                ..plain(id, Kind::List, vec!["Xbox Series X".to_owned(), "Xbox Series S".to_owned()], usize::from(chosen), 0)
            }
        }
        Id::Text => plain(id, Kind::List, TEXTS.iter().map(|x| t(x.1).to_owned()).collect(), text_size(s), 0),
        Id::Heap => {
            let read = extra::heap().flatten().unwrap_or(extra::HEAP_DEFAULT);
            let now = extra::asked().unwrap_or(read);
            let names = HEAPS.iter().map(|&mb| if mb < 1024 { format!("{mb} MB") } else { format!("{} GB", mb / 1024) });
            Row {
                at: HEAPS.iter().position(|&mb| mb == now),
                restarts: true,
                pending: now != read,
                ..plain(id, Kind::List, names.collect(), 0, 0)
            }
        }
        Id::Profile => {
            use mouse::Profile;
            let mut names = vec![t("vectra.v.classic").to_owned(), t("vectra.v.modern").to_owned()];
            let at = match mouse::profile() {
                Profile::Classic => 0,
                Profile::Modern => 1,
                Profile::Custom => 2,
            };
            // Not one to choose: what the profile becomes once a key is changed.
            if at == 2 {
                names.push(t("menu.choice.custom").to_owned());
            }
            plain(id, Kind::List, names, at, 0)
        }
        Id::Bind(i) => {
            let text = mouse::binding_text(mouse::CONTROLS[i].key).filter(|k| k != "none");
            let text = text.unwrap_or_else(|| t("vectra.v.no_key").to_owned());
            Row { at: Some(0), default: None, ..plain(id, Kind::Key, vec![text], 0, 0) }
        }
        Id::Keys | Id::Recommend | Id::Export | Id::Import | Id::Restart | Id::BenchRun | Id::BenchRecord => button(id),
    })
}

/// The value next to the one a row has: a bar ends at its ends, a list goes
/// round and past the values this PC cannot have.
pub(super) fn next(row: &Row, back: bool) -> usize {
    let n = row.values.len().max(1);
    let at = row.at.unwrap_or(0);
    match (row.kind, back) {
        (Kind::Bar, true) => at.saturating_sub(1),
        (Kind::Bar, false) => (at + 1).min(n - 1),
        _ => (1..n).map(|by| (at + if back { n - by } else { by }) % n).find(|&k| !row.is_blocked(k)).unwrap_or(at),
    }
}

/// Gives a row its value `to` (a place in its `values`).
pub(super) fn set(s: &mut State, row: &Row, to: usize) {
    if row.locked {
        s.menu.note = Some(t("vectra.note.locked").to_owned());
        return;
    }
    if row.at == Some(to) {
        return;
    }
    if row.is_blocked(to) {
        s.menu.note = Some(t("vectra.note.unavailable").to_owned());
        return;
    }
    let Some(&pick) = row.picks.get(to) else { return };
    match row.id {
        Id::Opt(key) => set_opt(s, key, pick),
        Id::FovFoot | Id::FovVehicle => set_opt(s, fov_key(&Here::read(s), row.id == Id::FovVehicle), pick),
        Id::Start(key) => {
            if let Some(i) = extra::start(key) {
                extra::set(s, i, pick);
            }
        }
        Id::Triggers => {
            // Off is a strength of its own, which applies at once.
            menu::set_value(s, "ds_triggers", None);
            set_start(s, "ds_trigger_strength", TRIGGERS[pick].0);
        }
        Id::Haptics => set_start(s, "ds_haptics", if pick == 0 { "0" } else { "auto" }),
        Id::Panel => {
            if let Some(i) = extra::start("perf_overlay") {
                extra::set(s, i, pick);
            }
        }
        Id::KeyboardDriving => {
            if let Err(e) = mouse::set_keyboard_driving(pick == 1) {
                not_saved(s, &e);
            }
        }
        Id::Console => menu::switch_console(s),
        Id::Text => menu::set_value(s, "text", (pick != 0).then_some(TEXTS[pick].0)),
        Id::Heap => {
            if !extra::set_heap(HEAPS[pick]) {
                s.menu.note = Some(t("vectra.note.heap_refused").to_owned());
            }
        }
        Id::Profile => {
            let profile = match pick {
                0 => mouse::Profile::Classic,
                1 => mouse::Profile::Modern,
                _ => return,
            };
            if let Err(e) = mouse::set_profile(profile) {
                not_saved(s, &e);
            }
        }
        Id::Bind(_) | Id::Keys | Id::Recommend | Id::Export | Id::Import | Id::Restart | Id::BenchRun | Id::BenchRecord => {}
    }
}

/// A change of `controls.ini` that applies now but could not be kept.
pub(super) fn not_saved(s: &mut State, why: &str) {
    println!("controls       menu: controls.ini not written ({why})");
    s.menu.note = Some(t("vectra.note.keys_not_saved").to_owned());
}

fn set_opt(s: &mut State, key: &str, pick: usize) {
    if let Some(o) = opt_at(s, key) {
        menu::change(s, o, menu::pick(pick));
    }
}

fn set_start(s: &mut State, key: &str, value: &str) {
    if let Some(i) = extra::start(key)
        && let Some(to) = STARTS[i].values.iter().position(|v| v.0 == value)
    {
        extra::set(s, i, to);
    }
}

/// Keeps the panel's size for the next start, unless something outside the
/// menu fixes it.
pub(super) fn keep_panel(s: &mut State, size: usize) {
    if start_fixed("perf_overlay") {
        return;
    }
    let value = ["0", "mini", "1"][size.min(2)];
    if menu::value(s, "perf_overlay").as_deref().unwrap_or("0") != value {
        menu::set_value(s, "perf_overlay", (value != "0").then_some(value));
    }
}

/// Puts a row back to its default.
pub(super) fn reset(s: &mut State, row: &Row) {
    match (row.id, row.default) {
        (Id::Bind(i), _) => {
            let key = mouse::CONTROLS[i].key;
            let change = mouse::ControlsImport { binds: vec![(key, mouse::classic_text(key).to_owned())], ..Default::default() };
            if let Err(e) = mouse::import_controls(&change) {
                not_saved(s, &e);
            }
        }
        (_, Some(to)) => set(s, row, to),
        _ => {}
    }
}

/// Puts every option back to its default, those without a row too. The keys,
/// the shader heap (the driver's, not a file of ours) and what is fixed from
/// outside stay.
pub(super) fn reset_all(s: &mut State) {
    for o in 0..s.opts.len() {
        if s.opts[o].env.is_none() {
            menu::change(s, o, None);
        }
    }
    for (i, start) in STARTS.iter().enumerate() {
        let to = extra::default_of(start);
        // (The panel may show without being kept, from a start that fixed it.)
        let panel = start.key == "perf_overlay" && panel(s) != to;
        if !extra::fixed(i) && (extra::current(s, i) != to || panel) {
            extra::set(s, i, to);
        }
    }
    if !menu::console_fixed() && menu::series_s(s) {
        menu::switch_console(s);
    }
    menu::set_value(s, "text", None);
    if !mouse::keyboard_driving_wanted()
        && let Err(e) = mouse::set_keyboard_driving(true)
    {
        not_saved(s, &e);
    }
}

/// What nothing chosen means for an option or start option, and any value of
/// one, in the words of its row (`super::recommend`'s list of changes).
pub(super) fn value_name(s: &State, key: &str, value: &str) -> String {
    let here = Here::read(s);
    if let Some(opt) = opt_of(s, key) {
        let number = match super::parse(opt.def, value) {
            Some(Some(i)) => Some(opt.def.choices[i].value),
            _ => match default_of(&here, opt) {
                Unset::Value(v) => Some(v),
                Unset::Automatic => return t("menu.choice.auto").to_owned(),
                Unset::Unknown => None,
            },
        };
        return number.map_or_else(|| "–".to_owned(), |v| shown(s, opt, v, &opt.number(v)));
    }
    let value = if value == "default" { "" } else { value };
    extra::start(key)
        .and_then(|i| STARTS[i].values.iter().find(|v| v.0 == value))
        .map_or_else(|| value.to_owned(), |v| start_value(STARTS[extra::start(key).unwrap_or(0)].key, v.0, v.1))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::settings::file::File;
    use vectraseco_game::settings::SETTINGS;

    /// A state with every option, nothing chosen, that writes to a folder of its own.
    pub(in crate::settings) fn state() -> State {
        let dir = std::env::temp_dir().join(format!("vectraseco-rows-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        State {
            path: dir.join("settings.ini"),
            file: File::parse(""),
            opts: SETTINGS
                .iter()
                .map(|def| Opt { def, wanted: None, running: None, queued: None, title: def.choices.last().map(|c| c.value), env: None })
                .collect(),
            menu: menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        }
    }

    /// A PC where every row and value has a use.
    const ALL: Here = Here {
        vendor: Vendor::Nvidia,
        dlss: true,
        fsr: true,
        ditto: true,
        dlss_frames: true,
        generated: 5,
        offered: true,
        streamline: true,
        heap: true,
        mapped: true,
        hdr: true,
        bars: true,
        wide: true,
        dualsense: true,
        haptics: true,
        upscales: true,
        generates: true,
        capped: true,
        blurs: true,
        panel: true,
        first_person: false,
        lag_beside: true,
        denoises: true,
        quality: 0,
    };

    fn choose(s: &mut State, key: &str, text: &str) {
        let o = opt_at(s, key).expect("an option");
        s.opts[o].wanted = s.opts[o].def.choices.iter().position(|c| c.text == text);
        assert!(s.opts[o].wanted.is_some(), "{key} has no {text}");
    }

    fn texts(row: &Row) -> Vec<&str> {
        row.values.iter().map(String::as_str).collect()
    }

    /// No value twice, no default that is a value of its own, and the value a
    /// row has is one of its values.
    #[test]
    fn every_value_is_offered_once_and_the_default_is_one_of_them() {
        let _held = crate::settings::test_globals();
        let s = state();
        let amd = Here { vendor: Vendor::Amd, dlss: false, dlss_frames: false, upscales: false, generates: false, ..ALL };
        for here in [ALL, amd] {
            for tab in 0..TABS.len() {
                for row in of_tab(&s, &here, tab) {
                    let mut seen = std::collections::BTreeSet::new();
                    assert!(row.values.iter().all(|v| seen.insert(v)), "{:?}: {:?}", row.id, row.values);
                    assert_eq!(row.values.len(), row.picks.len(), "{:?}", row.id);
                    assert!(row.at.is_none_or(|at| at < row.values.len()), "{:?}", row.id);
                    if !matches!(row.kind, Kind::Button | Kind::Key) && !row.locked {
                        assert!(row.default.is_some(), "{:?} has no default", row.id);
                    }
                    if row.kind == Kind::Switch {
                        assert_eq!(texts(&row), [t("menu.choice.off"), t("menu.choice.on")], "{:?}", row.id);
                    }
                }
            }
        }
    }

    /// Each option of the tabs is one the layer has.
    #[test]
    fn every_row_sets_something() {
        for id in TABS.iter().flat_map(|tab| tab.1) {
            match id {
                Id::Opt(key) => assert!(SETTINGS.iter().any(|d| d.key == *key), "{key}"),
                Id::Start(key) => assert!(extra::start(key).is_some(), "{key}"),
                _ => {}
            }
        }
    }

    #[test]
    fn choosing_the_default_keeps_nothing() {
        let _held = crate::settings::test_globals();
        let mut s = state();
        choose(&mut s, "upscaler_mode", "quality");
        let quality = opt_row(&s, &ALL, Id::Opt("upscaler_mode"), "upscaler_mode").expect("a row");
        assert_ne!(quality.at, quality.default);
        set(&mut s, &quality, quality.default.expect("a default"));
        assert_eq!(s.opts[opt_at(&s, "upscaler_mode").expect("there")].wanted, None);
        let performance = opt_row(&s, &ALL, Id::Opt("upscaler_mode"), "upscaler_mode").expect("a row");
        assert_eq!(performance.at, performance.default);
        // A value kept by name that is the default's shows as the default.
        choose(&mut s, "upscaler_mode", "performance");
        let kept = opt_row(&s, &ALL, Id::Opt("upscaler_mode"), "upscaler_mode").expect("a row");
        assert_eq!(kept.at, kept.default);
    }

    /// The title's own value has its place among the others, also when it is
    /// none of those offered.
    #[test]
    fn the_titles_own_value_stands_in_its_order() {
        let _held = crate::settings::test_globals();
        let mut s = state();
        let gamma = opt_at(&s, "gamma").expect("there");
        s.opts[gamma].title = Some(15.0);
        let row = opt_row(&s, &ALL, Id::Opt("gamma"), "gamma").expect("a row");
        let middle = row.default.expect("a default");
        assert_eq!(row.values[middle], "0");
        assert_eq!((row.values[middle - 1].as_str(), row.values[middle + 1].as_str()), ("-1", "+1"));
        s.opts[gamma].title = Some(15.5);
        let row = opt_row(&s, &ALL, Id::Opt("gamma"), "gamma").expect("a row");
        assert_eq!(row.values[row.default.expect("a default")], "+0.5");
        s.opts[gamma].title = None;
        let row = opt_row(&s, &ALL, Id::Opt("gamma"), "gamma").expect("a row");
        assert_eq!((row.at, row.default), (None, None));
    }

    /// A raised option left alone shows the raised value as what it has.
    #[test]
    fn the_visual_quality_moves_the_default_of_what_it_raises() {
        let _held = crate::settings::test_globals();
        let mut s = state();
        let sun = opt_at(&s, "directional_shadow_quality").expect("there");
        s.opts[sun].title = Some(2.0);
        let of = |s: &State, here: &Here| {
            let row = opt_row(s, here, Id::Opt("directional_shadow_quality"), "directional_shadow_quality").expect("a row");
            (row.values[row.at.expect("a value")].clone(), row.at == row.default)
        };
        assert_eq!(of(&s, &ALL), (t("menu.choice.high").to_owned(), true));
        let high = Here { quality: 1, ..ALL };
        assert_eq!(of(&s, &high), (t("menu.choice.ultra").to_owned(), true));
        choose(&mut s, "directional_shadow_quality", "low");
        assert_eq!(of(&s, &high), (t("menu.choice.low").to_owned(), false));
    }

    /// Every PC has the same rows and values: a player with another card finds
    /// DLSS, Reflex and the rest where the guides say they are.
    #[test]
    fn every_row_and_value_is_there_on_every_pc() {
        let _held = crate::settings::test_globals();
        let s = state();
        let least = Here {
            vendor: Vendor::Amd,
            dlss: false,
            fsr: false,
            ditto: false,
            dlss_frames: false,
            generated: 1,
            offered: false,
            streamline: false,
            heap: false,
            mapped: false,
            hdr: false,
            bars: false,
            wide: false,
            dualsense: false,
            haptics: false,
            upscales: false,
            generates: false,
            capped: false,
            blurs: false,
            panel: false,
            first_person: false,
            lag_beside: false,
            denoises: false,
            quality: 0,
        };
        for tab in 0..TABS.len() {
            let of = |here: &Here| of_tab(&s, here, tab).iter().map(|r| (r.id, r.values.len())).collect::<Vec<_>>();
            assert_eq!(of(&least), of(&ALL));
        }
    }

    #[test]
    fn a_streaming_budget_past_the_card_is_warned_of() {
        let (id, warning) = (Id::Start("stream_budget"), t("vectra.note.stream_budget"));
        assert!(start_about(id, "stream_budget", 3000, 8133).ends_with(warning));
        for (mb, card) in [(0, 8133), (2000, 8133), (3000, 16_304), (3000, 0)] {
            assert_eq!(start_about(id, "stream_budget", mb, card), about(id), "{mb} on {card}");
        }
        let card = Id::Start("card_budget");
        assert_eq!(start_about(card, "card_budget", 8192, 8133), about(card));
    }

    #[test]
    fn what_this_pc_cannot_have_is_dim_and_not_chosen() {
        let _held = crate::settings::test_globals();
        let mut s = state();
        let amd = Here { vendor: Vendor::Amd, dlss: false, dlss_frames: false, heap: false, streamline: false, mapped: false, generates: false, ..ALL };
        for id in [Id::Opt("reflex"), Id::Opt("nvapi_cvv"), Id::Start("mfg_unlocker"), Id::Start("fg_backend"), Id::Heap] {
            let r = row(&s, &amd, id).expect("a row");
            assert!(r.dim && r.unavailable, "{id:?}");
            assert!(!row(&s, &ALL, id).expect("a row").unavailable, "{id:?}");
        }
        assert!(!row(&s, &amd, Id::Opt("antilag2")).expect("a row").dim);
        for (lag_beside, dim) in [(true, false), (false, true)] {
            let generating = Here { generates: true, lag_beside, ..amd };
            assert_eq!(row(&s, &generating, Id::Opt("antilag2")).expect("a row").dim, dim);
        }
        let other = Here { denoises: false, ..amd };
        assert!(!row(&s, &amd, Id::Opt("ray_regeneration")).expect("a row").unavailable);
        assert!(row(&s, &other, Id::Opt("ray_regeneration")).expect("a row").unavailable);
        let upscaler = row(&s, &amd, Id::Opt("upscaler")).expect("a row");
        assert_eq!(texts(&upscaler)[1..], ["DLSS", "FSR", "DittoSR"]);
        assert_eq!(upscaler.blocked, [false, true, false, false]);
        assert!(!upscaler.unavailable);
        // Asked for by name: said, not taken. Stepping goes past it.
        set(&mut s, &upscaler, 1);
        assert_eq!(s.opts[opt_at(&s, "upscaler").expect("there")].wanted, None);
        assert_eq!(s.menu.note.as_deref(), Some(t("vectra.note.unavailable")));
        assert_eq!((next(&upscaler, true), next(&upscaler, false)), (0, 3));
        // Off now, but it can be: no effect yet, still set.
        let generator = row(&s, &amd, Id::Opt("frame_generator")).expect("a row");
        assert!(generator.dim && !generator.unavailable && generator.blocked[0]);
        let few = Here { generated: 1, ..ALL };
        assert!(few.offers("frame_generation", 1.0) && !few.offers("frame_generation", 2.0));
    }

    #[test]
    fn a_bar_ends_at_its_ends_and_a_list_goes_round() {
        let bar = Row::sample("x", Kind::Bar, &["1", "2"]);
        assert_eq!((next(&bar, true), next(&bar, false)), (0, 1));
        let list = Row::sample("x", Kind::List, &["1", "2"]);
        assert_eq!((next(&list, true), next(&list, false)), (1, 1));
    }

    fn catalogs() -> Vec<(&'static str, std::collections::BTreeMap<&'static str, &'static str>)> {
        use vectraseco_core::i18n;
        i18n::languages().map(|(tag, _)| (tag, i18n::messages(tag).iter().copied().collect())).collect()
    }

    /// The menu's texts in every language: a short name without a full stop, an
    /// explanation, and none of the layer's inner words.
    #[test]
    fn the_texts_keep_their_rules_in_every_language() {
        const INNER: [&str; 12] = [".ini", ".dll", ".txt", ".log", "vseco_", "olyport", "larp", "f10", "nvngx", "hook", "back buffer", "0x"];
        let ids = TABS.iter().flat_map(|tab| tab.1.iter().copied()).chain([Id::Profile]).chain((0..mouse::CONTROLS.len()).map(Id::Bind));
        let keys: Vec<String> = ids
            .map(|id| match id {
                Id::Bind(i) => format!("vectra.key.{}", mouse::CONTROLS[i].key),
                _ => format!("vectra.{}", text_key(id)),
            })
            .collect();
        for (tag, messages) in catalogs() {
            let of = |key: String| *messages.get(key.as_str()).unwrap_or_else(|| panic!("{tag} has no {key}"));
            for key in &keys {
                let name = of(format!("{key}.name"));
                let about = of(if key.starts_with("vectra.key.") { "vectra.key.about".to_owned() } else { format!("{key}.about") });
                assert!((1..=28).contains(&name.chars().count()), "{tag} {key}: {name:?} is {} long", name.chars().count());
                assert!(!name.ends_with('.'), "{tag} {key}: {name:?}");
                assert!(about.ends_with(['.', '。']), "{tag} {key}: {about:?}");
                assert!(about.chars().count() <= 150, "{tag} {key}: {about:?}");
            }
            for (key, text) in messages.iter().filter(|m| m.0.starts_with("vectra.")) {
                let lower = text.to_lowercase();
                assert!(!INNER.iter().any(|w| lower.contains(w)), "{tag} {key}: {text:?}");
            }
        }
    }

    /// The names of a start option's values, and of the title's choices, are
    /// each their own in every language.
    #[test]
    fn no_value_has_the_name_of_another_in_any_language() {
        let sets: Vec<Vec<&str>> = STARTS
            .iter()
            .map(|o| o.values.iter().map(|v| v.1).collect())
            .chain([
                TEXTS.iter().map(|x| x.1).collect(),
                vec!["menu.choice.low", "menu.choice.medium", "menu.choice.high", "menu.choice.ultra", "menu.choice.custom", "menu.choice.special"],
                vec![
                    "menu.choice.native",
                    "menu.choice.ultra_quality",
                    "menu.choice.quality",
                    "menu.choice.balanced",
                    "menu.choice.performance",
                    "menu.choice.ultra_performance",
                ],
                vec!["menu.choice.off", "menu.choice.on", "menu.choice.boost"],
                vec!["menu.choice.full", "menu.choice.1_level_down", "menu.choice.2_levels_down"],
                vec!["menu.choice.rendered", "menu.choice.displayed"],
                vec!["vectra.v.centered", "vectra.v.edges"],
                vec!["vectra.v.quality_console", "vectra.v.quality_high", "vectra.v.quality_max"],
                TABS.iter().map(|tab| tab.0).collect(),
            ])
            .collect();
        for (tag, messages) in catalogs() {
            for set in &sets {
                let mut seen = std::collections::BTreeSet::new();
                for key in set {
                    let text = messages.get(key).copied().unwrap_or(key);
                    assert!(seen.insert(text), "{tag}: {text:?} twice in {set:?}");
                }
            }
        }
    }
}
