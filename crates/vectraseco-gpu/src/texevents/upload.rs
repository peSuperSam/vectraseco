use super::*;

/// An upload waiting for a drain.
pub(super) struct Pending {
    pub(super) late: Arc<Late>,
    /// The frame its event came in.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    pub(super) frame: u64,
}

/// A queued upload's bytes. The title leaves the memory a view names as it
/// is from the view's write to the memory's release (on the console the GPU
/// reads it there at every draw), so the bytes need not be read inside the
/// title's call: the texture thread reads and detiles them ([`read_late`]),
/// or the drain that reaches the upload first. A release of the memory
/// marks the upload ([`release`], before the memory goes): a read that ends
/// after the mark is thrown away, and none starts.
pub(super) struct Late {
    pub(super) hosted: Arc<Hosted>,
    pub(super) shape: Arc<Shape>,
    pub(super) address: u64,
    state: Mutex<Bytes>,
    /// Told when a read ends or the upload is dropped (a drain waits for a
    /// read the texture thread is in).
    pub(super) settled: std::sync::Condvar,
}
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Late {}
// SAFETY: as above.
unsafe impl Sync for Late {}

pub(super) enum Bytes {
    /// Not read yet.
    Waiting,
    /// One thread is reading them.
    Reading,
    /// In upload memory (the buffer and the offset in it; none: they could
    /// not be detiled, no copy), with the bytes counted against [`BOUND`].
    Read(Option<(ID3D12Resource, u64)>, u64),
    /// Their memory was released first: no copy, only the move to the
    /// shader-read state.
    Dropped,
}

impl Late {
    pub(super) fn new(hosted: Arc<Hosted>, shape: Arc<Shape>, address: u64) -> Arc<Late> {
        Arc::new(Late {
            hosted,
            shape,
            address,
            state: Mutex::new(Bytes::Waiting),
            settled: std::sync::Condvar::new(),
        })
    }

