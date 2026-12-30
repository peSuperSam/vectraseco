//! How long tile mappings hold the graphics queue (diagnostics builds).
//!
//! `crate::sparse` maps card memory into its buffers with
//! `UpdateTileMappings` on the graphics queue, between two submissions. No
//! list runs then, so no timestamp of a list's shows what it takes: the card
//! only looks idle. Here each group of such calls goes between two small lists of
//! our own ([`around`]), each with one timestamp, the second one's also
//! copying both out. The time between the two is what the queue was
//! held, and about what two lists cost with nothing between them, which
//! the ignored test below prints.
//!
//! Nothing waits for them: what has landed is read at the next call and at
//! the report ([`report`]). Each is counted in the frame its calls were sent
//! in. The card runs them up to some frames later, so a frame is judged by
//! the mappings sent in it and in the [`BEFORE`] frames before it, the slow
//! frames against the others.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// Pairs of lists: as many groups of calls may be on the queue unread.
const PAIRS: u64 = 256;
/// Frames before a frame whose mappings count for it too.
const BEFORE: usize = 2;
/// A hold this long gets a line of its own, in microseconds.
const LONG_US: f64 = 3_000.0;
/// Such lines between two reports.
const LONG_LINES: u32 = 8;

/// A group of calls sent and not read yet.
struct Sent {
    unmap: bool,
    tiles: u32,
    frame: u64,
}

/// A group of calls read.
#[derive(Clone, Copy)]
struct Hold {
    unmap: bool,
    tiles: u32,
    frame: u64,
    us: f64,
}

/// The lists and what they write.
struct Lists {
    _allocator: ID3D12CommandAllocator,
    _heap: ID3D12QueryHeap,
    _back: ID3D12Resource,
    /// Two for each pair: the one before the calls and the one behind them.
    lists: Vec<Option<ID3D12CommandList>>,
    /// `_back`, mapped: two ticks for each pair.
    ticks: *const u64,
    ticks_per_us: f64,
    /// Reaches a pair's number once it has run.
    fence: ID3D12Fence,
    /// The last pair's number.
    sent: u64,
    air: VecDeque<Sent>,
}

// SAFETY: D3D12 objects may be used from any thread, and the mapping lives
// as long as they do.
unsafe impl Send for Lists {}

#[derive(Default)]
struct State {
    lists: Option<Lists>,
    /// The lists could not be made: nothing is measured.
    failed: bool,
    /// The frame now, and the lengths of those ended since the last report
    /// but for the ones it kept, by number, in microseconds.
    frame: u64,
    frames: VecDeque<(u64, u32)>,
    holds: Vec<Hold>,
    /// Groups of calls with no pair free for them.
    missed: u32,
    long_lines: u32,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl Lists {
    fn new(queue: &ID3D12CommandQueue) -> windows::core::Result<Self> {
        let mut device: Option<ID3D12Device> = None;
        let readback = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: PAIRS * 16,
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
        let (mut heap, mut back) = (None::<ID3D12QueryHeap>, None::<ID3D12Resource>);
        let mut at = std::ptr::null_mut();
        // SAFETY: plain object creation; a read-back buffer may stay mapped;
        // each list is closed before the next one uses the allocator.
        unsafe {
            queue.GetDevice(&mut device)?;
            let device = device.ok_or_else(windows::core::Error::empty)?;
            device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: PAIRS as u32 * 2,
                    NodeMask: 0,
                },
                &mut heap,
            )?;
            device.CreateCommittedResource(
                &readback,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut back,
            )?;
            let heap = heap.ok_or_else(windows::core::Error::empty)?;
            let back = back.ok_or_else(windows::core::Error::empty)?;
            back.Map(0, None, Some(&mut at))?;
            let allocator: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let mut lists = Vec::with_capacity(PAIRS as usize * 2);
            for i in 0..PAIRS as u32 * 2 {
                let list: ID3D12GraphicsCommandList = device.CreateCommandList(
                    0,
                    D3D12_COMMAND_LIST_TYPE_DIRECT,
                    &allocator,
                    None,
                )?;
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i);
                if i % 2 == 1 {
                    list.ResolveQueryData(
                        &heap,
                        D3D12_QUERY_TYPE_TIMESTAMP,
                        i - 1,
                        2,
                        &back,
                        u64::from(i - 1) * 8,
                    );
                }
                list.Close()?;
                lists.push(Some(list.cast()?));
            }
            crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &readback, &back);
            Ok(Lists {
                _allocator: allocator,
                _heap: heap,
                _back: back,
                lists,
                ticks: at.cast(),
                ticks_per_us: queue.GetTimestampFrequency()? as f64 / 1e6,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                sent: 0,
                air: VecDeque::new(),
            })
        }
    }

    /// Where the pair `number` lies.
    fn pair(number: u64) -> usize {
        (number % PAIRS) as usize * 2
    }

    /// Takes the pairs that have run.
    fn landed(&mut self, holds: &mut Vec<Hold>) {
        // SAFETY: a fence of ours.
        let done = unsafe { self.fence.GetCompletedValue() };
        // A removed device's fence reads as the largest value: nothing ran.
        if done > self.sent {
            return;
        }
        while let Some(first) = (self.sent - self.air.len() as u64 + 1 <= done)
            .then(|| self.sent - self.air.len() as u64 + 1)
        {
            let Some(s) = self.air.pop_front() else {
                return;
            };
            let at = Self::pair(first);
            // SAFETY: inside the mapped buffer; the card has written both.
            let [from, to] = [at, at + 1].map(|i| unsafe { self.ticks.add(i).read_volatile() });
            holds.push(Hold {
                unmap: s.unmap,
                tiles: s.tiles,
                frame: s.frame,
                us: to.saturating_sub(from) as f64 / self.ticks_per_us,
            });
        }
    }
}

