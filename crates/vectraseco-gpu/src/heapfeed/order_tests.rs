//! The order of the bytes when many threads announce at once: what the
//! copies leave on the card is what title memory holds, whoever's bytes
//! were taken first ([`super::later`]). The feed is one of the test's own,
//! its upload memory plain memory, and the card a second plain memory the
//! copies are carried out in.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4,
};

use super::{Event, Feed, Heap, Queued, announce, drain};
use crate::staging::{Made, Staging, Want};

const THREADS: usize = 16;
/// Each thread's own range, then the ranges they share, then the card's own.
const OWN: usize = 256 << 10;
const SHARED: usize = 128 << 10;
const PARTS: usize = 8;
const CARDS: usize = 64 << 10;
const HEAP: usize = THREADS * OWN + PARTS * SHARED + CARDS;
const CARDS_AT: usize = HEAP - CARDS;
const CARDS_BYTE: u8 = 0xE7;

/// Any resource: nothing reads or writes it, a copy only names one. None
/// without Windows' software adapter.
fn resource() -> Option<ID3D12Resource> {
    // SAFETY: plain creation of a device and a small buffer.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        let adapter: IDXGIAdapter = factory.EnumWarpAdapter().ok()?;
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).ok()?;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_UPLOAD,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 256,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        device?
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut buffer,
            )
            .ok()?;
        buffer
    }
}

/// xorshift.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
}

struct Rig {
    feed: Mutex<Feed>,
    buffer: ID3D12Resource,
    title: usize,
    card: usize,
    /// Sends go one after another, as the host's do.
    sending: Mutex<()>,
    sent: AtomicU64,
}

impl Rig {
    fn new(buffer: ID3D12Resource) -> Rig {
        let title = vec![0u8; HEAP].leak().as_mut_ptr() as usize;
        let card = vec![0u8; HEAP].leak();
        card[CARDS_AT..].fill(CARDS_BYTE);
        let mut feed = Feed::new(Staging::new("test", false, |_, _| ()));
        feed.heap = Some(Heap {
            start: title,
            end: title + HEAP,
            shadow: Arc::new(crate::shadow::Shadow::test_over(
                buffer.clone(),
                title as u64,
                HEAP as u64,
            )),
            direct: None,
        });
        feed.cards_own = vec![(title + CARDS_AT, title + HEAP)];
        Rig {
            feed: Mutex::new(feed),
            buffer,
            title,
            card: card.as_mut_ptr() as usize,
            sending: Mutex::new(()),
            sent: AtomicU64::new(0),
        }
    }

    fn make(&self, want: Want) -> Option<Made> {
        Some(want.test_make(self.buffer.clone()))
    }

    fn write(&self, at: usize, len: usize, byte: u8) {
        // SAFETY: inside the title memory, which lives for the run. Another
        // thread may read it meanwhile, as the title's own do.
        unsafe { std::ptr::write_bytes((self.title + at) as *mut u8, byte, len) };
    }

    fn say(&self, at: usize, len: usize) {
        announce(&self.feed, self.title + at, len, Event::WriteBack, |w| {
            self.make(w)
        });
    }

    /// A submission: its copies carried out on the card. `after` runs
    /// before the next one.
    fn send(&self, after: impl FnOnce()) {
        let _one = self.sending.lock().unwrap();
        // Nothing here has finished until its copies are carried out.
        let number = u64::MAX;
        if let Some((queued, _)) = drain(&self.feed, number, |w| self.make(w)) {
            let from = |q: &Queued| {
                let feed = self.feed.lock().unwrap();
                feed.staging.test_data(q.arena.unwrap()) as usize + q.offset as usize
            };
            for q in &queued {
                assert!((q.at + q.len) as usize <= HEAP);
                // SAFETY: a piece of an arena kept for the run, into the
                // card's memory, one send at a time.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        from(q) as *const u8,
                        (self.card + q.at as usize) as *mut u8,
                        q.len as usize,
                    );
                }
            }
            self.feed.lock().unwrap().staging.test_finished(number);
            self.sent.fetch_add(queued.len() as u64, Ordering::Relaxed);
        }
        after();
    }

    fn differing(&self, at: usize, len: usize) -> usize {
        // SAFETY: both live for the run; the caller has seen to it that
        // nobody writes there.
        let (title, card) = unsafe {
            (
                std::slice::from_raw_parts((self.title + at) as *const u8, len),
                std::slice::from_raw_parts((self.card + at) as *const u8, len),
            )
        };
        title.iter().zip(card).filter(|(a, b)| a != b).count()
    }
}

