use super::*;
use crate::host::FastSet;
use crate::pipeline::host::compiler_guard;

/// Where a pipeline stands with the makers.
pub(super) const NOT_QUEUED: u8 = 0;
/// Listed, or created by the title, and asked for by nothing yet.
pub(super) const QUEUED: u8 = 1;
/// A draw or dispatch asks for it now ([`ready`]): ahead of the queued.
pub(super) const REQUESTED: u8 = 2;
pub(super) const MAKING: u8 = 3;

/// How far into a lane [`take_passing`] looks for a pipeline
/// whose new shaders no other worker is compiling: a material's variants
/// run to more than 64 in the world's load (a model of the queue over its
/// 22,882 pipelines left 441 such starts at 64, 4 at 256).
const GRAPHICS_SCAN: usize = 256;

pub(super) struct Queue {
    /// Compute pipelines, made ahead of the graphics variants: the slowest
    /// to make start with every worker free, not as the last few. (Each
    /// lane in the order queued: largest shaders first took a quarter
    /// longer, 2,164 s against 1,731 s for the whole set made anew.)
    compute_queued: VecDeque<Arc<Pending>>,
    queued: VecDeque<Arc<Pending>>,
    pub(super) requested: VecDeque<Arc<Pending>>,
    /// Every shader a popped pipeline had ([`Pending::stage_keys`]): the
    /// first pipeline with one has the driver compile it.
    started: FastSet<usize>,
    /// Of those, the ones the first pipeline is still being made with, and
    /// by which worker: until that worker pops again ([`Queue::done`]).
    compiling: Vec<(usize, usize)>,
}

impl Queue {
    pub(super) const fn new() -> Self {
        Self {
            compute_queued: VecDeque::new(),
            queued: VecDeque::new(),
            requested: VecDeque::new(),
            started: FastSet::with_hasher(std::hash::BuildHasherDefault::new()),
            compiling: Vec::new(),
        }
    }

    /// Worker `worker` made what it popped last (or leaves).
    fn done(&mut self, worker: usize) {
        self.compiling.retain(|&(w, _)| w != worker);
    }

    /// Queues a pipeline, or puts a queued one among those asked for.
    /// Returns whether it is new to the queue, or `None` if nothing changed.
    pub(super) fn push(&mut self, p: &Arc<Pending>, priority: u8) -> Option<bool> {
        let prev = p.queue_state.load(Ordering::Relaxed);
        if prev >= priority {
            return None;
        }
        p.queue_state.store(priority, Ordering::Relaxed);
        if priority == REQUESTED {
            self.requested.push_back(p.clone());
        } else if p.computes() {
            self.compute_queued.push_back(p.clone());
        } else {
            self.queued.push_back(p.clone());
        }
        Some(prev == NOT_QUEUED)
    }

    /// The next pipeline for worker `worker` to make, marked as being made
    /// by it ([`Pending::maker`]) under the queue's lock.
    pub(super) fn pop(&mut self, worker: usize) -> Option<Arc<Pending>> {
        self.done(worker);
        // A draw waits for each of these: one whose shaders collide is passed
        // over only for another that is asked for.
        let requested = take_passing(&mut self.requested, REQUESTED, &self.compiling);
        // A queued entry can have been asked for since, and claimed.
        let p = requested
            .or_else(|| {
                std::iter::from_fn(|| self.compute_queued.pop_front())
                    .find(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED)
            })
            .or_else(|| take_passing(&mut self.queued, QUEUED, &self.compiling))?;
        for key in p.stage_keys() {
            if self.started.insert(key) {
                self.compiling.push((worker, key));
            }
        }
        p.queue_state.store(MAKING, Ordering::Relaxed);
        p.maker.store(worker_id(worker), Ordering::Release);
        Some(p)
    }
}

