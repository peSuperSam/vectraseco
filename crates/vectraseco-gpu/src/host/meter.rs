use super::*;

/// Time spent in submissions since the last frame-rate line, in
/// microseconds: preparing them on the CPU (title memory copies, texture
/// detiling), then waiting for the GPU.
pub(super) static SUBMISSION_US: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// After submissions: shader-written ranges compared and copied back into
/// title memory (microseconds, bytes that differed), since the last
/// frame-rate line.
pub(super) static COPY_BACK: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// The card's clock, for the frame line of every run, in microseconds since
/// the last one: how long the card had nothing of ours queued on either
/// host queue; how much of that while the thread that holds the submission
/// lock was working (the card idle behind us: preparing and copying back
/// are done with the card standing); how long that thread stood waiting for
/// the card; how long both host queues had something of ours to run with
/// neither standing at a wait for the other (the card could run both); and
/// per queue how long it stood at a wait for the other ([`card_clock_held`]).
///
/// Every send of lists to a queue is followed by a signal the clock knows of:
/// the submission's own on the host's fence ([`Host::card_sent_behind`]), or
/// one on a fence of the clock's own for that queue where the send has none
/// ([`Host::card_sent`]). A thread of the clock
/// per queue waits for the newest signal on it and notes the moment the
/// card reached it with nothing newer sent; the next send to that queue
/// ends that queue's idle stretch.
pub(super) static CARD_CLOCK_US: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// Of the thread that holds the submission lock: the microseconds it has
/// worked so far (preparing, copying back; not its waits for the card), and
/// since when it works now ([`now_us`] plus one; 0: it does not).
pub(super) static WORKING: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// The thread that holds the submission lock starts (`on`) or stops
/// working; whether it worked until now.
pub(super) fn working(on: bool) -> bool {
    let now = now_us() + 1;
    let since = WORKING[1].swap(if on { now } else { 0 }, Ordering::Relaxed);
    if since != 0 {
        WORKING[0].fetch_add(now.saturating_sub(since), Ordering::Relaxed);
    }
    since != 0
}

/// [`WORKING`] as of now: microseconds worked so far.
pub(super) fn worked() -> u64 {
    let since = WORKING[1].load(Ordering::Relaxed);
    let now = if since != 0 {
        (now_us() + 1).saturating_sub(since)
    } else {
        0
    };
    WORKING[0].load(Ordering::Relaxed) + now
}

/// The thread that holds the submission lock stood waiting for the card
/// from `since` until now ([`CARD_CLOCK_US`]).
pub(super) fn stood(since: std::time::Instant) {
    CARD_CLOCK_US[2].fetch_add(since.elapsed().as_micros() as u64, Ordering::Relaxed);
}

/// What [`CARD_CLOCK_US`] is measured with.
pub(super) struct CardClock {
    /// A fence per host queue.
    pub(super) fences: [ID3D12Fence; 2],
    /// The host's own fence per host queue ([`Host::fences`]), which a
    /// queue's wait for the other names.
    pub(super) host: [ID3D12Fence; 2],
    pub(super) state: Mutex<ClockState>,
    /// Per queue: a signal was sent.
    pub(super) sent: [std::sync::Condvar; 2],
    /// Per queue: a wait for the other queue was put on it.
    pub(super) waits: [std::sync::Condvar; 2],
}

/// A signal behind a send, by which the clock tells that it has run.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct ClockMark {
    /// On the host's own fence for the queue, else on the clock's.
    pub(super) host: bool,
    pub(super) value: u64,
}

impl CardClock {
    /// The fence `mark`, of host queue `queue`, is on.
    pub(super) fn fence(&self, queue: usize, mark: ClockMark) -> &ID3D12Fence {
        if mark.host {
            &self.host[queue]
        } else {
            &self.fences[queue]
        }
    }
}

/// [`CardClock`]'s state.
pub(super) struct ClockState {
    /// Sends so far to each queue.
    pub(super) sent: [u64; 2],
    /// The signal behind each queue's last send.
    pub(super) mark: [ClockMark; 2],
    /// Per queue, since when the card has reached its last signal (`None`
    /// while something sent to it is not run).
    pub(super) idle: [Option<std::time::Instant>; 2],
    /// While both are idle: since when, and what [`worked`] said then.
    pub(super) none: Option<(std::time::Instant, u64)>,
    /// Per queue, the waits for the other queue put on it and not yet
    /// watched, oldest first: the signal behind the last send before the
    /// wait, and the value of the other queue's host fence it waits for.
    pub(super) waits: [std::collections::VecDeque<(ClockMark, u64)>; 2],
    /// Per queue, while it stands at a wait for the other queue (what was
    /// sent to it before the wait has run, the other has not reached the
    /// wait's value): since when.
    pub(super) held: [Option<std::time::Instant>; 2],
    /// While both have something sent and not run and neither stands at a
    /// wait for the other: since when.
    pub(super) both: Option<std::time::Instant>,
}

