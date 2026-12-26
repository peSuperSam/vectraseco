use super::*;

/// What made a copy or fill step (`Step::Copy`, `Step::Fill`), for the
/// steps' counts (`crate::safecopy::steps_line`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StepFrom {
    /// The title's buffer-region copy (`list.rs`, `copy_buffer_region`).
    CopyRegion,
    /// The title's copy of a whole buffer (`list.rs`, `copy_resource`).
    CopyResource,
    /// A constant buffer view in a descriptor table (`draw.rs`).
    FillTable,
    /// A root constant buffer view not on 256 bytes (`draw.rs`,
    /// `root_view`).
    FillRoot,
    /// A block the list handed out to the title (`draw.rs`,
    /// `upload_view`).
    FillUpload,
    /// A texture copy's source footprint in a buffer (`list.rs`).
    FillFootprint,
}

impl StepFrom {
    #[cfg(feature = "diagnostics")]
    pub(crate) const N: usize = 6;
    #[cfg(feature = "diagnostics")]
    pub(crate) const ALL: [StepFrom; Self::N] = [
        Self::CopyRegion,
        Self::CopyResource,
        Self::FillTable,
        Self::FillRoot,
        Self::FillUpload,
        Self::FillFootprint,
    ];

    #[cfg(feature = "diagnostics")]
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::CopyRegion => "title buffer-region copies",
            Self::CopyResource => "title whole-buffer copies",
            Self::FillTable => "fills for table constant views",
            Self::FillRoot => "fills for root constant views not on 256 bytes",
            Self::FillUpload => "fills of upload blocks",
            Self::FillFootprint => "fills of texture copy footprints",
        }
    }
}

/// One piece of submission-time work, in recorded order.
pub(super) enum Step {
    /// A copy into title memory (destination, source, bytes, what made
    /// it): the title's buffer copies, which later refreshes must see.
    Copy(usize, usize, usize, StepFrom),
    /// A copy of title memory into the list's own upload memory
    /// (destination, source, bytes, what made it).
    Fill(usize, usize, usize, StepFrom),
    /// Brings a range (address, bytes) of a buffer's host copy up to date:
    /// once per submission, whichever lists ask, until a `Copy` or `Run`
    /// intervenes. With who asked (diagnostics, `crate::askwhy`).
    Refresh(std::sync::Arc<crate::shadow::Shadow>, usize, usize, Ask),
    /// Work that may write title memory.
    Run(Box<dyn Fn() + Send>),
    /// Work that writes host memory only.
    Host(Box<dyn Fn() + Send>),
    /// Work that writes host memory only, reading title memory `(address, bytes)`.
    HostRead(usize, usize, Box<dyn Fn() + Send>),
    /// Shaders write a range (address, bytes) of a buffer's host copy.
    GpuWrite(std::sync::Arc<crate::shadow::Shadow>, usize, usize),
    /// Brings exactly a range (address, bytes) of a buffer's host copy up
    /// to date, copied whole from title memory with nothing asked of the
    /// guards: a root view read by the engine's size (`crate::rootsize`).
    /// The checks of submissions sent ahead ([`late`]) take it as a read of
    /// title memory, as they take a `Refresh`; it is never done on the card
    /// behind the flights ([`plan_card_order`]).
    Exact(std::sync::Arc<crate::shadow::Shadow>, usize, usize, Ask),
}

