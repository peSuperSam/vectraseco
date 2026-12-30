use super::*;

/// A list of ours sent ahead of a submission, open, and the lease of the
/// allocator it records from (`crate::allocators`).
pub(super) type Small = (crate::allocators::Lease, ID3D12GraphicsCommandList);

/// The graphics queue's lists of the layer's sends ([`Host::small_list`]:
/// readback objects' bytes up to their copies, [`Host::small_send`]; the
/// texture events' uploads; title lists' waits
/// recorded anew), each with the submission it went in, the lease of the
/// allocator it was recorded from and the copies it names, held until that
/// submission has finished ([`FINISHED`]); then the lease goes back and the
/// list is used again.
pub(super) type SmallList = (
    u64,
    Option<crate::allocators::Lease>,
    ID3D12GraphicsCommandList,
    Vec<std::sync::Arc<crate::shadow::Shadow>>,
);
pub(super) static SMALL_LISTS: Mutex<Vec<SmallList>> = Mutex::new(Vec::new());
pub(super) static SMALL_COMPUTE_LISTS: Mutex<Vec<SmallList>> = Mutex::new(Vec::new());

/// Lists of [`SMALL_LISTS`] whose submission has finished, opened again ahead
/// of their next use ([`Host::small_ahead`]): opening one took the thread that
/// sends a frame 0.15 to 0.30 ms a frame, with the card waiting for it.
static SMALL_READY: Mutex<Vec<Small>> = Mutex::new(Vec::new());
const SMALL_READY_MOST: usize = 4;

/// The copy queue's lists ([`Host::copy_send`]), each with the submission
/// it went ahead of and the lease of the allocator it was recorded from:
/// given back, and the list used again, once that submission has finished
/// ([`FINISHED`]), which its queue ran behind the list's copies.
pub(super) type CopyList = (
    u64,
    Option<crate::allocators::Lease>,
    ID3D12GraphicsCommandList,
);
pub(super) static COPY_LISTS: Mutex<Vec<CopyList>> = Mutex::new(Vec::new());

/// Keeps `small`, closed and sent ahead of submission `number`, with the
/// copies it names ([`SMALL_LISTS`]).
pub(super) fn keep_small(number: u64, small: Small, held: Vec<std::sync::Arc<crate::shadow::Shadow>>) {
    keep_small_for(false, number, small, held);
}

pub(super) fn keep_small_for(
    compute: bool,
    number: u64,
    (lease, list): Small,
    held: Vec<std::sync::Arc<crate::shadow::Shadow>>,
) {
    lease.closed();
    let pool = if compute {
        &SMALL_COMPUTE_LISTS
    } else {
        &SMALL_LISTS
    };
    pool.lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((number, Some(lease), list, held));
}

/// Keeps `copy`, closed and sent ahead of submission `number` on the copy
/// queue ([`COPY_LISTS`]).
pub(super) fn keep_copy(number: u64, (lease, list): Small) {
    lease.closed();
    COPY_LISTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((number, Some(lease), list));
}

/// Copies were sent to the copy queue ([`Host::copy_send`]) that its fence
/// is not yet signalled behind: signalled where the next host submission's
/// queue goes behind them ([`Host::behind_copies`]).
pub(super) static COPIES_UNSIGNALLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Since the last frame line: host submissions whose queue was to go behind
/// copies of the copy queue it was not behind yet ([`Host::behind_copies`]),
/// and of them those for which the copy queue had not reached them (a wait
/// was put on the queue).
pub(super) static COPY_WAITS: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Since the last frame line: per [`CopyClass`], the copies the copy queue
/// was sent and their bytes; then its lists (each an `ExecuteCommandLists`
/// call of its own) and its fence signals.
pub(super) static COPY_COUNTS: [std::sync::atomic::AtomicU64; 2 * COPY_CLASSES + 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2 * COPY_CLASSES + 2];
pub(super) const COPY_LIST_COUNT: usize = 2 * COPY_CLASSES;
pub(super) const COPY_SIGNAL_COUNT: usize = 2 * COPY_CLASSES + 1;

/// What a copy on the copy queue carries (for the counts only).
#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum CopyClass {
    /// The fed graphics heap (`crate::heapfeed`).
    Heap = 0,
    /// A buffer object's bytes (`crate::bufobj`, `crate::shadow::owned_sends`).
    Object = 1,
    /// A taken buffer's bytes (`crate::wcheap`, `crate::shadow::owned_sends`).
    Taken = 2,
    /// Pieces' bytes (`crate::pieces`, [`Host::pieces_send`]).
    Pieces = 3,
}

/// How many [`CopyClass`]es there are.
pub(super) const COPY_CLASSES: usize = 4;

/// A copy the copy queue makes ([`Host::copy_send`]): `len` bytes from
/// `offset` of upload buffer `from` to offset `at` of buffer `to` in the
/// card's memory.
pub(crate) struct CopyUp {
    pub(crate) class: CopyClass,
    pub(crate) to: ID3D12Resource,
    pub(crate) from: ID3D12Resource,
    pub(crate) offset: u64,
    pub(crate) at: u64,
    pub(crate) len: u64,
}

/// Disjoint ranges `[from, to)` of one buffer by their start, those that
/// touch joined.
/// Borrowed equivalent of [`CopyUp`] so callers can submit without cloning
/// `ID3D12Resource` COM pointers per copy.
pub(crate) struct CopyRef<'a> {
    pub(crate) class: CopyClass,
    pub(crate) to: &'a ID3D12Resource,
    pub(crate) from: &'a ID3D12Resource,
    pub(crate) offset: u64,
    pub(crate) at: u64,
    pub(crate) len: u64,
}

#[derive(Default)]
pub(super) struct Spans(pub(super) std::collections::BTreeMap<u64, u64>);

impl Spans {
    /// Add the bytes only if later writes do not already cover all of them.
    /// Reuse the predecessor found by the coverage check. A touching range
    /// on the left can usually grow in place.
    pub(super) fn add_if_uncovered(&mut self, from: u64, mut to: u64, scratch: &mut Vec<u64>) -> bool {
        use std::ops::Bound::{Excluded, Included};

        let mut extended = None;
        if let Some((&left, end)) = self.0.range_mut(..=from).next_back() {
            if *end >= to {
                return false;
            }
            if *end >= from {
                *end = to;
                extended = Some(left);
            }
        }
        // The predecessor already accounts for a key at `from`. Existing
        // spans never touch, so absorbing a successor cannot reach another.
        scratch.clear();
        scratch.extend(
            self.0
                .range((Excluded(from), Included(to)))
                .map(|(&a, _)| a),
        );
        if extended.is_some() && scratch.is_empty() {
            return true;
        }
        for &a in scratch.iter() {
            to = to.max(self.0.remove(&a).unwrap());
        }
        self.0.insert(extended.unwrap_or(from), to);
        true
    }

    /// A conflicting write starts a new run. Leave this run untouched on
    /// failure. Otherwise only the two immediate neighbours can touch.
    pub(super) fn try_add_disjoint(&mut self, from: u64, mut to: u64) -> bool {
        let start = match self.0.range(..to).next_back() {
            Some((_, &end)) if end > from => return false,
            Some((&left, &end)) if end == from => left,
            _ => from,
        };
        if let Some(right) = self.0.remove(&to) {
            to = right;
        }
        self.0.insert(start, to);
        true
    }
}

// Keep the straightforward, independent operations for the reference planner.
#[cfg(test)]
impl Spans {
    /// Whether one range holds all of `[from, to)`.
    pub(super) fn covers(&self, from: u64, to: u64) -> bool {
        self.0
            .range(..=from)
            .next_back()
            .is_some_and(|(_, &end)| end >= to)
    }

    /// Whether a range shares a byte with `[from, to)`.
    pub(super) fn meets(&self, from: u64, to: u64) -> bool {
        self.0
            .range(..to)
            .next_back()
            .is_some_and(|(_, &end)| end > from)
    }

    pub(super) fn add(&mut self, mut from: u64, mut to: u64, scratch: &mut Vec<u64>) {
        if let Some((&a, &b)) = self.0.range(..=from).next_back()
            && b >= from
        {
            from = a;
            to = to.max(b);
        }
        scratch.clear();
        scratch.extend(self.0.range(from..=to).map(|(&a, _)| a));
        for &a in scratch.iter() {
            if let Some(b) = self.0.remove(&a) {
                to = to.max(b);
            }
        }
        self.0.insert(from, to);
    }
}