/// After a change of a queue's idle or held time: starts or ends the
/// stretch in which both queues run something ([`ClockState::both`]).
pub(super) fn clock_both(state: &mut ClockState) {
    let on = (0..2).all(|q| state.idle[q].is_none() && state.held[q].is_none());
    if on {
        state.both.get_or_insert_with(std::time::Instant::now);
    } else if let Some(since) = state.both.take() {
        CARD_CLOCK_US[3].fetch_add(since.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
}

/// The clock's second thread for host queue `queue`: for each wait for the
/// other queue put on it, in order, notes from when the queue stands at
/// the wait (what was sent before it has run) until the other queue has
/// reached the wait's value.
pub(super) fn card_clock_held(clock: &'static CardClock, queue: usize) {
    // SAFETY: a plain event of our own.
    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
        return;
    };
    let reached = |fence: &ID3D12Fence, value: u64| {
        // SAFETY: a plain query; the fence and this thread's event.
        unsafe {
            if fence.GetCompletedValue() < value && fence.SetEventOnCompletion(value, event).is_ok()
            {
                WaitForSingleObject(event, INFINITE);
            }
        }
    };
    let other = crate::queues::other(queue);
    loop {
        let (before, value) = {
            let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
            let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
            loop {
                if let Some(wait) = state.waits[queue].pop_front() {
                    break wait;
                }
                state = clock.waits[queue]
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
        };
        reached(clock.fence(queue, before), before.value);
        // SAFETY: a plain query.
        if unsafe { clock.host[other].GetCompletedValue() } >= value {
            continue;
        }
        {
            let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
            state.held[queue] = Some(std::time::Instant::now());
            clock_both(&mut state);
        }
        reached(&clock.host[other], value);
        let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(since) = state.held[queue].take() {
            CARD_CLOCK_US[4 + queue]
                .fetch_add(since.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        clock_both(&mut state);
    }
}

// SAFETY: fences (free-threaded) behind a lock.
unsafe impl Send for CardClock {}
// SAFETY: as above.
unsafe impl Sync for CardClock {}

/// The clock's thread for host queue `queue`: waits for the newest signal
/// sent to it and notes when the card got there with nothing newer behind
/// it.
pub(super) fn card_clock_watch(clock: &'static CardClock, queue: usize) {
    // SAFETY: a plain event of our own.
    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else {
        tracing::warn!("card's clock: no event to wait on; its idle times stay 0");
        return;
    };
    CARD_CLOCK_WATCHED[queue].store(true, Ordering::Relaxed);
    let other = crate::queues::other(queue);
    let mut seen = 0;
    loop {
        let (target, mark) = {
            let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
            let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
            while state.sent[queue] == seen {
                state = clock.sent[queue]
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
            (state.sent[queue], state.mark[queue])
        };
        // SAFETY: the mark's fence and this thread's event.
        unsafe {
            if clock
                .fence(queue, mark)
                .SetEventOnCompletion(mark.value, event)
                .is_ok()
            {
                WaitForSingleObject(event, INFINITE);
            }
        }
        seen = target;
        let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.sent[queue] == target && state.idle[queue].is_none() {
            let now = std::time::Instant::now();
            state.idle[queue] = Some(now);
            clock_both(&mut state);
            if state.idle[other].is_some() {
                state.none = Some((now, worked()));
            }
        }
    }
}

/// Presents sent ahead ([`late`]), since the last frame-rate line: how many
/// earlier ones the card had not finished at each, how long the swap
/// chain's `Present` took, and how long after that call the present's own
/// flight landed (the card had copied the frame to the back buffer). For
/// the question of how far the title's frames run ahead of the picture.
#[derive(Default)]
pub(super) struct PresentsAhead {
    /// Presents in the air by the submission they flew as, and when their
    /// `Present` returned.
    flying: std::collections::VecDeque<(u64, std::time::Instant)>,
    presents: u64,
    /// Earlier presents in the air at a present: summed, the most.
    air: (u64, u64),
    /// `Present` calls, microseconds: summed, the longest.
    call: (u64, u64),
    /// From `Present` returning to the flight landing, microseconds:
    /// landings, summed, the longest.
    land: (u64, u64, u64),
}

pub(super) static PRESENTS_AHEAD: Mutex<Option<PresentsAhead>> = Mutex::new(None);

pub(super) fn presents_ahead() -> std::sync::MutexGuard<'static, Option<PresentsAhead>> {
    PRESENTS_AHEAD.lock().unwrap_or_else(|e| e.into_inner())
}

/// A present sent ahead as submission `flown`, with `air` earlier ones not
/// finished, whose `Present` took `call`.
pub(super) fn present_ahead(flown: u64, air: u64, call: std::time::Duration) {
    let mut p = presents_ahead();
    let p = p.get_or_insert_with(PresentsAhead::default);
    let us = call.as_micros() as u64;
    p.presents += 1;
    p.air = (p.air.0 + air, p.air.1.max(air));
    p.call = (p.call.0 + us, p.call.1.max(us));
    p.flying.push_back((flown, std::time::Instant::now()));
}

/// Submissions up to `last` have landed: the presents among them.
pub(super) fn presents_landed(last: u64) {
    let mut p = presents_ahead();
    let Some(p) = p.as_mut() else { return };
    while let Some(&(flown, since)) = p.flying.front() {
        if flown > last {
            break;
        }
        p.flying.pop_front();
        let us = since.elapsed().as_micros() as u64;
        p.land = (p.land.0 + 1, p.land.1 + us, p.land.2.max(us));
    }
}

/// For the frame-rate line: [`PresentsAhead`].
pub(super) fn presents_ahead_line() {
    let mut p = presents_ahead();
    let Some(p) = p.as_mut() else { return };
    if p.presents == 0 {
        return;
    }
    let n = p.presents as f64;
    tracing::debug!(
        "presents sent ahead: {} since the last line; earlier presents the card had not finished at each: {:.2} on \
         average, {} at most; the swap chain's Present call {:.2} ms on average, {:.1} ms the longest; from that call \
         to the present's flight landing {:.1} ms on average, {:.1} ms the longest ({} landed)",
        p.presents,
        p.air.0 as f64 / n,
        p.air.1,
        p.call.0 as f64 / n / 1000.0,
        p.call.1 as f64 / 1000.0,
        if p.land.0 == 0 {
            0.0
        } else {
            p.land.1 as f64 / p.land.0 as f64 / 1000.0
        },
        p.land.2 as f64 / 1000.0,
        p.land.0,
    );
    (p.presents, p.air, p.call, p.land) = (0, (0, 0), (0, 0), (0, 0, 0));
}

/// Whether the clock's thread for each host queue watches it
/// ([`card_clock_watch`]), which is what counts the idle time in
/// [`CARD_CLOCK_US`]. The threads say so themselves: that the clock was made
/// does not say that both started and got their event. Until both watch
/// (before the first send, or for the whole run where one could not), the
/// idle time stays 0, which is not a card that was never idle.
pub(super) static CARD_CLOCK_WATCHED: [std::sync::atomic::AtomicBool; 2] =
    [const { std::sync::atomic::AtomicBool::new(false) }; 2];

/// For the frame-rate line: [`CARD_CLOCK_US`] per frame, `ms` being the
/// frame's time. Returns the card's busy share by this count, in percent;
/// `None`, with no line, while the clock's threads do not watch both queues
/// ([`CARD_CLOCK_WATCHED`]).
pub(super) fn card_clock_line(frames: f64, ms: f64) -> Option<f64> {
    let [idle, behind, stood, both, graphics, compute] = CARD_CLOCK_US
        .each_ref()
        .map(|c| c.swap(0, Ordering::Relaxed) as f64 / 1000.0 / frames);
    if !CARD_CLOCK_WATCHED.iter().all(|w| w.load(Ordering::Relaxed)) {
        return None;
    }
    let busy = if ms > 0.0 {
        (100.0 * (1.0 - idle / ms)).clamp(0.0, 100.0)
    } else {
        0.0
    };
    tracing::debug!(
        "the card's clock per frame: nothing of ours queued {idle:.1} ms (the card about {:.0}% busy by this count), \
         {behind:.1} ms of that while the submitting thread was working (the card idle behind us), the rest while the title \
         had not submitted; the submitting thread stood waiting for the card {stood:.1} ms; both host queues had \
         something of ours to run, neither standing at a wait for the other, {both:.1} ms; standing at a wait for \
         the other queue: the graphics queue {graphics:.1} ms, the compute queue {compute:.1} ms",
        busy
    );
    Some(busy)
}

/// The line after the frame line, indented as its continuation: the
/// card's memory as the system counts it for this process
/// ([`Host::video_memory_groups`]), in the words of the memory account's
/// line (`crate::hostmem`).
pub(super) fn card_memory_line([own, shared]: [[u64; 4]; 2]) -> String {
    format!(
        "  card memory, the system's count: the card's own in use {} MB of a budget of {} MB, the PC's shared with the \
         card in use {} MB of {} MB",
        own[1] >> 20,
        own[0] >> 20,
        shared[1] >> 20,
        shared[0] >> 20,
    )
}

/// The frame line's words for the card's busy share ([`card_clock_line`]).
pub(super) fn busy_text(busy: Option<f64>) -> String {
    match busy {
        Some(busy) => format!("the card about {busy:.0}% busy"),
        None => "the card's busy share unknown (no card clock)".to_owned(),
    }
}

/// Of the preparing: title memory copies (microseconds, bytes), since the
/// last frame-rate line.
pub(crate) static PREPARING: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// Host buffers made since the start, as (count, bytes): in the upload heap
/// (staging, list scratch), shared with the processor (host copies of title
/// memory) and the graphics card's own (indirect arguments, twins' copies).
/// For the memory line: against what is alive, they show what was let go.
pub(crate) static MADE: [std::sync::atomic::AtomicU64; 6] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// What of that is alive now, for the memory line (`MADE` counts what was
/// ever made: 42,607 upload buffers, 77.9 GB, in five minutes of one run,
/// and nothing said how many were alive): host lists; the lists' scratch
/// chunks and their bytes; of those, the chunks no list holds (kept for the
/// next list, [`Spare`]) and their bytes; chunks taken from those kept
/// instead of made, since the start; and the lists' other upload buffers
/// (texture data copied from buffers, scratch too big for a chunk) and
/// their bytes.
pub(crate) static ALIVE: [std::sync::atomic::AtomicU64; 8] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 8];

/// About host lists, for the memory line: lists made by the host since the
/// start; preludes made (a list's second list, for its prelude or its list
/// behind, made when it first needs one, [`HostList::prelude`]); and, in
/// diagnostics builds, the bytes the process's private memory grew by while
/// lists were being made
/// (what a list costs: host objects with the driver's command memory; 631
/// lists were alive in one run, each with a prelude it may never use).
/// Then the lists alive that were never reset since they were made: the
/// host sides of title lists the title made and has not used (a host list
/// cost 0.68 MB of private memory in one run: 431 MB for the 632 the title
/// makes at its start).
pub(crate) static LISTS: [std::sync::atomic::AtomicU64; 4] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 4];

/// The process's private bytes: its committed private memory
/// (`PagefileUsage` of the short form of the counters), one counter read
/// with no walk of the working set. Around the making of lists, and the
/// performance panel's Commit row, made on the frame's path: there
/// [`private_resident`] cost a walk of every page of the working set (the
/// system counts `PrivateWorkingSetSize` so), several ms at 30 GB and more,
/// a late present then an early one each time the panel was made (every
/// 250 ms).
pub(crate) fn private_bytes() -> u64 {
    memory_counters().PagefileUsage as u64
}

/// The short form of the process's memory counters.
fn memory_counters() -> windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c
}

/// The PC's memory at a present, for the hitch line: a long pause with much
/// read back from disk is the PC short of memory, not work of the frame's.
#[derive(Clone, Copy)]
pub(super) struct PcMemory {
    /// Physical memory free, in bytes.
    pub(super) free: u64,
    /// Since the PC's start, in pages (the counts wrap): read from disk for
    /// an access that did not find them in memory, whoever's, files' pages
    /// among them; and changed pages written out to the page files.
    pub(super) read: u32,
    pub(super) written: u32,
}

const PAGE: u64 = 4096;

impl PcMemory {
    /// About a microsecond. `None` where the system does not say it as
    /// expected.
    pub(super) fn now() -> Option<Self> {
        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtQuerySystemInformation(
                class: u32,
                info: *mut std::ffi::c_void,
                length: u32,
                returned: *mut u32,
            ) -> i32;
        }
        const SYSTEM_PERFORMANCE_INFORMATION: u32 = 2;
        // (u64s: the structure's first members are.)
        let mut info = [0u64; 64];
        let mut returned = 0;
        // SAFETY: a plain query into a local of that many bytes.
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PERFORMANCE_INFORMATION,
                info.as_mut_ptr().cast(),
                size_of_val(&info) as u32,
                &mut returned,
            )
        };
        let word = |at: usize| (info[at / 8] >> (at % 8 * 8)) as u32;
        // The places of `AvailablePages`, `PageReadCount` and
        // `DirtyPagesWriteCount`, as the structure has been since the first
        // 64-bit Windows (its header names none of them).
        (status >= 0 && returned >= 100).then(|| PcMemory {
            free: u64::from(word(44)) * PAGE,
            read: word(80),
            written: word(96),
        })
    }

    /// The hitch line's words, `before` being the present before.
    pub(super) fn since(self, before: Self) -> String {
        let mb = |now: u32, then: u32| f64::from(now.wrapping_sub(then)) * PAGE as f64 / 1e6;
        format!(
            "PC memory free {} MB; since the present before, {:.1} MB read from disk for memory not there, {:.1} MB \
             written to the page files",
            self.free >> 20,
            mb(self.read, before.read),
            mb(self.written, before.written),
        )
    }
}