/// The first pipeline of `lane` in `state` none of whose shaders another
/// worker is compiling for the first time, within [`GRAPHICS_SCAN`] of
/// the front; else the front one. For the graphics and requested lanes.
///
/// The host driver compiles each new
/// shader at the pipeline it first comes with and reuses it whatever
/// the partner or state (NVIDIA, cold cache: 5.0 s for a pipeline with
/// a new mesh and pixel shader, 37 ms with both compiled), and the title
/// creates a material's variants one after another. Taken in order, 12
/// workers started 5,943 of the world load's 22,882 pipelines while one
/// of their shaders was being compiled elsewhere, and the driver compiled
/// it again: 8,354 s of process time; 7 such starts and 7,164 s (-14 %)
/// with this (2,000 of them: 1,151-1,177 s against 856-907 s).
/// Only the order changes, never what is made.
fn take_passing(
    lane: &mut VecDeque<Arc<Pending>>,
    state: u8,
    compiling: &[(usize, usize)],
) -> Option<Arc<Pending>> {
    // An entry can have moved on since: asked for, or claimed by a title
    // thread ([`claim`]).
    while lane
        .front()
        .is_some_and(|p| p.queue_state.load(Ordering::Relaxed) != state)
    {
        lane.pop_front();
    }
    let at = if compiling.is_empty() {
        0
    } else {
        lane.iter()
            .take(GRAPHICS_SCAN)
            .position(|p| {
                p.queue_state.load(Ordering::Relaxed) == state
                    && !p
                        .stage_keys()
                        .any(|k| compiling.iter().any(|&(_, c)| c == k))
            })
            .unwrap_or(0)
    };
    lane.remove(at)
}

pub(super) static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());
static AVAILABLE: Condvar = Condvar::new();

/// Queues `p`, or puts it ahead of the queued for a draw that asks. Queue
/// changes and worker claims happen under the same lock.
pub(super) fn start(p: &Arc<Pending>, priority: u8) {
    // An ask looks under the lock ([`Queue::push`]): a worker may be about
    // to release the pipeline it is making ([`Pending::make`]).
    if priority != REQUESTED && p.queue_state.load(Ordering::Relaxed) >= priority {
        return;
    }
    if !workers() {
        if p.queue_state.swap(MAKING, Ordering::Relaxed) == NOT_QUEUED {
            p.make();
        }
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(new) = queue.push(p, priority) {
        if new {
            let waiting = WAITING.fetch_add(1, Ordering::Relaxed) + 1;
            PEAK.fetch_max(waiting, Ordering::Relaxed);
            HOLD_PEAK.fetch_max(waiting, Ordering::Relaxed);
        }
        AVAILABLE.notify_one();
    }
}

fn next(worker: usize) -> Arc<Pending> {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(p) = queue.pop(worker) {
            return p;
        }
        queue = AVAILABLE.wait(queue).unwrap_or_else(|e| e.into_inner());
    }
}

/// How many workers make pipelines: three quarters of the logical
/// processors, 2 to 24. A worker is busy for the whole of a compile (the
/// driver's compiler runs on the calling thread), and the whole set is
/// made while the title stands at its menu ([`holding_input`]), where it
/// has little to do itself. On a 32-thread PC (16 cores) the
/// driver's compiles run side by side, at a cost each: the 176 compute
/// pipelines over 0.2 s that one run made one or two at a time took 344 s
/// there, 427 s with eight in flight (1.24 times as long each)
/// and 710 s with 24 (an offline warm of that time on an empty cache, our
/// translation on the same threads, 2.06 times): 8 / 1.24 = 6.5 and
/// 24 / 2.06 = 11.7 compiles' worth at once. Offline, 32 threads made the
/// 83,579 listed pipelines anew in 253 s.
///
/// Fewer on a PC with less memory ([`default_workers_for`]), and more
/// while the title is held at its menu ([`hold_workers_for`]): the second
/// count, of which those past the first leave when the hold ends.
/// On AMD the default is capped at 8: the driver's compiler (amdxc64)
/// crashes under parallel load (larp #208). An explicit
/// `VSECO_PRELOAD_THREADS` (or `VSECO_PRELOAD_CPU`) value still wins:
/// `low`, `medium`, `high`, `max` or a number.
fn worker_count() -> (usize, usize) {
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    let ram_gib = total_ram_gib();
    let default = default_workers_for(logical, ram_gib);
    let env_val = vectraseco_core::env::var("VSECO_PRELOAD_THREADS")
        .or_else(|_| vectraseco_core::env::var("VSECO_PRELOAD_CPU"))
        .ok();
    let asked = match env_val
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("low") => Some((logical / 4).max(1)),
        Some("medium" | "med") => Some((logical / 2).max(2)),
        Some("high") => Some((logical * 3 / 4).clamp(2, 24)),
        Some("max" | "full") => Some(logical.clamp(2, 32)),
        Some(n) => n.parse::<usize>().ok().map(|v| v.clamp(1, 32)),
        None => None,
    };
    let (mut workers, mut while_held) = match asked {
        Some(n) => (n, n),
        None => (default, hold_workers_for(logical, ram_gib)),
    };
    if asked.is_none() && amd_host() {
        workers = workers.min(8);
        while_held = while_held.min(8);
        tracing::info!(
            workers,
            while_held,
            logical,
            "host pipeline workers: AMD default capped at 8 (amdxc64 compiler crashes; VSECO_PRELOAD_THREADS wins)"
        );
    }
    tracing::info!(workers, while_held, logical, ram_gib = ?ram_gib, "host pipeline workers: started");
    (workers, while_held)
}