/// The copies `copies` in the order they were taken, as the copy
/// queue's runs: indices into `copies`, in order. The same bytes are the
/// same offsets of the same buffer (the destinations are buffers of their
/// own: no two alias). A copy all of whose bytes later copies write is left
/// out (those hold later bytes); a copy that writes a byte an earlier copy
/// of the run writes begins the next run, which the queue runs after it.
pub(super) fn copy_runs(copies: &[CopyRef<'_>]) -> Vec<Vec<usize>> {
    copy_runs_core(copies.len(), |i| {
        let c = &copies[i];
        (c.to.as_raw() as usize, c.at, c.len)
    })
}

#[derive(Default)]
pub(super) struct GenSpans {
    pub(super) gen_id: u32,
    pub(super) spans: Spans,
}

// Adapted from CNF-Larp (72dadfb). Prove that each destination is written
// in ascending, disjoint spans. Different buffers may be interleaved.
// Bound the scan's per-item work and keep the existing planner for all
// other cases, including empty and overflowing spans.
pub(super) fn ordered_copies(items: &[(usize, u64, u64, u32)]) -> bool {
    let mut ends = [(0usize, 0u64); 8];
    let mut used = 0;
    for &(id, at, end, _) in items {
        if end <= at || end == u64::MAX {
            return false;
        }
        if let Some((_, last)) = ends[..used].iter_mut().find(|(key, _)| *key == id) {
            if at < *last {
                return false;
            }
            *last = end;
        } else {
            if used == ends.len() {
                return false;
            }
            ends[used] = (id, end);
            used += 1;
        }
    }
    true
}

pub(super) fn copy_runs_core(n: usize, get: impl Fn(usize) -> (usize, u64, u64)) -> Vec<Vec<usize>> {
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![vec![0]];
    }
    thread_local! {
        static COPY_RUNS_SCRATCH: std::cell::RefCell<(
            Vec<(usize, u64, u64, u32)>,
            Vec<u8>,
            Spans,
            FastMap<usize, GenSpans>,
            Vec<u64>,
            u32,
        )> = std::cell::RefCell::new((
            Vec::new(),
            Vec::new(),
            Spans::default(),
            FastMap::default(),
            Vec::new(),
            0,
        ));
    }
    COPY_RUNS_SCRATCH.with(|cell| {
        let (items, state, cluster_spans, run_map, scratch, gen_ctr) = &mut *cell.borrow_mut();
        items.clear();
        if items.capacity() < n {
            items.reserve(n - items.capacity());
        }
        let mut any_zero = false;
        for i in 0..n {
            let (to, at, len) = get(i);
            if len == 0 {
                any_zero = true;
            }
            items.push((to, at, at.saturating_add(len), i as u32));
        }
        if n >= 16 && ordered_copies(items) {
            return vec![(0..n).collect()];
        }
        // Sort by (buffer, start offset) so overlapping intervals on the same
        // buffer are contiguous connected components.
        items.sort_unstable_by_key(|&(to, at, _, _)| (to, at));

        // 0 = dropped (covered by later copies), 1 = kept & disjoint, 2 = kept & clustered.
        state.clear();
        state.resize(n, 1);
        let mut any_clustered = false;
        let mut kept_count = n;

        let mut start = 0usize;
        while start < n {
            let to = items[start].0;
            let mut max_end = items[start].2;
            let mut end = start + 1;
            while end < n && items[end].0 == to {
                let cur_at = items[end].1;
                if cur_at < max_end || (any_zero && cur_at <= max_end) {
                    if items[end].2 > max_end {
                        max_end = items[end].2;
                    }
                    end += 1;
                } else {
                    break;
                }
            }
            let clen = end - start;
            if clen == 1 {
                // Singleton: cannot be covered by or conflict with any other copy.
            } else if clen == 2 && !any_zero {
                let mut a = items[start];
                let mut b = items[start + 1];
                if a.3 > b.3 {
                    std::mem::swap(&mut a, &mut b);
                }
                // `a` is earlier than `b`.
                if b.1 <= a.1 && b.2 >= a.2 {
                    state[a.3 as usize] = 0;
                    kept_count -= 1;
                    // `b` is now alone in this component; stays `1` (disjoint).
                } else {
                    state[a.3 as usize] = 2;
                    state[b.3 as usize] = 2;
                    any_clustered = true;
                }
            } else if !any_zero
                && items[start].1 == items[end - 1].1
                && max_end != u64::MAX
                && items[start..end].iter().all(|item| item.2 == max_end)
            {
                // Sorted starts agree at both ends, and every write ends at
                // max_end. Only the last input write survives. The sort is
                // unstable, so take the greatest original index explicitly.
                let mut last = 0;
                for &(_, _, _, idx) in &items[start..end] {
                    state[idx as usize] = 0;
                    last = last.max(idx as usize);
                }
                state[last] = 1;
                kept_count -= clen - 1;
            } else {
                let cluster = &mut items[start..end];
                cluster.sort_unstable_by_key(|c| std::cmp::Reverse(c.3));
                cluster_spans.0.clear();
                let mut survivors = 0usize;
                let mut last_survivor = 0usize;
                for &(_, at, end_at, idx) in cluster.iter() {
                    if cluster_spans.add_if_uncovered(at, end_at, scratch) {
                        survivors += 1;
                        last_survivor = idx as usize;
                    } else {
                        state[idx as usize] = 0;
                        kept_count -= 1;
                    }
                }
                if survivors >= 2 {
                    for &(_, _, _, idx) in cluster.iter() {
                        if state[idx as usize] != 0 {
                            state[idx as usize] = 2;
                        }
                    }
                    any_clustered = true;
                } else if survivors == 1 {
                    // Only one copy survived in this component: disjoint in pass 2.
                    state[last_survivor] = 1;
                }
            }
            start = end;
        }

        if kept_count == 0 {
            return Vec::new();
        }
        if !any_clustered {
            let mut only = Vec::with_capacity(kept_count);
            for (i, &st) in state.iter().enumerate() {
                if st != 0 {
                    only.push(i);
                }
            }
            return vec![only];
        }

        // General pass 2: only clustered copies (`state == 2`) touch `run_map`.
        // Generation tagging avoids freeing `BTreeMap`s on every run split.
        *gen_ctr = gen_ctr.wrapping_add(1);
        if *gen_ctr == 0 {
            run_map.clear();
            *gen_ctr = 1;
        }
        // At least one copy survived pass 1.
        let mut runs = vec![Vec::new()];
        for i in 0..n {
            let st = state[i];
            if st == 0 {
                continue;
            }
            if st == 2 {
                let (to, at, len) = get(i);
                let end_at = at.saturating_add(len);
                let entry = run_map.entry(to).or_default();
                if entry.gen_id != *gen_ctr {
                    entry.spans.0.clear();
                    entry.gen_id = *gen_ctr;
                }
                if !entry.spans.try_add_disjoint(at, end_at) {
                    runs.push(Vec::new());
                    *gen_ctr = gen_ctr.wrapping_add(1);
                    if *gen_ctr == 0 {
                        run_map.clear();
                        *gen_ctr = 1;
                    }
                    let first = run_map.entry(to).or_default();
                    first.gen_id = *gen_ctr;
                    first.spans.0.clear();
                    first.spans.0.insert(at, end_at);
                }
            }
            runs.last_mut().unwrap().push(i);
        }
        if run_map
            .capacity()
            .saturating_mul(std::mem::size_of::<(usize, GenSpans)>())
            > KEEP_BYTES
        {
            run_map.clear();
            run_map.shrink_to_fit();
        }
        runs
    })
}

/// The report's line of the copy queue, per frame: copies and
/// megabytes by [`CopyClass`], lists and fence signals, and the host
/// submissions put behind it ([`Host::behind_copies`]) with those it had
/// not reached. Said only when there is something to say.
pub(crate) fn copy_line(frames: f64) {
    let c: [u64; 2 * COPY_CLASSES + 2] =
        std::array::from_fn(|i| COPY_COUNTS[i].swap(0, Ordering::Relaxed));
    let waits = COPY_WAITS.each_ref().map(|c| c.swap(0, Ordering::Relaxed));
    crate::record_stats::report(frames, &c[..2 * COPY_CLASSES]);
    let skips = take_early_skips();
    if c.iter().all(|&v| v == 0) && waits == [0, 0] && skips == [0, 0] {
        return;
    }
    let n = |v: u64| v as f64 / frames;
    let mb = |v: u64| v as f64 / 1e6 / frames;
    let class = |k: CopyClass| (n(c[2 * k as usize]), mb(c[2 * k as usize + 1]));
    let [h, o, t, w] = [
        CopyClass::Heap,
        CopyClass::Object,
        CopyClass::Taken,
        CopyClass::Pieces,
    ]
    .map(class);
    // With `VSECO_CARD_TIMES` an INFO line: what the copy queue carries over the bus each frame.
    macro_rules! copy_say {
        ($($t:tt)*) => {
            if crate::cardzones::times() { tracing::info!($($t)*) } else { tracing::debug!($($t)*) }
        };
    }
    copy_say!(
        "the copy queue per frame: copies sent (MB) of the fed graphics heap {:.1} ({:.2}), of buffer objects {:.1} \
         ({:.2}), of taken buffers {:.1} ({:.2}), of pieces {:.1} ({:.2}); {:.1} lists, {:.1} fence \
         signals; host submissions put behind it {:.1}, of them {:.1} it had not reached; early feed skipped: busy {:.2}, live {:.2}",
        h.0,
        h.1,
        o.0,
        o.1,
        t.0,
        t.1,
        w.0,
        w.1,
        n(c[COPY_LIST_COUNT]),
        n(c[COPY_SIGNAL_COUNT]),
        n(waits[0]),
        n(waits[1]),
        n(skips[0]),
        n(skips[1]),
    );
}

