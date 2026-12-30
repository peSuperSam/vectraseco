//! The feed with no copy: the fed heap's card buffer lies in card memory the
//! CPU maps, and an announcement writes its bytes there itself.
//!
//! For AMD's driver on Windows, where the upload memory of the feed's copies
//! was already card memory (`crate::staging`): each byte crossed the bus into
//! one place of the card's and was copied to another there, and the queues
//! waited for that. Where the card has no such memory, or none is left, the
//! feed copies as before; so it does with the check (`VSECO_HEAP_CHECK=1`),
//! which follows the copies.
//!
//! **What the card may be reading.** On the console a CPU write is seen by
//! all GPU work that has not run, so the title itself keeps the bytes that
//! work still to run reads. The copies relied on that too: the copy queue
//! never waited for the lists sent before.
//!
//! **Order.** The last bytes written to an address must be the newest. A
//! thread reads title memory and writes the card's under the lock of the
//! address's block ([`BLOCK`]; of all the blocks it writes at once), so whoever comes last has read last, after
//! every announcement before it. The bytes have left the processor before the
//! lock is let go, so before the announcement returns, and so before any
//! submission the title makes after it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError, RwLock, RwLockReadGuard};

use super::{Event, REFUSED, count, outside, take};

/// Bytes of title memory under one lock, and how many locks there are: a
/// block's is the one of its number. The title announces some 12,000 ranges a
/// frame, neighbours from different threads, and most waits are those of draw
/// packets, four ranges of some 500 bytes together: with 4 KB under a lock six
/// threads took 2.3 times as long over them (`what_a_packets_locks_cost`).
/// Less than 1 KB makes the larger ranges dearer than it saves.
const BLOCK: usize = 1 << 10;
const LOCKS: usize = 4096;

/// The most blocks written at once, under all their locks and with one fence:
/// those of one aligned stretch. Its locks follow each other and are taken in
/// their order, so no two writers wait for each other.
const STRETCH: usize = 16;

/// The fed heap's card buffer as the CPU writes it.
pub(super) struct Direct {
    /// The heap's title range, `[start, end)`.
    start: usize,
    end: usize,
    /// Where the CPU writes the byte of `start`.
    card: usize,
    /// (On the heap: too large to be made on the stack of a title's thread.)
    locks: Box<[BlockLock]>,
    /// The ranges the card alone writes ([`super::cards_own`]).
    cards_own: CardsOwn,
}

/// A block's lock, on a line of memory of its own: a lock is two bytes, and
/// with 32 on a line, threads that wrote different blocks waited for the line.
#[repr(align(64))]
struct BlockLock(Mutex<()>);

/// Copies of [`CardsOwn`]'s ranges.
const COPIES: usize = 16;

/// The ranges the card alone writes, in copies with a lock each: a write
/// holds one copy for reading while it is under way. With one lock for all,
/// the title's threads passed its line of memory between them at each of the
/// frame's thousands of writes, twice; the ranges change once a frame.
struct CardsOwn([Copy; COPIES]);

/// A copy, on lines of memory of its own (the processor fetches them in twos).
#[repr(align(128))]
struct Copy(RwLock<Vec<(usize, usize)>>);

thread_local! {
    /// The copy this thread reads.
    static COPY: usize = {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        NEXT.fetch_add(1, Ordering::Relaxed) % COPIES
    };
}

impl CardsOwn {
    fn new(ranges: Vec<(usize, usize)>) -> CardsOwn {
        CardsOwn(std::array::from_fn(|_| Copy(RwLock::new(ranges.clone()))))
    }

    fn read(&self) -> RwLockReadGuard<'_, Vec<(usize, usize)>> {
        self.0[COPY.with(|&i| i)]
            .0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Each copy in turn: a write that began with the ranges before holds its
    /// copy, so none is under way when this returns.
    fn set(&self, ranges: &[(usize, usize)]) {
        for copy in &self.0 {
            let mut own = copy.0.write().unwrap_or_else(PoisonError::into_inner);
            own.clear();
            own.extend_from_slice(ranges);
        }
    }
}

