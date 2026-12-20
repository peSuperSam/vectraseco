//! Parse `<root>\data\benchmark\results.csv` for the Benchmarks panel.

use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;

const MAX_ROWS: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenchmarkRow {
    pub time_utc: String,
    pub seconds: f64,
    pub frames: u64,
    pub average_fps: f64,
    pub low_1_fps: f64,
    pub low_01_fps: f64,
    pub least_fps: f64,
    pub most_fps: f64,
    pub median_ms: f64,
    pub p99_ms: f64,
    pub route: String,
    /// The `[settings]` of `settings\<stamp>.ini`, in the file's order.
    pub settings: Vec<(String, String)>,
    /// Frames of each second, from `curves\<stamp>.csv`.
    pub curve: Vec<f32>,
    /// The user's own name for the run.
    pub name: String,
}

/// `2026-12-18 07:42:20` names its files `2026-12-18_07-42-20`.
fn stamp(time_utc: &str) -> Option<String> {
    let ok = !time_utc.is_empty()
        && time_utc
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | ':' | ' '));
    ok.then(|| time_utc.replace(' ', "_").replace(':', "-"))
}

pub fn parse_settings(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .skip_while(|line| *line != "[settings]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter(|line| !line.starts_with(';'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect()
}

pub fn parse_curve(text: &str) -> Vec<f32> {
    text.lines()
        .skip(1)
        .filter_map(|line| line.split(',').nth(1)?.trim().parse().ok())
        .take(3600)
        .collect()
}

pub fn results_path(root: &Path) -> std::path::PathBuf {
    root.join("data").join("benchmark").join("results.csv")
}

pub fn load(root: &Path) -> Result<Vec<BenchmarkRow>> {
    let path = results_path(root);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("não foi possível ler {}", path.display()))?;
    let mut rows = parse_results_csv(&text);
    let dir = path.parent().unwrap_or(root);
    let names = names(dir);
    for row in &mut rows {
        row.name = names.get(&row.time_utc).cloned().unwrap_or_default();
        let Some(stamp) = stamp(&row.time_utc) else {
            continue;
        };
        // Older runs have neither file.
        let read = |name: &str, extension: &str| {
            std::fs::read_to_string(dir.join(name).join(format!("{stamp}.{extension}")))
        };
        row.settings = read("settings", "ini")
            .map(|text| parse_settings(&text))
            .unwrap_or_default();
        row.curve = read("curves", "csv")
            .map(|text| parse_curve(&text))
            .unwrap_or_default();
    }
    Ok(rows)
}

