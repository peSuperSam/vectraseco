use super::*;

/// Pipelines made and kept because the title created them during its
/// world's load ([`Pending::world`]).
pub(super) static WORLD_LOAD_KEPT: AtomicU64 = AtomicU64::new(0);

/// The most creations the world's load marks to keep: the world's first
/// second made 139 at their draws in one run, so this covers the entry burst
/// while bounding what an 8-12 GB card or a 16-32 GB PC holds extra.
pub(super) const WORLD_LOAD_MAX: u64 = 256;

/// Creations the world's load has marked ([`world_load_admits`]).
static WORLD_LOAD_MARKED: AtomicU64 = AtomicU64::new(0);

/// Whether one more creation in the world's load may be marked to keep: not
/// past [`WORLD_LOAD_MAX`], and not once Windows commit headroom is low (the
/// same 4 GiB floor that pauses drawn-pipeline retention).
pub(super) fn world_load_admits(p: &Pending) -> bool {
    if p.world.load(Ordering::Relaxed) {
        return true;
    }
    let marked = WORLD_LOAD_MARKED.load(Ordering::Relaxed);
    if marked.is_multiple_of(DRAWN_COMMIT_CHECK_STRIDE) {
        refresh_drawn_commit_guard();
    }
    if !world_load_may_mark(marked, DRAWN_COMMIT_LOW.load(Ordering::Relaxed)) {
        return false;
    }
    WORLD_LOAD_MARKED.fetch_add(1, Ordering::Relaxed) < WORLD_LOAD_MAX
}

/// [`world_load_admits`] for `marked` creations so far and the commit guard.
pub(super) fn world_load_may_mark(marked: u64, commit_low: bool) -> bool {
    kept_under_commit_guard(marked < WORLD_LOAD_MAX, commit_low)
}

/// Whether `VSECO_KEEP_WORLD_LOAD` keeps the pipelines made for the world's
/// load: opt-in, only when it is `1`.
pub(super) fn parse_keep_world_load(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

pub(super) fn keep_world_load() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        parse_keep_world_load(
            vectraseco_core::env::var("VSECO_KEEP_WORLD_LOAD")
                .ok()
                .as_deref(),
        )
    })
}

/// The detour of the title's render-phase build is placed
/// ([`render_phases_hooked`]): only then does [`wait_until_all_made`] run,
/// so only then can [`PHASES_DONE`] close the world-load window.
pub(super) static PHASES_HOOKED: AtomicBool = AtomicBool::new(false);

/// When (host ms) the menu's hold ended; 0 while it has not.
pub(super) static HOLD_ENDED_MS: AtomicU64 = AtomicU64::new(0);

/// The longest the world-load window stays open after the hold, in case the
/// render phases are never built (a title left at its menu).
pub(super) const WORLD_LOAD_WINDOW_MS: u64 = 600_000;

/// The menu's hold ended: opens the world-load window ([`in_world_load`]).
/// The clock is read only with `VSECO_KEEP_WORLD_LOAD=1`.
fn note_hold_ended() {
    if keep_world_load() {
        HOLD_ENDED_MS.store(crate::host::now_ms().max(1), Ordering::Relaxed);
    }
}

/// Called when the detour of the title's render-phase build is placed.
pub(crate) fn render_phases_hooked() {
    PHASES_HOOKED.store(true, Ordering::Relaxed);
}

/// Whether a creation now falls in the world's load: the render-phase
/// detour is placed, the hold is over, the phases are not built yet, and
/// the hold ended less than [`WORLD_LOAD_WINDOW_MS`] ago. Without the
/// detour nothing would close the window, so it never opens.
pub(super) fn in_world_load(
    hooked: bool,
    hold: bool,
    phases_done: bool,
    hold_ended_ms: u64,
    now_ms: u64,
) -> bool {
    hooked
        && !hold
        && !phases_done
        && hold_ended_ms != 0
        && now_ms.saturating_sub(hold_ended_ms) < WORLD_LOAD_WINDOW_MS
}