    pub(super) fn state(&self) -> std::sync::MutexGuard<'_, Bytes> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Reads and detiles `late`'s bytes unless that is done, being done by the
/// other reader (a drain then waits for it) or of no use any more.
/// `by_drain`: a drain reads what the texture thread has not reached; the
/// texture thread leaves an upload over the upload bound to the drain.
pub(super) fn read_late(late: &Late, by_drain: bool) {
    {
        let mut state = late.state();
        while by_drain && matches!(*state, Bytes::Reading) {
            state = late.settled.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        if !matches!(*state, Bytes::Waiting) {
            return;
        }
        *state = Bytes::Reading;
    }
    let _zone = vectraseco_tracy::zone!("texture events: detile");
    #[cfg(feature = "diagnostics")]
    let began = std::time::Instant::now();
    // No lock is held over the read: a release marks the upload and goes on.
    let settle = |to: Bytes| {
        let mut state = late.state();
        let kept = matches!(*state, Bytes::Reading);
        if kept {
            *state = to;
        }
        drop(state);
        late.settled.notify_all();
        kept
    };
    // The host texture, if no slot needed it yet: here, on the texture
    // thread, for nearly every one. One the host has no memory for has no
    // copy, and its entry leaves: its views read null.
    if late
        .hosted
        .texture(if by_drain {
            Maker::Drain
        } else {
            Maker::Thread
        })
        .is_none()
    {
        if settle(Bytes::Read(None, 0)) {
            add(REFUSED, 1);
            let gone = with_registry(|r| {
                let its = r
                    .entries
                    .get(&late.address)
                    .is_some_and(|e| Arc::ptr_eq(&e.hosted, &late.hosted));
                if its {
                    r.unplace(late.address);
                }
                its
            });
            if gone {
                told(late.address);
            }
        }
        return;
    }
    let footprints = late.shape.footprints(&late.hosted.desc);
    let memory = footprints.and_then(|f| {
        upload_then(
            f.total,
            |q| by_drain || q.bytes == 0 || q.bytes + f.total <= BOUND,
            |q, cut| {
                if !by_drain {
                    q.bytes += f.total;
                }
                cut
            },
        )
    });
    let (Some(f), Some((buffer, offset, at))) = (footprints, memory) else {
        // No upload memory: the drain's turn, which goes without the copy.
        settle(if by_drain {
            Bytes::Read(None, 0)
        } else {
            Bytes::Waiting
        });
        return;
    };
    let mut hash = None;
    let reader = if by_drain {
        Reader::Drain
    } else {
        Reader::Thread
    };
    let (detiled, _missing) = with_runs(
        late.address,
        late.shape.size,
        &late.shape.runs,
        reader,
        |tiled| {
            if check_on() {
                hash = Some(hash_runs(tiled, &late.shape.runs));
            }
            crate::texture::detile_into(&late.shape.layout, tiled, at, &f.parts)
        },
    );
    let counted = if by_drain { 0 } else { f.total };
    if !settle(Bytes::Read(detiled.then_some((buffer, offset)), counted)) {
        // Released while it was read: the bytes may be anything.
        add(READ_RELEASED, 1);
        return;
    }
    #[cfg(feature = "diagnostics")]
    add(
        if by_drain { DRAIN_READ_US } else { LATE_US },
        began.elapsed().as_micros() as u64,
    );
    if !detiled {
        add(NOT_DETILED, 1);
        return;
    }
    add(
        if by_drain {
            BYTES_AT_DRAIN
        } else {
            BYTES_AT_EVENT
        },
        f.total,
    );
    if by_drain {
        add(DEFERRED, 1);
    }
    #[cfg(feature = "diagnostics")]
    late.hosted
        .read_for_copy(late.address, &late.shape, _missing);
    // (Bytes not there are counted in diagnostics builds only.)
    if hash.is_some() || _missing > 0 {
        with_registry(|r| {
            if let Some(e) = r.entries.get_mut(&late.address)
                && Arc::ptr_eq(&e.hosted, &late.hosted)
            {
                if hash.is_some() {
                    e.hash = hash;
                }
                #[cfg(feature = "diagnostics")]
                {
                    let serial = e.serial;
                    not_there(
                        r,
                        (late.address, serial),
                        &late.shape,
                        _missing,
                        by_drain,
                        crate::frame::current(),
                    );
                }
            }
        });
    }
}

pub(super) fn texevent_threads_for(logical: usize, raw: Option<&str>) -> usize {
    if let Some(n) = raw.and_then(|v| v.trim().parse::<usize>().ok()) {
        return n.clamp(1, 8);
    }
    // Keep the texture pool at 2 workers on <=16T so
    // streaming does not oversubscribe 8C/16T hosts (6 threads with mips/detile).
    if logical <= 16 {
        if logical >= 4 { 2 } else { 1 }
    } else {
        4
    }
}

/// Deterministic shard index for a texture's title address so every [`Late`]
/// targeting the same texture runs on the same worker in strict FIFO order.
pub(super) fn texevent_shard_for(address: u64, shards: usize) -> usize {
    if shards <= 1 {
        return 0;
    }
    let mixed = (address >> 12) ^ (address >> 24);
    (mixed as usize) % shards
}

/// Hands `late` to a small sharded pool of texture worker threads (started on
/// first use) so distinct streamed textures detile across cores ahead of
/// submissions while all updates for the same texture stay strictly in-order.
pub(super) fn send_late(late: &Arc<Late>) {
    struct Shard {
        queue: Mutex<std::collections::VecDeque<Arc<Late>>>,
        more: std::sync::Condvar,
    }
    static POOL: OnceLock<Vec<Arc<Shard>>> = OnceLock::new();
    let shards = POOL.get_or_init(|| {
        let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
        let raw = vectraseco_core::env::var("VSECO_TEXEVENT_THREADS").ok();
        let count = texevent_threads_for(logical, raw.as_deref());
        let mut shards = Vec::with_capacity(count);
        for i in 0..count {
            let shard = Arc::new(Shard {
                queue: Mutex::new(std::collections::VecDeque::new()),
                more: std::sync::Condvar::new(),
            });
            let s = shard.clone();
            let work = move || {
                crate::host::frame_thread();
                loop {
                    let next = {
                        let mut q = s.queue.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(item) = q.pop_front() {
                                break item;
                            }
                            q = s.more.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    read_late(&next, false);
                }
            };
            match std::thread::Builder::new().name(format!("larp-textures-{i}")).spawn(work) {
                Ok(_) => shards.push(shard),
                Err(e) if shards.is_empty() => {
                    tracing::warn!("texture events: no texture thread, the drains read the textures' bytes: {e}");
                    return Vec::new();
                }
                Err(_) => break,
            }
        }
        tracing::info!(
            workers = shards.len(),
            "texture events: sharded texture worker pool started (VSECO_TEXEVENT_THREADS)"
        );
        shards
    });
    if !shards.is_empty() {
        let shard = &shards[texevent_shard_for(late.address, shards.len())];
        shard
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(late.clone());
        shard.more.notify_one();
    }
}

struct Arena {
    buffer: ID3D12Resource,
    data: *mut u8,
    used: u64,
}

#[derive(Default)]
pub(super) struct Queue {
    pub(super) uploads: Vec<Pending>,
    /// Title slots the events wrote, to make at the drain.
    pub(super) mirrors: Vec<u64>,
    /// Title slots to make null at the drain if their host slot still shows
    /// that texture (its memory was released).
    pub(super) unbind: Vec<(u64, Arc<Hosted>)>,
    /// Upload bytes waiting.
    pub(super) bytes: u64,
    arena: Option<Arena>,
    /// Uploads into title texture objects' host copies (the video planes),
    /// in event order, their bytes taken at the event ([`take_objects`]).
    pub(super) objects: Vec<ObjectUpload>,
}
// SAFETY: D3D12 objects are free-threaded; the arena's mapping is written
// only by the thread that cut the piece.
unsafe impl Send for Queue {}

/// Upload memory a cut lacks ([`Queue::cut`]): a buffer of its own of
/// that many bytes, or a new arena.
enum Want {
    Own(u64),
    Arena,
}

/// Upload memory made for a [`Want`], with no lock held ([`make_upload`]).
enum Made {
    Own(ID3D12Resource, *mut u8),
    Arena(Arena),
}

/// A cut of upload memory: the buffer, the offset in it, where the CPU
/// writes the bytes.
type Cut = (ID3D12Resource, u64, *mut u8);

/// The upload memory `want` asks for. Called with no lock held: a creation
/// is a driver call.
fn make_upload(want: Want) -> Option<Made> {
    let host = crate::host::host()?;
    Some(match want {
        Want::Own(len) => {
            let (buffer, data) = host.upload_buffer(crate::hostmem::Pool::Upload, len)?;
            Made::Own(buffer, data)
        }
        Want::Arena => {
            let (buffer, data) = host.upload_buffer(crate::hostmem::Pool::Upload, ARENA)?;
            crate::host::name(&buffer, || "texture events' upload memory".into());
            Made::Arena(Arena {
                buffer,
                data,
                used: 0,
            })
        }
    })
}

impl Queue {
    /// `len` bytes of upload memory on [`PLACEMENT`], cut from the arena, or
    /// what must be made first. `made`, memory made for an earlier `Want` of
    /// the same `len`: a buffer of its own is taken; an arena replaces the
    /// current one only if that still lacks room. What is not used any more
    /// (the made arena, or the one it replaced) is handed back, to be let go
    /// after the lock.
    fn cut(&mut self, len: u64, made: Option<Made>) -> Result<(Cut, Option<Made>), Want> {
        if len > OWN_UPLOAD {
            return match made {
                Some(Made::Own(buffer, data)) => Ok(((buffer, 0, data), None)),
                _ => Err(Want::Own(len)),
            };
        }
        let len = len.next_multiple_of(PLACEMENT);
        let spare = if self.arena.as_ref().is_none_or(|a| a.used + len > ARENA) {
            match made {
                Some(Made::Arena(a)) => self.arena.replace(a).map(Made::Arena),
                _ => return Err(Want::Arena),
            }
        } else {
            made
        };
        let a = self.arena.as_mut().ok_or(Want::Arena)?;
        let at = a.used;
        a.used += len;
        // SAFETY: inside the arena's mapping (`ARENA` bytes).
        Ok((
            (a.buffer.clone(), at, unsafe { a.data.add(at as usize) }),
            spare,
        ))
    }
}

/// `len` bytes of upload memory cut under `QUEUE`, and `then` run on the
/// queue with the cut in the same lock section. `may` decides under the
/// lock whether to cut at all (`None` if not).
///
/// `QUEUE` protects the queue only: memory to be made (a new arena, or a
/// buffer of its own over [`OWN_UPLOAD`]) is made with the lock let go
/// ([`make_upload`]), so that the drains are not held up by a creation;
/// then the lock is taken again, `may` decided again, and the cut made
/// with the new memory, which replaces the arena only if it still lacks
/// room (another cut may have made one meanwhile; the spare is let go after
/// the lock).
pub(super) fn upload_then<R>(
    len: u64,
    may: impl Fn(&Queue) -> bool,
    then: impl FnOnce(&mut Queue, Cut) -> R,
) -> Option<R> {
    let want = {
        let mut g = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        let q = g.get_or_insert_with(Queue::default);
        if !may(q) {
            return None;
        }
        match q.cut(len, None) {
            Ok((cut, _)) => return Some(then(q, cut)),
            Err(want) => want,
        }
    };
    let made = make_upload(want)?;
    let mut g = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let q = g.get_or_insert_with(Queue::default);
    if !may(q) {
        drop(g);
        drop(made);
        return None;
    }
    let (cut, spare) = q.cut(len, Some(made)).ok()?;
    let r = then(q, cut);
    drop(g);
    drop(spare);
    Some(r)
}

static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);

pub(super) fn with_queue<R>(f: impl FnOnce(&mut Queue) -> R) -> R {
    let mut g = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Queue::default))
}

