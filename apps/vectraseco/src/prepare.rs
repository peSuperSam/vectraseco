//! Headless `prepare-shaders`: warm the gameplay disk cache without a window.
//!
//! Structured stdout (`PROGRESS n/total`, `prepared …`) is the launcher contract.

use std::collections::{HashSet, VecDeque};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use clap::ValueEnum;
use vectraseco_shader::HwStage;
use vectraseco_shader::emit::host::{self, Host};
use vectraseco_shader::emit::{self, HostShader};

use crate::shader::{MAX_FILE, sources};

const MAX_BYTES: usize = 256 << 20;
const SCAN_REPORT_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum PrepareMode {
    /// Translate shaders without host D3D12 pipeline checks.
    Fast,
    /// Also warm compute and shaders from previously drawn graphics pipelines.
    Balanced,
    /// Request a host pipeline for every successfully translated shader.
    Full,
}

impl PrepareMode {
    fn wants_pipeline(self, stage: HwStage, drawn: bool) -> bool {
        match self {
            Self::Fast => false,
            Self::Balanced => matches!(stage, HwStage::Cs) || drawn,
            Self::Full => true,
        }
    }

    fn check_resolved(
        self,
        stage: HwStage,
        drawn: bool,
        mesh_support: Option<bool>,
        check: impl FnOnce() -> bool,
    ) -> PipelineCheck {
        if !self.wants_pipeline(stage, drawn) {
            PipelineCheck::NotRequested
        } else if stage == HwStage::Ms && mesh_support == Some(false) {
            PipelineCheck::UnsupportedMesh
        } else {
            PipelineCheck::Attempted(check())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PipelineCheck {
    NotRequested,
    UnsupportedMesh,
    Attempted(bool),
}

#[derive(Default)]
struct VertexStubs(VecDeque<(Box<[u8]>, HostShader)>);

impl VertexStubs {
    const LIMIT: usize = 16;

    fn vertex(&mut self, ps: &HostShader) -> Result<std::borrow::Cow<'_, HostShader>, String> {
        use vectraseco_shader::{Container, FourCC};
        let container = Container::parse(&ps.dxil).map_err(|e| e.to_string())?;
        let Some(input) = container.part(FourCC::ISG1) else {
            return host::stub_vs(ps).map(std::borrow::Cow::Owned);
        };
        if let Some(i) = self
            .0
            .iter()
            .position(|(key, _)| key.as_ref() == input.data)
        {
            return Ok(std::borrow::Cow::Borrowed(&self.0[i].1));
        }
        let vs = host::stub_vs(ps)?;
        if input.data.len() + vs.dxil.capacity() > 16 * 1024 {
            return Ok(std::borrow::Cow::Owned(vs));
        }
        if self.0.len() == Self::LIMIT {
            self.0.pop_front();
        }
        self.0.push_back((input.data.into(), vs));
        Ok(std::borrow::Cow::Borrowed(&self.0.back().unwrap().1))
    }
}

fn check_pipeline(
    (h, stub_ps): &(Host, HostShader),
    shader: &HostShader,
    stubs: &mut VertexStubs,
) -> Result<(), String> {
    match shader.stage {
        HwStage::Vs => h.pipeline(shader, stub_ps).map(drop),
        HwStage::Cs => h.compute_pipeline(shader).map(drop),
        HwStage::Ms => h.mesh_pipeline(shader, stub_ps).map(drop),
        _ => h.pipeline(stubs.vertex(shader)?.as_ref(), shader).map(drop),
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn byte_budget(slots: usize) -> usize {
    if slots <= 2 { MAX_BYTES / 8 } else { MAX_BYTES }
}

#[derive(Default)]
struct State {
    waiting: VecDeque<(Vec<u8>, blake3::Hash)>,
    bytes: usize,
    active: usize,
    closed: bool,
    aborted: bool,
}

#[derive(Default)]
struct Queue {
    state: Mutex<State>,
    ready: Condvar,
    space: Condvar,
}

impl Queue {
    fn push(&self, bytes: Vec<u8>, hash: blake3::Hash, limit: impl Fn() -> usize) -> Result<()> {
        let size = bytes.capacity();
        let mut q = lock(&self.state);
        loop {
            if q.closed {
                anyhow::bail!("shader worker exited during discovery");
            }
            if q.bytes == 0 || size == 0 || size <= limit().saturating_sub(q.bytes) {
                break;
            }
            q = self.space.wait(q).unwrap_or_else(|e| e.into_inner());
        }
        q.bytes += size;
        q.waiting.push_back((bytes, hash));
        self.ready.notify_one();
        Ok(())
    }

    fn take(&self, slots: usize) -> Option<(Vec<u8>, blake3::Hash)> {
        let mut q = lock(&self.state);
        loop {
            if q.waiting.is_empty() {
                if q.closed {
                    return None;
                }
                q = self.ready.wait(q).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            if q.active >= slots.max(1) {
                q = self.ready.wait(q).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            let job = q.waiting.pop_front()?;
            q.active += 1;
            return Some(job);
        }
    }

    fn finish(&self, size: usize) {
        let mut q = lock(&self.state);
        q.bytes = q.bytes.saturating_sub(size);
        q.active = q.active.saturating_sub(1);
        self.space.notify_one();
        self.ready.notify_one();
    }
}

struct Close<'a>(&'a Queue);

impl Drop for Close<'_> {
    fn drop(&mut self) {
        let mut q = lock(&self.0.state);
        q.closed = true;
        if std::thread::panicking() {
            q.aborted = true;
            q.waiting.clear();
        }
        self.0.ready.notify_all();
        self.0.space.notify_all();
    }
}

#[derive(Default)]
struct Stats {
    done: usize,
    skipped: usize,
    skipped_reasons: Vec<(String, usize)>,
    pipelines: usize,
    failed_pipelines: usize,
    unsupported_mesh: usize,
    shader_time: Duration,
    pipeline_time: Duration,
    total: Option<usize>,
    last_reported: Option<usize>,
}

impl Stats {
    fn record(&mut self, failure: Option<&str>, check: PipelineCheck) {
        self.done += 1;
        if let Some(error) = failure {
            self.skipped += 1;
            let reason = error.lines().next().unwrap_or(error).to_owned();
            if let Some((_, n)) = self.skipped_reasons.iter_mut().find(|(r, _)| r == &reason) {
                *n += 1;
            } else if self.skipped_reasons.len() < 40 {
                self.skipped_reasons.push((reason, 1));
            }
        }
        match check {
            PipelineCheck::Attempted(true) => self.pipelines += 1,
            PipelineCheck::Attempted(false) => self.failed_pipelines += 1,
            PipelineCheck::UnsupportedMesh => self.unsupported_mesh += 1,
            PipelineCheck::NotRequested => {}
        }
    }

    fn report_completion(&mut self, emit: impl FnOnce(String)) {
        if self.done.is_multiple_of(64) || self.total == Some(self.done) {
            self.report(emit);
        }
    }

    fn report(&mut self, emit: impl FnOnce(String)) {
        if let Some(total) = self.total
            && self.last_reported != Some(self.done)
        {
            emit(format!("PROGRESS {}/{total}", self.done));
            self.last_reported = Some(self.done);
        }
    }

    fn lines(&self) -> Vec<String> {
        let mut rows = self.skipped_reasons.clone();
        rows.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        rows.into_iter()
            .map(|(reason, n)| format!("skipped      {n} x {reason}"))
            .collect()
    }
}

fn print_status(line: String) {
    println!("{line}");
    let _ = std::io::stdout().flush();
}

fn worker_threads(jobs: Option<usize>, logical: usize, pipelines: bool, amd: bool) -> usize {
    if !pipelines {
        return jobs.unwrap_or(logical).max(1);
    }
    let wanted = jobs.map_or_else(
        || {
            let n = (logical * 3 / 4).clamp(2, 24);
            if amd { n.min(8) } else { n }
        },
        |j| j.clamp(1, 24),
    );
    wanted.max(1)
}

#[cfg(test)]
fn preparation_device<H>(
    mode: PrepareMode,
    prepare_cache: impl FnOnce() -> Result<(), &'static str>,
    make_device: impl FnOnce() -> Result<H, String>,
) -> Result<Option<H>> {
    let pipelines = mode != PrepareMode::Fast;
    if !pipelines {
        prepare_cache().map_err(anyhow::Error::msg)?;
        return Ok(None);
    }
    make_device().map(Some).map_err(anyhow::Error::msg)
}

fn settings_path(cfg: &vectraseco_core::Config, paths: &[PathBuf]) -> PathBuf {
    let dir = match paths {
        [path] if path.is_dir() => Some(path.as_path()),
        _ => cfg.game_dir.as_deref(),
    };
    let manifest = dir
        .and_then(|dir| std::fs::read_to_string(dir.join("MicrosoftGame.config")).ok())
        .unwrap_or_default();
    let title = vectraseco_hle::runtime::Title::from_manifest(&manifest);
    cfg.data_dir
        .join(format!("{:08X}", title.id))
        .join("settings.ini")
}

fn pipelines_dir(cfg: &vectraseco_core::Config, settings: &Path) -> Result<PathBuf> {
    use vectraseco_core::config::{cache_dir_at, pipelines_override};
    let setting = vectraseco_hle::settings::layer_value(settings, "pipeline_cache_dir");
    let env = vectraseco_core::env::var_os("VSECO_PIPELINE_CACHE_DIR");
    if let Some((dir, _from)) = pipelines_override(env.as_deref(), setting.as_deref()) {
        match cache_dir_at(&dir) {
            Ok(dir) => {
                return Ok(dir);
            }
            Err(e) => tracing::warn!(
                "pipeline cache: {} cannot be used ({e:#}); the cache's pipelines folder is used",
                dir.display()
            ),
        }
    }
    cfg.cache_subdir("pipelines")
}

fn scan(
    paths: &[PathBuf],
    mut submit: impl FnMut(Vec<u8>, blake3::Hash) -> Result<()>,
    mut report: impl FnMut(usize, usize),
) -> Result<usize> {
    let mut seen = HashSet::new();
    let mut last = Instant::now();
    let mut files = 0usize;
    for root in paths {
        for entry in walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
        {
            if !entry.file_type().is_file() || entry.metadata().map_or(0, |m| m.len()) > MAX_FILE {
                continue;
            }
            let Ok(data) = std::fs::read(entry.path()) else {
                continue;
            };
            files += 1;
            for source in sources(&data) {
                let Some(bytes) = source.bytes() else {
                    continue;
                };
                let hash = blake3::hash(&bytes);
                if !seen.insert(hash) {
                    continue;
                }
                submit(bytes.into_owned(), hash)?;
            }
            if last.elapsed() >= SCAN_REPORT_INTERVAL {
                report(files, seen.len());
                last = Instant::now();
            }
        }
    }
    report(files, seen.len());
    Ok(seen.len())
}

/// Warm `VSECO_CACHE_DIR/shaders` (and host pipelines when not Fast) with the
/// same hardware limits Play uses. Does not map or start the title.
pub fn prepare_shaders(paths: Vec<PathBuf>, mode: PrepareMode, jobs: Option<usize>) -> Result<()> {
    let pipelines = mode != PrepareMode::Fast;
    let paths = crate::default_paths(paths)?;
    let cfg = vectraseco_core::Config::load()?;
    let settings = settings_path(&cfg, &paths);
    let cache_dir = cfg.cache_subdir("shaders")?;
    vectraseco_hle::modules::d3d12x::use_shader_cache(
        cache_dir.clone(),
        pipelines_dir(&cfg, &settings)?,
    );
    vectraseco_hle::modules::d3d12x::shader_replace::open().map_err(anyhow::Error::msg)?;
    // Gameplay adapter first: wave width, NVIDIA flag and view-heap limits
    // are part of the shader-cache key. Host::new() only compiles pipelines.
    vectraseco_gpu::prepare::prepare_host_for_cache().map_err(anyhow::Error::msg)?;
    let device = if pipelines {
        Some((
            vectraseco_gpu::prepare::pipeline_host().map_err(anyhow::Error::msg)?,
            host::stub_ps(),
        ))
    } else {
        None
    };
    let mesh_support = device
        .as_ref()
        .and_then(|(h, _)| vectraseco_gpu::prepare::mesh_shader_support(&h.device));

    println!("cache_dir    {}", cache_dir.display());
    println!(
        "host         wave32={} view_heap_limit={} view_title_limit={}",
        emit::host_uses_wave32(),
        emit::view_heap_limit(),
        emit::view_title_limit(),
    );
    println!("containers   scanning for shaders");
    let _ = std::io::stdout().flush();

    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    let amd = emit::host_is_amd();
    let threads = worker_threads(jobs, logical, pipelines, amd).min(logical.max(24));
    let queue = Queue::default();
    let stats = Mutex::new(Stats::default());
    let start = Instant::now();
    let drawn = if mode == PrepareMode::Balanced {
        vectraseco_gpu::prepare::drawn_shaders_to_prepare()
    } else {
        HashSet::new()
    };

    let total = std::thread::scope(|scope| -> Result<usize> {
        let _producer = Close(&queue);
        for i in 0..threads {
            let queue = &queue;
            let stats = &stats;
            let device = &device;
            let drawn = &drawn;
            std::thread::Builder::new()
                .name(format!("vectraseco-prepare-{i}"))
                .stack_size(8 << 20)
                .spawn_scoped(scope, move || {
                    let _worker = Close(queue);
                    let mut stubs = VertexStubs::default();
                    while let Some((bytes, hash)) = queue.take(threads) {
                        let size = bytes.capacity();
                        let before = Instant::now();
                        let shader = vectraseco_gpu::prepare::warm_container(&bytes);
                        let shader_time = before.elapsed();
                        let mut pipeline_time = Duration::ZERO;
                        let mut check = PipelineCheck::NotRequested;
                        if let Some(device) = device {
                            let before = Instant::now();
                            let hex = hash.to_hex();
                            let name = &hex[..16];
                            let used = !drawn.is_empty() && drawn.contains(name);
                            if shader
                                .as_ref()
                                .map_or(true, |s| mode.wants_pipeline(s.stage, used))
                            {
                                if let Ok(s) = &shader {
                                    check =
                                        mode.check_resolved(s.stage, used, mesh_support, || {
                                            check_pipeline(device, s, &mut stubs).is_ok()
                                        });
                                }
                            }
                            pipeline_time = before.elapsed();
                        }
                        drop(bytes);
                        queue.finish(size);
                        let mut s = lock(stats);
                        s.record(shader.as_ref().err().map(String::as_str), check);
                        s.shader_time += shader_time;
                        s.pipeline_time += pipeline_time;
                        s.report_completion(print_status);
                    }
                })?;
        }
        let counts = scan(
            &paths,
            |bytes, hash| queue.push(bytes, hash, || byte_budget(threads)),
            |files, unique| {
                print_status(format!(
                    "containers   scanning for shaders (files scanned: {files}, unique shaders: {unique})"
                ));
            },
        )?;
        lock(&stats).total = Some(counts);
        lock(&stats).report(print_status);
        Ok(counts)
    })?;

    if total == 0 {
        println!("prepared     0/0 shaders (no shader containers found)");
        return Ok(());
    }
    let s = stats.into_inner().unwrap_or_else(|e| e.into_inner());
    if s.unsupported_mesh != 0 {
        eprintln!(
            "Shader preparation: {} mesh pipeline checks unsupported on this device.",
            s.unsupported_mesh,
        );
    }
    if s.failed_pipelines != 0 {
        eprintln!(
            "Shader preparation: {} pipeline checks failed. These pipelines may need to compile during play.",
            s.failed_pipelines,
        );
    }
    let (hits, misses) = vectraseco_gpu::prepare::shader_cache_stats();
    println!(
        "timing       wall_ms={} shader_worker_ms={} pipeline_worker_ms={} workers={threads} mode={mode:?}",
        start.elapsed().as_millis(),
        s.shader_time.as_millis(),
        s.pipeline_time.as_millis(),
    );
    println!(
        "prepared     {}/{total} shaders ({hits} cached, {misses} newly translated, {} pipelines, {} skipped)",
        s.done - s.skipped,
        s.pipelines,
        s.skipped,
    );
    for line in s.lines() {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_requires_hardware_settings_without_creating_a_pipeline_device() {
        let unused = || -> Result<(), String> { panic!("Fast requested pipeline validation") };
        let message = "VectraSeco could not initialize Direct3D 12.";
        let error = preparation_device(PrepareMode::Fast, || Err(message), unused).unwrap_err();
        assert_eq!(error.to_string(), message);
        assert_eq!(
            preparation_device(PrepareMode::Fast, || Ok(()), unused).unwrap(),
            None
        );
        for mode in [PrepareMode::Balanced, PrepareMode::Full] {
            let no_probe = || panic!("pipeline validation must select its own device");
            assert_eq!(
                preparation_device(mode, no_probe, || Ok(42)).unwrap(),
                Some(42)
            );
            let error =
                preparation_device::<()>(mode, no_probe, || Err(message.into())).unwrap_err();
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn completion_reports_batches_and_non_batch_final_without_ticks() {
        let mut lines = Vec::new();
        let mut stats = Stats::default();
        for _ in 0..64 {
            stats.record(None, PipelineCheck::NotRequested);
            stats.report_completion(|line| lines.push(line));
        }
        assert!(lines.is_empty());
        stats.total = Some(129);
        stats.report(|line| lines.push(line));
        for _ in 64..129 {
            stats.record(None, PipelineCheck::NotRequested);
            stats.report_completion(|line| lines.push(line));
        }
        assert_eq!(
            lines,
            ["PROGRESS 64/129", "PROGRESS 128/129", "PROGRESS 129/129"]
        );
    }

    #[test]
    fn pipeline_counts_separate_failures_from_skips() {
        use PipelineCheck::*;
        let mut s = Stats::default();
        for check in [
            NotRequested,
            Attempted(false),
            Attempted(true),
            UnsupportedMesh,
            Attempted(true),
        ] {
            s.record(None, check);
        }
        assert_eq!((s.pipelines, s.failed_pipelines, s.skipped), (2, 1, 0));
        assert_eq!((s.done, s.unsupported_mesh), (5, 1));
    }

    #[test]
    fn unsupported_mesh_is_prepared_but_failed_translation_is_skipped() {
        let mut s = Stats::default();
        let check =
            PrepareMode::Full.check_resolved(HwStage::Ms, false, Some(false), || unreachable!());
        s.record(None, check);
        s.record(Some("bad shader"), PipelineCheck::NotRequested);
        assert_eq!((s.done, s.done - s.skipped, s.skipped), (2, 1, 1));
        assert_eq!(
            (s.unsupported_mesh, s.pipelines, s.failed_pipelines),
            (1, 0, 0)
        );
    }

    #[test]
    fn balanced_only_requests_compute_or_drawn_graphics() {
        assert!(!PrepareMode::Fast.wants_pipeline(HwStage::Cs, true));
        assert!(PrepareMode::Balanced.wants_pipeline(HwStage::Cs, false));
        assert!(!PrepareMode::Balanced.wants_pipeline(HwStage::Ps, false));
        assert!(PrepareMode::Balanced.wants_pipeline(HwStage::Ps, true));
        assert!(PrepareMode::Full.wants_pipeline(HwStage::Ps, false));
    }

    #[test]
    fn worker_cap_on_amd_with_pipelines_is_eight() {
        assert_eq!(worker_threads(None, 16, true, true), 8);
        assert_eq!(worker_threads(None, 16, true, false), 12);
        assert_eq!(worker_threads(None, 16, false, true), 16);
        assert_eq!(worker_threads(Some(4), 16, true, true), 4);
    }
}