impl Host {
    /// A list for the sends ahead of a submission ([`Host::small_send`]
    /// and the others), open on one of this thread's allocators: one whose
    /// submission has finished, or a new one. [`keep_small`] keeps it once
    /// it is closed and sent.
    pub(super) fn small_list(&self) -> Option<Small> {
        self.small_list_for(false)
    }

    pub(super) fn small_list_for(&self, compute: bool) -> Option<Small> {
        let kind = crate::queues::allocator_kind(compute);
        let is_compute = kind == crate::allocators::COMPUTE;
        if !is_compute {
            let ready = SMALL_READY.lock().unwrap_or_else(|e| e.into_inner()).pop();
            if ready.is_some() {
                return ready;
            }
        }
        let finished = FINISHED.load(Ordering::Acquire);
        let kept = {
            let pool_lock = if is_compute {
                &SMALL_COMPUTE_LISTS
            } else {
                &SMALL_LISTS
            };
            let mut pool = pool_lock.lock().unwrap_or_else(|e| e.into_inner());
            // Those whose submission has finished give their allocators back.
            for (_, lease, ..) in pool.iter_mut().filter(|(n, ..)| *n <= finished) {
                *lease = None;
            }
            pool.iter()
                .position(|(n, ..)| *n <= finished)
                .map(|i| pool.swap_remove(i).2)
        };
        let list = match kept {
            Some(list) => list,
            None => self.closed_list(kind)?,
        };
        match crate::submitzones::host(|| crate::allocators::open(kind, &list)) {
            Ok(lease) => Some((lease, list)),
            Err(e) => {
                tracing::warn!(error = %e, "submissions: a list sent ahead of one did not open");
                None
            }
        }
    }

    /// Opens small lists of the graphics queue ahead of their use, up to
    /// [`SMALL_READY_MOST`], from those whose submission has finished: by the
    /// thread that resets landed lists, which nobody waits for. None is made
    /// here, so there are as many as the sends made.
    pub(super) fn small_ahead(&self) {
        let ready = || SMALL_READY.lock().unwrap_or_else(|e| e.into_inner());
        let room = SMALL_READY_MOST.saturating_sub(ready().len());
        if room == 0 {
            return;
        }
        let finished = FINISHED.load(Ordering::Acquire);
        let mut leases = Vec::new();
        let mut lists = Vec::new();
        {
            let mut pool = SMALL_LISTS.lock().unwrap_or_else(|e| e.into_inner());
            leases.extend(
                pool.iter_mut()
                    .filter(|(n, ..)| *n <= finished)
                    .filter_map(|(_, lease, ..)| lease.take()),
            );
            while lists.len() < room
                && let Some(i) = pool.iter().position(|(n, ..)| *n <= finished)
            {
                lists.push(pool.swap_remove(i));
            }
        }
        // (Their allocators are reset here, with the pool let go.)
        drop(leases);
        for (_, _, list, held) in lists {
            drop(held);
            match crate::submitzones::host(|| {
                crate::allocators::open_ahead(crate::allocators::DIRECT, &list)
            }) {
                Ok(lease) => ready().push((lease, list)),
                Err(e) => {
                    tracing::warn!(error = %e, "submissions: a list to be sent ahead of one did not open");
                    return;
                }
            }
        }
    }

    /// A list of ours with the title's wait for earlier work as
    /// `crate::barriers::sync_wait` records it, for a title list submitted
    /// again with no reset since ([`Repeat`]): one of the small lists, kept
    /// until submission `number` has finished, so that no list is sent
    /// again while it may be on the card. `None` where no list could be
    /// had, the wait not be recorded or the list not be closed.
    pub(super) fn sync_list(&self, queue: usize, number: u64) -> Option<ID3D12CommandList> {
        let compute = queue == crate::queues::COMPUTE && crate::queues::async_compute();
        let (lease, list) = self.small_list_for(compute)?;
        crate::cardzones::layer(
            &list,
            false,
            "layer: title's waits for earlier work, recorded again",
        );
        let recorded = crate::barriers::sync_on(&list).is_ok();
        // (A list not sent is not closed for the card's times: they are
        // not read.)
        if recorded {
            crate::cardzones::layer_close(&list);
        }
        // SAFETY: an open list of ours; closed also where nothing was
        // recorded, as a list kept is.
        let closed = unsafe { list.Close() }.is_ok();
        let out = if recorded && closed {
            list.cast().ok()
        } else {
            None
        };
        keep_small_for(compute, number, (lease, list), Vec::new());
        out
    }

    /// Ahead of submission `number`'s lists, and of the card's other copies
    /// ([`Host::card_before`]): the bytes of taken buffers of the
    /// write-combined heap and of buffer objects waiting to go up to their
    /// copies (`crate::shadow::owned_sends`, `crate::wcheap`,
    /// `crate::bufobj`).
    ///
    /// Buffer objects' and taken buffers' go to the copy queue
    /// ([`Host::copy_send`]), in the order they were taken, and order
    /// neither host queue: every host submission from this one on goes
    /// behind them ([`Host::behind_copies`]). Each was taken at the title's
    /// event for its bytes (a write lock's close, initial data, a use under
    /// an open lock), into a buffer of its own in the card's memory. On the
    /// console a CPU write there is seen by all GPU work that has not run, so
    /// the title itself keeps lists still to run from depending on those
    /// bytes as they were: a buffer object no shader writes (it leaves the
    /// class otherwise), and a taken ring member is written by the CPU again
    /// only once the lists of its last use are behind the title's latency
    /// limit, their async work joined to the graphics queue.
    /// Nothing the layer's own work in a list does reads or writes
    /// these copies (their shader writes are not declared, compared or
    /// copied back).
    ///
    /// A readback object's (`crate::copyback`) stays on the graphics queue
    /// behind every compute flight the card may still run: the layer copies
    /// it back behind its writers, and no rule of the title's read so far
    /// orders a CPU write into it against that.
    /// Unified path (`VSECO_OPT_COPY_BATCH`): drains disjoint `pieces_send`,
    /// `small_send` (non-readback), and `heapfeed` copies into a single
    /// `copy_send_refs` submission on the COPY queue with zero per-copy COM
    /// clones and batched retirement. Returns any readback-object uploads
    /// (`owned`) for the caller to submit on the GRAPHICS queue in their
    /// original position after `texture_send` ([`Host::send_readback_owned`]).
    pub(super) fn small_and_heap_send(&self, number: u64) -> Vec<crate::shadow::OwnedSend> {
        let _zone = vectraseco_tracy::zone!("small_and_heap_send");
        let pieces = crate::pieces::take();
        let owned_all = if crate::shadow::owned_sends_waiting() {
            crate::shadow::owned_sends(number)
        } else {
            Vec::new()
        };
        let (owned, up): (Vec<_>, Vec<_>) = owned_all
            .into_iter()
            .partition(|send| send.copy.readback().is_some());
        let heap = if crate::heapfeed::queued() {
            crate::heapfeed::take_for_send(number)
        } else {
            None
        };
        let total = pieces.len() + up.len() + heap.as_ref().map_or(0, |(q, _)| q.len());
        if total > 0 {
            if !pieces.is_empty() {
                crate::sparse::send(self);
                self.copies_behind_tiles();
            }
            let mut copies: Vec<CopyRef<'_>> = Vec::with_capacity(total);
            for c in &pieces {
                copies.push(CopyRef {
                    class: c.class,
                    to: &c.to,
                    from: &c.from,
                    offset: c.offset,
                    at: c.at,
                    len: c.len,
                });
            }
            for send in &up {
                copies.push(CopyRef {
                    class: if send.copy.uploaded() {
                        CopyClass::Object
                    } else {
                        CopyClass::Taken
                    },
                    to: &send.copy.buffer,
                    from: &send.upload,
                    offset: send.offset,
                    at: send.at,
                    len: send.len,
                });
            }
            if let Some((ref queued, ref buffer)) = heap {
                for q in queued {
                    copies.push(CopyRef {
                        class: CopyClass::Heap,
                        to: buffer,
                        from: &q.buffer,
                        offset: q.offset,
                        at: q.at,
                        len: q.len,
                    });
                }
            }
            self.copy_send_refs(number, &copies);
            drop(copies);
            if !pieces.is_empty() {
                crate::pieces::sent(&pieces);
            }
            let mut retired_bytes: usize = pieces
                .iter()
                .fold(0usize, |acc, c| acc.saturating_add(c.len as usize));
            let mut retired_up: Vec<ID3D12Resource> = Vec::new();
            let mut retired_shadows: Vec<std::sync::Arc<crate::shadow::Shadow>> =
                Vec::with_capacity(up.len());
            for send in up {
                if send.own_buffer() {
                    retired_bytes = retired_bytes.saturating_add(send.len as usize);
                    retired_up.push(send.upload);
                }
                retired_shadows.push(send.copy);
            }
            if let Some((queued, _buffer)) = heap {
                for q in queued {
                    if q.arena.is_none() {
                        retired_bytes = retired_bytes.saturating_add(q.len as usize);
                        retired_up.push(q.buffer);
                    }
                }
            }
            if !pieces.is_empty() || !retired_up.is_empty() || !retired_shadows.is_empty() {
                retire_release(retired_bytes, (pieces, retired_up, retired_shadows));
            }
        }
        owned
    }