/// What a list does on the CPU when it is submitted: copies between host
/// memory regions (title buffers, upload buffers and buffer copies), and
/// the upload buffers its GPU commands read, kept until the list is reset.
#[derive(Default)]
pub(super) struct Deferred {
    /// Destination, source, bytes.
    pub(super) copies: Vec<Step>,
    pub(super) uploads: Vec<ID3D12Resource>,
    /// The bytes of `uploads` (counted in [`ALIVE`] while they are held).
    pub(super) upload_bytes: u64,
    /// Host objects the list's commands name (pipelines, root signatures,
    /// descriptor heaps): the title may release its objects before it
    /// submits the list.
    pub(super) kept: Vec<windows::core::IUnknown>,
    /// The objects of `kept`, by interface pointer: each is kept once
    /// however often the list's commands name it.
    pub(super) kept_ids: FastSet<usize>,
    /// Host pipeline pointers (`ID3D12PipelineState`) bound on this list:
    /// kept separate from `kept_ids` so an earlier [`HostList::keep`] on a
    /// pipeline cannot suppress [`HostList::used_pipeline`] in hang reports.
    pub(super) bound_pipelines: FastSet<usize>,
    /// Host copies whose card buffer is the layer's that the list's commands
    /// read or write, each once, by pointer ([`HostList::hold_copy`]).
    pub(super) copies_held: FastMap<usize, std::sync::Arc<crate::shadow::Shadow>>,
    /// What else the list's commands need alive until it has run: a DLSS
    /// feature it evaluated (`crate::dlss`).
    pub(super) held: Vec<Box<dyn std::any::Any + Send>>,
    /// Buffer ranges refreshed since the last title copy (host copy,
    /// address, bytes): refreshing them again would find the same bytes.
    pub(super) refreshed: FastSet<(usize, usize, usize)>,
    /// Textures the list has used ([`HostList::first_use`]).
    pub(super) textures: FastSet<usize>,
    /// Bottom-of-pipe writes, done once the list has run: address, what,
    /// bytes.
    pub(super) writes: Vec<(usize, crate::queue::Written, usize)>,
    /// Textures read back (texture to buffer copies), done once the list
    /// has run: the host buffer the list copies the texels into, the title
    /// memory they go to, the bytes of a row, the rows, the title's row
    /// pitch.
    pub(super) backs: Vec<(ID3D12Resource, usize, [usize; 3])>,
    /// For `crate::copyback`: the textures the list moved into a write
    /// state, by resource, with their host copies.
    pub(super) wrote: FastMap<usize, std::sync::Arc<crate::resource::HostTexture>>,
    /// For `crate::copyback`: the copies into textures' readback buffers
    /// recorded behind the list's submission, counted once it has run.
    pub(super) texture_backs: Vec<crate::copyback::Back>,
    /// For `crate::copyback`: the ranges of readback objects the list
    /// declared written, grouped by the copy for each generation.
    pub(super) readbacks: Vec<crate::copyback::readbacks::Writes>,
    /// For `crate::copyback`: the copies of readback objects recorded
    /// behind the list's submission, landed once it has run.
    pub(super) readback_backs: Vec<crate::copyback::readbacks::Back>,
    /// Whether the indirect-work budget is zeroed for this recording (a
    /// step on the CPU, or in the list for the card's copy).
    pub(super) budget_zeroed: bool,
    /// The bytes of the indirect scratch buffer the clamps of this
    /// recording wrote, from its start ([`HostList::indirect_slot`]).
    pub(super) indirect_used: u64,
    /// Buffer objects (`crate::bufobj`) the list used while a write lock
    /// on them was open, each once: their bytes go up at its submission.
    pub(super) open_uses: Vec<std::sync::Arc<crate::bufobj::Object>>,
    /// Fills of table constant views done at the list's close instead of
    /// as steps (`crate::fillclose`).
    pub(super) at_close: crate::fillclose::AtClose,
    /// Diagnostics: the constants the list reads in the heap view, and
    /// their bytes at its submission (`crate::constcheck`).
    #[cfg(feature = "diagnostics")]
    pub(super) heap_constants: crate::constcheck::Held,
    /// Diagnostics, with the fed heap's check: the ranges of the fed heap
    /// the list's binds read, compared at its submission with what went up
    /// (`crate::heapfeed::Reads`).
    #[cfg(feature = "diagnostics")]
    pub(super) fed_reads: crate::heapfeed::Reads,
    /// Diagnostics: the indirect records the CPU wrote, as recorded.
    #[cfg(feature = "diagnostics")]
    pub(super) records: crate::argstat::Records,
    /// The list ends at a bottom-of-pipe value write that a queue may wait
    /// for (`crate::list`'s cut at such a write): its submission signals
    /// the host queue's fence right behind it ([`Host::submit`]).
    pub(super) ends_at_write: bool,
}

impl Deferred {
    /// Holds `buffer` (`size` bytes of upload memory) until the list is
    /// reset.
    pub(super) fn hold_upload(&mut self, buffer: ID3D12Resource, size: u64) {
        ALIVE[6].fetch_add(1, Ordering::Relaxed);
        ALIVE[7].fetch_add(size, Ordering::Relaxed);
        self.upload_bytes += size;
        self.uploads.push(buffer);
    }
}