/// Small and large writes of [`THREADS`] threads for `time`: each into its
/// own range, checked behind a send, and into ranges shared with the
/// others, over each other's bytes; some reach into the card's own.
fn announcing(time: Duration) {
    let Some(buffer) = resource() else {
        eprintln!("no software adapter: skipped");
        return;
    };
    let rig = Rig::new(buffer);
    let parts: [Mutex<()>; PARTS] = Default::default();
    let end = Instant::now() + time;
    let stop = AtomicBool::new(false);
    let (said, wrong) = (AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|s| {
        for t in 0..THREADS {
            let (rig, parts, stop, said, wrong) = (&rig, &parts, &stop, &said, &wrong);
            s.spawn(move || {
                let mut dice = Dice(0x9E37_79B9_7F4A_7C15 ^ (t as u64 * 7919 + 1));
                while !stop.load(Ordering::Relaxed) {
                    if Instant::now() >= end {
                        stop.store(true, Ordering::Relaxed);
                    }
                    for _ in 0..40 {
                        said.fetch_add(1, Ordering::Relaxed);
                        let byte = dice.below(256) as u8;
                        let len = match dice.below(20) {
                            0 => 8192 + dice.below(60 << 10),
                            1..=4 => 1024 + dice.below(3000),
                            _ => 1 + dice.below(700),
                        };
                        if dice.below(3) == 0 {
                            let p = dice.below(PARTS);
                            let at = THREADS * OWN + p * SHARED + dice.below(SHARED - len);
                            let turn = parts[p].lock().unwrap();
                            rig.write(at, len, byte);
                            // Said in the order written, or in any.
                            if dice.below(2) == 0 {
                                rig.say(at, len);
                                drop(turn);
                            } else {
                                drop(turn);
                                rig.say(at, len);
                            }
                        } else if dice.below(50) == 0 {
                            rig.say(CARDS_AT - 100, 300);
                        } else {
                            let at = t * OWN + dice.below(OWN - len);
                            rig.write(at, len, byte);
                            rig.say(at, len);
                            if dice.below(12) == 0 {
                                rig.send(|| {
                                    if rig.differing(at, len) != 0 {
                                        wrong.fetch_add(1, Ordering::Relaxed);
                                    }
                                });
                            }
                        }
                    }
                }
            });
        }
    });
    rig.send(|| ());
    let left = rig.differing(0, CARDS_AT);
    // SAFETY: as in `differing`.
    let cards = unsafe { std::slice::from_raw_parts((rig.card + CARDS_AT) as *const u8, CARDS) };
    eprintln!(
        "{} announcements, {} copies",
        said.load(Ordering::Relaxed),
        rig.sent.load(Ordering::Relaxed)
    );
    assert_eq!(
        wrong.load(Ordering::Relaxed),
        0,
        "sends that missed bytes announced before them"
    );
    assert_eq!(
        left, 0,
        "bytes of the card that differ from title memory at the end"
    );
    assert!(
        cards.iter().all(|&b| b == CARDS_BYTE),
        "the card's own bytes were written"
    );
}

#[test]
fn copies_hold_the_last_bytes_whoever_takes_them_first() {
    announcing(Duration::from_millis(1500));
}

/// The same for longer, for a change to the feed.
#[test]
#[ignore = "manual: 40 seconds on every processor"]
fn copies_hold_the_last_bytes_for_long() {
    announcing(Duration::from_secs(40));
}
