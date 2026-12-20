//! The title's constant arenas made larger than the console's, for the two
//! stores in them that run dry (`vectraseco_game::hooks::Arenas`).
//!
//! The entry pool (20,000 entries of 48 bytes) gives null when its free
//! list is empty, and the title writes through it. The constants heap (18
//! MiB, every drawable's constant buffers) marks itself used whole when it
//! finds no run of free units, one locked write a unit, and gives the 16
//! bytes before it: freezes, then a trap or a lost device.
//!
//! The title hands the card both as offsets into one buffer over its
//! graphics heap, which the layer keeps whole in the card's memory and fills
//! from title memory (`vectraseco_gpu::heapfeed`). So memory for them must
//! be mapped title memory inside that buffer. Both arenas' sizes come from
//! the title's configuration and are raised before it reads them: the title
//! then reserves, maps, records and gives back the larger ones itself, and
//! the buffer and the feed follow.
//!
//! The first arena grows by what the larger entry pool takes ([`ENTRY_ROOM`]).
//! That moves what lies after it by as much and no more: the card finds
//! entries by their number from the buffer's start, and 3 MiB leaves every
//! such number in as many bits as it had. The second arena, the last, grows
//! at its end ([`OVERFLOW_ROOM`]), which moves nothing, and the constants heap
//! overflows into that end: its allocator asks here where it found no room,
//! and a block outside the heap comes back here when the title frees it.
//! While the heap has room its allocator runs as it was.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use vectraseco_game::hooks::Arenas;

const MIB: usize = 1 << 20;
/// The entry pool's entries, four times the title's. Its free list numbers
/// entries in 17 bits, and its maker takes at most 0x5FFFFF bytes.
const ENTRIES: u32 = 80_000;
const ENTRY: usize = 48;
const ENTRY_ROOM: usize = 3 * MIB;
const OVERFLOW_ROOM: usize = 32 * MIB;
const _: () = assert!(ENTRIES < 0x1_FFFF && ENTRIES as usize * ENTRY <= 0x5F_FFFF);
/// The constants heap's unit.
const UNIT: usize = 16;
/// An arena's configured size above this is not one.
const ARENA_MOST: usize = 512 * MIB;
const PAGE: usize = 0x1_0000;

static TABLE: std::sync::OnceLock<(Arenas, usize)> = std::sync::OnceLock::new();
static MAKE: AtomicUsize = AtomicUsize::new(0);
static LAY_OUT: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);
/// Where the allocator goes from [`no_run`]: with a block, and without one.
static GIVEN: AtomicUsize = AtomicUsize::new(0);
static NO_RUN_ON: AtomicUsize = AtomicUsize::new(0);
/// The first arena has [`ENTRY_ROOM`] more than the title asked for.
static ENTRY_ROOM_MADE: AtomicBool = AtomicBool::new(false);
static OVERFLOW: Mutex<Option<Units>> = Mutex::new(None);
/// The overflow's units in use at most, and frees of blocks of neither.
static OVERFLOW_MOST: AtomicUsize = AtomicUsize::new(0);
static STRANGERS: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// Memory given out in units of 16 bytes, a bit for each, set while the
/// unit is free: as in the title's own bitmap, since the title may free a
/// block in parts or several as one.
#[derive(Debug)]
struct Units {
    at: usize,
    units: usize,
    free: Vec<u64>,
    used: usize,
    /// Where the last search ended: the next one starts here.
    next: usize,
}

impl Units {
    fn new(at: usize, bytes: usize) -> Self {
        let units = bytes / UNIT;
        let mut free = vec![u64::MAX; units.div_ceil(64)];
        if let (Some(last), rest @ 1..) = (free.last_mut(), units % 64) {
            *last = (1 << rest) - 1;
        }
        Self { at, units, free, used: 0, next: 0 }
    }

    fn is_free(&self, unit: usize) -> bool {
        self.free[unit / 64] >> (unit % 64) & 1 != 0
    }

    /// The first run of `need` free units in `[from, to)`.
    fn run(&self, need: usize, from: usize, to: usize) -> Option<usize> {
        let (mut start, mut unit) = (from, from);
        while unit < to {
            if unit.is_multiple_of(64) && self.free[unit / 64] == 0 {
                unit += 64;
                start = unit;
            } else if self.is_free(unit) {
                unit += 1;
                if unit - start == need {
                    return Some(start);
                }
            } else {
                unit += 1;
                start = unit;
            }
        }
        None
    }

