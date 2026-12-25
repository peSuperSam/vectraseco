//! The title's longest render phase taken from its queue before phases that need not end first.
//!
//! The render thread queues the frame's parallel phases in the order they are submitted in, and
//! the recording threads take them first in, first out. The phase that builds the ray-tracing
//! structures is the longest and about the thirty-fourth of them, so in a heavy frame it is
//! also the last to end, and the frame waits for it alone
//! (`vectraseco_game::subrender`, `PhaseQueue`).
//!
//! Only the order the threads take them in changes. What a phase recorded is submitted by its
//! place in the title's own list of the frame's phases, which was given to it when it was
//! queued, and the title takes phases that end in any order. The phase goes ahead only of those
//! the build has been seen recording beside it; one of any other waiting in front of it, or
//! taken and not ended, keeps it where it is.
//!
//! The queue is a ring of entries under a lock of the title's: a thread that has the lock and
//! is about to take the front entry first puts the phase there, where it may go.
//!
//! The thread that records the phase has a priority one step higher while it does: the
//! recording threads run at the common one, below the title's jobs, and with more threads ready
//! than processors the phase otherwise waits for one several times on its way. (One step, no
//! more: at the priority of the title's jobs it was faster still, and took from them.)

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use vectraseco_game::subrender::PhaseQueue;

struct Live {
    queue: &'static PhaseQueue,
    base: usize,
    /// [`PhaseQueue::beside`], a bit for each number.
    beside: u128,
}

static LIVE: OnceLock<Live> = OnceLock::new();

/// Phases taken and not ended that the early phase waits for.
static BEFORE: AtomicU32 = AtomicU32::new(0);

/// How many entries the early phase first went ahead of, for the log (0: not yet).
static AHEAD: AtomicUsize = AtomicUsize::new(0);

/// The numbers `numbers` as bits; none is 128 or more ([`PhaseQueue::beside`]).
fn bits(numbers: &[u32]) -> u128 {
    numbers
        .iter()
        .filter_map(|&n| 1u128.checked_shl(n))
        .fold(0, |all, bit| all | bit)
}

/// Whether the phase `early` has to wait for the end of phase `number`.
fn holds_back(number: u32, early: u32, beside: u128) -> bool {
    number != early
        && 1u128
            .checked_shl(number)
            .is_none_or(|bit| beside & bit == 0)
}

/// How many of the entries `waiting` (front first, by phase number; `None`: the title's word to
/// a thread to stop taking) the phase `early` may be taken ahead of: 0 where it is not among
/// them or one before it holds it back.
fn ahead(waiting: impl Iterator<Item = Option<u32>>, early: u32, beside: u128) -> usize {
    for (k, number) in waiting.enumerate() {
        match number {
            Some(number) if number == early => return k,
            Some(number) if !holds_back(number, early, beside) => {}
            _ => break,
        }
    }
    0
}

/// Moves the entry `k` places behind slot `first` of a ring of `len` slots there, and each
/// before it one place back.
fn bring_forward(
    first: usize,
    k: usize,
    len: usize,
    get: impl Fn(usize) -> usize,
    set: impl Fn(usize, usize),
) {
    let slot = |k: usize| (first + k) % len;
    let entry = get(slot(k));
    for k in (0..k).rev() {
        set(slot(k + 1), get(slot(k)));
    }
    set(slot(0), entry);
}

/// In place of the lock a recording thread takes to take the next entry: the lock, then the
/// early phase put in front where it may go, and the entry the thread is about to take counted
/// if the early phase waits for it.
extern "system" fn take(lock: usize) {
    let Some(live) = LIVE.get() else { return };
    let q = live.queue;
    // SAFETY: the function this call site named, with its argument.
    let original: extern "system" fn(usize) = unsafe { std::mem::transmute(live.base + q.lock) };
    original(lock);
    // SAFETY (all below): the ring, its counts and its entries are the title's, written only
    // under the lock this thread now has; an entry in the ring was filled in before it was put
    // there.
    let word = |rva: usize| unsafe { ((live.base + rva) as *const u32).read_volatile() };
    let slots = (live.base + q.ring) as *mut usize;
    let get = |slot: usize| unsafe { slots.add(slot).read_volatile() };
    let set = |slot: usize, entry: usize| unsafe { slots.add(slot).write_volatile(entry) };
    let number = |entry: usize| {
        (entry != 0).then(|| unsafe { ((entry + q.number) as *const u32).read_volatile() })
    };
    // The slot taken last, -1 before the first.
    let first = match word(q.taken).wrapping_add(1) as usize {
        first if first < q.slots => first,
        _ => 0,
    };
    let count = (word(q.count) as usize).min(q.slots);
    if count == 0 {
        return;
    }
    let waiting = (0..count).map(|k| number(get((first + k) % q.slots)));
    let k = ahead(waiting, q.early, live.beside);
    if k > 0 && BEFORE.load(Ordering::Acquire) == 0 {
        bring_forward(first, k, q.slots, get, set);
        let _ = AHEAD.compare_exchange(0, k, Ordering::Relaxed, Ordering::Relaxed);
    }
    if number(get(first)).is_some_and(|n| holds_back(n, q.early, live.beside)) {
        BEFORE.fetch_add(1, Ordering::Relaxed);
    }
}