impl State {
    /// Takes what has run, with a line for each long hold.
    fn landed(&mut self) {
        let Some(lists) = self.lists.as_mut() else {
            return;
        };
        let from = self.holds.len();
        lists.landed(&mut self.holds);
        for h in self.holds[from..].iter().filter(|h| h.us >= LONG_US) {
            if self.long_lines < LONG_LINES {
                self.long_lines += 1;
                tracing::info!(
                    "tile mappings held the graphics queue {:.2} ms: {} of {} tiles, sent in frame {}, now frame {}",
                    h.us / 1e3,
                    if h.unmap { "unmapping" } else { "mapping" },
                    h.tiles,
                    h.frame,
                    self.frame,
                );
            }
        }
    }
}

/// Runs `send`, which puts tile mappings of `tiles` tiles on `queue`, the
/// graphics queue, between two timestamps. Under the submission lock.
pub(crate) fn around(queue: &ID3D12CommandQueue, unmap: bool, tiles: u32, send: impl FnOnce()) {
    let mut all = state();
    let s = all.get_or_insert_default();
    if s.lists.is_none() && !s.failed {
        match Lists::new(queue) {
            Ok(l) => s.lists = Some(l),
            Err(e) => {
                s.failed = true;
                tracing::warn!("the tile mappings' times cannot be taken ({e})");
            }
        }
    }
    s.landed();
    let frame = s.frame;
    let Some(l) = s.lists.as_mut() else {
        drop(all);
        return send();
    };
    if l.air.len() as u64 == PAIRS {
        s.missed += 1;
        drop(all);
        return send();
    }
    let number = l.sent + 1;
    let at = Lists::pair(number);
    // SAFETY: closed lists of ours, whose last run has ended (its pair was
    // taken above), on a queue of their type.
    unsafe { queue.ExecuteCommandLists(&l.lists[at..=at]) };
    send();
    // SAFETY: as above, and a fence of ours.
    let signalled = unsafe {
        queue.ExecuteCommandLists(&l.lists[at + 1..=at + 1]);
        queue.Signal(&l.fence, number)
    };
    if signalled.is_err() {
        // The device is gone: what is on the queue is never read.
        s.lists = None;
        s.failed = true;
        return;
    }
    l.sent = number;
    l.air.push_back(Sent {
        unmap,
        tiles,
        frame,
    });
}