/// Installed physical RAM in GiB (rounded down), or `None` if unavailable.
fn total_ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: `dwLength` is initialized to the struct's exact size.
    if unsafe { GlobalMemoryStatusEx(&mut mem) } != 0 && mem.ullTotalPhys > 0 {
        Some(mem.ullTotalPhys >> 30)
    } else {
        None
    }
}

/// Default pipeline compiler worker count: scaled to CPU threads AND capped by
/// physical RAM so concurrent D3D12 driver compiles (~400–600 MB working set each)
/// do not exhaust system memory or thrash the pagefile on 16–32 GiB PCs.
///
/// Measured on 12 threads with 32 GiB, the whole set made anew (83,961
/// pipelines, the driver's own cache empty): 8 workers 2,104 s and 9.9 GB
/// private at most, 9 workers 1,854 s and 9.5 GB, 12 workers 1,723 s and
/// 11.5 GB with 13 GB of the PC's memory still free.
pub(super) fn default_workers_for(logical: usize, ram_gib: Option<u64>) -> usize {
    let cpu_target = (logical * 3 / 4).clamp(2, 24);
    cpu_target.min(memory_cap(ram_gib)).max(2)
}

/// The most workers a PC's memory lets compile at once.
fn memory_cap(ram_gib: Option<u64>) -> usize {
    // (A PC sold with n GiB reports a little under it: 31 for 32.)
    match ram_gib {
        Some(gb) if gb <= 16 => 4,
        Some(gb) if gb <= 24 => 6,
        Some(gb) if gb <= 32 => 12,
        Some(gb) if gb <= 64 => 16,
        Some(_) => 24,
        None => 8,
    }
}

/// How many workers make pipelines while the title is held at its menu
/// ([`holding_input`]): one for each logical processor, up to 24 and to what
/// the memory lets ([`memory_cap`]). The title draws its menu and nothing
/// else then, and the workers stay below its threads' priority.
pub(super) fn hold_workers_for(logical: usize, ram_gib: Option<u64>) -> usize {
    logical
        .clamp(2, 24)
        .min(memory_cap(ram_gib))
        .max(default_workers_for(logical, ram_gib))
}

/// Whether worker `index` leaves: one of those only the hold has
/// ([`hold_workers_for`]), once the hold is over.
pub(super) fn leaves(index: usize, steady: usize, holding: bool) -> bool {
    index >= steady && !holding
}

/// The pipeline workers' stack size, if not the default (2 MiB).
///
/// The host driver compiles on these threads: under Wine, vkd3d-proton's
/// DXIL to SPIR-V translation recurses deep enough to pass 2 MiB on some of
/// the title's programs.
/// `VSECO_WORKER_STACK_MB=<n>` sets it (`0`: the default); unset, 64 MiB
/// under Wine, the default elsewhere. Reserved, not committed: it costs
/// address space, not memory.
fn worker_stack() -> Option<usize> {
    let mb = vectraseco_core::env::var("VSECO_WORKER_STACK_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok());
    match mb {
        Some(0) => None,
        Some(mb) => Some(mb.min(1024) << 20),
        None => crate::host::on_wine().then_some(64 << 20),
    }
}

/// Starts the workers ([`worker_count`]) on first use.
fn workers() -> bool {
    static RUNNING: OnceLock<bool> = OnceLock::new();
    *RUNNING.get_or_init(|| {
        let mut running = false;
        guard_start();
        let (steady, while_held) = worker_count();
        for i in 0..while_held {
            running |= spawn_worker_slot(Some((i, steady)));
        }
        running
    })
}

/// Whether the workers run at normal priority while the title is held at
/// its menu ([`holding_input`]), and below normal only from then on.
/// `VSECO_PIPELINE_HOLD_PRIORITY=normal|below`.
fn raise_in_hold() -> bool {
    static RAISE: OnceLock<bool> = OnceLock::new();
    *RAISE.get_or_init(|| {
        parse_raise_in_hold(
            vectraseco_core::env::var("VSECO_PIPELINE_HOLD_PRIORITY")
                .ok()
                .as_deref(),
        )
    })
}

pub(super) fn parse_raise_in_hold(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("normal" | "1") => true,
        Some("below" | "below_normal" | "0") => false,
        _ => RAISE_IN_HOLD_DEFAULT,
    }
}