/// Does `work` with this thread one step above the common priority, below the title's jobs,
/// unless it has that or more; then its own again.
fn hurried<R>(work: impl FnOnce() -> R) -> R {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    // SAFETY: this thread's own handle and priority. (An error reads as the most of all.)
    let own = unsafe { GetThreadPriority(GetCurrentThread()) };
    let raised = own < THREAD_PRIORITY_ABOVE_NORMAL
        // SAFETY: as above.
        && unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) } != 0;
    let result = work();
    if raised {
        // SAFETY: as above.
        unsafe { SetThreadPriority(GetCurrentThread(), own) };
    }
    result
}

/// In place of a recording thread's call that records the entry it took: the call, the early
/// phase's [`hurried`], then the phase no longer counted ([`take`]).
extern "system" fn run(entry: usize, b: usize, c: usize) -> usize {
    let Some(live) = LIVE.get() else { return 0 };
    let q = live.queue;
    // SAFETY: the function this call site named, with its arguments.
    let original: extern "system" fn(usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(live.base + q.run) };
    // SAFETY: the entry this thread took, the title's until the phase has ended.
    let number = unsafe { ((entry + q.number) as *const u32).read_volatile() };
    if number == q.early {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let k = AHEAD.load(Ordering::Relaxed);
        if k > 0 {
            ONCE.call_once(|| {
                tracing::info!("render phase {number}: taken ahead of {k} queued before it")
            });
        }
    }
    let result = if number == q.early {
        hurried(|| original(entry, b, c))
    } else {
        original(entry, b, c)
    };
    if holds_back(number, q.early, live.beside) {
        BEFORE.fetch_sub(1, Ordering::Release);
    }
    result
}