/// The system's commit charge and its limit, in bytes (`CommitTotal` and
/// `CommitLimit` of the performance information: the commit of every
/// process together, and what the physical memory and the page files can
/// back). One call, no walk; `None` when the system does not answer. Said
/// beside [`private_bytes`] in the memory line, so the system's commit
/// can be told from the process's own.
pub(crate) fn system_commit() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetPerformanceInfo, PERFORMANCE_INFORMATION,
    };
    let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
    let mut info = PERFORMANCE_INFORMATION {
        cb: size,
        ..Default::default()
    };
    // SAFETY: the buffer and its size describe a writable PERFORMANCE_INFORMATION.
    if unsafe { K32GetPerformanceInfo(&mut info, size) } == 0
        || info.PageSize == 0
        || info.CommitLimit == 0
    {
        return None;
    }
    let page = info.PageSize as u64;
    Some((
        (info.CommitTotal as u64).saturating_mul(page),
        (info.CommitLimit as u64).saturating_mul(page),
    ))
}

/// The memory line's commit fields, appended after its other fields (tools
/// read the line by its fields, so the earlier ones keep their words): the
/// process's commit (its private bytes), then the system's commit and
/// limit when the system said them.
pub(crate) fn commit_fields(process: u64, system: Option<(u64, u64)>) -> String {
    match system {
        Some((used, limit)) => {
            format!(
                "; process commit {} MB; system commit {} of {} MB",
                process >> 20,
                used >> 20,
                limit >> 20
            )
        }
        None => format!(
            "; process commit {} MB; system commit unknown",
            process >> 20
        ),
    }
}