impl Deferred {
    /// What dropping it and taking a new one did, keeping the containers'
    /// capacity ([`Reuse`]): the counts of [`Drop`] first, then each field
    /// in the order of its declaration, the order they were dropped in.
    pub(super) fn clear(&mut self) {
        let Deferred {
            copies,
            uploads,
            upload_bytes,
            kept,
            kept_ids,
            bound_pipelines,
            copies_held,
            held,
            refreshed,
            textures,
            writes,
            backs,
            wrote,
            texture_backs,
            readbacks,
            readback_backs,
            budget_zeroed,
            indirect_used,
            open_uses,
            at_close,
            #[cfg(feature = "diagnostics")]
            heap_constants,
            #[cfg(feature = "diagnostics")]
            fed_reads,
            #[cfg(feature = "diagnostics")]
            records,
            ends_at_write,
        } = self;
        ALIVE[6].fetch_sub(uploads.len() as u64, Ordering::Relaxed);
        ALIVE[7].fetch_sub(*upload_bytes, Ordering::Relaxed);
        copies.reuse();
        uploads.reuse();
        *upload_bytes = 0;
        kept.reuse();
        kept_ids.reuse();
        bound_pipelines.reuse();
        copies_held.reuse();
        held.reuse();
        refreshed.reuse();
        textures.reuse();
        writes.reuse();
        backs.reuse();
        wrote.reuse();
        texture_backs.reuse();
        readbacks.reuse();
        readback_backs.reuse();
        *budget_zeroed = false;
        *indirect_used = 0;
        open_uses.reuse();
        at_close.reuse();
        #[cfg(feature = "diagnostics")]
        heap_constants.reuse();
        #[cfg(feature = "diagnostics")]
        fed_reads.reuse();
        #[cfg(feature = "diagnostics")]
        records.reuse();
        *ends_at_write = false;
    }
}

/// The most bytes of capacity one container of a list's ([`Deferred`],
/// `crate::draw::State`) keeps across the list's reset; one that grew
/// past it is let go and starts empty, as every one did before. A list's
/// reset dropped every container, and each recording grew them again
/// (a run's profile: heap allocation 6% of the recording threads'
/// samples, with the vectors' and maps' growth among it). The bound keeps
/// one large recording from holding its memory for the run on a host list
/// that later records little (host lists move between the title's lists
/// through `crate::list`'s idle ones; rtoff1 had 887 alive), and bounds
/// what clearing a map costs (it walks the map's whole capacity). Not
/// measured: how large lists' containers grow.
pub(crate) const KEEP_BYTES: usize = 256 << 10;

/// The per-list maps' and sets' hasher: their keys are pointers,
/// addresses and small numbers the layer makes, each mixed once
/// (`crate::descriptor::stage::KeyHasher`) in place of SipHash.
pub(crate) type FastHash = std::hash::BuildHasherDefault<crate::descriptor::stage::KeyHasher>;
pub(crate) type FastMap<K, V> = std::collections::HashMap<K, V, FastHash>;
pub(crate) type FastSet<K> = std::collections::HashSet<K, FastHash>;

/// Emptied for the next use, with its capacity kept up to [`KEEP_BYTES`].
/// The elements are dropped in the same order either way.
pub(crate) trait Reuse {
    fn reuse(&mut self);
}

impl<T> Reuse for Vec<T> {
    fn reuse(&mut self) {
        if self.capacity().saturating_mul(std::mem::size_of::<T>()) > KEEP_BYTES {
            *self = Vec::new();
        } else {
            self.clear();
        }
    }
}

impl<K, V, S: Default> Reuse for std::collections::HashMap<K, V, S> {
    fn reuse(&mut self) {
        if self
            .capacity()
            .saturating_mul(std::mem::size_of::<(K, V)>())
            > KEEP_BYTES
        {
            *self = Self::default();
        } else {
            self.clear();
        }
    }
}

impl<K, S: Default> Reuse for std::collections::HashSet<K, S> {
    fn reuse(&mut self) {
        if self.capacity().saturating_mul(std::mem::size_of::<K>()) > KEEP_BYTES {
            *self = Self::default();
        } else {
            self.clear();
        }
    }
}

/// Names one after the other in one buffer. A list notes the name of each
/// pipeline it binds, for the reports of a slow or lost submission, and a
/// string of its own for each was a request for memory a name.
#[derive(Default, Clone)]
pub(crate) struct Names {
    text: String,
    /// Where each name ends in `text`.
    ends: Vec<usize>,
}

impl Names {
    pub(crate) fn push(&mut self, name: &str) {
        self.text.push_str(name);
        self.ends.push(self.text.len());
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &str> {
        let mut from = 0;
        self.ends.iter().map(move |&end| {
            let name = &self.text[from..end];
            from = end;
            name
        })
    }
}

impl Reuse for Names {
    fn reuse(&mut self) {
        if self.text.capacity() > KEEP_BYTES {
            self.text = String::new();
        } else {
            self.text.clear();
        }
        self.ends.reuse();
    }
}

/// The names of the pipelines that the lists of a submission bind.
pub(super) fn pipelines_of(runs: &[&super::HostList]) -> Names {
    let mut all = Names::default();
    for run in runs {
        let names = run.pipelines.lock().unwrap_or_else(|e| e.into_inner());
        names.iter().for_each(|name| all.push(name));
    }
    all
}

/// Each name once, in order.
impl std::fmt::Debug for Names {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: std::collections::BTreeSet<&str> = self.iter().collect();
        f.debug_set().entries(names).finish()
    }
}