    /// Sends non-readback taken-buffer/buffer-object uploads on the COPY queue
    /// and returns any pending readback-object uploads for
    /// [`Host::send_readback_owned`].
    pub(super) fn small_send(&self, number: u64) -> Vec<crate::shadow::OwnedSend> {
        let _zone = vectraseco_tracy::zone!("small_send");
        let owned = if crate::shadow::owned_sends_waiting() {
            crate::shadow::owned_sends(number)
        } else {
            Vec::new()
        };
        if owned.is_empty() {
            return Vec::new();
        }
        let (owned, up): (Vec<_>, Vec<_>) = owned
            .into_iter()
            .partition(|send| send.copy.readback().is_some());
        if !up.is_empty() {
            let copies: Vec<CopyUp> = up
                .iter()
                .map(|send| CopyUp {
                    class: if send.copy.uploaded() {
                        CopyClass::Object
                    } else {
                        CopyClass::Taken
                    },
                    to: send.copy.buffer.clone(),
                    from: send.upload.clone(),
                    offset: send.offset,
                    at: send.at,
                    len: send.len,
                })
                .collect();
            self.copy_send(number, &copies);
            // Until this submission has finished (it is counted started),
            // whose queue runs behind the copies: the copies they go into,
            // and the upload buffers of their own (an arena's piece is kept
            // by its arena until then).
            for send in up {
                if send.own_buffer() {
                    retire(send.upload);
                }
                retire(send.copy);
            }
        }
        owned
    }