/// The process's private memory that is in the PC's physical memory (the
/// memory lines of the log; a walk of the working set, so off the frame's
/// path: [`private_bytes`]). The private bytes are not that on
/// Windows: they count every page committed, touched or not, and whatever
/// else the system charges to the process's commit. Windows reports the
/// private working set in the longer form of the counters
/// (`PROCESS_MEMORY_COUNTERS_EX2`, Windows 10 22H2 on); a system that
/// fills only the short form leaves the field 0, or refuses the longer
/// one, and the private bytes stand in: an older Windows, and Wine, whose
/// private bytes are the anonymous memory resident or swapped out, so the
/// same thing already.
pub(crate) fn private_resident() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    /// `PROCESS_MEMORY_COUNTERS_EX2`: `cb`, the page faults, six sizes
    /// (the working set's and the quotas'), `PagefileUsage`, its peak and
    /// `PrivateUsage`, `PrivateWorkingSetSize`, `SharedCommitUsage`.
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        _page_faults: u32,
        _before: [usize; 6],
        pagefile: usize,
        _between: [usize; 2],
        private_working_set: usize,
        _shared_commit: u64,
    }
    let mut c = Counters {
        cb: size_of::<Counters>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process; the structure begins as the short form does
    // and `cb` says its whole size, which is what the call may fill.
    let filled =
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), c.cb) } != 0;
    if filled && c.private_working_set != 0 {
        return c.private_working_set as u64;
    }
    // The short form, which every system fills.
    c = Counters {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: as above; the short form is the structure's beginning, up
    // to the peak of `PagefileUsage`.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), c.cb) };
    c.pagefile as u64
}

/// The profiler's plots (`vectraseco_tracy`), at each present: the frame's
/// time and its share of counters, some of which the lines below take
/// every second (`Second`) or every five (`Lines`, diagnostics builds).
/// Each is read at every present and the difference plotted; a counter
/// taken by a line counts from 0 again.
pub(super) struct Plots {
    at: Option<std::time::Instant>,
    last: [u64; PLOTTED],
}

/// [`Plots::read`]'s figures, and those of them the one-second lines take.
pub(super) const PLOTTED: usize = 17;
pub(super) const TAKEN_EACH_SECOND: [usize; 7] = [2, 4, 5, 6, 7, 8, 9];
#[cfg(feature = "diagnostics")]
pub(super) const TAKEN_BY_LINES: [usize; 7] = [10, 11, 12, 13, 14, 15, 16];

impl Plots {
    fn new() -> Plots {
        Plots {
            at: None,
            last: Plots::read(),
        }
    }

    fn read() -> [u64; PLOTTED] {
        let mut v = [0; PLOTTED];
        if !vectraseco_tracy::ON {
            return v;
        }
        v[0] = crate::draw::drawn();
        v[1] = crate::draw::dispatched();
        v[2] = crate::draw::dropped_now();
        v[3] = STARTED.load(Ordering::Relaxed);
        v[4] = SUBMISSION_US[0].load(Ordering::Relaxed);
        v[5] = SUBMISSION_US[1].load(Ordering::Relaxed);
        for i in 0..2 {
            v[6 + i] = PREPARING[i].load(Ordering::Relaxed);
        }
        v[8] = COPY_BACK[0].load(Ordering::Relaxed);
        v[9] = COPY_BACK[1].load(Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        {
            use crate::copystat::{C, count};
            for (i, c) in [
                C::Copies,
                C::CopyBytes,
                C::Refreshes,
                C::RefreshBytes,
                C::RecordCalls,
                C::RecordNs,
                C::WatchUs,
            ]
            .into_iter()
            .enumerate()
            {
                v[10 + i] = count(c);
            }
        }
        v
    }

    /// A frame was presented: its plots.
    fn frame(&mut self) {
        if !vectraseco_tracy::ON {
            return;
        }
        let now = Plots::read();
        let d: [f64; PLOTTED] = std::array::from_fn(|i| now[i].saturating_sub(self.last[i]) as f64);
        self.last = now;
        let at = std::time::Instant::now();
        if let Some(before) = self.at.replace(at) {
            vectraseco_tracy::plot!("frame ms", (at - before).as_secs_f64() * 1e3);
        }
        vectraseco_tracy::plot!("draws", d[0]);
        vectraseco_tracy::plot!("dispatches", d[1]);
        vectraseco_tracy::plot!("draws dropped", d[2]);
        vectraseco_tracy::plot!("pipelines being made", crate::pipeline::making() as f64);
        vectraseco_tracy::plot!("submissions", d[3]);
        vectraseco_tracy::plot!("submissions: preparing ms", d[4] / 1e3);
        vectraseco_tracy::plot!("submissions: waiting for the card ms", d[5] / 1e3);
        vectraseco_tracy::plot!("copies ms", d[6] / 1e3);
        vectraseco_tracy::plot!("copies MB", d[7] / 1e6);
        vectraseco_tracy::plot!("copying back ms", d[8] / 1e3);
        vectraseco_tracy::plot!("copying back MB", d[9] / 1e6);
        #[cfg(feature = "diagnostics")]
        {
            vectraseco_tracy::plot!("title copies", d[10]);
            vectraseco_tracy::plot!("title copies MB", d[11] / 1e6);
            vectraseco_tracy::plot!("refreshes", d[12]);
            vectraseco_tracy::plot!("refreshes MB", d[13] / 1e6);
            vectraseco_tracy::plot!("list calls", d[14]);
            vectraseco_tracy::plot!("list calls ms", d[15] / 1e6);
            vectraseco_tracy::plot!("write-watch askings ms", d[16] / 1e3);
        }
    }

    /// The counters `which` were taken (set to 0) by a line.
    fn taken(&mut self, which: &[usize]) {
        for &i in which {
            self.last[i] = 0;
        }
    }
}

/// The figures of the logged frame-rate line, summed over every second
/// since it was last logged ([`Meter::frame`]): each second adds its totals,
/// so the line is of all those seconds and not of the last one alone.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(super) struct Headline {
    secs: f64,
    frames: f64,
    /// Per [`HEADLINE_FIGURES`]: the totals.
    sums: [f64; HEADLINE_FIGURES],
    /// The card's busy percent times the seconds it was counted for, and
    /// those seconds.
    busy: f64,
    busy_secs: f64,
}

/// The per-frame figures of the line, in order: ms preparing, ms waiting
/// for the GPU, ms of copies and their MB, ms copying back and its MB,
/// draws, draws dropped, indirect executions.
pub(super) const HEADLINE_FIGURES: usize = 9;

impl Headline {
    /// A second `secs` long of `frames` frames, with these per-frame
    /// figures and the card's busy percent where it was counted.
    pub(super) fn add(
        &mut self,
        secs: f64,
        frames: f64,
        per_frame: [f64; HEADLINE_FIGURES],
        busy: Option<f64>,
    ) {
        self.secs += secs;
        self.frames += frames;
        for (sum, figure) in self.sums.iter_mut().zip(per_frame) {
            *sum += figure * frames;
        }
        if let Some(busy) = busy {
            self.busy += busy * secs;
            self.busy_secs += secs;
        }
    }