const RAISE_IN_HOLD_DEFAULT: bool = false;

/// Whether a worker runs at normal priority for the pipeline it makes next.
pub(super) fn raised_now(holding: bool, raise_in_hold: bool) -> bool {
    holding && raise_in_hold
}

/// The most pipelines waiting or being made in play that still have their
/// workers at normal priority from the start ([`soon_drawn`]).
pub(super) const FEW_IN_PLAY: u64 = 2;

/// Whether a worker makes a pipeline no draw has asked for yet at normal
/// priority: one the title creates in play, with few others under way
/// (`waiting`, this one included). The title draws with such a pipeline 25
/// to 50 ms after it creates it, and a draw then waits for it however long
/// it takes: one that began below normal had a processor for 65% of its
/// 2.4 s, and the frame stood for 0.6 s of them. A batch stays below the
/// title's threads.
pub(super) fn soon_drawn(in_play: bool, waiting: u64) -> bool {
    in_play && waiting <= FEW_IN_PLAY
}

/// Workers a waiting thread can raise ([`boost_maker`]); any past these
/// keep their own priority throughout.
pub(super) const BOOSTABLE: usize = 64;

/// Each worker's thread, duplicated with only the rights to set and read
/// its priority ([`register_worker`]); 0 before it starts or if that
/// failed. Never closed: a waiter may hold one it just read, and a closed
/// handle's value can be reused for another object; a thread that left
/// keeps a valid handle its priority calls fail on.
static WORKER_HANDLES: [AtomicUsize; BOOSTABLE] = [const { AtomicUsize::new(0) }; BOOSTABLE];

/// Boost state per worker in [`BOOSTED`]: unboosted, provisionally
/// checking ownership under [`PRIORITY_LOCKS`], or raised to normal priority.
/// Separating `BOOST_CHECKING` from `BOOST_RAISED` keeps `after_made`
/// lock-free when unboosted without letting a stale waiter's provisional
/// check make a live waiter (or `boost_on_pop`) skip raising on its
/// lock-free fast path.
pub(super) const BOOST_NONE: u8 = 0;
pub(super) const BOOST_CHECKING: u8 = 1;
pub(super) const BOOST_RAISED: u8 = 2;

/// Workers raised to normal priority by a thread waiting for the pipeline
/// they make ([`boost_maker`]), until they set themselves back
/// ([`after_made`]). Set and cleared only under the worker's lock
/// ([`PRIORITY_LOCKS`]); read without it only to skip taking it.
static BOOSTED: [AtomicU8; BOOSTABLE] = [const { AtomicU8::new(BOOST_NONE) }; BOOSTABLE];

/// Taken around each change of worker `i`'s priority and of its mark in
/// [`BOOSTED`], by the worker and by the threads that raise it: every
/// priority call on one worker is ordered by it, so a worker never sets
/// itself back over a raise it has not seen, and a raise never lands after
/// the worker is done with the pipeline it was for. Not taken by a worker
/// whose priority stays as it knows it, nor by a waiter that finds it marked.
static PRIORITY_LOCKS: [Mutex<()>; BOOSTABLE] = [const { Mutex::new(()) }; BOOSTABLE];

/// Worker `i`'s id in [`Pending::maker`]: its index plus one.
pub(super) fn worker_id(i: usize) -> u32 {
    u32::try_from(i + 1).unwrap_or(u32::MAX)
}

/// Sets the calling worker's own priority: normal, or below normal.
/// Whether it was set.
fn set_own_thread_priority(normal: bool) -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
    };
    let priority = if normal {
        THREAD_PRIORITY_NORMAL
    } else {
        THREAD_PRIORITY_BELOW_NORMAL
    };
    // SAFETY: a plain call on our own thread's pseudo handle.
    unsafe { SetThreadPriority(GetCurrentThread(), priority) != 0 }
}

/// Keeps worker `i`'s thread handle for [`boost_maker`] (on the worker's own thread).
fn register_worker(i: usize) {
    use windows_sys::Win32::Foundation::{DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, THREAD_QUERY_LIMITED_INFORMATION,
        THREAD_SET_LIMITED_INFORMATION,
    };
    let Some(slot) = WORKER_HANDLES.get(i) else {
        return;
    };
    let mut handle: HANDLE = std::ptr::null_mut();
    // SAFETY: duplicates this thread's pseudo handle into a real one, for
    // this process, with no options.
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentThread(),
            GetCurrentProcess(),
            &mut handle,
            THREAD_SET_LIMITED_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION,
            0,
            0,
        )
    } != 0;
    if duplicated {
        slot.store(handle as usize, Ordering::Release);
    } else {
        tracing::debug!(
            worker = i,
            "host pipeline workers: no handle to raise one by, waits on it are not boosted"
        );
    }
}