    /// Submits readback-object uploads on the GRAPHICS queue after
    /// `texture_send`, preserving their ordering relative to mip/texture
    /// uploads and prior shader writes.
    pub(super) fn send_readback_owned(&self, number: u64, owned: Vec<crate::shadow::OwnedSend>) {
        if owned.is_empty() {
            return;
        }
        self.graphics_send(crate::queues::SEND_READBACK, |t| {
            owned
                .iter()
                .any(|send| t.names(std::sync::Arc::as_ptr(&send.copy) as usize))
        });
        let Some((lease, list)) = self.small_list() else {
            fail(format_args!(
                "no host list to send readback objects' bytes up"
            ));
        };
        crate::cardzones::layer(&list, true, "layer: readback objects' bytes up");
        // SAFETY: the list's last submission finished; live buffers (held
        // with the list until this one has).
        let sent = unsafe {
            (|| -> windows::core::Result<()> {
                // What shaders of submissions before wrote, first.
                list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    ..Default::default()
                }]);
                // In the order they were made: a later one holds later bytes.
                for send in &owned {
                    list.CopyBufferRegion(
                        &send.copy.buffer,
                        send.at,
                        &send.upload,
                        send.offset,
                        send.len,
                    );
                }
                crate::cardzones::layer_close(&list);
                crate::submitzones::host(|| -> windows::core::Result<()> {
                    list.Close()?;
                    self.queues[crate::queues::GRAPHICS].ExecuteCommandLists(&[Some(list.cast()?)]);
                    Ok(())
                })?;
                Ok(())
            })()
        };
        if let Err(e) = sent {
            fail(format_args!(
                "readback objects' bytes could not be sent up ({e})"
            ));
        }
        self.card_sent(crate::queues::GRAPHICS);
        let mut held: Vec<std::sync::Arc<crate::shadow::Shadow>> = Vec::with_capacity(owned.len());
        let mut retired_up: Vec<ID3D12Resource> = Vec::new();
        let mut retired_bytes: usize = 0;
        for send in owned {
            if send.own_buffer() {
                retired_bytes = retired_bytes.saturating_add(send.len as usize);
                retired_up.push(send.upload);
            }
            held.push(send.copy);
        }
        if !retired_up.is_empty() {
            retire_release(retired_bytes, retired_up);
        }
        keep_small(number, (lease, list), held);
    }

    /// Ahead of submission `number`'s lists, behind the refreshes of the
    /// windows' copies and the sends to the taken buffers': the taken
    /// buffers' bytes over the title memory's in the windows whose asks
    /// reach them ([`crate::shadow::taken_overlays`]). On the graphics
    /// queue, behind the compute flights that may write them.
    pub(super) fn send_taken_overlays(&self, number: u64) {
        let overlays = crate::shadow::taken_overlays();
        if overlays.is_empty() {
            return;
        }
        self.graphics_send(crate::queues::SEND_READBACK, |t| {
            overlays
                .iter()
                .any(|o| t.names(std::sync::Arc::as_ptr(&o.taken) as usize))
        });
        // The buffers' own bytes may still be on the copy queue.
        self.behind_copies(crate::queues::GRAPHICS);
        let Some((lease, list)) = self.small_list() else {
            fail(format_args!("no host list to copy taken buffers' bytes"));
        };
        crate::cardzones::layer(&list, true, "layer: taken buffers over windows");
        // SAFETY: the list's last submission finished; live buffers (held
        // with the list until this one has); ranges within both.
        let sent = unsafe {
            (|| -> windows::core::Result<()> {
                // What shaders of submissions before wrote, first.
                list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    ..Default::default()
                }]);
                for o in &overlays {
                    list.CopyBufferRegion(&o.window.buffer, o.to, &o.taken.buffer, o.from, o.len);
                }
                crate::cardzones::layer_close(&list);
                crate::submitzones::host(|| -> windows::core::Result<()> {
                    list.Close()?;
                    self.queues[crate::queues::GRAPHICS].ExecuteCommandLists(&[Some(list.cast()?)]);
                    Ok(())
                })?;
                Ok(())
            })()
        };
        if let Err(e) = sent {
            fail(format_args!("taken buffers' bytes could not be copied ({e})"));
        }
        self.card_sent(crate::queues::GRAPHICS);
        let held = overlays
            .into_iter()
            .flat_map(|o| [o.window, o.taken])
            .collect();
        keep_small(number, (lease, list), held);
    }

    /// A list of the copy queue's for [`Host::copy_send`], open on one of
    /// this thread's copy allocators: one whose submission has finished, or
    /// a new one. [`keep_copy`] keeps it once it is closed and sent.
    pub(super) fn copy_list(&self) -> Option<Small> {
        let finished = FINISHED.load(Ordering::Acquire);
        let mut dropped_leases = Vec::new();
        let kept = {
            let mut pool = COPY_LISTS.lock().unwrap_or_else(|e| e.into_inner());
            // Those whose submission has finished give their allocators back
            // (dropped outside COPY_LISTS so allocator.Reset() does not hold the lock).
            for (_, lease, _) in pool.iter_mut().filter(|(n, ..)| *n <= finished) {
                if let Some(l) = lease.take() {
                    dropped_leases.push(l);
                }
            }
            pool.iter()
                .position(|(n, ..)| *n <= finished)
                .map(|i| pool.swap_remove(i).2)
        };
        drop(dropped_leases);
        let list = match kept {
            Some(list) => list,
            None => self.closed_list(crate::allocators::COPY)?,
        };
        match crate::submitzones::host(|| crate::allocators::open(crate::allocators::COPY, &list)) {
            Ok(lease) => Some((lease, list)),
            Err(e) => {
                tracing::warn!(error = %e, "copy queue: no list");
                None
            }
        }
    }

    /// Ahead of submission `number`'s lists, under the submission lock:
    /// `copies` go to the copy queue in the order given, which is the order
    /// their bytes were taken ([`copy_runs`]: a copy all of whose bytes
    /// later ones write is left out; each run is a list of its own and an
    /// `ExecuteCommandLists` call of its own, in order, its copies writing no
    /// byte another copy of the run writes; a byte two runs write is written
    /// by the later run last, the calls finishing in order on the queue).
    /// The copy queue's fence is signalled behind them where the next host
    /// submission's queue goes behind them ([`Host::behind_copies`]), so
    /// that one submission's sends of every class take one signal. The lists
    /// are used again once submission `number` has finished; what they read
    /// and write (the upload buffers and the destinations) is the caller's
    /// to keep until then.
    pub(crate) fn copy_send(&self, number: u64, copies: &[CopyUp]) {
        if copies.is_empty() {
            return;
        }
        let refs: Vec<CopyRef<'_>> = copies
            .iter()
            .map(|c| CopyRef {
                class: c.class,
                to: &c.to,
                from: &c.from,
                offset: c.offset,
                at: c.at,
                len: c.len,
            })
            .collect();
        self.copy_send_refs(number, &refs);
    }

    pub(crate) fn copy_send_refs(&self, number: u64, copies: &[CopyRef<'_>]) {
        let _zone = vectraseco_tracy::zone!("copy_send");
        crate::record_stats::requested(copies.len());
        if copies.is_empty() {
            return;
        }
        let opt = crate::perf_flags::opt_copy_batch();
        let info = |i: usize| {
            let c = &copies[i];
            (
                c.to.as_raw() as usize,
                c.from.as_raw() as usize,
                c.at,
                c.offset,
                c.len,
                c.class as usize,
            )
        };
        let mut runs = copy_stream::prepare(copies.len(), info, || copy_runs(copies));
        let count = runs.len();
        if count == 0 {
            return;
        }
        let mut emit_run =
            |list: &ID3D12GraphicsCommandList, k: usize, local: &mut [u64; 2 * COPY_CLASSES]| {
                runs.emit(k, info, opt, |i, len| {
                    let c = &copies[i];
                    // SAFETY: the list is open and the caller keeps both buffers alive.
                    // Emission joins only contiguous ranges in the same pair of buffers.
                    unsafe { list.CopyBufferRegion(c.to, c.at, c.from, c.offset, len) };
                    local[2 * c.class as usize] += 1;
                    local[2 * c.class as usize + 1] += len;
                });
            };
        let mut first_list: Option<Small> = None;
        if opt && count > 1 {
            let Some((lease, list)) = self.copy_list() else {
                fail(format_args!("no list for the copy queue"));
            };
            if let Ok(list7) = list.cast::<ID3D12GraphicsCommandList7>() {
                let global = D3D12_GLOBAL_BARRIER {
                    SyncBefore: D3D12_BARRIER_SYNC_COPY,
                    SyncAfter: D3D12_BARRIER_SYNC_COPY,
                    AccessBefore: D3D12_BARRIER_ACCESS_COPY_DEST,
                    AccessAfter: D3D12_BARRIER_ACCESS_COPY_DEST,
                };
                let group = D3D12_BARRIER_GROUP {
                    Type: D3D12_BARRIER_TYPE_GLOBAL,
                    NumBarriers: 1,
                    Anonymous: D3D12_BARRIER_GROUP_0 {
                        pGlobalBarriers: &global,
                    },
                };
                let mut local = [0u64; 2 * COPY_CLASSES];
                // SAFETY: `list` is open on this thread's copy allocator; buffers
                // stay live until `number` finishes; global COPY_DEST->COPY_DEST
                // enhanced barrier orders overlapping runs on a COPY queue.
                let sent = unsafe {
                    crate::submitzones::host(|| -> windows::core::Result<()> {
                        for r_idx in 0..count {
                            if r_idx > 0 {
                                list7.Barrier(&[group]);
                            }
                            emit_run(&list, r_idx, &mut local);
                        }
                        list.Close()?;
                        self.copy_queue.ExecuteCommandLists(&[Some(list.cast()?)]);
                        Ok(())
                    })
                };
                if let Err(e) = sent {
                    fail(format_args!(
                        "copies could not be sent on the copy queue ({e})"
                    ));
                }
                keep_copy(number, (lease, list));
                for (idx, val) in local.into_iter().enumerate() {
                    if val != 0 {
                        COPY_COUNTS[idx].fetch_add(val, Ordering::Relaxed);
                    }
                }
                COPY_COUNTS[COPY_LIST_COUNT].fetch_add(1, Ordering::Relaxed);
                COPIES_UNSIGNALLED.store(true, Ordering::Relaxed);
                return;
            }
            // Reuse the already-open base list for the first fallback run.
            first_list = Some((lease, list));
        }
        for r_idx in 0..count {
            let Some((lease, list)) = first_list.take().or_else(|| self.copy_list()) else {
                fail(format_args!("no list for the copy queue"));
            };
            let mut local = [0u64; 2 * COPY_CLASSES];
            // SAFETY: the list's last submission finished; live buffers (the
            // caller keeps them until this one has).
            let sent = unsafe {
                crate::submitzones::host(|| -> windows::core::Result<()> {
                    emit_run(&list, r_idx, &mut local);
                    list.Close()?;
                    self.copy_queue.ExecuteCommandLists(&[Some(list.cast()?)]);
                    Ok(())
                })
            };
            if let Err(e) = sent {
                fail(format_args!(
                    "copies could not be sent on the copy queue ({e})"
                ));
            }
            keep_copy(number, (lease, list));
            for (idx, val) in local.into_iter().enumerate() {
                if val != 0 {
                    COPY_COUNTS[idx].fetch_add(val, Ordering::Relaxed);
                }
            }
            COPY_COUNTS[COPY_LIST_COUNT].fetch_add(1, Ordering::Relaxed);
            COPIES_UNSIGNALLED.store(true, Ordering::Relaxed);
        }
    }

    /// Signals [`Host::copy_fence`] once behind any unsignalled copy-queue
    /// work so [`Host::copy_queue`] can advance and signal concurrently with
    /// CPU submission preparation. Called under the submission lock, as
    /// [`Host::copy_send`] is.
    pub(super) fn signal_copies(&self) {
        if COPIES_UNSIGNALLED.swap(false, Ordering::Relaxed) {
            let value = self.copy_sent.load(Ordering::Acquire) + 1;
            // SAFETY: our queue and its fence.
            if let Err(e) = unsafe { self.copy_queue.Signal(&self.copy_fence, value) } {
                fail(format_args!(
                    "the copy queue's fence could not be signalled ({e})"
                ));
            }
            self.copy_sent.store(value, Ordering::Release);
            COPY_COUNTS[COPY_SIGNAL_COUNT].fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Host queue `queue` runs nothing sent to it from here on before the
    /// copy queue has run everything sent to it so far ([`Host::copy_send`]):
    /// the copy queue's fence signalled behind what it was sent since its
    /// last signal, and a wait on the queue for that value, unless the
    /// queue was told to wait for that much before or the fence has reached
    /// it. Counted ([`COPY_WAITS`]) where the queue was not behind it yet.
    /// Called under the submission lock, as [`Host::copy_send`] is; taken
    /// under the lock of [`Host::copy_waited`], so that whatever any thread
    /// sends to the queue after it returns is behind the copies.
    pub(super) fn behind_copies(&self, queue: usize) {
        self.signal_copies();
        let value = self.copy_sent.load(Ordering::Acquire);
        let mut waited = self.copy_waited.lock().unwrap_or_else(|e| e.into_inner());
        if value <= waited[queue] {
            return;
        }
        waited[queue] = value;
        COPY_WAITS[0].fetch_add(1, Ordering::Relaxed);
        // SAFETY: a plain query.
        if unsafe { self.copy_fence.GetCompletedValue() } >= value {
            return;
        }
        // SAFETY: our queue and the copy queue's fence, at a value whose
        // signal is on the copy queue.
        if let Err(e) = unsafe { self.queues[queue].Wait(&self.copy_fence, value) } {
            fail(format_args!(
                "a host queue could not be told to wait for the copy queue ({e})"
            ));
        }
        COPY_WAITS[1].fetch_add(1, Ordering::Relaxed);
        crate::cardzones::behind(queue, crate::cardzones::WAIT_COPY);
    }

    /// Ahead of submission `number`'s lists and of everything else of it:
    /// the pieces' bytes waiting to go up (`crate::pieces`), on the copy
    /// queue, as the title's pager puts its page mappings on a copy queue of
    /// its own that nothing orders against its other queues. Every host
    /// submission from this one on goes behind them
    /// ([`Host::behind_copies`]).
    ///
    /// A piece's memory is a chunk of a reserved buffer, mapped on the
    /// graphics queue (`crate::sparse`): the mappings of every chunk taken
    /// so far go out first here, which holds those of every copy taken (a
    /// piece takes its chunks before its bytes are queued), and the copy
    /// queue goes behind them ([`Host::copies_behind_tiles`]).
    pub(super) fn pieces_send(&self, number: u64) {
        let _zone = vectraseco_tracy::zone!("pieces_send");
        let copies = crate::pieces::take();
        if copies.is_empty() {
            return;
        }
        crate::sparse::send(self);
        self.copies_behind_tiles();
        self.copy_send(number, &copies);
        crate::pieces::sent(&copies);
        // Until this submission has finished (it is counted started), whose
        // queue runs behind the copies: the upload memory, and the buffer
        // written (a piece's own buffer is let go when its piece's release
        // has settled, which can be before the copy has run).
        if crate::perf_flags::opt_copy_batch() {
            retire(copies);
        } else {
            for c in copies {
                retire(c.from);
                retire(c.to);
            }
        }
    }

    /// Ahead of submission `number`'s lists: what waits in
    /// `crate::texevents`. The slots showing textures whose memory was
    /// released keep them for the lists that may still read them
    /// (`crate::texevents::linger`), and are made null last here, once
    /// those have finished; one list moves the textures filled again to
    /// the copy state, copies every upload, and moves every texture of the
    /// drain to the shader-read state, where they stay; then the slots the
    /// events wrote are made, but those held on what they showed
    /// (`crate::texevents::hold`); then the held slots whose texture's
    /// copy now runs before every list that may read them, or whose texture
    /// left the registry.
    pub(super) fn texture_send(&self, number: u64) {
        let _zone = vectraseco_tracy::zone!("texture_send");
        // The mip handles' first: a handle's slots are made again after its
        // texture's copies, under the same holds.
        self.mips_send(number);
        if let Some(drained) = crate::texevents::take() {
            self.texture_drain(number, drained);
        }
        let due = crate::texevents::due();
        if !due.is_empty() {
            let began = std::time::Instant::now();
            for handle in due {
                crate::descriptor::mirror_now(handle);
                crate::texevents::tried(handle);
            }
            crate::texevents::flips_took(began.elapsed().as_micros() as u64);
        }
        // Last, so that a slot held on a released texture is flipped
        // first: the slots whose released texture no list reads any more.
        for (handle, hosted) in crate::texevents::lingered(finished()) {
            // (A slot shows only a texture that was made.)
            if let Some(texture) = hosted.made()
                && crate::descriptor::unmake_shown(handle, texture)
            {
                crate::slotfree::nulled(
                    handle,
                    false,
                    || "a released texture of the registry".to_string(),
                    || "by the end of a linger".to_string(),
                );
                crate::texevents::nulled();
            }
        }
    }

    /// [`Host::texture_send`]'s drain of what the events queued.
    pub(super) fn texture_drain(&self, number: u64, drained: crate::texevents::Drained) {
        // Slots showing a texture whose memory was released keep it for
        // the lists that may still read them (`crate::texevents::linger`).
        for (handle, hosted) in drained.unbind {
            crate::texevents::linger(handle, hosted, number);
        }
        if !drained.uploads.is_empty() {
            // (Its textures are the title's streamed ones, named by views
            // in heaps: not tracked per flight.)
            self.graphics_send(crate::queues::SEND_EVENT_TEXTURES, |_| false);
            let read = crate::texevents::shader_read();
            let Some((lease, list)) = self.small_list() else {
                fail(format_args!("no host list for the texture events' uploads"));
            };
            let recording = vectraseco_tracy::zone!("texture events: record the uploads");
            let copies: Vec<_> = drained.uploads.iter().map(|u| u.copies()).collect();
            let mut early = Early::default();
            for (upload, copies) in drained.uploads.iter().zip(&copies) {
                let levels = copies.iter().flat_map(|(_, c)| c).map(|c| c.0);
                early.upload(&upload.hosted, levels);
            }
            let (first, ahead) = early.open(self);
            crate::cardzones::layer(&list, true, "layer: texture uploads");
            // Each texture moves once to the copy state and once out of it,
            // however many uploads of it the drain has.
            let mut seen = FastSet::default();
            // (Each with its texture, made here if neither the texture
            // thread nor a slot needed it yet; one the host had no memory
            // for has no copy and no state.)
            let textures: Vec<(&crate::texevents::Hosted, &ID3D12Resource)> = drained
                .uploads
                .iter()
                .map(|u| &*u.hosted)
                .filter(|h| seen.insert(std::ptr::from_ref(*h) as usize))
                .filter_map(|h| Some((h, h.texture(crate::texevents::Maker::Drain)?)))
                .collect();
            // Those this list copies into. The others are in the common
            // state, as they were made and as the copy queue leaves them.
            let here: FastSet<usize> = drained
                .uploads
                .iter()
                .zip(&ahead)
                .filter(|(u, ahead)| !**ahead || u.hosted.ready())
                .map(|(u, _)| std::ptr::from_ref(&*u.hosted) as usize)
                .collect();
            let copied =
                |h: &crate::texevents::Hosted| here.contains(&(std::ptr::from_ref(h) as usize));
            let to_copy: Vec<D3D12_RESOURCE_BARRIER> = textures
                .iter()
                .filter(|(h, _)| copied(h))
                .map(|(h, texture)| {
                    let from = if h.ready() { read } else { D3D12_RESOURCE_STATE_COMMON };
                    transition(texture, from, D3D12_RESOURCE_STATE_COPY_DEST)
                })
                .collect();
            let to_read: Vec<D3D12_RESOURCE_BARRIER> = textures
                .iter()
                .map(|(h, texture)| {
                    let from = if copied(h) {
                        D3D12_RESOURCE_STATE_COPY_DEST
                    } else {
                        D3D12_RESOURCE_STATE_COMMON
                    };
                    transition(texture, from, read)
                })
                .collect();
            // SAFETY: the list's last submission finished; live textures and
            // upload buffers (retired below, held by the drain until then),
            // footprints inside them.
            let sent = unsafe {
                (|| -> windows::core::Result<()> {
                    if !to_copy.is_empty() {
                        list.ResourceBarrier(&to_copy);
                    }
                    for ((upload, copies), ahead) in drained.uploads.iter().zip(&copies).zip(&ahead) {
                        let Some((buffer, copies)) = copies else {
                            continue;
                        };
                        let Some(texture) = upload.hosted.made() else {
                            continue;
                        };
                        let onto = match &first {
                            Some((_, first)) if *ahead => first,
                            _ => &list,
                        };
                        for &copy in copies {
                            upload_level(onto, texture, buffer, copy);
                        }
                    }
                    if !to_read.is_empty() {
                        list.ResourceBarrier(&to_read);
                    }
                    drop(recording);
                    if let Some(first) = first {
                        self.early_send(number, first);
                    }
                    crate::cardzones::layer_close(&list);
                    crate::submitzones::host(|| -> windows::core::Result<()> {
                        list.Close()?;
                        self.queues[crate::queues::GRAPHICS]
                            .ExecuteCommandLists(&[Some(list.cast()?)]);
                        Ok(())
                    })?;
                    Ok(())
                })()
            };
            if let Err(e) = sent {
                fail(format_args!(
                    "the texture events' uploads could not be sent ({e})"
                ));
            }
            for (h, _) in &textures {
                h.set_sent(number);
            }
            keep_small(number, (lease, list), Vec::new());
            self.card_sent(crate::queues::GRAPHICS);
        }
        // Until this submission has finished (it is counted started).
        retire_unique_upload_buffers(
            drained
                .uploads
                .into_iter()
                .filter_map(|upload| upload.buffer()),
        );
        let _slots = vectraseco_tracy::Worked::new(vectraseco_tracy::zone!(
            "texture events: make the slots",
            "{} slots",
            drained.mirrors.len()
        ));
        for handle in drained.mirrors {
            crate::descriptor::mirror_now(handle);
        }
    }

    /// [`Host::texture_send`]'s part for the mip handles (`crate::mips`):
    /// one list makes their queued uploads and card copies in the order
    /// they were queued (but for new textures' uploads, which may go ahead
    /// on the copy queue: [`Early`]), each texture moved to the copy state it needs
    /// (destination, or source for a card copy) from the state the last op
    /// left it in (one never drained is in the common state, one
    /// drained in its resting state, `crate::texevents::Hosted::rest`), and
    /// every texture of the list to its resting state at its end. A texture
    /// that became a handle's
    /// is recorded as copied ahead of this submission, becomes the handle's
    /// entry if it waited behind it (`crate::texevents::handle_shows`:
    /// exchanged while no drain had sent it), and the slots
    /// showing the handle are made again ([`crate::texevents::hold`] keeps
    /// each on its old texture until the new one's copies run before every
    /// list that can read it).
    pub(super) fn mips_send(&self, number: u64) {
        use crate::mips::Op;
        use crate::texevents::Hosted;
        // The kept textures' look at the card's memory, once a submission.
        crate::mips::submission();
        let ops = crate::mips::take();
        if ops.is_empty() {
            return;
        }
        let _zone = vectraseco_tracy::zone!("mips: the handles' copies");
        struct Seen {
            hosted: std::sync::Arc<Hosted>,
            texture: ID3D12Resource,
        }
        // (A texture the host had no memory for has no copy and no state.)
        fn find(
            seen: &mut Vec<Seen>,
            places: &mut FastMap<usize, usize>,
            groups: &mut CopyGroups,
            hosted: &std::sync::Arc<Hosted>,
        ) -> Option<usize> {
            let key = std::sync::Arc::as_ptr(hosted) as usize;
            if let Some(&i) = places.get(&key) {
                return Some(i);
            }
            let texture = {
                // Its wait for the thread that makes it, or the making here.
                let _zone = vectraseco_tracy::zone!("mips: wait for or make the texture");
                hosted.texture(crate::texevents::Maker::Drain)?.clone()
            };
            let state = if hosted.ready() {
                hosted.rest()
            } else {
                D3D12_RESOURCE_STATE_COMMON
            };
            seen.push(Seen {
                hosted: hosted.clone(),
                texture,
            });
            groups.add(state);
            places.insert(key, seen.len() - 1);
            Some(seen.len() - 1)
        }
        // The group's moves in one call, then its copies in their order.
        // SAFETY (the caller's): as the recording's below.
        unsafe fn record(
            list: &ID3D12GraphicsCommandList,
            seen: &[Seen],
            moves: &mut Vec<Move>,
            copies: &mut Vec<(D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION)>,
        ) {
            if !moves.is_empty() {
                let barriers: Vec<D3D12_RESOURCE_BARRIER> = moves
                    .drain(..)
                    .map(|(i, from, to)| transition(&seen[i].texture, from, to))
                    .collect();
                // SAFETY: the caller's.
                unsafe { list.ResourceBarrier(&barriers) };
            }
            for (to, from) in copies.drain(..) {
                // SAFETY: the caller's.
                unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
            }
        }
        self.graphics_send(crate::queues::SEND_MIP_HANDLES, |_| false);
        let Some((lease, list)) = self.small_list() else {
            fail(format_args!("no host list for the mip handles' copies"));
        };
        crate::cardzones::layer(&list, true, "layer: mip handles' copies");
        let mut early = Early::default();
        for op in &ops {
            match op {
                Op::Upload { into, copies, .. } => early.upload(into, copies.iter().map(|c| c.0)),
                Op::Copy {
                    from,
                    into,
                    subresources,
                } => {
                    early.copy(from, subresources.iter().map(|s| s.0));
                    early.copy(into, subresources.iter().map(|s| s.1));
                }
                Op::Shows { .. } => {}
            }
        }
        let (first, ahead) = early.open(self);
        let mut ahead = ahead.into_iter();
        let mut seen: Vec<Seen> = Vec::new();
        let mut places = FastMap::default();
        let mut groups = CopyGroups::default();
        let mut shows = Vec::new();
        let mut buffers = Vec::new();
        // SAFETY: the list's last submission finished; live textures and
        // upload buffers (retired below, held until then), footprints and
        // subresources inside them.
        let sent = unsafe {
            (|| -> windows::core::Result<()> {
                // Without the zones inside it: the recording alone.
                let recording = vectraseco_tracy::zone!("mips: record the copies");
                let mut moves: Vec<Move> = Vec::new();
                let mut waiting = Vec::new();
                for op in &ops {
                    match op {
                        Op::Upload {
                            into,
                            buffer,
                            copies,
                        } => {
                            buffers.push(buffer.clone());
                            let ahead = ahead.next() == Some(true);
                            let Some(i) = find(&mut seen, &mut places, &mut groups, into)
                            else {
                                continue;
                            };
                            if let Some((_, first)) = first.as_ref().filter(|_| ahead) {
                                for &copy in copies {
                                    upload_level(first, &seen[i].texture, buffer, copy);
                                }
                                continue;
                            }
                            let needs = [(i, D3D12_RESOURCE_STATE_COPY_DEST)];
                            if groups.closes(&needs) {
                                record(&list, &seen, &mut moves, &mut waiting);
                            }
                            groups.enter(&needs, &mut moves);
                            for &(subresource, footprint) in copies {
                                let to = D3D12_TEXTURE_COPY_LOCATION {
                                    pResource: std::mem::transmute_copy(&seen[i].texture),
                                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                        SubresourceIndex: subresource,
                                    },
                                };
                                let from = D3D12_TEXTURE_COPY_LOCATION {
                                    pResource: std::mem::transmute_copy(buffer),
                                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                        PlacedFootprint: footprint,
                                    },
                                };
                                waiting.push((to, from));
                            }
                        }
                        Op::Copy {
                            from,
                            into,
                            subresources,
                        } => {
                            let (Some(f), Some(i)) = (
                                find(&mut seen, &mut places, &mut groups, from),
                                find(&mut seen, &mut places, &mut groups, into),
                            ) else {
                                continue;
                            };
                            let needs = [
                                (f, D3D12_RESOURCE_STATE_COPY_SOURCE),
                                (i, D3D12_RESOURCE_STATE_COPY_DEST),
                            ];
                            if groups.closes(&needs) {
                                record(&list, &seen, &mut moves, &mut waiting);
                            }
                            groups.enter(&needs, &mut moves);
                            for &(source, destination) in subresources {
                                let to = D3D12_TEXTURE_COPY_LOCATION {
                                    pResource: std::mem::transmute_copy(&seen[i].texture),
                                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                        SubresourceIndex: destination,
                                    },
                                };
                                let from = D3D12_TEXTURE_COPY_LOCATION {
                                    pResource: std::mem::transmute_copy(&seen[f].texture),
                                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                        SubresourceIndex: source,
                                    },
                                };
                                waiting.push((to, from));
                            }
                        }
                        Op::Shows { handle, hosted } => {
                            let _ = find(&mut seen, &mut places, &mut groups, hosted);
                            shows.push((*handle, hosted.clone()));
                        }
                    }
                }
                record(&list, &seen, &mut moves, &mut waiting);
                groups.close();
                for (i, s) in seen.iter().enumerate() {
                    groups.enter(&[(i, s.hosted.rest())], &mut moves);
                }
                record(&list, &seen, &mut moves, &mut waiting);
                drop(recording);
                if let Some(first) = first {
                    self.early_send(number, first);
                }
                crate::cardzones::layer_close(&list);
                crate::submitzones::host(|| -> windows::core::Result<()> {
                    list.Close()?;
                    self.queues[crate::queues::GRAPHICS].ExecuteCommandLists(&[Some(list.cast()?)]);
                    Ok(())
                })?;
                Ok(())
            })()
        };
        if let Err(e) = sent {
            fail(format_args!(
                "the mip handles' copies could not be sent ({e})"
            ));
        }
        for s in &seen {
            s.hosted.drained();
        }
        for (handle, hosted) in &shows {
            hosted.set_sent(number);
            // One exchanged with no drain's copies behind it waited behind
            // the handle's entry: it is the entry from here on, before the
            // handle's slots are made again below.
            crate::texevents::handle_sent(*handle, hosted);
            // A loaded handle's upload is on the queue ahead of anything
            // sent from here on (`crate::mips::level_image`).
            crate::mips::sent(*handle);
        }
        keep_small(number, (lease, list), Vec::new());
        self.card_sent(crate::queues::GRAPHICS);
        // Until this submission has finished (it is counted started).
        retire_unique_upload_buffers(buffers);
        drop(seen);
        drop(ops);
        let handles: Vec<u64> = shows.into_iter().map(|(handle, _)| handle).collect();
        let slots = crate::texevents::slots_showing_batch(&handles);
        crate::mips::remade(slots.len() as u64);
        for slot in slots {
            crate::descriptor::remake(slot, crate::descriptor::host::By::Drain);
        }
    }

    /// Ahead of submission `number`'s lists: the uploads of
    /// `crate::texevents` into title texture objects' host copies (the
    /// video planes). One list takes each texture from the layouts the
    /// lists submitted so far left it in to the copy destination layout
    /// where those do not hold a copy's write (`crate::barriers::bracket`),
    /// copies every upload in event order, and takes it back.
    pub(super) fn object_send(&self, number: u64) {
        let _zone = vectraseco_tracy::zone!("object_send");
        let uploads = crate::texevents::take_objects(number);
        if uploads.is_empty() {
            return;
        }
        self.graphics_send(crate::queues::SEND_OBJECT_TEXTURES, |t| {
            uploads.iter().any(|u| {
                t.textures
                    .contains_key(&(std::sync::Arc::as_ptr(&u.host) as usize))
            })
        });
        // Each texture is taken once to the copy layout and once out of it.
        let mut seen = FastSet::default();
        let mut to_copy = Vec::new();
        let mut back = Vec::new();
        for u in &uploads {
            if !seen.insert(std::sync::Arc::as_ptr(&u.host) as usize) {
                continue;
            }
            let (there, from) =
                crate::barriers::bracket(&u.host, crate::barriers::ACCESS_COPY_DEST);
            to_copy.extend(there);
            back.extend(from);
        }
        let Some((lease, list)) = self.small_list() else {
            fail(format_args!(
                "no host list for the texture events' uploads into texture objects"
            ));
        };
        crate::cardzones::layer(&list, true, "layer: uploads into texture objects");
        // SAFETY: the list's last submission finished; live textures and
        // upload buffers (retired below, held until then), footprints
        // inside them.
        let sent = unsafe {
            (|| -> windows::core::Result<()> {
                crate::barriers::record_textures(&list, &to_copy);
                for u in &uploads {
                    for &(subresource, footprint) in &u.copies {
                        let to = D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(&u.host.texture),
                            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                SubresourceIndex: subresource,
                            },
                        };
                        let from = D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(&u.buffer),
                            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                PlacedFootprint: footprint,
                            },
                        };
                        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                    }
                }
                crate::barriers::record_textures(&list, &back);
                crate::cardzones::layer_close(&list);
                crate::submitzones::host(|| -> windows::core::Result<()> {
                    list.Close()?;
                    self.queues[crate::queues::GRAPHICS].ExecuteCommandLists(&[Some(list.cast()?)]);
                    Ok(())
                })?;
                Ok(())
            })()
        };
        if let Err(e) = sent {
            fail(format_args!(
                "the texture events' uploads into texture objects could not be sent ({e})"
            ));
        }
        keep_small(number, (lease, list), Vec::new());
        self.card_sent(crate::queues::GRAPHICS);
        // Until this submission has finished (it is counted started).
        // An arena stays with its [`crate::staging::Staging`], which waits
        // for it itself.
        for u in uploads {
            if u.arena.is_none() {
                retire(u.buffer);
            }
            retire(u.host);
        }
    }

    /// Lists of ours just went to host queue `queue`: the clock's signal
    /// goes behind them, and that queue's idle stretch, if one was under
    /// way, ends here, with the card's if the other queue was idle too
    /// ([`CARD_CLOCK_US`]).
    pub(super) fn card_sent(&self, queue: usize) {
        self.clock_sent(queue, None);
    }

    /// [`Host::card_sent`] where the host's own fence for the queue is
    /// signalled with `value` behind the lists: the clock goes by that, and
    /// no second signal is sent.
    pub(super) fn card_sent_behind(&self, queue: usize, value: u64) {
        self.clock_sent(queue, Some(value));
    }

    fn clock_sent(&self, queue: usize, signalled: Option<u64>) {
        let Some(clock) = self.card_clock() else {
            return;
        };
        let _host = crate::submitzones::within(crate::submitzones::Kind::Host);
        let mut state = clock.state.lock().unwrap_or_else(|e| e.into_inner());
        state.sent[queue] += 1;
        state.mark[queue] = match signalled {
            Some(value) => ClockMark { host: true, value },
            None => {
                let value = state.sent[queue];
                // SAFETY: our queue and the clock's fence.
                let _ = unsafe { self.queues[queue].Signal(&clock.fences[queue], value) };
                ClockMark { host: false, value }
            }
        };
        if state.idle[queue].take().is_some() {
            if let Some((since, worked_then)) = state.none.take() {
                CARD_CLOCK_US[0].fetch_add(since.elapsed().as_micros() as u64, Ordering::Relaxed);
                CARD_CLOCK_US[1].fetch_add(worked().saturating_sub(worked_then), Ordering::Relaxed);
            }
            clock_both(&mut state);
        }
        drop(state);
        clock.sent[queue].notify_one();
    }
}