thread_local! {
    /// Per-thread scratch set for deduplicating open buffer-object uses across
    /// the lists of one submission ([`Host::submit`]).
    pub(super) static SENT_OBJECTS: std::cell::RefCell<FastSet<usize>> =
        std::cell::RefCell::new(FastSet::default());
}

/// Lazily takes the thread-local open-use dedupe set out of its `RefCell` on
/// first [`SentObjects::insert`], and on drop trims/clears it via
/// [`Reuse::reuse`] and returns it to thread-local storage.
///
/// Submissions with no open uses touch neither TLS nor `RefCell`. Taking the
/// set out avoids holding a `RefCell` borrow across submission callbacks
/// (re-entrancy safe) and drops any dirty set cleanly on unwind.
pub(super) struct SentObjects(pub(super) Option<FastSet<usize>>);

impl SentObjects {
    pub(super) fn new() -> Self {
        Self(None)
    }

    pub(super) fn insert(&mut self, id: usize) -> bool {
        let set = self.0.get_or_insert_with(|| {
            SENT_OBJECTS.with(|cell| std::mem::take(&mut *cell.borrow_mut()))
        });
        set.insert(id)
    }
}

impl Drop for SentObjects {
    fn drop(&mut self) {
        if let Some(mut set) = self.0.take() {
            if std::thread::panicking() {
                return;
            }
            set.reuse();
            SENT_OBJECTS.with(|cell| {
                let mut slot = cell.borrow_mut();
                if set.capacity() >= slot.capacity() {
                    *slot = set;
                }
            });
        }
    }
}

impl Drop for Deferred {
    fn drop(&mut self) {
        ALIVE[6].fetch_sub(self.uploads.len() as u64, Ordering::Relaxed);
        ALIVE[7].fetch_sub(self.upload_bytes, Ordering::Relaxed);
    }
}

