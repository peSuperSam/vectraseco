//! Painted pipeline loading/compilation overlay shown at the top centre.
//! Minimal translucent card matching the small FPS panel's typography and palette,
//! with a status indicator, smooth rounded progress bar, grouped counts, rate, and ETA.

use super::super::panels;
use super::canvas::{Align, Canvas};

/// Reference height used by `small.rs` so all overlays scale consistently.
const REF_H: f32 = 941.0;

/// State rendered by [`paint`].
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub made: u64,
    pub of: u64,
    pub loading_cache: bool,
    pub rate_per_s: Option<f64>,
    pub eta_s: Option<u64>,
}

fn scale(height: u32) -> f32 {
    (height as f32 / REF_H).max(0.5)
}

/// Formats an integer with ASCII thousands separators (`84015` -> `"84,015"` or `"84.015"`).
pub(super) fn format_count(n: u64) -> String {
    let s = n.to_string();
    let len = s.len();
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats an ETA in seconds into a compact string (`"~18s"`, `"~2m 05s"`, `"~1h 12m"`).
pub(super) fn format_eta(secs: u64) -> String {
    if secs < 60 {
        format!("~{}s", secs.max(1))
    } else if secs < 3600 {
        format!("~{}m {:02}s", secs / 60, secs % 60)
    } else {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        format!("~{}h {:02}m", h, m)
    }
}

/// Paints the pipeline progress card for an output `height` pixels tall.
pub(super) fn paint(p: &Progress, height: u32) -> Canvas {
    let k = scale(height) * panels::scale();
    let card_w = 460.0;
    let card_h = 64.0;
    let pad_x = 18.0;
    let radius = 12.0;

    let w = (card_w * k).ceil() as u32;
    let h = (card_h * k).ceil() as u32;
    let mut c = Canvas::new(w, h);
    c.k = k;

    // Vice Dusk palette matching the launcher (`ui/src/style.css`).
    let bg = [17, 11, 30]; // #110b1e (--color-panel)
    let bg_alpha = (panels::opacity().max(0.76) * 0.94).clamp(0.72, 0.92);
    let border = [46, 34, 74]; // #2e224a (--color-line)
    let track = [33, 23, 56]; // #211738 (--color-elevated)
    let ivory = [250, 244, 248]; // #faf4f8 (--color-ivory)
    let secondary = [195, 180, 209]; // #c3b4d1 (--color-secondary)

    c.round_rect(0.0, 0.0, card_w * k, card_h * k, radius * k, bg, bg_alpha);
    c.round_rect_stroke(
        0.5 * k,
        0.5 * k,
        (card_w - 1.0) * k,
        (card_h - 1.0) * k,
        radius * k,
        1.0 * k,
        border,
        0.95,
    );

    let percent = (p.made * 100).checked_div(p.of).unwrap_or(0).min(100);
    let is_ready = p.of > 0 && p.made >= p.of;
    let is_preparing = p.made == 0 && !is_ready;
    let is_finalizing = !is_ready && !is_preparing && percent >= 95;

    let (title_key, accent_l, accent_r) = if is_ready {
        ("overlay.pipelines_ready", [46, 230, 166], [46, 230, 166]) // #2ee6a6 (--color-ok)
    } else if is_preparing {
        ("overlay.preparing_pipelines", [168, 85, 247], [168, 85, 247]) // #a855f7 (--color-dusk)
    } else if is_finalizing {
        if p.loading_cache {
            ("overlay.finalizing_pipelines", [168, 85, 247], [56, 189, 248])
        } else {
            ("overlay.finalizing_pipelines", [255, 107, 157], [255, 190, 123])
        }
    } else if p.loading_cache {
        ("overlay.loading_pipelines", [168, 85, 247], [56, 189, 248]) // #a855f7 -> #38bdf8
    } else {
        ("overlay.compiling_pipelines", [255, 107, 157], [255, 190, 123]) // #ff6b9d -> #ffbe7b
    };

    // Row 1: status dot + title on the left, percentage on the right.
    let title = vectraseco_core::i18n::text(title_key);
    let pct_text = if is_ready {
        "100%".to_string()
    } else {
        format!("{percent}%")
    };

    let row1_mid = 19.0;
    c.circle((pad_x + 4.0) * k, row1_mid * k, 3.5 * k, accent_r, 0.98);
    c.text(
        (pad_x + 14.0) * k,
        (row1_mid - 13.0 * 0.60) * k,
        13.0 * k,
        500,
        ivory,
        0.98,
        Align::Left,
        title,
    );

    let pct_size = 14.5;
    let pct_drawn = pct_size * super::canvas::FIGURES;
    let pct_w = c.measure(pct_size * k, 600, &pct_text) / k;
    let _ = c.text(
        (card_w - pad_x - pct_w) * k,
        (row1_mid - pct_drawn * 0.60) * k,
        pct_size * k,
        600,
        accent_r,
        1.0,
        Align::Left,
        &pct_text,
    );

    // Row 2: rounded progress bar with Vice Dusk track and gradient fill.
    let bar_x = pad_x;
    let bar_y = 33.5;
    let bar_w = card_w - pad_x * 2.0;
    let bar_h = 5.5;
    let bar_r = bar_h * 0.5;
    c.round_rect(
        bar_x * k,
        bar_y * k,
        bar_w * k,
        bar_h * k,
        bar_r * k,
        track,
        0.95,
    );
    let frac = if is_ready {
        1.0
    } else if p.of == 0 {
        0.0
    } else {
        (p.made as f32 / p.of as f32).clamp(0.0, 1.0)
    };
    let fill_w = (bar_w * frac).max(if frac > 0.0 { bar_h } else { 0.0 });
    if fill_w > 0.0 {
        c.round_rect_gradient(
            bar_x * k,
            bar_y * k,
            fill_w * k,
            bar_h * k,
            bar_r * k,
            accent_l,
            accent_r,
            0.98,
        );
    }

    // Row 3: formatted count on the left, stabilized rate and ETA on the right.
    let row3_y = 45.5;
    let meta_size = 11.0;
    let count_text = if p.of > 0 {
        format!("{} / {}", format_count(p.made), format_count(p.of))
    } else {
        String::new()
    };
    if !count_text.is_empty() {
        c.text(
            pad_x * k,
            row3_y * k,
            meta_size * k,
            400,
            secondary,
            0.90,
            Align::Left,
            &count_text,
        );
    }

    let right_text = if is_ready {
        String::new()
    } else {
        match (p.rate_per_s, p.eta_s) {
            (Some(rate), Some(eta)) if rate >= 0.5 && p.made < p.of => {
                format!("{}/s  ·  {}", format_count(rate.round() as u64), format_eta(eta))
            }
            (Some(rate), _) if rate >= 0.5 => format!("{}/s", format_count(rate.round() as u64)),
            _ => String::new(),
        }
    };
    if !right_text.is_empty() {
        let right_w = c.measure(meta_size * k, 400, &right_text) / k;
        let _ = c.text(
            (card_w - pad_x - right_w) * k,
            row3_y * k,
            meta_size * k,
            400,
            secondary,
            0.88,
            Align::Left,
            &right_text,
        );
    }

    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_counts_and_eta() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1234), "1,234");
        assert_eq!(format_count(84015), "84,015");
        assert_eq!(format_eta(0), "~1s");
        assert_eq!(format_eta(18), "~18s");
        assert_eq!(format_eta(125), "~2m 05s");
        assert_eq!(format_eta(4320), "~1h 12m");
    }
}