/// One event at a time: its registry decision, host texture and upload.
pub(super) static EVENT: Mutex<()> = Mutex::new(());

thread_local! {
    static READ: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Who reads title memory through [`with_runs`] (counted apart where pages
/// are not there): an entry's read by the texture thread, by a drain (one
/// it reached first, over the upload bound, or again after a write of
/// ours), a texture object's host copy at its event or making, the check's
/// hash.
#[derive(Clone, Copy)]
pub(super) enum Reader {
    Thread,
    Drain,
    Object,
    #[cfg(feature = "diagnostics")]
    Check,
}

/// `f` with `size` bytes from `address` of which only the pieces `runs`
/// (offset, length) are read from title memory (pages not there read as
/// zeros; counted by `reader`); the bytes between them are whatever this
/// thread's buffer held, and nothing may look at them. Also returns, in
/// diagnostics builds, the bytes of the runs that were not there (by
/// 64 KiB block, `crate::texture::mapped_bytes`; 0 in other builds).
pub(super) fn with_runs<R>(
    address: u64,
    size: usize,
    runs: &[(u64, u64)],
    reader: Reader,
    f: impl FnOnce(&[u8]) -> R,
) -> (R, u64) {
    READ.with(|read| {
        let mut read = read.borrow_mut();
        if read.len() < size {
            read.resize(size, 0);
        }
        let bytes = &mut read[..size];
        #[cfg_attr(not(feature = "diagnostics"), allow(unused_mut))]
        let mut missing = 0;
        let zone = vectraseco_tracy::zone!("texture events: read the title's memory");
        for &(at, len) in runs {
            let (at, len) = (at as usize, len as usize);
            let Some(piece) = bytes.get_mut(at..at + len) else {
                continue;
            };
            let from = address + at as u64;
            if !crate::host::read_title(from as *const u8, piece) {
                add(UNREADABLE + reader as usize, 1);
                #[cfg(feature = "diagnostics")]
                {
                    missing += (len as u64)
                        .saturating_sub(crate::texture::mapped_bytes(from as *const u8, len));
                }
                // The piecewise copy skips what is not there: zeros first,
                // not the bytes of an earlier read of this thread's.
                piece.fill(0);
                crate::host::copy_mapped(piece.as_mut_ptr(), from as *const u8, len, false);
            }
        }
        drop(zone);
        (f(bytes), missing)
    })
}

/// Diagnostics: the levels an entry shows were not all there at its read
/// (`missing` bytes of them, read as zeros): counted, and followed until a
/// later event at the address or the entry's release ([`NOT_THERE`]), so
/// the report says how long such zeros were shown. Called with the
/// registry's lock held.
#[cfg(feature = "diagnostics")]
fn not_there(
    r: &Registry,
    entry: (u64, u64),
    shape: &Shape,
    missing: u64,
    at_drain: bool,
    frame: u64,
) {
    if missing == 0 {
        return;
    }
    add(MISSING_READS, 1);
    add(MISSING_BYTES, missing);
    let shown: u64 = shape.runs.iter().map(|r| r.1).sum();
    let seen = format!(
        "{missing:#x} of the {shown:#x} bytes of its shown levels not there at its {} read",
        if at_drain { "drain's" } else { "event's" },
    );
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 16 {
        tracing::warn!(
            entry = %described(r, entry.0, frame),
            seen = %seen,
            "texture events: the levels an entry shows were not all there at its read (zeros shown until a later \
             event at its address or its release; followed)"
        );
    }
    follow(NOT_THERE, entry, None, frame, seen);
}

/// Diagnostics: the first title level of `shape` from which every level's
/// bytes at `address` are there now (by 64 KiB block,
/// `crate::texture::mapped_bytes`), the levels from `l` on being the pieces
/// [`runs`] gives for `l` (the smaller levels first in each slice). Where
/// the layout's slices are not the title's (3D, thick), all or nothing.
/// `crate::texlevels::NONE_THERE`: not even the smallest level.
#[cfg(feature = "diagnostics")]
pub(super) fn complete_from(address: u64, shape: &Shape) -> u32 {
    let there = |pieces: &[(u64, u64)]| {
        pieces.iter().all(|&(at, len)| {
            crate::texture::mapped_bytes((address + at) as *const u8, len as usize) >= len
        })
    };
    (shape.held..shape.layout.desc.mips.max(shape.held + 1))
        .find(|&level| match runs(&shape.layout, level) {
            Some(pieces) => there(&pieces),
            None => level == shape.held && there(&shape.runs),
        })
        .unwrap_or(crate::texlevels::NONE_THERE)
}