fn names(dir: &Path) -> std::collections::BTreeMap<String, String> {
    std::fs::read_to_string(dir.join("names.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Names a run; an empty name takes it off.
pub fn rename(root: &Path, time_utc: &str, name: &str) -> Result<()> {
    let dir = root.join("data").join("benchmark");
    let mut all = names(&dir);
    let name: String = name.trim().chars().take(40).collect();
    if name.is_empty() {
        all.remove(time_utc);
    } else {
        all.insert(time_utc.to_owned(), name);
    }
    crate::cache::write_atomic(&dir.join("names.json"), serde_json::to_string(&all)?)?;
    Ok(())
}

/// Takes a run out of `results.csv`, with its settings and curve files.
pub fn delete(root: &Path, time_utc: &str) -> Result<()> {
    let stamp = stamp(time_utc).context("invalid_benchmark")?;
    let path = results_path(root);
    let text = std::fs::read_to_string(&path)?;
    let kept: String = text
        .split_inclusive('\n')
        .filter(|line| line.split(',').next().map(str::trim) != Some(time_utc))
        .collect();
    crate::cache::write_atomic(&path, kept)?;
    let dir = path.parent().unwrap_or(root);
    for (folder, extension) in [("settings", "ini"), ("curves", "csv")] {
        let _ = std::fs::remove_file(dir.join(folder).join(format!("{stamp}.{extension}")));
    }
    rename(root, time_utc, "")
}

#[cfg(test)]
#[test]
fn a_run_is_named_and_deleted_alone() {
    let root = std::env::temp_dir().join(format!("vectraseco-bench-edit-{}", std::process::id()));
    std::fs::create_dir_all(root.join("data/benchmark")).unwrap();
    let row = |time: &str| format!("{time},10,600,60,50,40,30,70,16,20,all\n");
    std::fs::write(results_path(&root), row("2026-12-01 10:00:00") + &row("2026-12-02 10:00:00")).unwrap();
    rename(&root, "2026-12-02 10:00:00", "FSR").unwrap();
    assert_eq!(load(&root).unwrap()[0].name, "FSR");
    delete(&root, "2026-12-02 10:00:00").unwrap();
    let left = load(&root).unwrap();
    assert_eq!((left.len(), left[0].time_utc.as_str()), (1, "2026-12-01 10:00:00"));
    std::fs::remove_dir_all(&root).unwrap();
}

pub fn parse_results_csv(text: &str) -> Vec<BenchmarkRow> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with("time_utc") {
            continue;
        }
        if let Some(row) = parse_row(line) {
            rows.push(row);
        }
    }
    rows.reverse();
    rows.truncate(MAX_ROWS);
    rows
}

fn parse_row(line: &str) -> Option<BenchmarkRow> {
    let mut parts = line.split(',');
    let time_utc = parts.next()?.trim().to_owned();
    if time_utc.is_empty() {
        return None;
    }
    let seconds = parts.next()?.trim().parse().ok()?;
    let frames = parts.next()?.trim().parse().ok()?;
    let average_fps = parts.next()?.trim().parse().ok()?;
    let low_1_fps = parts.next()?.trim().parse().ok()?;
    let low_01_fps = parts.next()?.trim().parse().ok()?;
    let least_fps = parts.next()?.trim().parse().ok()?;
    let most_fps = parts.next()?.trim().parse().ok()?;
    let median_ms = parts.next()?.trim().parse().ok()?;
    let p99_ms = parts.next()?.trim().parse().ok()?;
    let route = parts.next().unwrap_or("").trim().to_owned();
    Some(BenchmarkRow {
        time_utc,
        seconds,
        frames,
        average_fps,
        low_1_fps,
        low_01_fps,
        least_fps,
        most_fps,
        median_ms,
        p99_ms,
        route,
        settings: Vec::new(),
        name: String::new(),
        curve: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_keeps_the_last_twenty_newest_first() {
        let mut csv = String::from(
            "time_utc,seconds,frames,average_fps,low_1_fps,low_01_fps,least_fps,most_fps,median_ms,p99_ms,route\r\n",
        );
        for n in 1..=22 {
            csv.push_str(&format!(
                "2026-12-15 {n:02}:00:00,10.0,600,60.00,50.00,40.00,30.00,70.00,16.600,20.000,all\r\n"
            ));
        }
        let rows = parse_results_csv(&csv);
        assert_eq!(rows.len(), 20);
        assert_eq!(rows[0].time_utc, "2026-12-15 22:00:00");
        assert_eq!(rows[19].time_utc, "2026-12-15 03:00:00");
        assert_eq!(rows[0].average_fps, 60.0);
        assert_eq!(rows[0].route, "all");
    }

    #[test]
    fn a_run_takes_its_settings_and_curve_by_time() {
        let root =
            std::env::temp_dir().join(format!("vectraseco-launcher-run-{}", std::process::id()));
        let bench = root.join("data").join("benchmark");
        std::fs::create_dir_all(bench.join("settings")).unwrap();
        std::fs::create_dir_all(bench.join("curves")).unwrap();
        std::fs::write(
            results_path(&root),
            "2026-12-18 07:42:20,2.0,60,30,20,10,9,40,33,40,all\n",
        )
        .unwrap();
        std::fs::write(
            bench.join("settings").join("2026-12-18_07-42-20.ini"),
            "; c\n[run]\nroute = all\n[settings]\nupscaler = fsr\n",
        )
        .unwrap();
        std::fs::write(
            bench.join("curves").join("2026-12-18_07-42-20.csv"),
            "second,fps,longest_ms\n1,34,38.2\n2,32,37.5\n",
        )
        .unwrap();
        let rows = load(&root).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(rows[0].settings, vec![("upscaler".to_owned(), "fsr".to_owned())]);
        assert_eq!(rows[0].curve, vec![34.0, 32.0]);
    }

    #[test]
    fn missing_file_is_empty() {
        let dir =
            std::env::temp_dir().join(format!("vectraseco-launcher-bench-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load(&dir).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