    fn give(&mut self, need: usize) -> Option<usize> {
        if need == 0 || need > self.units - self.used {
            return None;
        }
        let first = self
            .run(need, self.next, self.units)
            .or_else(|| self.run(need, 0, self.units.min(self.next + need)))?;
        for unit in first..first + need {
            self.free[unit / 64] &= !(1 << (unit % 64));
        }
        self.used += need;
        self.next = first + need;
        Some(self.at + first * UNIT)
    }

    /// Takes `units` from `at` back; false for an address that is not here.
    fn take_back(&mut self, at: usize, units: usize) -> bool {
        if !(self.at..self.at + self.units * UNIT).contains(&at) {
            return false;
        }
        let first = (at - self.at) / UNIT;
        for unit in first..(first + units).min(self.units) {
            self.used -= usize::from(!self.is_free(unit));
            self.free[unit / 64] |= 1 << (unit % 64);
        }
        true
    }
}

fn overflow() -> MutexGuard<'static, Option<Units>> {
    OVERFLOW.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A title global, which other threads may store meanwhile.
///
/// # Safety
/// `address` is an aligned global of the mapped image.
unsafe fn global<T: Copy>(address: usize) -> T {
    // SAFETY: by the contract.
    unsafe { (address as *const T).read_volatile() }
}

/// A configured arena size with `more` added, if it is one.
fn raised(configured: usize, more: usize) -> Option<usize> {
    (MIB..=ARENA_MOST).contains(&configured).then(|| configured.next_multiple_of(PAGE) + more)
}

/// In place of the function that makes the arenas.
extern "system" fn make() -> u64 {
    // SAFETY: the detour saved the function as it was, with this signature,
    // before the hook could be reached.
    let original: extern "system" fn() -> u64 = unsafe { std::mem::transmute(MAKE.load(Ordering::Acquire)) };
    let Some((t, base)) = TABLE.get() else {
        return original();
    };
    let sizes = t.configured.map(|at| base + at);
    // SAFETY: the title's configuration, aligned u64 globals of its image;
    // this function is their only reader and runs once, at boot.
    let before: [usize; 2] = unsafe { [global(sizes[0]), global(sizes[1])] };
    let (Some(first), Some(second)) = (raised(before[0], ENTRY_ROOM), raised(before[1], OVERFLOW_ROOM)) else {
        tracing::warn!(?before, "title arenas: the configured sizes are not ones known, left as they are");
        return original();
    };
    // SAFETY: as above.
    unsafe {
        (sizes[0] as *mut usize).write_volatile(first);
        (sizes[1] as *mut usize).write_volatile(second);
    }
    let mut result = original();
    if result & 0xFF == 0 {
        // No room for the larger ones: the title's own sizes, as before.
        tracing::warn!("title arenas: the larger ones could not be made, the title's sizes are used");
        // SAFETY: as above.
        unsafe {
            (sizes[0] as *mut usize).write_volatile(before[0]);
            (sizes[1] as *mut usize).write_volatile(before[1]);
        }
        result = original();
        return result;
    }
    // SAFETY: the title's record of the arenas it made, in its image.
    let made = t.made.map(|of| unsafe { [global::<usize>(base + of[0]), global::<usize>(base + of[1])] });
    if made[0][0] != 0 && made[0][1] == first {
        ENTRY_ROOM_MADE.store(true, Ordering::Release);
    }
    if made[1][0] != 0 && made[1][1] == second {
        *overflow() = Some(Units::new(made[1][0] + second - OVERFLOW_ROOM, OVERFLOW_ROOM));
    }
    tracing::info!(
        first_mb = first / MIB,
        second_mb = second / MIB,
        entry_room = ENTRY_ROOM_MADE.load(Ordering::Relaxed),
        overflow = overflow().is_some(),
        "title arenas: made larger than the console's"
    );
    result
}

/// How many entries the pool gets for the title's `count`: more only if
/// the growth fits the room made for it.
fn entries_for(count: u32) -> Option<u32> {
    let more = ENTRIES.checked_sub(count).filter(|&more| more > 0 && count > 0)?;
    (more as usize * ENTRY <= ENTRY_ROOM).then_some(ENTRIES)
}

/// In place of the function that lays the stores out in the arenas.
extern "system" fn lay_out(config: *mut u8, a: u64, b: u32) -> u64 {
    // SAFETY: as in `make`.
    let original: extern "system" fn(*mut u8, u64, u32) -> u64 =
        unsafe { std::mem::transmute(LAY_OUT.load(Ordering::Acquire)) };
    if let Some((t, _)) = TABLE.get()
        && ENTRY_ROOM_MADE.load(Ordering::Acquire)
        && !config.is_null()
    {
        // SAFETY: the configuration the caller copied to its own stack for this call.
        let at = unsafe { config.add(t.entries_at) }.cast::<u32>();
        // SAFETY: as above.
        let count = unsafe { at.read_unaligned() };
        match entries_for(count) {
            Some(entries) => {
                // SAFETY: as above.
                unsafe { at.write_unaligned(entries) };
                tracing::info!(title = count, entries, "title arenas: the entry pool is larger");
            }
            None => tracing::warn!(count, "title arenas: the entry pool keeps the title's count"),
        }
    }
    original(config, a, b)
}