impl HostList {
    /// Runs the list's submission-time steps; refreshes go into `batch`
    /// (the title's big buffers, a 174 MB one among them, are read by most
    /// lists of a submission, through many ranges).
    /// Runs deferred host steps on this list and returns whether `deferred`
    /// contained any queued work (checked before `at_close.run(false)` clears
    /// close-time fills).
    pub(super) fn run_deferred(&self, batch: &mut Batch) -> bool {
        #[cfg(feature = "diagnostics")]
        use crate::copystat::{C, add};
        let _zone = vectraseco_tracy::zone!("steps of a list");
        #[cfg(feature = "diagnostics")]
        crate::texlevels::submitted(std::ptr::from_ref(self) as usize, started());
        let had_deferred = {
            let mut deferred = self.deferred();
            let had_work = !(deferred.copies.is_empty()
                && deferred.uploads.is_empty()
                && deferred.kept.is_empty()
                && deferred.copies_held.is_empty()
                && deferred.held.is_empty()
                && deferred.textures.is_empty()
                && deferred.writes.is_empty()
                && deferred.backs.is_empty()
                && deferred.at_close.is_empty());
            // Fills held for a close that did not come; with the check,
            // those done at the close against their sources now.
            deferred.at_close.run(false);
            #[cfg(feature = "diagnostics")]
            deferred.at_close.check();
            // Diagnostics: the constants read in the heap view, as a fill
            // done now would copy them.
            #[cfg(feature = "diagnostics")]
            deferred.heap_constants.take();
            // Diagnostics, with the fed heap's check: what the list reads in
            // the fed heap against what went up, before this submission's
            // copies are sent.
            #[cfg(feature = "diagnostics")]
            deferred.fed_reads.check();
            #[cfg(feature = "diagnostics")]
            deferred.records.check();
            had_work
        };
        // Diagnostics: the pass recorder's executions on the list get their
        // submission (`crate::passrec`).
        #[cfg(feature = "diagnostics")]
        crate::passrec::submitted(self);
        self.card_declared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.card_closed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        if !had_deferred {
            return false;
        }
        for step in &self.deferred().copies {
            // The profiler's zone of the step, by kind (fine zones).
            let _zone = if vectraseco_tracy::fine() {
                use vectraseco_tracy::location as at;
                vectraseco_tracy::Zone::at(match step {
                    Step::Copy(..) => at!("step: title buffer copy"),
                    Step::Fill(..) => at!("step: fill of upload memory"),
                    Step::Refresh(..) => at!("step: refresh"),
                    Step::Exact(..) => at!("step: exact refresh"),
                    Step::Run(_) => at!("step: work that may write title memory"),
                    Step::Host(_) | Step::HostRead(..) => at!("step: host work"),
                    Step::GpuWrite(..) => at!("step: shader writes declared"),
                })
            } else {
                vectraseco_tracy::Zone::off()
            };
            // Timed only where it is counted (the CPU's copies, fills and
            // steps of ours): most steps are refreshes and shader-write
            // declarations, 14,000 a frame, and a clock read each was part
            // of a run's 2.3% of the submitting thread in the clock.
            let started = matches!(
                step,
                Step::Copy(..) | Step::Fill(..) | Step::Run(_) | Step::Host(_) | Step::HostRead(..)
            )
            .then(std::time::Instant::now);
            let since = || started.map_or(0, |s| s.elapsed().as_micros() as u64);
            let copied = match step {
                &Step::Copy(dst, src, len, made) => {
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Copies, 1);
                        add(C::CopyBytes, len as u64);
                    }
                    #[cfg(not(feature = "diagnostics"))]
                    let _ = made;
                    // On the card, behind the flights ([`copy_late`]).
                    if let Some((source, dest, extra)) =
                        PLANNED.with(|p| match p.borrow().get(&(step as *const Step as usize)) {
                            Some(Planned::Copy(a, b, _, _, extra)) => {
                                Some((a.clone(), b.clone(), extra.clone()))
                            }
                            _ => None,
                        })
                    {
                        self.copy_on_card(&source, &dest, dst, src, len, batch);
                        CARD_ORDER[0].fetch_add(1, Ordering::Relaxed);
                        CARD_ORDER[1].fetch_add(len as u64, Ordering::Relaxed);
                        // Other copies over the destination's bytes that the
                        // submission refreshes after the copy: the same.
                        for (other, a, b) in &extra {
                            self.copy_on_card(&source, other, *a, src + (a - dst), b - a, batch);
                            CARD_ORDER[8].fetch_add(1, Ordering::Relaxed);
                        }
                        #[cfg(feature = "diagnostics")]
                        crate::safecopy::count_step(made, crate::safecopy::how::CARD, len);
                        continue;
                    }
                    batch.title_written();
                    let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::Steps);
                    let read = crate::safecopy::step();
                    copy_mapped(dst as *mut u8, src as *const u8, len, true);
                    #[cfg(feature = "diagnostics")]
                    crate::safecopy::count_step(made, read.how(), len);
                    drop(read);
                    // With the submission's one asking: the journal learns it.
                    crate::watch::wrote(dst, len);
                    len
                }
                &Step::Fill(dst, src, len, made) => {
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Copies, 1);
                        add(C::CopyBytes, len as u64);
                    }
                    #[cfg(not(feature = "diagnostics"))]
                    let _ = made;
                    // On the card, in the list's prelude ([`fill_late`]).
                    if let Some((shadow, chunk, at, from)) =
                        PLANNED.with(|p| match p.borrow().get(&(step as *const Step as usize)) {
                            Some(Planned::Fill(shadow, chunk, at, from, ..)) => {
                                Some((shadow.clone(), chunk.clone(), *at, *from))
                            }
                            _ => None,
                        })
                    {
                        // The title's bytes there first (the refresh leaves
                        // what the shaders are writing alone); they go up
                        // ahead of the lists.
                        batch.add(&shadow, src, len, Ask::sized(Who::Fill, len as u64));
                        self.card_fills
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((chunk, at, shadow, from, len as u64));
                        FILL_LATE[0].fetch_add(1, Ordering::Relaxed);
                        FILL_LATE[4].fetch_add(len as u64, Ordering::Relaxed);
                        #[cfg(feature = "diagnostics")]
                        crate::safecopy::count_step(made, crate::safecopy::how::CARD, len);
                        continue;
                    }
                    let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::Steps);
                    // Its source in place where views the runtime mapped
                    // show it (`crate::safecopy::read`).
                    let read = crate::safecopy::step();
                    copy_mapped(dst as *mut u8, src as *const u8, len, false);
                    #[cfg(feature = "diagnostics")]
                    crate::safecopy::count_step(made, read.how(), len);
                    drop(read);
                    len
                }
                Step::Refresh(shadow, address, len, ask) => {
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Refreshes, 1);
                        add(C::RefreshBytes, *len as u64);
                    }
                    // What other copies' shaders write there, from them on
                    // the card behind the flights ([`refresh_late`]): those
                    // bytes closed to this copy's refreshes first (the
                    // refresh leaves them as they are), until this flight
                    // lands.
                    PLANNED.with(|p| {
                        if let Some(Planned::Refresh(pieces)) =
                            p.borrow().get(&(step as *const Step as usize))
                        {
                            for (source, a, b) in pieces {
                                if let (Some(from), Some(to)) =
                                    (source.offset_in(*a as u64), shadow.offset_in(*a as u64))
                                {
                                    {
                                        let _phase =
                                            crate::vmcalls::enter(crate::vmcalls::Phase::Declare);
                                        shadow.closing(*a, b - a);
                                    }
                                    self.card_closed
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .push((shadow.clone(), *a, b - a, source.clone()));
                                    CARD_COPIES.with(|c| {
                                        c.borrow_mut().push(CardCopy {
                                            src: source.clone(),
                                            from,
                                            dst: shadow.clone(),
                                            to,
                                            len: (b - a) as u64,
                                        })
                                    });
                                    CARD_ORDER[4].fetch_add((b - a) as u64, Ordering::Relaxed);
                                }
                            }
                            CARD_ORDER[3].fetch_add(1, Ordering::Relaxed);
                            if !shadow.carded() {
                                CARD_ORDER[9].fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    });
                    batch.add(shadow, *address, *len, *ask);
                    continue;
                }
                Step::Exact(shadow, address, len, ask) => {
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Refreshes, 1);
                        add(C::RefreshBytes, *len as u64);
                    }
                    batch.add_exact(shadow, *address, *len, *ask);
                    continue;
                }
                Step::Run(work) | Step::Host(work) | Step::HostRead(_, _, work) => {
                    if matches!(step, Step::Run(_)) {
                        batch.title_written();
                    }
                    let phase = crate::vmcalls::enter(crate::vmcalls::Phase::Steps);
                    work();
                    drop(phase);
                    // It wrote title memory, where is not known here: the
                    // submission's one asking ends, later refreshes ask anew.
                    if matches!(step, Step::Run(_)) {
                        crate::watch::ask_once_end();
                    }
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::Runs, 1);
                        add(C::RunUs, since());
                    }
                    continue;
                }
                Step::GpuWrite(shadow, address, len) => {
                    // The shaders start from the title's data: this copy's
                    // pending refresh first. The other copies' wait for
                    // the next flush of all (flushing all of them at every
                    // range a dispatch writes made thousands of write-watch
                    // askings a frame).
                    if batch.has(shadow) {
                        let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::RefreshOne);
                        batch.flush_one(shadow);
                    }
                    #[cfg(feature = "diagnostics")]
                    let snapshot = std::time::Instant::now();
                    let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::Declare);
                    shadow.writing(*address, *len);
                    #[cfg(feature = "diagnostics")]
                    {
                        add(C::GpuWrites, 1);
                        add(C::SnapshotUs, snapshot.elapsed().as_micros() as u64);
                    }
                    continue;
                }
            };
            PREPARING[0].fetch_add(since(), Ordering::Relaxed);
            PREPARING[1].fetch_add(copied as u64, Ordering::Relaxed);
        }
        had_deferred
    }
}