/// The heap's, once it is made and for the run.
static DIRECT: OnceLock<Direct> = OnceLock::new();

pub(super) fn direct() -> Option<&'static Direct> {
    DIRECT.get()
}

/// The heap `[start, end)` is written at `card` from here on.
pub(super) fn begin(
    start: usize,
    end: usize,
    card: usize,
    cards_own: Vec<(usize, usize)>,
) -> &'static Direct {
    DIRECT.get_or_init(|| Direct::new(start, end, card, cards_own))
}

impl Direct {
    pub(super) fn new(
        start: usize,
        end: usize,
        card: usize,
        cards_own: Vec<(usize, usize)>,
    ) -> Direct {
        Direct {
            start,
            end,
            card,
            locks: (0..LOCKS).map(|_| BlockLock(Mutex::new(()))).collect(),
            cards_own: CardsOwn::new(cards_own),
        }
    }

    /// The card alone writes `ranges` from here on: no write into them is
    /// under way when this returns.
    pub(super) fn cards_own(&self, ranges: &[(usize, usize)]) {
        self.cards_own.set(ranges);
    }

    /// Title memory `[from, to)`, what of it lies in the heap and is not the
    /// card's own, goes to the card. No lock of the feed's is held.
    pub(super) fn write(&self, from: usize, to: usize, event: Event) {
        let (from, to) = (from.max(self.start), to.min(self.end));
        if from >= to {
            return;
        }
        let own = self.cards_own.read();
        let mut kept = 0;
        for (a, b) in outside(from, to, &own) {
            self.put(a, b);
            kept += b - a;
            count(2 * event as usize, 1);
            count(2 * event as usize + 1, (b - a) as u64);
        }
        if kept < to - from {
            count(REFUSED, 1);
            count(REFUSED + 1, (to - from - kept) as u64);
        }
    }

    /// The whole heap, at its making.
    pub(super) fn fill(&self) {
        self.put(self.start, self.end);
    }

    fn put(&self, from: usize, to: usize) {
        let mut at = from;
        while at < to {
            let first = at / BLOCK;
            let end = to.min((first / STRETCH + 1) * STRETCH * BLOCK);
            let mut held = [const { None }; STRETCH];
            for (block, held) in (first..end.div_ceil(BLOCK)).zip(&mut held) {
                *held = Some(
                    self.locks[block % LOCKS]
                        .0
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner),
                );
            }
            take(at, (self.card + (at - self.start)) as *mut u8, end - at);
            // Card memory is write-combined: sent out before the next writer
            // of the blocks may come.
            #[cfg(target_arch = "x86_64")]
            // SAFETY: a fence alone.
            unsafe {
                std::arch::x86_64::_mm_sfence();
            }
            drop(held);
            at = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    const HEAP: usize = 40 * BLOCK + 512;

    fn memory(byte: u8) -> usize {
        vec![byte; HEAP].leak().as_mut_ptr() as usize
    }

    fn bytes(at: usize) -> &'static [u8] {
        // SAFETY: `memory`'s, written by nobody while it is looked at.
        unsafe { std::slice::from_raw_parts(at as *const u8, HEAP) }
    }

    #[test]
    fn a_write_goes_where_it_is_cut_to_the_heap_and_not_into_the_cards_own() {
        let (title, card) = (memory(7), memory(0));
        let own = (title + BLOCK - 100, title + BLOCK + 100);
        let direct = Direct::new(title, title + HEAP, card, vec![own]);
        // From before the heap to past its end.
        direct.write(title - 4096, title + HEAP + 4096, Event::Layer);
        for (i, &b) in bytes(card).iter().enumerate() {
            let cards = (own.0..own.1).contains(&(title + i));
            assert_eq!(b, if cards { 0 } else { 7 }, "byte {i}");
        }
        // Outside it: nothing.
        direct.write(title - 4096, title, Event::Layer);
        direct.cards_own(&[]);
        direct.write(own.0 + 1, own.0 + 2, Event::Layer);
        assert_eq!(bytes(card)[BLOCK - 101..BLOCK - 97], [7, 0, 7, 0]);
        direct.fill();
        assert_eq!(bytes(card), bytes(title));
    }

