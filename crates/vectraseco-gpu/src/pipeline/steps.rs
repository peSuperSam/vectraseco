//! Where a worker's time goes while it makes one pipeline, so that one that
//! took long in play says which step it stood at (`make::workers`): in runs
//! of 2026-12-23 draws waited 0.25 to 1.1 s for pipelines created from their
//! blob, the driver's own part 5.5 ms at most.

use std::cell::Cell;
use std::time::{Duration, Instant};

/// A step of [`super::make`]'s making that can wait for something.
#[derive(Clone, Copy)]
pub(super) enum Step {
    /// A shader's translation: read from the cache or made.
    Translate,
    /// The root signature, made by the driver.
    Root,
    /// The blob read from its file.
    Blob,
    /// The warm manifest's lock.
    Manifest,
    /// The system's commit read for the guard.
    Commit,
}

const STEPS: usize = 5;

std::thread_local! {
    /// This thread's time at each step since the last [`take`].
    static SPENT: Cell<[Duration; STEPS]> = const { Cell::new([Duration::ZERO; STEPS]) };
}

/// Runs `f`, its time added to `step` of this thread.
pub(super) fn timed<R>(step: Step, f: impl FnOnce() -> R) -> R {
    let began = Instant::now();
    let out = f();
    add(step, began.elapsed());
    out
}

pub(super) fn add(step: Step, took: Duration) {
    let mut spent = SPENT.get();
    spent[step as usize] += took;
    SPENT.set(spent);
}

/// This thread's times since the last call, begun anew.
pub(super) fn take() -> Spent {
    Spent(SPENT.replace([Duration::ZERO; STEPS]))
}

pub(super) struct Spent([Duration; STEPS]);

impl Spent {
    pub(super) fn ms(&self, step: Step) -> f64 {
        self.0[step as usize].as_secs_f64() * 1e3
    }
}

/// The processor time this thread has used, in the system's steps of about
/// 16 ms.
pub(super) fn processor_time() -> Duration {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let mut times = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: a query of our own thread into locals.
    if unsafe { GetThreadTimes(GetCurrentThread(), created, ended, kernel, user) } == 0 {
        return Duration::ZERO;
    }
    let of = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    Duration::from_nanos((of(kernel) + of(user)) * 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_add_up_by_step_and_begin_anew_when_taken() {
        let _ = take();
        add(Step::Blob, Duration::from_millis(3));
        add(Step::Blob, Duration::from_millis(4));
        assert_eq!(timed(Step::Commit, || 7), 7);
        let spent = take();
        assert_eq!(spent.ms(Step::Blob), 7.0);
        assert_eq!(spent.ms(Step::Root), 0.0);
        assert_eq!(take().ms(Step::Blob), 0.0);
    }
}