/// A texture's move between states: its place in the drain's list of
/// textures, the state it is in, the one it goes to.
type Move = (usize, D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATES);

/// The copies of [`Host::mips_send`] put in groups: a group's state moves
/// are recorded in one call ahead of its copies. A move may go ahead of the
/// copies queued before it only while none of them uses its texture: one
/// that does closes the group.
#[derive(Default)]
struct CopyGroups {
    /// By texture: the state the moves so far leave it in, and the group
    /// that last copied from or into it.
    textures: Vec<(D3D12_RESOURCE_STATES, u32)>,
    closed: u32,
}

impl CopyGroups {
    fn add(&mut self, state: D3D12_RESOURCE_STATES) {
        self.textures.push((state, 0));
    }

    fn close(&mut self) {
        self.closed += 1;
    }

    /// Whether a copy with these needs starts a new group; what waits is
    /// then to be recorded before [`CopyGroups::enter`].
    fn closes(&mut self, needs: &[(usize, D3D12_RESOURCE_STATES)]) -> bool {
        let group = self.closed + 1;
        let moved = needs.iter().any(|&(i, state)| {
            let (now, used) = self.textures[i];
            now != state && used == group
        });
        if moved {
            self.close();
        }
        moved
    }

    /// The moves a copy with these needs asks, added to its group's.
    fn enter(&mut self, needs: &[(usize, D3D12_RESOURCE_STATES)], moves: &mut Vec<Move>) {
        for &(i, state) in needs {
            let (now, used) = &mut self.textures[i];
            if *now != state {
                moves.push((i, *now, state));
                *now = state;
            }
            *used = self.closed + 1;
        }
    }
}