/// The title's allocator found no room for `units`: a block of the
/// overflow, or 0.
extern "system" fn give(units: u64) -> u64 {
    let mut overflow = overflow();
    let given = overflow.as_mut().and_then(|o| Some((o.give(units as usize)?, o.used)));
    drop(overflow);
    match given {
        Some((at, used)) => {
            if OVERFLOW_MOST.fetch_max(used, Ordering::Relaxed) == 0 {
                tracing::warn!("title arenas: the constants heap is full, its overflow is in use (said once)");
            }
            at as u64
        }
        None => {
            if REFUSED.fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::error!(units, "title arenas: the constants heap and its overflow are full (said once)");
            }
            0
        }
    }
}

/// Jumped to from the allocator where it found no run of free units (the
/// result's address in rcx, the units in rdx, the stack on 16 bytes): with
/// a block of the overflow to the allocator's end, without one on as the
/// title had it, with the registers it still reads and the two instructions
/// the jump displaced.
#[unsafe(naked)]
unsafe extern "C" fn no_run() {
    core::arch::naked_asm!(
        "push rax",
        "push rcx",
        "push rdx",
        "push r9",
        "push r10",
        "push r11",
        "sub rsp, 32",
        "mov rcx, rdx",
        "call {give}",
        "add rsp, 32",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop rdx",
        "pop rcx",
        "test rax, rax",
        "jz 2f",
        "add rsp, 8",
        "jmp qword ptr [rip + {given}]",
        "2:",
        "pop rax",
        "mov r8d, -1",
        "mov r14d, r15d",
        "jmp qword ptr [rip + {on}]",
        give = sym give,
        given = sym GIVEN,
        on = sym NO_RUN_ON,
    )
}

/// In place of the constants heap's free.
extern "system" fn free(at: usize, bytes: usize, align: usize) -> u64 {
    if let Some((t, base)) = TABLE.get() {
        // SAFETY: the heap's first byte and its size, set before its first block.
        let (first, size): (usize, usize) = unsafe { (global(base + t.constants), global(base + t.constants + 8)) };
        if at.wrapping_sub(first) >= size {
            let ours = overflow().as_mut().is_some_and(|o| o.take_back(at, bytes.div_ceil(UNIT)));
            if !ours && STRANGERS.fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::warn!(
                    at = format_args!("{at:#x}"),
                    bytes,
                    "title arenas: a block of neither the constants heap nor its overflow is freed, left alone (said once)"
                );
            }
            return 0;
        }
    }
    // SAFETY: as in `make`.
    let original: extern "system" fn(usize, usize, usize) -> u64 =
        unsafe { std::mem::transmute(FREE.load(Ordering::Acquire)) };
    original(at, bytes, align)
}

/// Places the hooks on the arenas, if the build has them. Call before the
/// title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(t) = vectraseco_game::hooks::hooks(blake3_hex).and_then(|h| h.arenas) else {
        tracing::warn!("hook: none for this build (title arenas): they are the console's");
        return;
    };
    if TABLE.set((t, base)).is_err() {
        return;
    }
    GIVEN.store(base + t.given, Ordering::Release);
    NO_RUN_ON.store(base + t.no_run_on, Ordering::Release);
    // The free before the allocator, and the arenas last: without them no
    // block of the overflow exists and the pool keeps its count.
    // SAFETY (each): the table is for this exact image (its hash), mapped at
    // `base`; the bytes are compared before they are written, the hooks have
    // the functions' signatures (`no_run` is entered by a jump and leaves by
    // one), and no title code runs yet.
    let placed = unsafe {
        let detour = |f: vectraseco_game::hooks::Function, hook: usize, original| {
            vectraseco_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original)
        };
        detour(t.constants_free, free as *const () as usize, &FREE)
            .and_then(|()| {
                vectraseco_loader::replace(base + t.no_run.rva, t.no_run.entry, no_run as *const () as usize)
            })
            .and_then(|()| vectraseco_loader::patch(base + t.all_used.rva, t.all_used.old, t.all_used.new))
            .and_then(|()| detour(t.lay_out, lay_out as *const () as usize, &LAY_OUT))
            .and_then(|()| detour(t.make, make as *const () as usize, &MAKE))
    };
    if let Err(e) = placed {
        tracing::warn!("hook: title arenas not enlarged: {e}");
    }
    watch();
}