/// Queues every pipeline the list of earlier runs names
/// (`super::created`), on a thread of its own, and starts the progress
/// ([`progress`]). The title creates its first pipelines in its first
/// seconds, before its menu; from then the workers have the whole set, the
/// second batch included, which the title itself creates only when its
/// world loads.
///
/// Prewarm quad mask variants ([`Pending::quad_of`]) only for pipeline
/// keys a previous draw requested. Many pipelines share render targets
/// with fading draws but never use the mask. A first request for a new
/// variant is handled by [`ready`], including its usual cache lookup.
/// `VSECO_QUAD_PREWARM=1` ([`quad_prewarm`]) adds the variant of every
/// pipeline that can take the mask.
pub(super) fn listed() {
    HOLD.store(true, Ordering::Relaxed);
    let spawned = std::thread::Builder::new()
        .name("vectraseco-pipelines-listed".into())
        .spawn(|| {
            let began = Instant::now();
            // Before any listed pipeline is queued: those it names are then
            // passed over undescribed (`Pending::make`).
            super::super::manifest::load();
            let with_variant = super::super::created::quads();
            let [mut queued, mut variants] = [0u64; 2];
            // What is read here is also what the first save of the list needs
            // of the files (`super::created::seed`), so that the blobs' writer
            // does not read and key them again; only when both read whole.
            let read = super::super::blobs::dir().map(|dir| {
                super::super::created::read_listed(dir, |pending| {
                    let p = shared(pending);
                    queue(&p);
                    queued += 1;
                    // `VSECO_QUAD_PREWARM=1`: also every pipeline that can take the
                    // quad sample mask (the title's dithered fade-in), not only those
                    // an earlier run's draw asked a variant of. An unseen variant is
                    // not ready at its first fade-in draw: since v1.2.1 that draw is
                    // drawn whole with the base pipeline until the workers have made
                    // it (by default), or waits for it to be compiled on the draw
                    // thread, 0.3-1.8 s each (83 of one run's 93 in-play compiles),
                    // with `VSECO_QUAD_VARIANT_WAIT=1`. Prewarmed, it is made here and
                    // kept (`keeps_quad_variant`), so it is ready. Guessing is why it
                    // is opt-in: #109 narrowed the startup prewarm to the variants
                    // used before, as guessed ones caused real creations on warm
                    // starts. `takes_quad_mask` keeps the guess to pipelines that can
                    // take the mask at all.
                    if let Some(g) = p.graphics.as_deref()
                        && (with_variant.contains(p.key())
                            || (quad_prewarm() && g.takes_quad_mask()))
                    {
                        queue(&shared(Pending::quad_of(&p)));
                        variants += 1;
                    }
                    p
                })
            });
            let without_shader = match read {
                Some(Ok(read)) => {
                    let n = read.without_shader;
                    super::super::created::seed(read);
                    n
                }
                Some(Err(e)) => {
                    tracing::warn!(error = %e, "pipelines: the listed creations could not be read");
                    0
                }
                None => 0,
            };
            tracing::info!(
                listed = queued + without_shader,
                queued,
                quad_mask_variants = variants,
                without_a_stored_shader = without_shader,
                ms = began.elapsed().as_millis() as u64,
                "pipelines: those of the title's creations in earlier runs are queued"
            );
            LISTED_QUEUED.store(true, Ordering::Relaxed);
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread to queue the listed ones");
        LISTED_QUEUED.store(true, Ordering::Relaxed);
    }
    progress();
}

/// `VSECO_QUAD_PREWARM=1`: [`listed`] and [`created`] also prewarm the quad
/// mask variant of every pipeline that can take the mask
/// (`GraphicsState::takes_quad_mask`), not only those a draw asked for in an
/// earlier run. Opt-in: upstream's #109 narrowed the startup prewarm to
/// previously used variants because guessing caused real creations on warm
/// starts. Since v1.2.1 every quad mask variant made is kept resident while
/// the commit headroom holds (`keeps_quad_variant`), so the guessed ones cost
/// memory too; the drawn-pipeline commit guard pauses that.
pub(super) fn quad_prewarm() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_quad_prewarm(vectraseco_core::env::var("VSECO_QUAD_PREWARM").ok().as_deref());
        if on {
            tracing::info!("pipelines (VSECO_QUAD_PREWARM): quad mask variants of every depth-tested triangle pipeline are prewarmed");
        }
        on
    })
}

