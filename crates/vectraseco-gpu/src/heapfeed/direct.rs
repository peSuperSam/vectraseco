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
//! address's block ([`BLOCK`]), so whoever comes last has read last, after
//! every announcement before it. The bytes have left the processor before the
//! lock is let go, so before the announcement returns, and so before any
//! submission the title makes after it.

use std::sync::{Mutex, OnceLock, PoisonError, RwLock};

use super::{Event, REFUSED, count, outside, take};

/// Bytes of title memory under one lock, and how many locks there are: a
/// block's is the one of its number.
const BLOCK: usize = 64 << 10;
const LOCKS: usize = 256;

/// The fed heap's card buffer as the CPU writes it.
pub(super) struct Direct {
    /// The heap's title range, `[start, end)`.
    start: usize,
    end: usize,
    /// Where the CPU writes the byte of `start`.
    card: usize,
    locks: [Mutex<()>; LOCKS],
    /// The ranges the card alone writes ([`super::cards_own`]), held for
    /// reading while a write is under way.
    cards_own: RwLock<Vec<(usize, usize)>>,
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
    pub(super) const fn new(
        start: usize,
        end: usize,
        card: usize,
        cards_own: Vec<(usize, usize)>,
    ) -> Direct {
        Direct {
            start,
            end,
            card,
            locks: [const { Mutex::new(()) }; LOCKS],
            cards_own: RwLock::new(cards_own),
        }
    }

    /// The card alone writes `ranges` from here on: no write into them is
    /// under way when this returns.
    pub(super) fn cards_own(&self, ranges: Vec<(usize, usize)>) {
        *self
            .cards_own
            .write()
            .unwrap_or_else(PoisonError::into_inner) = ranges;
    }

    /// Title memory `[from, to)`, what of it lies in the heap and is not the
    /// card's own, goes to the card. No lock of the feed's is held.
    pub(super) fn write(&self, from: usize, to: usize, event: Event) {
        let (from, to) = (from.max(self.start), to.min(self.end));
        if from >= to {
            return;
        }
        let own = self
            .cards_own
            .read()
            .unwrap_or_else(PoisonError::into_inner);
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
            let block = at / BLOCK;
            let end = to.min((block + 1) * BLOCK);
            let _block = self.locks[block % LOCKS]
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            take(at, (self.card + (at - self.start)) as *mut u8, end - at);
            // Card memory is write-combined: sent out before the next writer
            // of the block may come.
            #[cfg(target_arch = "x86_64")]
            // SAFETY: a fence alone.
            unsafe {
                std::arch::x86_64::_mm_sfence();
            }
            at = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    const HEAP: usize = 3 * BLOCK + 512;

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
        direct.cards_own(Vec::new());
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
        // (Across the edge of two blocks.)
        let first = title.next_multiple_of(BLOCK) - 256;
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