/// A frame was presented, `us` after the one before.
pub(crate) fn presented(us: u32) {
    let mut all = state();
    let s = all.get_or_insert_default();
    s.frames.push_back((s.frame, us));
    s.frame += 1;
}

/// `sorted`'s value at `share` of its length.
fn at(sorted: &[f64], share: f64) -> f64 {
    sorted
        .get(((sorted.len().max(1) - 1) as f64 * share).round() as usize)
        .copied()
        .unwrap_or(0.0)
}

/// What the slow frames and the others had of mappings.
#[derive(Debug, PartialEq)]
struct Split {
    /// Frames, and the mean hold sent in each and the ones before it, in
    /// milliseconds: the slow ones, then the others.
    frames: [usize; 2],
    ms: [f64; 2],
    /// Slow frames whose hold is a third or more of what they took over the
    /// median.
    explained: usize,
}

/// Slow: half again the median or longer.
fn split(frames: &VecDeque<(u64, u32)>, holds: &[Hold]) -> Split {
    let mut held = std::collections::HashMap::<u64, f64>::new();
    for h in holds {
        *held.entry(h.frame).or_default() += h.us;
    }
    let mut times: Vec<f64> = frames.iter().map(|f| f64::from(f.1)).collect();
    times.sort_by(f64::total_cmp);
    let median = at(&times, 0.5);
    let mut s = Split {
        frames: [0; 2],
        ms: [0.0; 2],
        explained: 0,
    };
    for &(n, us) in frames {
        let us = f64::from(us);
        let sum: f64 = (n.saturating_sub(BEFORE as u64)..=n)
            .filter_map(|n| held.get(&n))
            .sum();
        let kind = usize::from(us < median * 1.5);
        s.frames[kind] += 1;
        s.ms[kind] += sum / 1e3;
        s.explained += usize::from(kind == 0 && sum * 3.0 >= us - median);
    }
    for k in 0..2 {
        s.ms[k] /= s.frames[k].max(1) as f64;
    }
    s
}

/// The line, of what was read since the last report.
pub(crate) fn report() {
    let mut all = state();
    let Some(s) = all.as_mut() else {
        return;
    };
    s.landed();
    s.long_lines = 0;
    // The last frames' mappings may still be on the queue: the next report's.
    let keep = s.lists.as_ref().map_or(s.frame, |l| {
        l.air.front().map_or(s.frame, |a| a.frame.min(s.frame))
    });
    let later = s.frames.partition_point(|f| f.0 < keep);
    let kept = s.frames.split_off(later);
    let frames = std::mem::replace(&mut s.frames, kept);
    // The holds of the frames before the first kept one count for it too.
    let holds = s.holds.clone();
    s.holds.retain(|h| h.frame + BEFORE as u64 >= keep);
    let missed = std::mem::take(&mut s.missed);
    drop(all);
    let (Some(first), Some(last)) = (frames.front(), frames.back()) else {
        return;
    };
    let own: Vec<Hold> = holds
        .iter()
        .filter(|h| (first.0..=last.0).contains(&h.frame))
        .copied()
        .collect();
    let n = frames.len() as f64;
    let mut us: Vec<f64> = own.iter().map(|h| h.us).collect();
    us.sort_by(f64::total_cmp);
    let of = |unmap: bool| {
        let (mut calls, mut tiles) = (0.0, 0.0);
        for h in own.iter().filter(|h| h.unmap == unmap) {
            calls += 1.0;
            tiles += f64::from(h.tiles);
        }
        (calls / n, tiles / n)
    };
    let ((maps, mapped), (unmaps, unmapped)) = (of(false), of(true));
    let split = split(&frames, &holds);
    tracing::info!(
        "tile mappings over {} frames: {maps:.2} maps of {mapped:.1} tiles and {unmaps:.2} unmaps of {unmapped:.1} a frame \
         held the graphics queue {:.3} ms a frame; each: median {:.0} us, 95th percentile {:.0}, longest {:.0}, {} over \
         1 ms ({missed} not timed); held ahead of a slow frame {:.3} ms ({} frames, {} explained by it), of another \
         {:.3} ms ({})",
        frames.len(),
        us.iter().sum::<f64>() / 1e3 / n,
        at(&us, 0.5),
        at(&us, 0.95),
        at(&us, 1.0),
        us.iter().filter(|&&u| u >= 1e3).count(),
        split.ms[0],
        split.frames[0],
        split.explained,
        split.ms[1],
        split.frames[1],
    );
}