/// A submission's refreshes of host copies run on several threads, a copy
/// to a thread, when a flush holds four or more.
///
/// A submission brings some sixty copies up to date: for each, the pages
/// the title wrote are asked for and read through the kernel into the
/// copy. One after the other on the submitting thread that was the frame
/// line's "copies", 45-50 ms a frame, and the copies have nothing to do
/// with one another: each refresh writes its own copy and its own notes,
/// and reads title memory. So the copies of a flush are spread over the
/// threads kept for the snapshots (`crate::shadow::wide`). The write-watch
/// journal and the guards are behind their own locks, as they are for the
/// title's threads.
pub(super) const WIDE_FROM: usize = 4;

/// Since the last frame-rate line: flushes spread
/// over threads, their wall time (us), their jobs (a copy each), the jobs'
/// summed time, the longest job of each flush summed, and the time the
/// submitting thread spent in jobs itself.
pub(super) static WIDE_REFRESH: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// A submission's refreshes not done yet, merged per buffer copy into the
/// range that covers them: done before a step that writes title memory or
/// gives a range to shaders, and before the lists run.
///
/// Also the textures brought up to date in the submission so far: most
/// lists of a world submission sample the same textures, and a texture in
/// physical-page memory is hashed whole each time it is checked. Checked
/// once, it is checked again only after a step that writes title memory.
#[derive(Default)]
pub(super) struct Batch {
    pub(super) refreshes: Vec<Gathered>,
    /// Where each copy (by address) is in `refreshes`: the list that makes
    /// the heap's buffers ready adds some 4,100 copies, and searching them
    /// for every refresh of a submission was tens of millions of
    /// comparisons a frame.
    pub(super) index: FastMap<usize, usize>,
}

