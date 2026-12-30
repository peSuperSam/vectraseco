//! Memory asked for ahead of its use.
//!
//! A bind and the heap pass go through many small things each on its own
//! line of memory, in no order the processor can guess, and wait for one
//! after the other. Asked for some steps ahead, several come at once.

/// Asks for every line `of` lies in ([`line`]).
#[inline(always)]
pub(crate) fn all<T>(of: &[T]) {
    let bytes = std::mem::size_of_val(of);
    let from = of.as_ptr().cast::<u8>();
    for at in (0..bytes).step_by(64) {
        line(from.wrapping_add(at));
    }
    // Begun inside a line, it may end in one more.
    if bytes > 0 {
        line(from.wrapping_add(bytes - 1));
    }
}

/// Asks the processor for the line of memory at `at`. Nothing is read, and
/// any address may be asked for.
#[inline(always)]
pub(crate) fn line<T>(at: *const T) {
    #[cfg(target_arch = "x86_64")]
    {
        use core::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
        // SAFETY: a prefetch reads nothing and faults at no address.
        unsafe { _mm_prefetch::<_MM_HINT_T0>(at.cast()) };
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = at;
}