/// What has been read since the last time, in microseconds.
#[cfg(test)]
pub(crate) fn taken() -> Vec<f64> {
    let mut all = state();
    let s = all.get_or_insert_default();
    s.landed();
    s.holds.drain(..).map(|h| h.us).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hold(frame: u64, us: f64) -> Hold {
        Hold {
            unmap: false,
            tiles: 1,
            frame,
            us,
        }
    }

    #[test]
    fn a_slow_frame_is_judged_by_its_mappings_and_the_ones_just_before() {
        let mut frames: VecDeque<(u64, u32)> = (10..20).map(|n| (n, 20_000)).collect();
        frames[5].1 = 40_000;
        frames[9].1 = 30_000;
        // Two frames before the first slow one; three before the second,
        // too far.
        let s = split(&frames, &[hold(13, 15_000.0), hold(16, 100.0)]);
        assert_eq!(s.frames, [2, 8]);
        assert_eq!(s.explained, 1);
        assert_eq!(s.ms[0], 7.5);
        // Frames 13 and 14 had the long one, 16 to 18 the short.
        assert!((s.ms[1] - (2.0 * 15.0 + 3.0 * 0.1) / 8.0).abs() < 1e-9);
    }

    #[test]
    fn even_frames_have_no_slow_one_and_nothing_divides_by_zero() {
        let frames: VecDeque<(u64, u32)> = (0..4).map(|n| (n, 20_000)).collect();
        let s = split(&frames, &[]);
        assert_eq!((s.frames, s.explained), ([0, 4], 0));
        assert_eq!(s.ms, [0.0, 0.0]);
        assert_eq!(split(&VecDeque::new(), &[]).frames, [0, 0]);
        assert_eq!(at(&[], 0.5), 0.0);
        assert_eq!(at(&[1.0, 2.0, 3.0], 1.0), 3.0);
    }

    /// More pairs than there are, so that lists run again: `cargo test
    /// --release -p vectraseco-gpu --features diagnostics
    /// pairs_with_nothing -- --ignored --nocapture`.
    #[test]
    #[ignore = "measures the card; run in release mode with --ignored --nocapture"]
    fn pairs_with_nothing_between_them_take_little() {
        let host = crate::host::host().expect("a card");
        let mut queue = None;
        host.tiles_send(false, |q| queue = Some(q.clone()));
        let queue = queue.expect("the graphics queue");
        let mut l = Lists::new(&queue).expect("the lists");
        let mut holds = Vec::new();
        for number in 1..=PAIRS * 3 {
            let at = Lists::pair(number);
            // SAFETY: closed lists that are not running: each is waited for.
            unsafe {
                queue.ExecuteCommandLists(&l.lists[at..=at]);
                queue.ExecuteCommandLists(&l.lists[at + 1..=at + 1]);
                queue.Signal(&l.fence, number).unwrap();
                while l.fence.GetCompletedValue() < number {
                    std::hint::spin_loop();
                }
            }
            l.sent = number;
            l.air.push_back(Sent {
                unmap: false,
                tiles: 0,
                frame: number,
            });
            l.landed(&mut holds);
        }
        assert_eq!(holds.len() as u64, PAIRS * 3);
        assert!(holds.iter().zip(1..).all(|(h, n)| h.frame == n));
        let mut us: Vec<f64> = holds.iter().map(|h| h.us).collect();
        us.sort_by(f64::total_cmp);
        println!(
            "nothing between: median {:.1} us, 95th percentile {:.1}, longest {:.1}",
            at(&us, 0.5),
            at(&us, 0.95),
            at(&us, 1.0)
        );
        assert!(at(&us, 0.5) < 1_000.0);
    }
}