    /// Over all its seconds: frames a second, ms a frame, the per-frame
    /// figures, the card's busy percent (if any second counted it).
    pub(super) fn figures(&self) -> (f64, f64, [f64; HEADLINE_FIGURES], Option<f64>) {
        let frames = self.frames.max(1.0);
        let fps = if self.secs > 0.0 {
            self.frames / self.secs
        } else {
            0.0
        };
        let ms = self.secs * 1000.0 / frames;
        let busy = (self.busy_secs > 0.0).then(|| self.busy / self.busy_secs);
        (fps, ms, self.sums.map(|sum| sum / frames), busy)
    }
}

/// The frame rate, shown in the window's caption every second and logged
/// every few seconds.
pub(super) struct Meter {
    pub(super) since: std::time::Instant,
    frames: u32,
    /// The frames presented since the last logged line: what the counters
    /// that only that line takes are divided by. `frames` is the last
    /// second's, and the line is logged every fifth second.
    line_frames: u64,
    /// The logged line's figures since it was last logged.
    headline: Headline,
    drawn: u64,
    pub(super) logged: std::time::Instant,
    /// When the frame before was presented, and the times between
    /// presents since the last logged line, in microseconds
    /// ([`Meter::intervals_line`]).
    presented: Option<std::time::Instant>,
    intervals: Vec<u32>,
    /// Host draws and empty title draws at the last present, for the hitch line.
    hitch_drawn: u64,
    hitch_empty: u64,
    /// The PC's memory at the last present, for the same.
    pc_memory: Option<PcMemory>,
    /// Hitch lines said since the last logged line (capped).
    hitches: u32,
    /// The caption the window had, once read.
    caption: Option<Vec<u16>>,
    plots: Plots,
}

impl Meter {
    pub(super) fn new() -> Self {
        let now = std::time::Instant::now();
        Meter {
            since: now,
            frames: 0,
            line_frames: 0,
            headline: Headline::default(),
            drawn: crate::draw::drawn(),
            logged: now,
            presented: None,
            intervals: Vec::new(),
            hitch_drawn: crate::draw::drawn(),
            hitch_empty: crate::list::empty_draws(),
            pc_memory: PcMemory::now(),
            hitches: 0,
            caption: None,
            plots: Plots::new(),
        }
    }

    /// The line of the times between the title's presents since the last
    /// such line, each taken where the present call returned: how even
    /// the frames reach the screen, which the frame line's average does
    /// not say. The title moves its world by the time its frame before took,
    /// so what shows as uneven motion is the change from
    /// one time to the next.
    fn intervals_line(&mut self) {
        let mut times = std::mem::take(&mut self.intervals);
        if times.len() >= 2 {
            let mut steps: Vec<u32> = times.windows(2).map(|w| w[0].abs_diff(w[1])).collect();
            times.sort_unstable();
            steps.sort_unstable();
            let at = |sorted: &[u32], share: f64| {
                f64::from(sorted[((sorted.len() - 1) as f64 * share).round() as usize]) / 1e3
            };
            tracing::info!(
                "times between presents over {} frames: shortest {:.1} ms, median {:.1}, 95th percentile {:.1}, 99th \
                 {:.1}, longest {:.1}; change from one to the next: median {:.1} ms, 95th percentile {:.1}, largest {:.1}",
                times.len(),
                at(&times, 0.0),
                at(&times, 0.5),
                at(&times, 0.95),
                at(&times, 0.99),
                at(&times, 1.0),
                at(&steps, 0.5),
                at(&steps, 0.95),
                at(&steps, 1.0),
            );
        }
        times.clear();
        self.intervals = times;
    }

    /// Counts a presented frame.
    pub(super) fn frame(&mut self, hwnd: HWND) {
        self.frame_at(hwnd, std::time::Instant::now());
    }