/// The value of `VSECO_QUAD_PREWARM`: on only for `1`.
pub(super) fn parse_quad_prewarm(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Quad mask variants queued with their pipeline's creation before the
/// render phases (`VSECO_QUAD_PREWARM`).
pub(super) static QUAD_AT_CREATION: AtomicU64 = AtomicU64::new(0);

/// Whether [`listed`] has queued all it had.
static LISTED_QUEUED: AtomicBool = AtomicBool::new(false);

/// Whether the title is kept at its menu ([`holding_input`]).
pub(super) static HOLD: AtomicBool = AtomicBool::new(false);

/// Whether the title gets no input yet: from its first creation of a
/// pipeline until the workers' queue has been empty for [`HOLD_EMPTY`]
/// with the listed pipelines queued. The title's menu shows and its world
/// does not start; the menu's own first batch is created within 4 s of
/// the first creation (58,003 graphics pipelines), far
/// faster than the workers make it, so a queue that long empty has no
/// more coming before a button is pressed. Held once: the pipelines the title creates
/// later (the second batch of a first run, with no list; tens in play)
/// are made beside the title.
pub fn holding_input() -> bool {
    HOLD.load(Ordering::Relaxed)
}

const HOLD_EMPTY: Duration = Duration::from_secs(3);

/// The title's render phases are built ([`wait_until_all_made`] returned):
/// its creations from then are in play.
pub(super) static PHASES_DONE: AtomicBool = AtomicBool::new(false);

/// Whether the title stands in [`wait_until_all_made`] (its watchdog is
/// fed meanwhile, [`feeder`]).
pub(super) static AT_PHASES: AtomicBool = AtomicBool::new(false);

/// Returns when no pipeline is queued or being made: called on the
/// title's thread where the title itself waits for all its pipeline jobs,
/// at the end of the routine that builds its render phases
/// (`frame_render_phases_create`).
/// That routine's constructors create the
/// title's second batch, some 23,500 pipelines, after the start is
/// pressed, and then wait with no limit for the console's compiles; here
/// a creation returns at once, so that wait is over at once and the world
/// started 23 s later with the batch still being made. In a run whose
/// list named the batch ([`listed`]) the queue is empty by then, and this
/// returns at once; in a first run the title stands on its loading screen
/// until the batch is made, the count at the top ([`progress`]).
pub fn wait_until_all_made() {
    let began = Instant::now();
    let waiting = WAITING.load(Ordering::Relaxed);
    feeder();
    AT_PHASES.store(true, Ordering::Relaxed);
    while WAITING.load(Ordering::Relaxed) > 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
    AT_PHASES.store(false, Ordering::Relaxed);
    PHASES_DONE.store(true, Ordering::Relaxed);
    tracing::info!(
        queued_at_its_start = waiting,
        ms = began.elapsed().as_millis() as u64,
        "pipelines: the title's render phases are built, it was held until every queued pipeline was made"
    );
    if keep_world_load() {
        tracing::info!(
            world_load_kept = WORLD_LOAD_KEPT.load(Ordering::Relaxed),
            world_load_marked = WORLD_LOAD_MARKED.load(Ordering::Relaxed),
            "pipelines (VSECO_KEEP_WORLD_LOAD): the world's load is over"
        );
    }
}

/// Pipelines made of those ever queued (by workers and by title threads).
static FINISHED: AtomicU64 = AtomicU64::new(0);

/// One left the queue made.
pub(super) fn finished() {
    FINISHED.fetch_add(1, Ordering::Relaxed);
    if WAITING.fetch_sub(1, Ordering::Relaxed) == 1 {
        say_drained();
    }
}

/// Starts the thread that shows the queue's progress across the top of
/// the picture while pipelines are being made, a bar and "made / of" for
/// the batch since the queue was last empty (while the title is held, and
/// later for a batch of [`SHOWN_FROM`] or more), and that ends the hold.
fn progress() {
    /// A batch smaller than this after the hold is not shown: a handful
    /// made in play would flash the bar.
    const SHOWN_FROM: u64 = 10;
    let spawned = std::thread::Builder::new().name("vectraseco-pipelines-progress".into()).spawn(|| {
        // What was finished when the batch began, and since when the queue is empty.
        let mut batch_from = FINISHED.load(Ordering::Relaxed);
        let mut batch_made_from = super::super::blobs::MADE.load(Ordering::Relaxed);
        let mut batch_loaded_from = super::super::blobs::LOADED.load(Ordering::Relaxed);
        let mut empty_since: Option<Instant> = None;
        let mut shown: Option<(u64, u64, bool, Option<u64>)> = None;
        let mut batch_started: Option<Instant> = None;
        let mut smooth_rate: Option<f64> = None;
        let mut last_sample: Option<(Instant, u64)> = None;
        let mut last_commit_sample = Instant::now();
        let mut commit_warning_active = false;
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let paused = DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
            if commit_sample_wanted(keep_graphics_pipelines(), keep_drawn_pipelines_enabled(), paused)
                && last_commit_sample.elapsed() >= COMMIT_SAMPLE_INTERVAL
            {
                last_commit_sample = Instant::now();
                let _one = GUARD_REFRESH.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(commit) = SystemCommit::sample() {
                    if keep_graphics_pipelines() {
                        let low = commit.headroom() < LOW_COMMIT_HEADROOM_BYTES;
                        if low && !commit_warning_active {
                            commit.report(LOW_COMMIT_HEADROOM_BYTES, "running");
                        }
                        commit_warning_active = low;
                    }
                    // Every sample, not only a low one: a pause ends once
                    // the headroom is back (#2446). A paused guard is
                    // looked at whatever the settings: a quad mask variant's
                    // worker pauses it with drawn-pipeline retention off.
                    if keep_drawn_pipelines_enabled() || DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
                        apply_drawn_commit_guard(&commit);
                    }
                }
            }
            let waiting = WAITING.load(Ordering::Relaxed);
            let made = FINISHED.load(Ordering::Relaxed).saturating_sub(batch_from);
            let of = made + waiting;
            let compiled = super::super::blobs::MADE.load(Ordering::Relaxed).saturating_sub(batch_made_from);
            let loaded = super::super::blobs::LOADED.load(Ordering::Relaxed).saturating_sub(batch_loaded_from);
            let loading_cache = loaded > 0 && loaded >= compiled;
            let hold = HOLD.load(Ordering::Relaxed);
            if waiting == 0 {
                let since = *empty_since.get_or_insert_with(Instant::now);
                if hold && LISTED_QUEUED.load(Ordering::Relaxed) && since.elapsed() >= HOLD_EMPTY {
                    note_hold_ended();
                    HOLD.store(false, Ordering::Relaxed);
                    let (shader_cache_hits, shader_cache_misses) = crate::shader_cache::counts();
                    // The `_s` times are thread-seconds summed over every
                    // thread since the start, as in the "host pipelines: all
                    // made" line: they run past the wall time with workers
                    // side by side.
                    let secs = |ns: &AtomicU64| ns.load(Ordering::Relaxed) as f64 / 1e9;
                    tracing::info!(
                        made,
                        resident_graphics = KEPT_FOR_DRAWS.load(Ordering::Relaxed),
                        loaded_with_blob = super::super::blobs::LOADED.load(Ordering::Relaxed),
                        skipped_with_blob = super::super::blobs::PASSED_OVER.load(Ordering::Relaxed),
                        created_without_blob = super::super::blobs::MADE.load(Ordering::Relaxed),
                        manifest_skipped = super::super::manifest::SKIPPED.load(Ordering::Relaxed),
                        translating_s = format_args!("{:.1}", secs(&super::super::TRANSLATION_NS[0])),
                        waiting_for_translations_s = format_args!("{:.1}", secs(&super::super::TRANSLATION_NS[1])),
                        workers_making_s = format_args!("{:.1}", secs(&WORKER_NS[1])),
                        pipeline_queue_peak = HOLD_PEAK.load(Ordering::Relaxed),
                        blob_writer_queue_peak = super::super::blobs::queue_peak(),
                        shader_cache_hits,
                        shader_cache_misses,
                        worker_priority_boosts = BOOSTS.load(Ordering::Relaxed),
                        "pipelines: every queued one is made, the title gets its input"
                    );
                    if quad_prewarm() {
                        tracing::info!(
                            quad_variants_at_creation = QUAD_AT_CREATION.load(Ordering::Relaxed),
                            "pipelines (VSECO_QUAD_PREWARM): quad mask variants queued with their pipeline's creation"
                        );
                    }
                    if preload_asked(vectraseco_core::env::var("VSECO_PRELOAD").ok().as_deref()) {
                        preload_done(made);
                    }
                }
                if !HOLD.load(Ordering::Relaxed) {
                    if let Some((_, prev_of, prev_loading, _)) = shown.take() {
                        if prev_of > 0 {
                            crate::overlay::show_progress(crate::overlay::Progress {
                                made: prev_of,
                                of: prev_of,
                                loading_cache: prev_loading,
                                rate_per_s: None,
                                eta_s: None,
                            });
                            std::thread::sleep(Duration::from_millis(1200));
                        }
                        crate::overlay::hide_top();
                    }
                    batch_from = FINISHED.load(Ordering::Relaxed);
                    batch_made_from = super::super::blobs::MADE.load(Ordering::Relaxed);
                    batch_loaded_from = super::super::blobs::LOADED.load(Ordering::Relaxed);
                    batch_started = None;
                    smooth_rate = None;
                    last_sample = None;
                    continue;
                }
            } else {
                empty_since = None;
            }
            if hold || of >= SHOWN_FROM {
                let now = Instant::now();
                let started = *batch_started.get_or_insert(now);
                if let Some((prev_at, prev_made)) = last_sample {
                    let dt = now.duration_since(prev_at).as_secs_f64();
                    if dt >= 0.25 && made >= prev_made {
                        let inst_rate = (made - prev_made) as f64 / dt;
                        smooth_rate = Some(match smooth_rate {
                            Some(prev) => prev * 0.72 + inst_rate * 0.28,
                            None => inst_rate,
                        });
                        last_sample = Some((now, made));
                    }
                } else {
                    last_sample = Some((now, made));
                }
                let elapsed = now.duration_since(started).as_secs_f64();
                let rate = if elapsed >= 2.5 && made >= 10 {
                    smooth_rate.filter(|&r| r >= 0.5)
                } else {
                    None
                };
                let eta_s = rate.and_then(|r| {
                    let left = of.saturating_sub(made);
                    (left > 0).then(|| (left as f64 / r).ceil() as u64)
                });
                let key = (made, of, loading_cache, eta_s);
                if shown != Some(key) {
                    shown = Some(key);
                    crate::overlay::show_progress(crate::overlay::Progress {
                        made,
                        of,
                        loading_cache,
                        rate_per_s: rate,
                        eta_s,
                    });
                }
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread for their progress, the title is not held at its menu");
        note_hold_ended();
        HOLD.store(false, Ordering::Relaxed);
    }
}