    /// Many threads write the same words and announce ranges that overlap:
    /// at the end the card holds what title memory does.
    #[test]
    fn the_newest_bytes_stay_whoever_comes_last() {
        let (title, card) = (memory(0), memory(0));
        let direct = Direct::new(title, title + HEAP, card, Vec::new());
        // (Across the edge of two blocks, and not before the memory's start.)
        let first = (title + 256).next_multiple_of(BLOCK) - 256;
        const WORDS: usize = 64;
        let word = |i: usize| {
            // SAFETY: 8 bytes of `memory`'s on 8, only written as atomics here.
            unsafe { &*((first + 8 * i) as *const AtomicU64) }
        };
        let next = AtomicU64::new(1);
        for _ in 0..200 {
            let go = AtomicBool::new(false);
            std::thread::scope(|s| {
                for t in 0..8 {
                    let (direct, next, go, word) = (&direct, &next, &go, &word);
                    s.spawn(move || {
                        while !go.load(Ordering::Acquire) {
                            std::hint::spin_loop();
                        }
                        for i in 0..40 {
                            let at = (7 * t + 13 * i) % (WORDS - 8);
                            for k in at..at + 8 {
                                word(k).store(next.fetch_add(1, Ordering::Relaxed), Ordering::Release);
                            }
                            let from = first + 8 * at;
                            direct.write(from, from + 64, Event::Layer);
                        }
                    });
                }
                go.store(true, Ordering::Release);
            });
            assert_eq!(bytes(card), bytes(title));
        }
    }

    /// Every copy of the ranges changes, and the change waits for a write that
    /// holds any of them.
    #[test]
    fn a_change_of_the_cards_own_reaches_every_thread_and_waits_for_writes() {
        let own = CardsOwn::new(vec![(1, 2)]);
        own.set(&[(3, 4), (5, 6)]);
        for copy in &own.0 {
            assert_eq!(*copy.0.read().unwrap(), [(3, 4), (5, 6)]);
        }
        for held in &own.0 {
            let changed = AtomicBool::new(false);
            std::thread::scope(|s| {
                let write = held.0.read().unwrap();
                s.spawn(|| {
                    own.set(&[(7, 8)]);
                    changed.store(true, Ordering::Release);
                });
                std::thread::sleep(std::time::Duration::from_millis(5));
                assert!(!changed.load(Ordering::Acquire));
                drop(write);
            });
            assert!(changed.load(Ordering::Acquire));
        }
    }

    /// What asking for the card's own ranges costs a write, with one lock for
    /// all threads and with the copies.
    #[test]
    #[ignore = "a measurement"]
    fn what_the_cards_own_costs() {
        const ASKS: usize = 20_000;
        let ranges = vec![(1usize, 2usize), (3, 4)];
        let one = RwLock::new(ranges.clone());
        let copies = CardsOwn::new(ranges);
        for threads in [1, 4, 8, 12] {
            let each = |ask: &(dyn Fn() -> usize + Sync)| {
                let mut all: Vec<f64> = (0..21)
                    .map(|_| {
                        let spent = AtomicU64::new(0);
                        std::thread::scope(|s| {
                            for _ in 0..threads {
                                s.spawn(|| {
                                    let went = std::time::Instant::now();
                                    for _ in 0..ASKS {
                                        std::hint::black_box(ask());
                                    }
                                    let ns = went.elapsed().as_nanos() as u64;
                                    spent.fetch_add(ns, Ordering::Relaxed);
                                });
                            }
                        });
                        spent.load(Ordering::Relaxed) as f64 / (threads * ASKS) as f64
                    })
                    .collect();
                all.sort_by(f64::total_cmp);
                all[10]
            };
            // A write's copy while the ranges are held. (Never inlined: one
            // loop for all three, or its place in the code is what is measured.)
            #[inline(never)]
            fn write(n: usize) -> usize {
                (0..300).fold(n, |n, i| std::hint::black_box(n ^ i))
            }
            let none = each(&|| write(1));
            let before = each(&|| write(one.read().unwrap().len())) - none;
            let after = each(&|| write(copies.read().len())) - none;
            println!("{threads:2} threads: one lock {before:.1} ns, copies {after:.1} ns a write");
        }
    }