/// What a batch has gathered for one copy.
pub(super) struct Gathered {
    pub(super) shadow: std::sync::Arc<crate::shadow::Shadow>,
    /// The span that covers its plain refreshes (`Step::Refresh`; `from >
    /// to`: none).
    pub(super) from: usize,
    pub(super) to: usize,
    /// The ranges to bring up to date exactly (`Step::Exact`).
    pub(super) exact: Vec<(usize, usize)>,
    /// With `VSECO_ASK_WHY=1`: the plain refreshes (address, bytes, who
    /// asked) and the exact ones (`crate::askwhy`), in order.
    #[cfg(feature = "diagnostics")]
    pub(super) members: Vec<(usize, usize, Ask)>,
    #[cfg(feature = "diagnostics")]
    pub(super) exact_members: Vec<(usize, usize, Ask)>,
}

impl Batch {
    /// The copy's entry, made if it has none.
    pub(super) fn entry(&mut self, shadow: &std::sync::Arc<crate::shadow::Shadow>) -> &mut Gathered {
        let key = std::sync::Arc::as_ptr(shadow) as usize;
        let at = match self.index.get(&key) {
            Some(&at) => at,
            None => {
                self.index.insert(key, self.refreshes.len());
                self.refreshes.push(Gathered {
                    shadow: shadow.clone(),
                    from: usize::MAX,
                    to: 0,
                    exact: Vec::new(),
                    #[cfg(feature = "diagnostics")]
                    members: Vec::new(),
                    #[cfg(feature = "diagnostics")]
                    exact_members: Vec::new(),
                });
                self.refreshes.len() - 1
            }
        };
        &mut self.refreshes[at]
    }