    /// Counts a frame at `now`, also allowing the meter's interval boundaries
    /// to be tested without depending on how long the test machine takes.
    pub(super) fn frame_at(&mut self, hwnd: HWND, now: std::time::Instant) {
        if let Some(before) = self.presented.replace(now) {
            let us = (now - before).as_micros().min(u128::from(u32::MAX)) as u32;
            self.intervals.push(us);
            #[cfg(feature = "diagnostics")]
            crate::tilestat::presented(us);
            let drawn = crate::draw::drawn();
            let empty = crate::list::empty_draws();
            let frame_draws = drawn.saturating_sub(self.hitch_drawn);
            let frame_empty = empty.saturating_sub(self.hitch_empty);
            self.hitch_drawn = drawn;
            self.hitch_empty = empty;
            let pc_memory = PcMemory::now();
            let pc_before = std::mem::replace(&mut self.pc_memory, pc_memory);
            // 80 ms: a drop through 12 fps. Unit tests present at 100 ms;
            // those builds skip the line.
            #[cfg(not(test))]
            if us >= 80_000 && self.hitches < 8 {
                self.hitches += 1;
                let process = memory_counters();
                let pc = pc_memory
                    .zip(pc_before)
                    .map_or_else(String::new, |(now, before)| format!("; {}", now.since(before)));
                tracing::info!(
                    "hitch: {:.1} ms between presents, {frame_draws} draws this frame ({frame_empty} empty), process commit {} MB, \
                     {} MB of its memory in the PC's{pc}",
                    f64::from(us) / 1e3,
                    process.PagefileUsage >> 20,
                    process.WorkingSetSize >> 20
                );
            }
            #[cfg(test)]
            let _ = (frame_draws, frame_empty, us, pc_before);
        }
        #[cfg(feature = "diagnostics")]
        tracing::trace!(target: "vectraseco_gpu::frame", token = crate::frame::current(), "present: counted");
        #[cfg(feature = "diagnostics")]
        crate::copystat::presented();
        self.frames += 1;
        self.line_frames += 1;
        self.plots.frame();
        crate::list::thin_frame(now);
        crate::overlay::perf::frame();
        crate::cardzones::frame();
        let elapsed = now.saturating_duration_since(self.since);
        if elapsed < std::time::Duration::from_secs(1) {
            return;
        }
        let drawn = crate::draw::drawn();
        let frames = f64::from(self.frames);
        let fps = frames / elapsed.as_secs_f64();
        let ms = elapsed.as_secs_f64() * 1000.0 / frames;
        let draws = (drawn - self.drawn) as f64 / frames;
        (self.since, self.frames, self.drawn) = (now, 0, drawn);
        // Of a frame, ms preparing submissions and ms waiting for the GPU.
        let [cpu, gpu] =
            [0, 1].map(|i| SUBMISSION_US[i].swap(0, Ordering::Relaxed) as f64 / 1000.0 / frames);
        let [copy_ms, copy_mb] = [0, 1].map(|i| {
            let scale = if i % 2 == 0 { 1e3 } else { 1e6 };
            PREPARING[i].swap(0, Ordering::Relaxed) as f64 / scale / frames
        });
        let [back_ms, back_mb] =
            [0, 1].map(|i| COPY_BACK[i].swap(0, Ordering::Relaxed) as f64 / [1e3, 1e6][i] / frames);
        let dropped = crate::draw::take_dropped() as f64 / frames;
        self.plots.taken(&TAKEN_EACH_SECOND);
        let indirect = crate::list::take_indirect() as f64 / frames;
        let mesh_largest = MESH_GROUPS[0].swap(0, Ordering::Relaxed);
        let mesh_groups = MESH_GROUPS[1].swap(0, Ordering::Relaxed) as f64 / frames;
        let [spent, full] = [0, 1].map(|i| BUDGET_SPENT[i].swap(0, Ordering::Relaxed));
        tracing::debug!(
            "indirect mesh dispatches: the largest group count asked for {mesh_largest} (run: at most 65535), {mesh_groups:.0} groups asked per frame \
             by records clamped for their own draw (alone or replayed); the most of a list's indirect budget one run spent {:.2}%, \
             {full} runs spent all of it (their later records ran empty)",
            spent as f64 * 100.0 / f64::from(1u32 << 27),
        );
        {
            let n = CLAMP_NOTES
                .each_ref()
                .map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
            tracing::debug!(
                "indirect records the clamp bounded per frame: for their own execution {:.1}, the counts of {:.2} of them \
                 changed (bounds or budget)",
                n[1],
                n[0],
            );
        }
        {
            let m = |i: usize| crate::shadow::MAPPED[i].load(Ordering::Relaxed);
            let c = |i: usize| SCRATCH_ON_CARD[i].load(Ordering::Relaxed);
            tracing::debug!(
                "buffers in the card's memory that the CPU maps (GPU upload heaps), since the start: windows outside buffers \
                 {} MB alive ({} made, {} left in the PC's memory for room), {} declarations of \
                 shader writes to them (the CPU reads those over the bus); list scratch {} chunks {} MB",
                m(0) >> 20,
                m(1),
                m(2),
                m(3),
                c(0),
                c(1) >> 20
            );
            let r = crate::shadow::MAPPED_READ
                .each_ref()
                .map(|r| r.swap(0, Ordering::Relaxed) as f64 / 1e6 / frames);
            tracing::debug!(
                "  read by the CPU from copies mapped in the card's memory (write-combined, over the bus; each megabyte \
                 costs some tens of milliseconds), MB per frame: snapshots of declared ranges {:.3}, the compare after \
                 the card {:.3}, the landing's merges {:.3}, diagnostics {:.3}",
                r[0],
                r[1],
                r[3],
                r[4],
            );
            let o = crate::shadow::OVERLAID
                .each_ref()
                .map(|n| n.swap(0, Ordering::Relaxed) as f64 / frames);
            tracing::debug!(
                "  taken buffers' bytes copied over windows of title memory, per frame: {:.2} copies, {:.3} MB; {:.2} \
                 not made as neither side had changed",
                o[0],
                o[1] / 1e6,
                o[2],
            );
        }
        {
            let r = crate::shadow::RACE
                .each_ref()
                .map(|r| r.swap(0, Ordering::Relaxed));
            tracing::debug!(
                "  shader-written bytes at risk since the last line (each kind warned the first 8 times): declared ranges \
                 released while a flight in the air still declared them {} (diagnostics builds), released twice by one \
                 landing {}, snapshots given back with parts not yet taken {}, compares or merges that \
                 found no snapshot {}, merges left with title memory not there {}; snapshot parts taken {}; \
                 4 KiB pieces of our writes into title memory that failed {}",
                r[0],
                r[1],
                r[2],
                r[4],
                r[5],
                r[6],
                r[7],
            );
        }
        late_line(frames);
        #[cfg(feature = "diagnostics")]
        crate::queues::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::safecopy::steps_line(frames);
        #[cfg(feature = "diagnostics")]
        crate::fillclose::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::constcheck::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::passrec::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::descriptor::host::drawstat::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::descriptor::stage::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::list::dispatch_x_line(frames);
        #[cfg(feature = "diagnostics")]
        crate::skinstat::line(frames);
        #[cfg(feature = "diagnostics")]
        crate::nullviews::line(frames);
        let busy = card_clock_line(frames, ms);
        self.headline.add(
            elapsed.as_secs_f64(),
            frames,
            [
                cpu, gpu, copy_ms, copy_mb, back_ms, back_mb, draws, dropped, indirect,
            ],
            busy,
        );
        crate::overlay::perf::second(busy, copy_mb);
        crate::hostmem::second();
        crate::sessionwatch::second(elapsed.as_secs_f64(), fps, gpu, draws);
        crate::heapfeed::line(frames);
        copy_line(frames);
        presents_ahead_line();
        crate::shadow::back_line(frames);
        {
            let [passes, pieces, compares] =
                [0, 1, 2].map(|i| CARD_PASSES[i].swap(0, Ordering::Relaxed) as f64 / frames);
            if passes + compares > 0.0 {
                tracing::debug!(
                    "our passes over copies in the card's memory per frame: {passes:.0} hash passes over {pieces:.0} pieces after \
                     ranges were sent up, {compares:.0} compare passes"
                );
            }
        }
        {
            #[cfg(feature = "diagnostics")]
            crate::texture::unfed_line(frames);
            let [changes, waiting, under_way] = [0, 1, 2].map(|i| {
                crate::watch::REMAPS[i].swap(0, Ordering::Relaxed) as f64
                    / [1.0, 1e3, 1e3][i]
                    / frames
            });
            if changes > 0.0 {
                let [
                    maps,
                    mapped,
                    unmaps,
                    unmapped,
                    cuts,
                    again,
                    faults,
                    late,
                    section,
                    place,
                    singly,
                    joined,
                ] = crate::watch::VIEW_CALLS
                    .each_ref()
                    .map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
                tracing::debug!(
                    "changes of title memory's mapping per frame: {changes:.0}, {waiting:.1} ms of them waiting for reads in place, \
                     {under_way:.1} ms under way (each holds the bytes it changes); views mapped {maps:.1} showing {mapped:.1} \
                     pages, taken away {unmaps:.1} showing {unmapped:.1} pages, of them {cuts:.1} for a part only ({again:.1} \
                     pages mapped again) and {joined:.1} to be mapped again as part of a longer view; views that \
                     ended short of the pages asked for: {section:.1} at a page of another section, {place:.1} at a page not at the next place of the section, {singly:.1} pages \
                     mapped one by one over placeholders that would not join; title threads' faults in such a gap: \
                     {faults:.2} waited out, {late:.2} that found the address mapped again; views alive now {}",
                    crate::watch::VIEWS_ALIVE.load(Ordering::Relaxed)
                );
            }
            // The layer's allocator makes no such changes: its own line.
            crate::pager::line(frames);
            crate::mips::line(frames);
            crate::slotfree::line(frames);
            #[cfg(feature = "diagnostics")]
            crate::shows::line();
            #[cfg(feature = "diagnostics")]
            crate::tableslots::line(frames);
        }
        // Passes over the heap's buffer views for shaders that pick them by index.
        let picked = crate::draw::HEAP_BUFFER_PASSES.swap(0, Ordering::Relaxed) as f64 / frames;
        let picked_ms =
            crate::draw::HEAP_BUFFER_MICROS.swap(0, Ordering::Relaxed) as f64 / 1e3 / frames;
        let [picked_views, picked_copies] = [0, 1]
            .map(|i| crate::draw::HEAP_PASS_VIEWS[i].swap(0, Ordering::Relaxed) as f64 / frames);
        // Copies in the card's memory (`crate::shadow::cards`).
        let card = crate::shadow::card_stats();
        #[cfg(feature = "diagnostics")]
        let slow = crate::watch::slow_asks();
        // Over the same frames as the counts above.
        #[cfg(feature = "diagnostics")]
        let drops = crate::pipeline::take_drops();
        if now.saturating_duration_since(self.logged) >= std::time::Duration::from_secs(5) {
            self.logged = now;
            // Counts taken only here span the frames since the last logged
            // line, not the last second's `frames`.
            let line_frames = std::mem::take(&mut self.line_frames) as f64;
            let twin_frames = line_frames.max(1.0);
            let (twin_to_depth, twin_to_colour, planes) = {
                let (into_depth, into_twins, plane_passes) = crate::resource::take_twin_copies();
                (
                    into_depth as f64 / twin_frames,
                    into_twins as f64 / twin_frames,
                    plane_passes as f64 / twin_frames,
                )
            };
            self.intervals_line();
            #[cfg(feature = "diagnostics")]
            crate::descriptor::makings_line();
            #[cfg(feature = "diagnostics")]
            tracing::debug!(
                "write-watch askings of a millisecond or more: {:.1} a frame, {:.1} ms a frame; the longest asking {:.1} ms",
                slow[0] as f64 / frames,
                slow[1] as f64 / 1e3 / frames,
                slow[2] as f64 / 1e3
            );
            {
                use crate::shadow::SMALL;
                let taken: [f64; 2] = std::array::from_fn(|i| {
                    SMALL[1 + i].swap(0, Ordering::Relaxed) as f64 / line_frames
                });
                let merge: [f64; 4] = std::array::from_fn(|i| {
                    crate::shadow::MERGE_SETTLES[i].swap(0, Ordering::Relaxed) as f64 / line_frames
                });
                tracing::debug!(
                    "small title buffers' copies (under the least size of a copy in the card's memory) alive: {} in the \
                     PC's memory; per frame: {:.0} asked for in the card's memory, {:.0} in the PC's memory only; \
                     settles asked by the merge of title bytes under flights' writes, per frame, by why: not \
                     write-watched {:.2}, the journal could not say {:.2}, no snapshot {:.2}, too many changed runs for \
                     copies in the card's memory {:.2}",
                    SMALL[0].load(Ordering::Relaxed),
                    taken[0],
                    taken[1],
                    merge[0],
                    merge[1],
                    merge[2],
                    merge[3],
                );
            }
            {
                let per_frame = |i: usize| card[i] as f64 / frames;
                tracing::debug!(
                    "host copies in the card's memory: {} copies {} MB, their bytes from before {} MB; per frame: \
                     {:.1} MB sent up in {:.0} ranges, {:.0} pieces compared on the card, {:.0} of them fetched \
                     ({:.1} MB) with {:.1} more waits for the card ({:.1} ms)",
                    card[7],
                    card[8] >> 20,
                    card[9] >> 20,
                    per_frame(0) / 1e6,
                    per_frame(1),
                    per_frame(2),
                    per_frame(3),
                    per_frame(4) / 1e6,
                    per_frame(5),
                    per_frame(6) / 1e3
                );
            }
            crate::made::log(line_frames);
            crate::allocators::log(line_frames);
            {
                let why = [0, 1, 2, 3, 4].map(|i| {
                    crate::draw::HEAP_PASS_WHY[i].swap(0, Ordering::Relaxed) as f64 / line_frames
                });
                let freed = [0, 1].map(|i| {
                    crate::descriptor::host::FREED_SLOTS[i].swap(0, Ordering::Relaxed) as f64
                        / line_frames
                });
                // The sweep is a diagnostics build's (`crate::draw`'s pass).
                #[cfg(feature = "diagnostics")]
                let sweep = {
                    let found = [0, 1, 2, 3, 4]
                        .map(|i| crate::draw::HEAP_SWEEP_FOUND[i].load(Ordering::Relaxed));
                    format!(
                        "{:.0} as the sweep's share; slots the sweep found changed that none of those had named, so far: {} \
                         whose view had ended, {} whose memory has no copy any more, {} with a copy where there was none, {} \
                         with another copy, {} reading another range of the same copy",
                        why[4], found[0], found[1], found[2], found[3], found[4],
                    )
                };
                #[cfg(not(feature = "diagnostics"))]
                let sweep = "no sweep in this build";
                tracing::debug!(
                    "buffer views picked by index, looked at per frame by what named them: {:.0} written, {:.0} whose \
                     view a release ended, {:.0} whose memory's host copies changed, {:.0} in a pass over all of them, \
                     {sweep}; view slots the title freed per frame: {:.0}, {:.0} of them holding a buffer view (named as \
                     written)",
                    why[0],
                    why[1],
                    why[2],
                    why[3],
                    freed[0],
                    freed[1],
                );
            }
            tracing::debug!(
                "heap buffer views picked by index per frame: {picked:.1} passes, {picked_ms:.1} ms, {picked_views:.0} \
                 buffer views looked at, {picked_copies:.0} host copies refreshed; texture slots written so far: {placed} \
                 placed, {objects} of objects; buffer views left null as the host would refuse them, so far: {refused}",
                placed = crate::descriptor::host::PLACED_TEXTURE_SLOTS.load(Ordering::Relaxed),
                objects = crate::descriptor::host::OBJECT_TEXTURE_SLOTS.load(Ordering::Relaxed),
                refused = crate::descriptor::host::REFUSED_VIEWS.load(Ordering::Relaxed),
            );
            tracing::debug!(
                "depth textures with unordered access, so far: {du0} made, bound as depth {du1} times, cleared as depth \
                 {du2} times, unordered views refused {du3} times; depth twins: {} alive, {} depth textures left without \
                 one; per frame: twin copies {twin_to_depth:.1} into depth textures and {twin_to_colour:.1} into twins, \
                 depth planes drawn from their twins {planes:.1}; depth planes not given back to a twin, so far: {}",
                crate::resource::TWINS[0].load(Ordering::Relaxed),
                crate::resource::TWINS[1].load(Ordering::Relaxed),
                crate::resource::PLANES[1].load(Ordering::Relaxed),
                du0 = crate::resource::DEPTH_UNORDERED[0].load(Ordering::Relaxed),
                du1 = crate::resource::DEPTH_UNORDERED[1].load(Ordering::Relaxed),
                du2 = crate::resource::DEPTH_UNORDERED[2].load(Ordering::Relaxed),
                du3 = crate::resource::DEPTH_UNORDERED[3].load(Ordering::Relaxed),
            );
            // Of every second since the last line, not the last one alone.
            let (
                fps,
                ms,
                [
                    cpu,
                    gpu,
                    copy_ms,
                    copy_mb,
                    back_ms,
                    back_mb,
                    draws,
                    dropped,
                    indirect,
                ],
                busy,
            ) = std::mem::take(&mut self.headline).figures();
            tracing::info!(
                "{fps:.1} fps, {ms:.1} ms/frame ({cpu:.1} ms preparing: copies {copy_ms:.1} ms {copy_mb:.1} MB; {gpu:.1} ms \
                 on the GPU; {back_ms:.1} ms copying back {back_mb:.1} MB), {draws:.0} draws/frame; dropped per frame: \
                 {dropped:.0} without a host pipeline ({making} being made), {indirect:.0} indirect executions; {busy}",
                making = crate::pipeline::making(),
                busy = busy_text(busy),
            );
            let frames = line_frames.max(1.0);
            let barrier_calls = crate::barriers::take_calls() as f64 / frames;
            let stuck = crate::barriers::take_stuck() as f64 / frames;
            let empty = crate::list::take_empty() as f64 / frames;
            tracing::info!(
                "barriers: {barrier_calls:.0} host calls/frame, {stuck:.0} title calls already back to back; \
                 twin copies {twin_to_depth:.0}/frame into depth, {twin_to_colour:.0} into twins, {planes:.0} plane passes; \
                 empty draws {empty:.0}/frame"
            );
            self.hitches = 0;
            // `take_empty` zeroed the counter hitch deltas read.
            self.hitch_empty = 0;
            if let Some(groups) = host_if_initialized().and_then(|h| h.video_memory_groups()) {
                let line = card_memory_line(groups);
                // Kept for the summary a crashed run ends with.
                vectraseco_core::runinfo::set("card memory", line.trim_start());
                tracing::info!("{line}");
            }
            crate::reflex::line();
            crate::cardzones::report();
            crate::shadow::memory_line();
            crate::descriptor::fill_line();
            if let Some(report) = ON_EVERY_REPORT.get() {
                report();
            }
            #[cfg(feature = "diagnostics")]
            {
                crate::copystat::log(line_frames);
                crate::tilestat::report();
                let reports = ON_REPORT.lock().unwrap_or_else(|e| e.into_inner()).clone();
                for report in reports {
                    report();
                }
                self.plots.taken(&TAKEN_BY_LINES);
                for (why, n) in drops.iter().take(40) {
                    tracing::debug!(
                        "draws dropped without a host pipeline: {:.1} a frame, {why}",
                        *n as f64 / frames
                    );
                }
            }
        }
        if self.caption.is_none() {
            // The window's own text, read without a message.
            let mut buffer = vec![0u16; 512];
            // SAFETY: a window handle and a buffer of that length.
            let n = unsafe { InternalGetWindowText(hwnd, &mut buffer) };
            buffer.truncate(n.max(0) as usize);
            self.caption = Some(buffer);
        }
        let Some(caption) = &self.caption else { return };
        let text = format!(
            " | VectraSeco {} {fps:.0} fps {ms:.1} ms/frame {draws:.0} draws/frame",
            build_name()
        );
        let mut text: Vec<u16> = caption.iter().copied().chain(text.encode_utf16()).collect();
        text.push(0);
        // Setting the text waits for the window's thread (a title thread,
        // which may not pump for a while), so a thread of ours does it and
        // presenting never waits; it takes the newest text when free.
        static PENDING: Mutex<Option<(usize, Vec<u16>)>> = Mutex::new(None);
        static SETTER: std::sync::Once = std::sync::Once::new();
        *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((hwnd.0 as usize, text));
        SETTER.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("vectraseco-caption".into())
                .spawn(|| {
                    loop {
                        let next = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
                        match next {
                            // SAFETY: a window handle and a NUL-terminated text.
                            Some((hwnd, text)) => unsafe {
                                let _ = SetWindowTextW(HWND(hwnd as *mut _), PCWSTR(text.as_ptr()));
                            },
                            None => std::thread::sleep(std::time::Duration::from_millis(100)),
                        }
                    }
                });
        });
    }
}