    /// What the blocks' size costs: a frame's announcements as the title makes them (some
    /// 12,000 of 1.6 KB on average, neighbours made by different threads) into card memory.
    #[test]
    #[ignore = "AMD card on Windows; a measurement"]
    fn what_a_block_costs() {
        let host = crate::host::host().unwrap();
        if !host.is_amd() || crate::host::on_wine() {
            return;
        }
        const SIZE: usize = 32 << 20;
        let title: &'static [u8] = vec![1u8; SIZE].leak();
        let fed = crate::shadow::Shadow::test_fed(title);
        let card = fed.fed_mapped().expect("card memory the CPU maps");
        let start = title.as_ptr() as usize;
        // Announcements in address order: 128 bytes to 6 KB.
        let (mut cuts, mut at, mut seed) = (Vec::new(), start, 1u32);
        while cuts.len() < 12_000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = (seed >> 16) as usize;
            let len = if r.is_multiple_of(4) {
                1024 + r % 5120
            } else {
                128 + r % 1600
            };
            cuts.push((at, at + len));
            at += len;
        }
        assert!(at < start + SIZE);
        let direct = Direct::new(start, start + SIZE, card, Vec::new());
        let locks: Vec<Mutex<()>> = (0..16384).map(|_| Mutex::new(())).collect();
        for threads in [1, 6, 12] {
            for (block, count) in [
                (0, 0),
                (64 << 10, 256),
                (16 << 10, 1024),
                (4096, 4096),
                (2048, 8192),
                (1024, 16384),
            ] {
                let (mut best, mut works) = (f64::MAX, Vec::new());
                for _ in 0..30 {
                    let (next, spent) = (AtomicUsize::new(0), AtomicU64::new(0));
                    let went = std::time::Instant::now();
                    std::thread::scope(|s| {
                        for _ in 0..threads {
                            s.spawn(|| {
                                let went = std::time::Instant::now();
                                while let Some(&(from, to)) =
                                    cuts.get(next.fetch_add(1, Ordering::Relaxed))
                                {
                                    if block == 0 {
                                        // As it is.
                                        direct.put(from, to);
                                        continue;
                                    }
                                    let mut at = from;
                                    while at < to {
                                        let n = at / block;
                                        let end = to.min((n + 1) * block);
                                        let _block = locks[n % count].lock().unwrap();
                                        take(at, (card + (at - start)) as *mut u8, end - at);
                                        // SAFETY: a fence alone.
                                        unsafe { std::arch::x86_64::_mm_sfence() };
                                        at = end;
                                    }
                                }
                                spent
                                    .fetch_add(went.elapsed().as_nanos() as u64, Ordering::Relaxed);
                            });
                        }
                    });
                    best = best.min(went.elapsed().as_secs_f64() * 1e3);
                    works.push(spent.load(Ordering::Relaxed) as f64 / 1e6);
                }
                works.sort_by(f64::total_cmp);
                println!(
                    "{threads:2} threads, {block:6} B: best {best:.2} ms, processor {:.2} ms (median)",
                    works[15]
                );
            }
        }
    }

    /// What a block's size and a lock's place cost a draw packet's announcements: three ranges
    /// and the 92 bytes behind them, packets side by side made by different threads, into card
    /// memory; and the larger ranges of the other announcements.
    #[test]
    #[ignore = "AMD card on Windows; a measurement"]
    fn what_a_packets_locks_cost() {
        let host = crate::host::host().unwrap();
        if !host.is_amd() || crate::host::on_wine() {
            return;
        }
        trait Lock: Sync {
            fn of(&self) -> &Mutex<()>;
        }
        impl Lock for Mutex<()> {
            fn of(&self) -> &Mutex<()> {
                self
            }
        }
        impl Lock for BlockLock {
            fn of(&self) -> &Mutex<()> {
                &self.0
            }
        }
        #[inline(never)]
        fn put<const B: usize, L: Lock>(locks: &[L], from: usize, to: usize, card: usize) {
            let mut at = from;
            while at < to {
                let first = at / B;
                let end = to.min((first / STRETCH + 1) * STRETCH * B);
                let mut held = [const { None }; STRETCH];
                for (block, held) in (first..end.div_ceil(B)).zip(&mut held) {
                    *held = Some(locks[block % LOCKS].of().lock().unwrap());
                }
                take(at, (card + (at - from)) as *mut u8, end - at);
                // SAFETY: a fence alone.
                unsafe { std::arch::x86_64::_mm_sfence() };
                drop(held);
                at = end;
            }
        }
        const SIZE: usize = 32 << 20;
        let title: &'static [u8] = vec![1u8; SIZE].leak();
        let fed = crate::shadow::Shadow::test_fed(title);
        let card = fed.fed_mapped().expect("card memory the CPU maps");
        let start = title.as_ptr() as usize;
        let near: Vec<Mutex<()>> = (0..LOCKS).map(|_| Mutex::new(())).collect();
        let apart: Vec<BlockLock> = (0..LOCKS).map(|_| BlockLock(Mutex::new(()))).collect();
        type Put<'a> = &'a (dyn Fn(usize, usize) + Sync);
        let to = |from: usize| card + (from - start);
        let ways: [(&str, Put); 5] = [
            ("4096 near", &|a, b| put::<4096, _>(&near, a, b, to(a))),
            ("4096 apart", &|a, b| put::<4096, _>(&apart, a, b, to(a))),
            ("2048 apart", &|a, b| put::<2048, _>(&apart, a, b, to(a))),
            ("1024 apart", &|a, b| put::<1024, _>(&apart, a, b, to(a))),
            ("512 apart", &|a, b| put::<512, _>(&apart, a, b, to(a))),
        ];
        for (what, sizes) in [
            ("packets", &[64usize, 256, 96, 92][..]),
            ("larger packets", &[256, 1024, 128, 92][..]),
            ("ranges of 1.6 KB", &[1600][..]),
            ("ranges of 16 KB", &[16 << 10][..]),
        ] {
            let each: usize = sizes.iter().sum();
            let packets = (SIZE / each).min(6000);
            for threads in [1, 6, 12] {
                for pause in [10, 40] {
                    let mut all = [const { Vec::new() }; 5];
                    for _ in 0..15 {
                        for ((_, put), all) in ways.iter().zip(&mut all) {
                            let (next, spent) = (AtomicUsize::new(0), AtomicU64::new(0));
                            std::thread::scope(|s| {
                                for _ in 0..threads {
                                    s.spawn(|| {
                                        let went = std::time::Instant::now();
                                        loop {
                                            let n = next.fetch_add(1, Ordering::Relaxed);
                                            if n >= packets {
                                                break;
                                            }
                                            let mut at = start + n * each;
                                            for &len in sizes {
                                                (0..pause).for_each(|_| std::hint::spin_loop());
                                                put(at, at + len);
                                                at += len;
                                            }
                                        }
                                        let ns = went.elapsed().as_nanos() as u64;
                                        spent.fetch_add(ns, Ordering::Relaxed);
                                    });
                                }
                            });
                            all.push(spent.load(Ordering::Relaxed) as f64 / 1e6);
                        }
                    }
                    let line: Vec<String> = ways
                        .iter()
                        .zip(&mut all)
                        .map(|((name, _), all)| {
                            all.sort_by(f64::total_cmp);
                            format!("{name} {:.2}", all[7])
                        })
                        .collect();
                    println!(
                        "{what}, {threads:2} threads, pause {pause}: {} ms",
                        line.join(", ")
                    );
                }
            }
        }
    }

    /// On the card: it reads what the CPU wrote in place, through the heap's
    /// buffer and through one placed on another line of its heap; and what a
    /// write costs, beside one into upload memory joined from plain memory.
    #[test]
    #[ignore = "AMD card on Windows; copies a few MB on it"]
    fn the_card_reads_what_was_written_in_place() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};

        let host = crate::host::host().unwrap();
        if !host.is_amd() || crate::host::on_wine() {
            return;
        }
        const SIZE: usize = 16 << 20;
        let title: &'static mut [u8] = vec![0u8; SIZE].leak();
        for (i, b) in title.iter_mut().enumerate() {
            *b = (i.wrapping_mul(2_654_435_761) >> 13) as u8;
        }
        let title: &'static [u8] = title;
        let fed = crate::shadow::Shadow::test_fed(title);
        let card = fed.fed_mapped().expect("card memory the CPU maps");
        let start = title.as_ptr() as usize;
        let direct = Direct::new(start, start + SIZE, card, Vec::new());
        let went = std::time::Instant::now();
        direct.fill();
        println!("16 MB in one piece: {:?}", went.elapsed());

        let other = fed.on_element(start as u64 + 4, 12).unwrap();
        let back = host
            .shared_buffer(crate::hostmem::Pool::Copies, 2 * SIZE as u64)
            .expect("a buffer in the PC's memory")
            .0;
        // SAFETY: plain D3D12 on live objects; the copies end before the read.
        unsafe {
            let queue: ID3D12CommandQueue = host
                .device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_COPY,
                    ..Default::default()
                })
                .unwrap();
            let memory: ID3D12CommandAllocator = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)
                .unwrap();
            let list: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &memory, None)
                .unwrap();
            list.CopyBufferRegion(&back, 0, &fed.buffer, 0, SIZE as u64);
            list.CopyBufferRegion(&back, SIZE as u64, &other.0, other.1, SIZE as u64 - 4);
            list.Close().unwrap();
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
            queue.Signal(&fence, 1).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            WaitForSingleObject(event, INFINITE);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).unwrap();
            let read = std::slice::from_raw_parts(data as *const u8, 2 * SIZE);
            assert!(read[..SIZE] == *title);
            assert!(read[SIZE..2 * SIZE - 4] == title[4..]);
        }

        for len in [64usize, 256, 1700, 4096, 65_536] {
            let times = (SIZE / len).min(10_000);
            let each = |put: &dyn Fn(usize)| {
                let went = std::time::Instant::now();
                for i in 0..times {
                    put((i * 7919) % (SIZE / len) * len);
                }
                went.elapsed().as_nanos() as usize / times
            };
            let in_place = each(&|at| direct.write(start + at, start + at + len, Event::Layer));
            let scratch = vec![0u8; SIZE].leak().as_mut_ptr() as usize;
            let twice = each(&|at| {
                take(start + at, (scratch + at) as *mut u8, len);
                // SAFETY: both `SIZE` bytes, apart.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        (scratch + at) as *const u8,
                        (card + at) as *mut u8,
                        len,
                    );
                }
            });
            println!("{len} bytes: {in_place} ns in place, {twice} ns through plain memory");
        }
    }
}