/// Lets the longest render phase of the title in the image at `base` start sooner, if it is a
/// build we have the queue of. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    const WITHOUT: &str = "the render phases are taken in the title's order";
    let Some(s) = vectraseco_game::hooks::hooks(blake3_hex).and_then(|h| h.subrender) else {
        tracing::warn!("hook: none for this build (render phase queue): {WITHOUT}");
        return;
    };
    let queue = &s.queue;
    let _ = LIVE.set(Live {
        queue,
        base,
        beside: bits(queue.beside),
    });
    // (with the first call alone the phases counted never end, and the phase stays in its place)
    // SAFETY: the table is for this exact image (its hash), mapped at `base`; the bytes at each
    // call are compared, and no title code runs yet.
    let placed = unsafe {
        vectraseco_loader::call_site(
            base + queue.take_call.rva,
            &queue.take_call.bytes,
            take as *const () as usize,
        )
        .and_then(|()| {
            vectraseco_loader::call_site(
                base + queue.run_call.rva,
                &queue.run_call.bytes,
                run as *const () as usize,
            )
        })
    };
    match placed {
        Ok(()) => tracing::debug!(
            "hook: the render phases' queue at title+{:#x}: phase {} goes ahead of those recorded beside it",
            queue.take_call.rva,
            queue.early
        ),
        Err(e) => tracing::warn!("hook: the render phases' queue: {e}; {WITHOUT}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const EARLY: u32 = 78;

    fn go(waiting: &[Option<u32>]) -> usize {
        ahead(waiting.iter().copied(), EARLY, bits(&[65, 66, 69]))
    }

    #[test]
    fn goes_ahead_only_of_phases_recorded_beside_it() {
        assert_eq!(go(&[Some(65), Some(69), Some(EARLY), Some(1)]), 2);
        assert_eq!(go(&[Some(EARLY), Some(65)]), 0);
        // One it has to wait for in front of it, whatever its place.
        assert_eq!(go(&[Some(8), Some(65), Some(EARLY)]), 0);
        assert_eq!(go(&[Some(65), Some(8), Some(EARLY)]), 0);
        // A number no bit stands for is never beside it.
        assert_eq!(go(&[Some(65), Some(400), Some(EARLY)]), 0);
        // Never past the word to stop, nor where it does not wait.
        assert_eq!(go(&[Some(65), None, Some(EARLY)]), 0);
        assert_eq!(go(&[Some(65), Some(66)]), 0);
        assert_eq!(go(&[]), 0);
    }

    #[test]
    fn the_phase_itself_holds_nothing_back() {
        let beside = bits(&[65, 127, 128, 4_000]);
        assert!(!holds_back(EARLY, EARLY, beside));
        assert!(!holds_back(65, EARLY, beside));
        assert!(!holds_back(127, EARLY, beside));
        assert!(holds_back(64, EARLY, beside));
        assert!(holds_back(128, EARLY, beside));
        assert!(holds_back(u32::MAX, EARLY, beside));
    }

    #[test]
    fn bringing_forward_keeps_the_others_in_order_across_the_ring_s_end() {
        let ring = RefCell::new([10, 11, 12, 13, 14, 15, 16, 17]);
        let (get, set) = (
            |slot: usize| ring.borrow()[slot],
            |slot: usize, entry: usize| ring.borrow_mut()[slot] = entry,
        );
        // The front is slot 6: 16, 17, 10, 11, 12 wait, and the fourth goes to the front.
        bring_forward(6, 3, 8, get, set);
        assert_eq!(*ring.borrow(), [17, 10, 12, 13, 14, 15, 11, 16]);
        bring_forward(6, 0, 8, get, set);
        assert_eq!(*ring.borrow(), [17, 10, 12, 13, 14, 15, 11, 16]);
    }

    fn priority() -> i32 {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
        // SAFETY: this thread's own.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }

    #[test]
    fn a_thread_has_its_own_priority_again_after_hurried_work() {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
            THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_NORMAL,
            THREAD_PRIORITY_TIME_CRITICAL,
        };
        std::thread::spawn(|| {
            for (own, within) in [
                (THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_ABOVE_NORMAL),
                (THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_ABOVE_NORMAL),
                (THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_HIGHEST),
                (THREAD_PRIORITY_TIME_CRITICAL, THREAD_PRIORITY_TIME_CRITICAL),
            ] {
                // SAFETY: this thread's own.
                assert_ne!(unsafe { SetThreadPriority(GetCurrentThread(), own) }, 0);
                assert_eq!(hurried(priority), within);
                assert_eq!(priority(), own);
            }
        })
        .join()
        .unwrap();
    }

    /// A queue as the title's, taken from by eight threads as its recording threads do.
    mod threads {
        use super::super::*;
        use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64};

        const SLOTS: usize = 128;
        /// (no call is placed here)
        const CALL: vectraseco_game::mips::CallSite = vectraseco_game::mips::CallSite {
            rva: 0,
            bytes: [0; 5],
        };
        static RING: [AtomicUsize; SLOTS] = [const { AtomicUsize::new(0) }; SLOTS];
        static TAKEN: AtomicU32 = AtomicU32::new(u32::MAX);
        static COUNT: AtomicU32 = AtomicU32::new(0);
        static LOCKED: AtomicBool = AtomicBool::new(false);
        static SEMAPHORE: AtomicI64 = AtomicI64::new(0);
        static CLOCK: AtomicU64 = AtomicU64::new(1);
        static ENDED: AtomicUsize = AtomicUsize::new(0);

        #[repr(C)]
        struct Entry {
            phase: usize,
            number: u32,
            work: u32,
            taken: AtomicU64,
            began: AtomicU64,
            ended: AtomicU64,
        }

        fn now() -> u64 {
            CLOCK.fetch_add(1, Ordering::SeqCst)
        }

        extern "system" fn lock(_: usize) {
            while LOCKED.swap(true, Ordering::Acquire) {
                std::thread::yield_now();
            }
        }

        fn unlock() {
            LOCKED.store(false, Ordering::Release);
        }

        extern "system" fn record(entry: usize, b: usize, c: usize) -> usize {
            assert_eq!((b, c), (7, 9));
            // SAFETY: an entry of the frame under way, which outlives it.
            let entry = unsafe { &*(entry as *const Entry) };
            let hurried = i32::from(entry.number == 78);
            assert_eq!(super::priority(), hurried, "phase {}", entry.number);
            assert_eq!(entry.began.swap(now(), Ordering::SeqCst), 0, "taken twice");
            for _ in 0..entry.work {
                std::hint::spin_loop();
            }
            entry.ended.store(now(), Ordering::SeqCst);
            0
        }

        fn push(entry: usize, last: &mut usize) {
            lock(0);
            *last = (*last + 1) % SLOTS;
            RING[*last].store(entry, Ordering::Relaxed);
            COUNT.fetch_add(1, Ordering::Relaxed);
            unlock();
            SEMAPHORE.fetch_add(1, Ordering::Release);
        }

        fn thread() {
            loop {
                while SEMAPHORE
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                        (n > 0).then(|| n - 1)
                    })
                    .is_err()
                {
                    std::thread::yield_now();
                }
                take(0);
                let slot = (TAKEN.load(Ordering::Relaxed).wrapping_add(1) as usize) % SLOTS;
                TAKEN.store(slot as u32, Ordering::Relaxed);
                let entry = RING[slot].load(Ordering::Relaxed);
                COUNT.fetch_sub(1, Ordering::Relaxed);
                if entry != 0 {
                    // SAFETY: as in `record`.
                    unsafe { &*(entry as *const Entry) }
                        .taken
                        .store(now(), Ordering::SeqCst);
                }
                unlock();
                if entry == 0 {
                    return;
                }
                run(entry, 7, 9);
                ENDED.fetch_add(1, Ordering::Release);
            }
        }

        #[test]
        fn eight_threads_take_every_phase_once_and_none_too_soon() {
            let address = |at: *const ()| at as usize;
            let queue: &'static PhaseQueue = Box::leak(Box::new(PhaseQueue {
                lock: address(lock as *const ()),
                run: address(record as *const ()),
                ring: address(RING.as_ptr().cast()),
                slots: SLOTS,
                taken: address(TAKEN.as_ptr().cast_const().cast()),
                count: address(COUNT.as_ptr().cast_const().cast()),
                number: std::mem::offset_of!(Entry, number),
                early: 78,
                beside: &[65, 66, 67, 69, 70],
                take_call: CALL,
                run_call: CALL,
            }));
            let beside = bits(queue.beside);
            assert!(
                LIVE.set(Live {
                    queue,
                    base: 0,
                    beside
                })
                .is_ok()
            );
            let threads: Vec<_> = (0..8).map(|_| std::thread::spawn(thread)).collect();
            let mut seed = 0x2545_F491_4F6C_DD1Du64;
            let mut next = |below: u64| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed % below
            };
            let (mut last, mut went_ahead) = (SLOTS - 1, 0);
            for _ in 0..1_500 {
                let before = next(35) as usize;
                let frame: Vec<Entry> = (0..before + 12)
                    .map(|k| Entry {
                        phase: 1,
                        number: match k {
                            k if k == before => 78,
                            k if k < 4 || next(40) == 0 => 1 + next(60) as u32,
                            _ => queue.beside[next(5) as usize],
                        },
                        work: next(3_000) as u32,
                        taken: AtomicU64::new(0),
                        began: AtomicU64::new(0),
                        ended: AtomicU64::new(0),
                    })
                    .collect();
                ENDED.store(0, Ordering::Relaxed);
                for entry in &frame {
                    push(std::ptr::from_ref(entry) as usize, &mut last);
                }
                while ENDED.load(Ordering::Acquire) < frame.len() {
                    std::thread::yield_now();
                }
                let at = |stamp: &AtomicU64| stamp.load(Ordering::SeqCst);
                let early = &frame[before];
                let passed = |e: &&Entry| at(&e.taken) > at(&early.taken);
                let passed = frame[..before].iter().filter(passed).count();
                went_ahead += passed;
                // In its own place it is taken as the title takes it, whatever is under way;
                // ahead of others, only once those it waits for have ended.
                for entry in frame[..before].iter().filter(|_| passed > 0) {
                    if holds_back(entry.number, 78, beside) {
                        assert!(at(&entry.ended) < at(&early.began), "began too soon");
                    }
                }
                // The others are taken in their order.
                let others = frame.iter().enumerate().filter(|(k, _)| *k != before);
                assert!(others.map(|(_, e)| at(&e.taken)).is_sorted());
                assert!(frame.iter().all(|e| e.phase == 1 && at(&e.ended) != 0));
                assert_eq!(BEFORE.load(Ordering::Acquire), 0);
            }
            assert!(went_ahead > 1_500, "it went ahead of {went_ahead} only");
            for _ in &threads {
                push(0, &mut last);
            }
            for thread in threads {
                thread.join().unwrap();
            }
        }
    }
}