#[cfg(test)]
mod copy_group_tests {
    use super::*;

    const TO: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_DEST;
    const FROM: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_COPY_SOURCE;

    /// The groups' moves and copies, as recorded, for copies (from, into).
    fn run(states: &[D3D12_RESOURCE_STATES], copies: &[(usize, usize)]) -> Vec<(usize, usize)> {
        let mut groups = CopyGroups::default();
        states.iter().for_each(|&s| groups.add(s));
        let mut real = states.to_vec();
        let (mut moves, mut waiting, mut sizes) = (Vec::new(), Vec::new(), Vec::new());
        let mut record = |moves: &mut Vec<Move>, waiting: &mut Vec<(usize, usize)>| {
            sizes.push((moves.len(), waiting.len()));
            for (i, from, to) in moves.drain(..) {
                assert_eq!(real[i], from, "a move starts at the state its texture is in");
                real[i] = to;
            }
            for (from, into) in waiting.drain(..) {
                assert_eq!((real[from], real[into]), (FROM, TO));
            }
        };
        for &(from, into) in copies {
            let needs = [(from, FROM), (into, TO)];
            if groups.closes(&needs) {
                record(&mut moves, &mut waiting);
            }
            groups.enter(&needs, &mut moves);
            waiting.push((from, into));
        }
        record(&mut moves, &mut waiting);
        sizes
    }

    #[test]
    fn copies_between_different_textures_share_one_group() {
        let rest = D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE;
        assert_eq!(
            run(&[rest, TO, rest, TO, rest, TO], &[(0, 1), (2, 3), (4, 5), (0, 3)]),
            [(3, 4)]
        );
    }

    #[test]
    fn a_texture_copied_into_and_then_from_closes_the_group() {
        let rest = D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE;
        // 1 is written, then read, then written again.
        assert_eq!(
            run(&[rest, TO, TO, rest], &[(0, 1), (1, 2), (3, 1)]),
            [(1, 1), (1, 1), (2, 1)]
        );
    }
}