/// The entry pool's entries taken and its size.
///
/// # Safety
/// `pool` is 0 or the title's pool object, alive.
unsafe fn entries_taken(pool: usize, count_at: usize) -> Option<(u32, u32)> {
    if pool == 0 {
        return None;
    }
    // SAFETY: by the contract.
    let (taken, count): (usize, u32) = unsafe { (global(pool), global(pool + count_at)) };
    if taken == 0 || count == 0 || count > 0x1_FFFF {
        return None;
    }
    // Read while the title takes and frees: off by those in flight.
    // SAFETY: the title made `count` bytes there.
    let used = (0..count as usize).filter(|&i| unsafe { global::<u8>(taken + i) } & 1 != 0).count();
    Some((used as u32, count))
}

/// The constants heap's free units and all of them, once it is made.
fn constants_free(t: &Arenas, base: usize) -> Option<(u32, u32)> {
    // SAFETY: the title's globals; the bitmap's are set before `made`.
    let (made, bitmap, words): (u8, usize, u32) =
        unsafe { (global(base + t.constants_made), global(base + t.constants_bitmap), global(base + t.constants_words)) };
    if made == 0 || bitmap == 0 || words == 0 || words > 1 << 22 {
        return None;
    }
    // SAFETY: `words` words the title made once; it changes their bits with
    // locked instructions, beside which an atomic read may stand.
    let bitmap = unsafe { std::slice::from_raw_parts(bitmap as *const AtomicU32, words as usize) };
    Some((bitmap.iter().map(|w| w.load(Ordering::Relaxed).count_ones()).sum(), words * 32))
}