/// The worker a thread waiting for a pipeline raises: the one making it
/// (`maker`, its index plus one, [`Pending::maker`]), unless it is made or
/// past [`BOOSTABLE`].
pub(super) fn boost_target(maker: u32, made: bool) -> Option<usize> {
    let i = usize::try_from(maker).ok()?.checked_sub(1)?;
    (!made && i < BOOSTABLE).then_some(i)
}

/// Raises a worker (`raise`) and marks it raised (`mark`), under its lock
/// (`lock`), if it is not marked yet and still makes the pipeline the raise
/// is for (`still_making`): whether it raised it. A `raise` that fails
/// (false) leaves it unmarked. Once at most, never retried: the worker
/// clears the mark and sets itself back only under the same lock
/// ([`after_made`], [`set_own_priority`]), so no raise lands unmarked after
/// it set itself back, and none outlasts the pipeline it was for.
///
/// `BOOST_CHECKING` is stored before `still_making` looks, as the worker
/// gives the pipeline up ([`Making`]) before it looks at the mark
/// ([`after_made`]), all sequentially consistent: either the worker sees
/// `!= BOOST_NONE` and waits for the lock to clear it, or `still_making`
/// sees the pipeline given up and the mark returns to `BOOST_NONE` with no
/// raise. Because the lock-free fast path only skips on `BOOST_RAISED`, a
/// stale waiter checking an already-finished pipeline never causes a
/// concurrent live waiter or `boost_on_pop` to skip raising.
pub(super) fn raise_marked(
    lock: &Mutex<()>,
    mark: &AtomicU8,
    still_making: impl FnOnce() -> bool,
    raise: impl FnOnce() -> bool,
) -> bool {
    if mark.load(Ordering::Acquire) == BOOST_RAISED {
        return false;
    }
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    if mark.load(Ordering::Relaxed) == BOOST_RAISED {
        return false;
    }
    mark.store(BOOST_CHECKING, Ordering::SeqCst);
    if still_making() && raise() {
        mark.store(BOOST_RAISED, Ordering::SeqCst);
        return true;
    }
    mark.store(BOOST_NONE, Ordering::SeqCst);
    false
}

/// A worker's priority as it knows it (`raised`, [`raised_now`]) after a
/// pipeline: forgotten if a waiter raised it meanwhile (`mark`), so the
/// worker sets it again before its next pipeline. Waiters only raise; only
/// the worker lowers itself. Its lock (`lock`) is taken only when
/// `mark != BOOST_NONE`.
pub(super) fn after_made(lock: &Mutex<()>, mark: &AtomicU8, raised: Option<bool>) -> Option<bool> {
    if mark.load(Ordering::SeqCst) == BOOST_NONE {
        return raised;
    }
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    if mark.swap(BOOST_NONE, Ordering::SeqCst) == BOOST_RAISED {
        None
    } else {
        raised
    }
}

/// Sets a worker's own priority (`set`, normal if true) to `want` for its
/// next pipeline, unless it has it already as it knows it (`raised`), or a
/// waiter raised it (`mark`): raised, it stays so until [`after_made`].
/// The priority it knows then. Under its lock (`lock`) only to change it,
/// so no waiter's raise falls between the look at the mark and the change.
pub(super) fn set_own_priority(
    lock: &Mutex<()>,
    mark: &AtomicU8,
    raised: Option<bool>,
    want: bool,
    set: impl FnOnce(bool),
) -> Option<bool> {
    if raised == Some(want) {
        return raised;
    }
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    if mark.load(Ordering::Relaxed) == BOOST_RAISED {
        return raised;
    }
    set(want);
    Some(want)
}

/// Raises a worker that just took `p` ([`Queue::pop`]) itself (`raise`), if
/// a draw asked for `p` before ([`ready`] marks the ask before it queues it,
/// under the queue's lock): whether it did ([`raise_marked`]). A thread that
/// waits for `p` and looks at its maker later ([`boost_maker`]) finds it
/// marked and leaves it.
pub(super) fn boost_on_pop(
    lock: &Mutex<()>,
    mark: &AtomicU8,
    p: &Pending,
    raise: impl FnOnce() -> bool,
) -> bool {
    p.asked.load(Ordering::Relaxed) != u64::MAX && raise_marked(lock, mark, || true, raise)
}