    pub(super) fn add(
        &mut self,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: usize,
        len: usize,
        ask: Ask,
    ) {
        let end = address + len;
        let r = self.entry(shadow);
        (r.from, r.to) = (r.from.min(address), r.to.max(end));
        #[cfg(feature = "diagnostics")]
        if crate::askwhy::on() {
            r.members.push((address, len, ask));
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = ask;
    }

    /// A range of `shadow`'s copy to bring up to date exactly
    /// (`Step::Exact`).
    pub(super) fn add_exact(
        &mut self,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: usize,
        len: usize,
        ask: Ask,
    ) {
        let r = self.entry(shadow);
        r.exact.push((address, address + len));
        #[cfg(feature = "diagnostics")]
        if crate::askwhy::on() {
            r.exact_members.push((address, len, ask));
        }
        #[cfg(not(feature = "diagnostics"))]
        let _ = ask;
    }

    /// Whether a refresh of `shadow`'s copy is gathered.
    pub(super) fn has(&self, shadow: &std::sync::Arc<crate::shadow::Shadow>) -> bool {
        self.index
            .contains_key(&(std::sync::Arc::as_ptr(shadow) as usize))
    }

    /// Before shaders are given a range of `shadow`'s copy: its pending
    /// refresh is done, the others stay pending.
    pub(super) fn flush_one(&mut self, shadow: &std::sync::Arc<crate::shadow::Shadow>) {
        let Some(at) = self
            .index
            .remove(&(std::sync::Arc::as_ptr(shadow) as usize))
        else {
            return;
        };
        let gathered = self.refreshes.swap_remove(at);
        // The last entry took its place.
        if let Some(moved) = self.refreshes.get(at) {
            self.index
                .insert(std::sync::Arc::as_ptr(&moved.shadow) as usize, at);
        }
        Self::update(gathered);
    }

    /// Brings what was gathered for a copy up to date, timed.
    pub(super) fn update(gathered: Gathered) {
        let Gathered {
            shadow, from, to, ..
        } = &gathered;
        // (Plain refreshes there were: `from` is their lowest address.)
        if from <= to {
            // Why it asks (`crate::askwhy`).
            #[cfg(feature = "diagnostics")]
            let why = !gathered.members.is_empty();
            #[cfg(feature = "diagnostics")]
            if why {
                crate::askwhy::begin();
            }
            let started = std::time::Instant::now();
            let copied = shadow.update(*from, to - from);
            let us = started.elapsed().as_micros() as u64;
            #[cfg(feature = "diagnostics")]
            if why {
                crate::askwhy::end(
                    shadow,
                    *from,
                    *to,
                    &gathered.members,
                    crate::askwhy::Unit::Update,
                );
            }
            #[cfg(feature = "diagnostics")]
            crate::copystat::range(*from, to - from, us, 0);
            PREPARING[0].fetch_add(us, Ordering::Relaxed);
            PREPARING[1].fetch_add(copied as u64, Ordering::Relaxed);
        }
        if !gathered.exact.is_empty() {
            let started = std::time::Instant::now();
            let (ranges, copied, busy) = shadow.take_exact(&gathered.exact);
            let us = started.elapsed().as_micros() as u64;
            #[cfg(feature = "diagnostics")]
            crate::rootsize::taken_exact(ranges, copied as u64, busy as u64, us);
            #[cfg(not(feature = "diagnostics"))]
            let _ = (ranges, busy);
            #[cfg(feature = "diagnostics")]
            if !gathered.exact_members.is_empty() {
                let low = gathered.exact.iter().map(|r| r.0).min().unwrap_or(0);
                let high = gathered.exact.iter().map(|r| r.1).max().unwrap_or(0);
                crate::askwhy::end(
                    shadow,
                    low,
                    high,
                    &gathered.exact_members,
                    crate::askwhy::Unit::Exact,
                );
            }
            PREPARING[0].fetch_add(us, Ordering::Relaxed);
            PREPARING[1].fetch_add(copied as u64, Ordering::Relaxed);
        }
    }

    /// Before a step that writes title memory: pending refreshes are done
    /// first.
    pub(super) fn title_written(&mut self) {
        self.flush();
    }

    pub(super) fn flush(&mut self) {
        let _zone = vectraseco_tracy::zone!("flush: refreshes");
        self.index.clear();
        let _phase = crate::vmcalls::enter(if self.refreshes.len() >= WIDE_FROM {
            crate::vmcalls::Phase::RefreshWide
        } else {
            crate::vmcalls::Phase::RefreshSmall
        });
        // One write-watch asking for the copies that lie close together,
        // not one per copy (skipped when `ask_once` already covers the submission).
        let ahead = self.refreshes.len() > 1 && !crate::watch::kept();
        if ahead {
            let started = std::time::Instant::now();
            let ranges: Vec<(usize, usize)> = self
                .refreshes
                .iter()
                .filter(|r| r.from <= r.to && !r.shadow.unwatched())
                .map(|r| (r.from, r.to))
                .collect();
            crate::watch::ask_ahead(&ranges);
            PREPARING[0].fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        if self.refreshes.len() >= WIDE_FROM {
            // Each copy on its own, several at a time: a copy's refresh
            // writes that copy and reads title memory, nothing of another's.
            // The time counted is the time it took, not the threads' sum.
            let started = std::time::Instant::now();
            let before = PREPARING[0].load(Ordering::Relaxed);
            // Diagnostics ([`WIDE_REFRESH`]): each job's time, the longest,
            // and the submitting thread's own share.
            let me = std::thread::current().id();
            let times = std::sync::Arc::new([const { std::sync::atomic::AtomicU64::new(0) }; 3]);
            let n = self.refreshes.len() as u64;
            let jobs: Vec<Box<dyn FnOnce() + Send>> = self
                .refreshes
                .drain(..)
                .map(|gathered| {
                    let times = times.clone();
                    Box::new(move || {
                        let at = std::time::Instant::now();
                        Self::update(gathered);
                        let us = at.elapsed().as_micros() as u64;
                        times[0].fetch_add(us, Ordering::Relaxed);
                        times[1].fetch_max(us, Ordering::Relaxed);
                        if std::thread::current().id() == me {
                            times[2].fetch_add(us, Ordering::Relaxed);
                        }
                    }) as Box<dyn FnOnce() + Send>
                })
                .collect();
            crate::shadow::wide_run(jobs);
            let wall = started.elapsed().as_micros() as u64;
            for (i, v) in [
                1,
                wall,
                n,
                times[0].load(Ordering::Relaxed),
                times[1].load(Ordering::Relaxed),
                times[2].load(Ordering::Relaxed),
            ]
            .into_iter()
            .enumerate()
            {
                WIDE_REFRESH[i].fetch_add(v, Ordering::Relaxed);
            }
            let summed = PREPARING[0].load(Ordering::Relaxed).saturating_sub(before);
            PREPARING[0].fetch_sub(
                summed.saturating_sub(started.elapsed().as_micros() as u64),
                Ordering::Relaxed,
            );
        } else {
            for gathered in self.refreshes.drain(..) {
                Self::update(gathered);
            }
        }
        if ahead {
            crate::watch::ask_ahead_done();
        }
    }
}