/// Says once a minute how near either store came to its end.
fn watch() {
    let spawned = std::thread::Builder::new().name("vseco title arenas".into()).spawn(|| {
        let Some((t, base)) = TABLE.get() else { return };
        let (mut entries, mut free) = (None::<(u32, u32)>, None::<(u32, u32)>);
        for second in 1u64.. {
            std::thread::sleep(Duration::from_secs(1));
            if vectraseco_hle::modules::lifecycle::title_ending() {
                return;
            }
            // SAFETY: the pool's global; its object lives as long as play.
            if let Some(now) = unsafe { entries_taken(global(base + t.entry_pool), t.count_at) } {
                entries = Some(entries.map_or(now, |most| most.max(now)));
            }
            if let Some(now) = constants_free(t, *base) {
                free = Some(free.map_or(now, |least| least.min(now)));
            }
            if second.is_multiple_of(60)
                && let (Some((taken, count)), Some((least, units))) = (entries.take(), free.take())
            {
                tracing::info!(
                    entries_taken = taken,
                    entries = count,
                    constants_free_kb = least as usize * UNIT / 1024,
                    constants_kb = units as usize * UNIT / 1024,
                    overflow_most_kb = OVERFLOW_MOST.load(Ordering::Relaxed) * UNIT / 1024,
                    refused = REFUSED.load(Ordering::Relaxed),
                    "title arenas: nearest to full in the last minute"
                );
            }
        }
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "title arenas: not watched, no thread");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: usize = 0x1000_0000;

    #[test]
    fn units_are_given_apart_and_taken_back_one_by_one() {
        let mut o = Units::new(AT, 8 * UNIT);
        let (a, b) = (o.give(2).unwrap(), o.give(3).unwrap());
        assert_eq!((a, b), (AT, AT + 2 * UNIT));
        assert_eq!(o.give(4), None, "three are left");
        assert!(o.take_back(a + UNIT, 1), "a part of a block");
        assert_eq!((o.give(4), o.used), (None, 4), "four free, no run of them");
        assert!(o.take_back(a, 5), "two blocks as one, one unit already free");
        assert_eq!(o.used, 0);
        assert_eq!(o.give(8), Some(AT), "found from the start");
        assert_eq!(o.give(0), None);
    }

    #[test]
    fn a_run_is_found_across_words_and_after_the_end() {
        let mut o = Units::new(AT, 200 * UNIT);
        assert_eq!(o.give(60), Some(AT));
        assert_eq!(o.give(10), Some(AT + 60 * UNIT));
        assert_eq!(o.give(130), Some(AT + 70 * UNIT));
        assert_eq!(o.give(1), None);
        assert!(o.take_back(AT + 5 * UNIT, 20));
        assert_eq!(o.give(21), None);
        assert_eq!(o.give(20), Some(AT + 5 * UNIT));
    }

    #[test]
    fn a_block_from_elsewhere_is_not_taken() {
        let mut o = Units::new(AT, 4 * UNIT);
        o.give(4).unwrap();
        for stranger in [0, AT - UNIT, AT + 4 * UNIT] {
            assert!(!o.take_back(stranger, 1));
        }
        assert!(o.take_back(AT + 2 * UNIT, 100), "past the end: only what is here");
        assert_eq!(o.used, 2);
    }

    #[test]
    fn the_pool_grows_only_into_the_room_made() {
        assert_eq!(entries_for(20_000), Some(80_000));
        assert_eq!(entries_for(0), None);
        assert_eq!(entries_for(10_000), None, "the growth is more than the room");
        assert_eq!(entries_for(80_000), None);
        assert_eq!(entries_for(u32::MAX), None);
    }

    #[test]
    fn only_a_size_is_raised() {
        assert_eq!(raised(47 * MIB, ENTRY_ROOM), Some(50 * MIB));
        assert_eq!(raised(47 * MIB - 5, ENTRY_ROOM), Some(50 * MIB), "rounded as the title does");
        assert_eq!(raised(0, ENTRY_ROOM), None);
        assert_eq!(raised(usize::MAX, ENTRY_ROOM), None);
    }

    /// The card numbers 48-byte entries from the buffer's start: the first
    /// arena's growth must not push any number into one bit more.
    #[test]
    fn moving_what_follows_keeps_the_entries_numbers_in_their_bits() {
        let bits = |mib: usize| usize::BITS - (mib * MIB / ENTRY).leading_zeros();
        let more = ENTRY_ROOM / MIB;
        // The regions' ends on the Series X: 27, 74 and 174 MiB.
        assert_eq!(bits(74), bits(74 + more));
        assert_eq!(bits(174), bits(174 + more));
    }

    /// Stands in for the allocator up to where it found no run: the stack
    /// on 16 bytes, the result's address in rcx, the units in rdx, values
    /// in the registers it reads afterwards.
    #[unsafe(naked)]
    unsafe extern "C" fn allocator(out: *mut [u64; 4], units: u64) {
        core::arch::naked_asm!(
            "push r15",
            "push r14",
            "push rbx",
            "mov r15d, 0x77",
            "mov r9d, 0x99",
            "mov eax, 0x55",
            "jmp {no_run}",
            no_run = sym no_run,
        )
    }

    #[unsafe(naked)]
    unsafe extern "C" fn allocator_given() {
        core::arch::naked_asm!(
            "mov [rcx], rax",
            "mov qword ptr [rcx + 8], 0",
            "pop rbx",
            "pop r14",
            "pop r15",
            "ret"
        )
    }

    #[unsafe(naked)]
    unsafe extern "C" fn allocator_on() {
        core::arch::naked_asm!(
            "mov [rcx], r8",
            "mov [rcx + 8], r14",
            "mov [rcx + 16], r9",
            "mov [rcx + 24], rax",
            "pop rbx",
            "pop r14",
            "pop r15",
            "ret"
        )
    }

    #[test]
    fn the_allocator_gets_a_block_or_goes_on_as_it_was() {
        GIVEN.store(allocator_given as *const () as usize, Ordering::Release);
        NO_RUN_ON.store(allocator_on as *const () as usize, Ordering::Release);
        *overflow() = Some(Units::new(AT, 4 * UNIT));
        let ask = |units| {
            let mut out = [1u64; 4];
            // SAFETY: the stand-in, with its result's room.
            unsafe { allocator(&mut out, units) };
            out
        };
        assert_eq!(ask(3)[..2], [AT as u64, 0]);
        // Full: the displaced instructions ran and the registers are kept.
        assert_eq!(ask(2), [0xFFFF_FFFF, 0x77, 0x99, 0x55]);
        assert_eq!(ask(1)[..2], [(AT + 3 * UNIT) as u64, 0]);
        *overflow() = None;
        assert_eq!(ask(1), [0xFFFF_FFFF, 0x77, 0x99, 0x55]);
    }

    #[test]
    fn the_full_heaps_jump_lands_on_the_hooked_place() {
        let t = vectraseco_game::hooks::hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93")
            .and_then(|h| h.arenas)
            .expect("the build's entry");
        assert_eq!(t.all_used.new[0], 0xEB);
        assert_eq!(t.all_used.rva + 2 + t.all_used.new[1] as usize, t.no_run.rva);
        assert_eq!(t.no_run.rva + t.no_run.entry.len(), t.no_run_on);
    }
}