/// The release this executable was built as, for the window's caption and the log: what
/// `VSECO_BUILD` said when it was compiled (a release build sets it, as `v1.2.4-amd`), or
/// "dev" for any other build.
pub fn build_name() -> &'static str {
    match option_env!("VSECO_BUILD").or(option_env!("OLYPORT_BUILD")).or(option_env!("LARP_BUILD")) {
        Some(name) if !name.trim().is_empty() => name.trim(),
        _ => "dev",
    }
}

#[cfg(test)]
mod clock_tests {
    use super::*;

    /// The clock goes by the submission's own signal, and by one of its own
    /// where a send has none; either way it sees the card done.
    #[test]
    #[ignore = "requires a D3D12 adapter"]
    fn the_clock_sees_the_card_done_behind_either_signal() {
        let host = crate::host::host().expect("a host device");
        let queue = crate::queues::GRAPHICS;
        let clock = host.card_clock().expect("a clock");
        let idle = |own: bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let state = clock.state.lock().unwrap();
                assert_eq!(state.mark[queue].host, own);
                if state.idle[queue].is_some() {
                    return;
                }
                drop(state);
                assert!(std::time::Instant::now() < until, "never seen idle");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        for _ in 0..50 {
            let before = clock.state.lock().unwrap().sent[queue];
            let list = host.new_list().unwrap();
            list.close();
            host.execute(&[&list]);
            idle(true);
            host.card_sent(queue);
            idle(false);
            assert_eq!(clock.state.lock().unwrap().sent[queue], before + 2);
        }
    }

    /// `cargo test --release -p vectraseco-gpu clock_bench -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement; requires a D3D12 adapter"]
    fn clock_bench() {
        let host = crate::host::host().expect("a host device");
        let queue = crate::queues::GRAPHICS;
        let mut took = [Vec::new(), Vec::new()];
        for i in 0..4000 {
            let value = host.signalled[queue].load(Ordering::Acquire);
            let from = std::time::Instant::now();
            if i % 2 == 0 {
                host.card_sent(queue);
            } else {
                host.card_sent_behind(queue, value);
            }
            took[i % 2].push(from.elapsed().as_nanos());
            std::thread::sleep(std::time::Duration::from_micros(100));
        }
        took.iter_mut().for_each(|t| t.sort_unstable());
        println!(
            "a send told to the clock: with a signal of its own {} ns, by the submission's {} ns",
            took[0][1000], took[1][1000]
        );
    }
}