/// Raises the worker making `p` (`raise`, given its index), through its
/// lock and mark in `locks` and `marks` ([`raise_marked`]): whether it did.
/// Its maker is looked at again under the lock, so a worker that finished
/// `p` or gave it up to another meanwhile is left as it is.
pub(super) fn boost_maker_in(
    p: &Pending,
    locks: &[Mutex<()>],
    marks: &[AtomicU8],
    raise: impl FnOnce(usize) -> bool,
) -> bool {
    let target = || boost_target(p.maker.load(Ordering::SeqCst), p.made.get().is_some());
    let Some(i) = target() else { return false };
    let (Some(lock), Some(mark)) = (locks.get(i), marks.get(i)) else {
        return false;
    };
    raise_marked(lock, mark, || target() == Some(i), || raise(i))
}

/// Raises the worker making `p` to normal priority, for a thread that waits
/// for it: a below-normal worker is otherwise preempted by the title's own
/// threads while the title's render thread waits on it (priority
/// inversion). Once per worker until it sets itself back ([`after_made`]);
/// never one that is done with `p` ([`boost_maker_in`]).
pub(super) fn boost_maker(p: &Pending) {
    let raised = boost_maker_in(p, &PRIORITY_LOCKS, &BOOSTED, |i| {
        let handle = WORKER_HANDLES[i].load(Ordering::Acquire);
        // SAFETY: a handle of ours with the right to set the priority, never closed.
        handle != 0
            && unsafe {
                use windows_sys::Win32::System::Threading::{
                    SetThreadPriority, THREAD_PRIORITY_NORMAL,
                };
                SetThreadPriority(
                    handle as windows_sys::Win32::Foundation::HANDLE,
                    THREAD_PRIORITY_NORMAL,
                ) != 0
            }
    });
    if raised {
        BOOSTS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Workers raised by a waiting thread ([`boost_maker`]), since the start.
pub(super) static BOOSTS: AtomicU64 = AtomicU64::new(0);

/// Gives up a pipeline's maker (`slot`, [`Pending::maker`]) when the worker
/// whose id it holds (`id`, [`worker_id`]) is done with it, however
/// [`Pending::make`] ends. Left to another worker that took it since: one
/// released unasked ([`Pending::release_if_unasked`]) can be asked for,
/// queued and taken again before the worker that released it gets here.
pub(super) struct Making<'a> {
    slot: &'a AtomicU32,
    id: u32,
}

impl<'a> Making<'a> {
    pub(super) fn new(slot: &'a AtomicU32, id: u32) -> Self {
        Self { slot, id }
    }
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        // Sequentially consistent, before the worker looks at its mark
        // ([`raise_marked`]).
        let _ = self
            .slot
            .compare_exchange(self.id, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// Starts one pipeline worker. A worker the driver's compiler crashes under
/// never returns (see [`guard_start`]): `lost` replaces it with one of
/// these.
pub(super) fn spawn_worker() -> bool {
    spawn_worker_slot(None)
}

fn spawn_worker_slot(hold_role: Option<(usize, usize)>) -> bool {
    let slot = NEXT_SLOT.fetch_add(1, Ordering::Relaxed);
    let mut builder = std::thread::Builder::new().name(format!("vectraseco-pipelines-{slot}"));
    if let Some(stack) = worker_stack() {
        builder = builder.stack_size(stack);
    }
    let spawned = builder.spawn(move || {
        WORKER_SLOT.set(slot);
        register_worker(slot);
        // Its lock and mark ([`PRIORITY_LOCKS`], [`BOOSTED`]); a worker past
        // them (a replacement for one the compiler crashed under, [`lost`])
        // has its own, which no waiter raises by.
        let spare = (Mutex::new(()), AtomicU8::new(BOOST_NONE));
        let (lock, mark) = match (PRIORITY_LOCKS.get(slot), BOOSTED.get(slot)) {
            (Some(lock), Some(mark)) => (lock, mark),
            _ => (&spare.0, &spare.1),
        };
        let mut raised: Option<bool> = None;
        loop {
            if let Some((i, steady)) = hold_role
                && leaves(i, steady, holding_input())
            {
                QUEUE.lock().unwrap_or_else(|e| e.into_inner()).done(slot);
                WORKERS.fetch_sub(1, Ordering::Relaxed);
                return;
            }
            let asked = Instant::now();
            let p = next(slot);
            // A draw asked for it before this worker took it: raised from the
            // start, and set back after it ([`after_made`]).
            if boost_on_pop(lock, mark, &p, || set_own_thread_priority(true)) {
                BOOSTS.fetch_add(1, Ordering::Relaxed);
            }
            // Below the title's own threads (loading, recording), but not
            // while it is held at its menu, where it has little to do
            // ([`raise_in_hold`]), nor for one it is about to draw with
            // ([`soon_drawn`]); not over a raise a waiter made meanwhile
            // ([`set_own_priority`]).
            let in_play = PHASES_DONE.load(Ordering::Relaxed) && !holding_input();
            let want =
                raised_now(holding_input(), raise_in_hold()) || soon_drawn(in_play, waiting());
            raised = set_own_priority(lock, mark, raised, want, |normal| {
                set_own_thread_priority(normal);
            });
            let ran = steps::processor_time();
            let began = Instant::now();
            BUSY.fetch_add(1, Ordering::Relaxed);
            {
                // Cleared however `make` ends: no stale maker for a waiter
                // to raise. If the compiler crashes in here this thread never
                // returns: `lost` accounts for what follows for it.
                let _making = Making::new(&p.maker, worker_id(slot));
                let _compile = Compile::begin(slot, &p);
                compiler_guard::take_driver_ns();
                steps::take();
                p.make();
            }
            let (took, driver_ns) = (began.elapsed(), compiler_guard::take_driver_ns());
            note_slowest(&p, took, driver_ns);
            if took >= LONG_IN_PLAY && !holding_input() {
                let ran = steps::processor_time().saturating_sub(ran);
                say_long_in_play(&p, took, driver_ns, ran);
            }
            BUSY.fetch_sub(1, Ordering::Relaxed);
            // Raised by a waiter: only the worker sets itself back, at its
            // next pipeline ([`after_made`]).
            raised = after_made(lock, mark, raised);
            let ns = |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
            WORKER_NS[0].fetch_add(ns(began - asked), Ordering::Relaxed);
            WORKER_NS[1].fetch_add(ns(began.elapsed()), Ordering::Relaxed);
            finished();
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "host pipeline workers: one not started");
        false
    } else {
        WORKERS.fetch_add(1, Ordering::Relaxed);
        true
    }
}

/// A making this long in play is said with its steps ([`say_long_in_play`]).
const LONG_IN_PLAY: Duration = Duration::from_millis(60);

/// Where the time of one pipeline made in play went: at each step that can
/// wait, and on the processor (`ran`; far under `took`: the worker waited).
/// Said for the first 256 a draw or dispatch asked for (the others hold
/// nothing up) and then at each power of two.
fn say_long_in_play(p: &Pending, took: Duration, driver_ns: u64, ran: Duration) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if p.asked.load(Ordering::Relaxed) == u64::MAX {
        return;
    }
    let nth = SAID.fetch_add(1, Ordering::Relaxed) + 1;
    if nth > 256 && !nth.is_power_of_two() {
        return;
    }
    let spent = steps::take();
    let ms = |step| format!("{:.1}", spent.ms(step));
    tracing::info!(
        ms = took.as_millis() as u64,
        on_the_processor_ms = ran.as_millis() as u64,
        translation_ms = ms(Step::Translate),
        root_signature_ms = ms(Step::Root),
        blob_read_ms = ms(Step::Blob),
        driver_ms = format_args!("{:.1}", driver_ns as f64 / 1e6),
        manifest_ms = ms(Step::Manifest),
        commit_ms = ms(Step::Commit),
        shaders = ?p.shaders,
        nth,
        "pipeline: a worker took long over one in play"
    );
}

/// How many of the slowest pipelines are kept ([`SLOWEST`]).
pub(super) const SLOWEST_KEPT: usize = 24;

/// One of the slowest pipelines the workers made since the last line that
/// named them.
pub(super) struct Slow {
    /// Milliseconds in all, and of them in the driver's creation call (the
    /// rest is its shaders' translation, or the wait for another worker's).
    pub(super) ms: u64,
    pub(super) driver_ms: u64,
    pub(super) shaders: String,
}

/// The slowest pipelines made, the slowest first: which shaders a start
/// with nothing compiled spends its time on ([`say_drained`]).
static SLOWEST: Mutex<Vec<Slow>> = Mutex::new(Vec::new());
/// What a pipeline must take to be among them, in ms: a lock only for one
/// that may be.
static SLOWEST_FROM: AtomicU64 = AtomicU64::new(100);

fn note_slowest(p: &Pending, took: Duration, driver_ns: u64) {
    let ms = took.as_millis() as u64;
    if ms < SLOWEST_FROM.load(Ordering::Relaxed) {
        return;
    }
    let slow = Slow {
        ms,
        driver_ms: driver_ns / 1_000_000,
        shaders: format!("{:?}", p.shaders),
    };
    let mut all = SLOWEST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(from) = keep_slowest(&mut all, slow) {
        SLOWEST_FROM.store(from, Ordering::Relaxed);
    }
}

/// Puts `slow` in its place in `all`; the least that still counts once
/// `all` is full.
pub(super) fn keep_slowest(all: &mut Vec<Slow>, slow: Slow) -> Option<u64> {
    let at = all.partition_point(|s| s.ms >= slow.ms);
    all.insert(at, slow);
    all.truncate(SLOWEST_KEPT);
    (all.len() == SLOWEST_KEPT).then(|| all[SLOWEST_KEPT - 1].ms + 1)
}

/// The slowest pipelines since the last time, one line each.
fn say_slowest() {
    let all = std::mem::take(&mut *SLOWEST.lock().unwrap_or_else(|e| e.into_inner()));
    SLOWEST_FROM.store(100, Ordering::Relaxed);
    for (i, s) in all.iter().enumerate() {
        tracing::info!(
            place = i + 1,
            ms = s.ms,
            driver_ms = s.driver_ms,
            shaders = %s.shaders,
            "pipelines: among the slowest made"
        );
    }
}

/// The workers' time since the start, in ns: waiting for a pipeline to
/// make, and making them (of which the translations' and the host's are
/// `TRANSLATION_NS` and the blobs' counts). Read by [`say_drained`].
pub(super) static WORKER_NS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The most pipelines waiting at once since the workers last ran out.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// The most pipelines waiting at once since the start: never reset, unlike
/// [`PEAK`] ([`say_drained`]); said when the hold ends ([`progress`]).
pub(super) static HOLD_PEAK: AtomicU64 = AtomicU64::new(0);

/// The workers ran out of work: the "host pipelines: all made" line, after
/// a batch of 10 or more.
pub(super) fn say_drained() {
    use super::super::blobs::{LOADED, MADE};
    if PEAK.swap(0, Ordering::Relaxed) >= 10 {
        say_slowest();
        let (from_blob, compiled) = super::super::blobs::in_play_counts();
        tracing::debug!(
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed),
            created_in_play = from_blob.n + compiled.n,
            created_in_play_from_blob = from_blob.n,
            from_blob_driver_ms = format_args!("{:.1}", from_blob.total_ms),
            from_blob_longest_ms = format_args!("{:.1}", from_blob.longest_ms),
            created_in_play_compiled = compiled.n,
            compiled_driver_ms = format_args!("{:.1}", compiled.total_ms),
            compiled_longest_ms = format_args!("{:.1}", compiled.longest_ms),
            blocked_ms_total = format_args!("{:.3}", blocked_ms()),
            kept_for_draws = KEPT_FOR_DRAWS.load(Ordering::Relaxed),
            kept_compute = KEPT_COMPUTE.load(Ordering::Relaxed),
            released_unasked = RELEASED.load(Ordering::Relaxed),
            not_made_blob_on_disk = super::super::blobs::PASSED_OVER.load(Ordering::Relaxed),
            lasting_waits_kept = KEPT[0].load(Ordering::Relaxed),
            lasting_waits_lost = KEPT[1].load(Ordering::Relaxed),
            lasting_wait_ms = KEPT_MS.load(Ordering::Relaxed),
            created_graphics = CREATED[0].load(Ordering::Relaxed),
            created_compute = CREATED[1].load(Ordering::Relaxed),
            skipped_compiler_crash_list = SKIPPED_BAD.load(Ordering::Relaxed),
            workers_lost_to_compiler_crashes = GUARD_CAUGHT.load(Ordering::Relaxed),
            short_wait_episodes = SHORT[0].load(Ordering::Relaxed),
            short_wait_episode_ms = SHORT[1].load(Ordering::Relaxed),
            watchdog_feeds = FEEDS.load(Ordering::Relaxed),
            resident_gb = format_args!("{:.1}", crate::host::private_resident() as f64 / 1e9),
            workers_waiting_s = WORKER_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            workers_making_s = WORKER_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            translating_s = super::super::TRANSLATION_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            waiting_for_translations_s =
                super::super::TRANSLATION_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            "host pipelines: all made"
        );
    }
}
