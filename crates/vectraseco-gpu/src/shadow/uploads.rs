use super::*;

/// How the layer registers a title buffer (`crate::wcheap::registering`).
pub(crate) enum Registered {
    /// Mirrored, as any title memory.
    Mirrored,
    /// A buffer of the write-combined heap the GPU owns (`crate::wcheap`):
    /// with whether it has bytes the CPU wrote (initial data).
    Taken(bool),
    /// A buffer object of `crate::bufobj`.
    Uploaded(Arc<crate::bufobj::Object>),
}

/// A title buffer exists at `start` (`len` bytes). Inside the title's
/// creation of a buffer the write-combined heap gives to the GPU
/// (`crate::wcheap::registering`), it is taken here, before anything can
/// ask for its copy: a copy of another title buffer still registered over
/// its bytes (the buffer that had the address before, kept past its
/// release) is let go first, and windows outside buffers already over it
/// are counted (`crate::regions::Refused::WindowBefore`). Inside the
/// creation of a buffer object of `crate::bufobj` this registration is the
/// object's, and other title buffers still registered over its bytes are
/// let go the same way.
pub(crate) fn register(resource: usize, start: u64, len: u64) {
    let class = crate::wcheap::registering(start as usize, len as usize);
    insert(resource, start, len, class);
}

/// The buffer object `object` (`crate::bufobj`), which no resource of the
/// API registered inside its creation, at the creation's return: with
/// count x stride, under no resource (key 0).
pub(crate) fn register_object(object: Arc<crate::bufobj::Object>) {
    let (start, len) = (object.start as u64, object.len as u64);
    insert(0, start, len, Registered::Uploaded(object));
}

/// Whether a registered title buffer shares a byte with `[start, start +
/// len)`.
pub(crate) fn meets_registered(start: usize, len: usize) -> bool {
    let (start, end) = (start as u64, (start + len.max(1)) as u64);
    buffers()
        .range(..(end, 0))
        .rev()
        .take(256)
        .any(|(_, e)| e.end > start)
}

pub(super) fn insert(resource: usize, start: u64, len: u64, class: Registered) {
    let end = start + len;
    let take = match class {
        Registered::Taken(data) => Some(data),
        _ => None,
    };
    let uploaded = matches!(class, Registered::Uploaded(_));
    let mut stale: Vec<Arc<Shadow>> = Vec::new();
    // The end of an entry this one replaces under the same key, if longer:
    // its range is told changed too.
    let mut told = end;
    {
        let mut map = buffers_mut();
        // Another buffer registered over a buffer object in its class: its
        // entry is not the object's (counted, must be 0).
        if !uploaded
            && crate::bufobj::any()
            && map
                .range(..(end, 0))
                .rev()
                .take(256)
                .any(|(_, e)| e.end > start && e.object.as_ref().is_some_and(|o| o.in_class()))
        {
            crate::bufobj::registered_over(start as usize, len as usize);
        }
        if take.is_some() || uploaded {
            let over: Vec<(u64, usize)> = map
                .range(..(end, 0))
                .rev()
                .take(256)
                .filter(|(k, e)| e.end > start && (k.1 != resource || uploaded))
                .map(|(k, _)| *k)
                .collect();
            for key in over {
                let gone = map.remove(&key);
                if let Some(entry) = &gone {
                    crate::descriptor::stage::changed(key.0, entry.end);
                }
                let gone = gone.and_then(|e| e.shadow);
                if take.is_some() {
                    crate::wcheap::stale_entry(gone.is_some());
                }
                stale.extend(gone);
            }
        }
        let (taken, upload, object) = match class {
            Registered::Mirrored => (false, false, None),
            Registered::Taken(data) => (true, data, None),
            Registered::Uploaded(object) => (false, false, Some(object)),
        };
        insert_entry(
            &mut map,
            (start, resource),
            Entry {
                end,
                shadow: None,
                taken,
                upload,
                object,
            },
            &mut told,
            &mut stale,
        );
        // The buffer answers for its range from now on (and the one it
        // replaced no more for its own). Told under the lock, as every
        // other change is: no find sees the new map with the old count.
        crate::descriptor::stage::changed(start, told);
    }
    for shadow in stale {
        crate::host::retire(shadow);
    }
    if take.is_some() {
        let windows = {
            let loose = LOOSE.lock().unwrap_or_else(|e| e.into_inner());
            loose
                .range((start.saturating_sub(WINDOW), 0)..(end, 0))
                .filter(|(k, _)| k.0 + k.1 > start)
                .count()
        };
        for _ in 0..windows {
            crate::regions::refused(
                crate::regions::Refused::WindowBefore,
                start as usize,
                len as usize,
            );
        }
    }
}

/// The buffer object `object` (`crate::bufobj`) is released, or another
/// creation took its memory: its entries go, however they were registered,
/// with their copies, which the lists and uploads that hold them keep
/// alive.
pub(crate) fn let_go_object(object: &Arc<crate::bufobj::Object>) {
    let start = object.start as u64;
    let gone: Vec<Arc<Shadow>> = {
        let mut map = buffers_mut();
        let keys: Vec<(u64, usize)> = map
            .range((start, 0)..=(start, usize::MAX))
            .filter(|(_, e)| e.object.as_ref().is_some_and(|o| Arc::ptr_eq(o, object)))
            .map(|(k, _)| *k)
            .collect();
        keys.into_iter()
            .filter_map(|k| map.remove(&k))
            .filter_map(|e| {
                crate::descriptor::stage::changed(start, e.end);
                e.shadow
            })
            .collect()
    };
    for shadow in gone {
        crate::host::retire(shadow);
    }
}

/// A write lock on the buffer object `object` (`crate::bufobj`) closed:
/// the whole object goes up from title memory to its copy, ordered before
/// the next submission ([`owned_sends`]); before its first use nothing
/// does (that use reads title memory).
pub(crate) fn object_written(object: &Arc<crate::bufobj::Object>) -> crate::bufobj::Closed {
    let start = object.start as u64;
    let shadow = {
        let map = buffers();
        map.range((start, 0)..=(start, usize::MAX))
            .find(|(_, e)| e.object.as_ref().is_some_and(|o| Arc::ptr_eq(o, object)))
            .and_then(|(_, e)| e.shadow.clone())
            .filter(|s| s.uploaded.is_some())
    };
    match shadow {
        Some(shadow) => {
            owned_upload(&shadow, Upload::Written);
            crate::bufobj::Closed::Sent
        }
        None => crate::bufobj::Closed::BeforeUse,
    }
}

/// The taken buffer at `start` (`crate::wcheap`) closed a write lock: the
/// whole buffer goes up from title memory to its copy, ordered before the
/// next submission ([`owned_sends`]), or when the copy is made if it is not
/// yet. Some(true) if it went up now, Some(false) if it waits for the copy,
/// None if no taken buffer is registered there.
pub(crate) fn taken_written(start: u64) -> Option<bool> {
    // Its copy made, as at most closes: found with the table left as it is.
    let made = buffers()
        .range((start, 0)..=(start, usize::MAX))
        .map(|(_, e)| e)
        .find(|e| e.taken)
        .and_then(|e| e.shadow.clone().filter(|s| s.taken));
    if let Some(shadow) = made {
        owned_upload(&shadow, Upload::Written);
        return Some(true);
    }
    let shadow = {
        let mut map = buffers_mut();
        let entry = map
            .range_mut((start, 0)..=(start, usize::MAX))
            .map(|(_, e)| e)
            .find(|e| e.taken)?;
        match &entry.shadow {
            Some(shadow) if shadow.taken => shadow.clone(),
            _ => {
                entry.upload = true;
                return Some(false);
            }
        }
    };
    owned_upload(&shadow, Upload::Written);
    Some(true)
}

/// The readback object at `start` (`crate::copyback`) holds a CPU write
/// found at a lock's close: the whole object goes up from title memory to
/// its copy ahead of the next submission, or when the copy is made if it is
/// not yet. True if it went up now.
pub(crate) fn readback_written(start: u64) -> bool {
    let shadow = {
        let mut map = buffers_mut();
        let Some(entry) = map
            .range_mut((start, 0)..=(start, usize::MAX))
            .map(|(_, e)| e)
            .find(|e| e.taken)
        else {
            return false;
        };
        match &entry.shadow {
            Some(shadow) if shadow.readback.is_some() => shadow.clone(),
            _ => {
                entry.upload = true;
                return false;
            }
        }
    };
    owned_upload(&shadow, Upload::Readback);
    true
}

/// The taken buffer at `start` is released (`crate::wcheap`): out of the
/// table with its copy, which the lists that hold it keep alive. Returns
/// whether one was there.
pub(crate) fn let_go_taken(start: u64) -> bool {
    let gone: Vec<Option<Arc<Shadow>>> = {
        let mut map = buffers_mut();
        let keys: Vec<(u64, usize)> = map
            .range((start, 0)..=(start, usize::MAX))
            .filter(|(_, e)| e.taken)
            .map(|(k, _)| *k)
            .collect();
        keys.into_iter()
            .filter_map(|k| map.remove(&k))
            .map(|e| {
                crate::descriptor::stage::changed(start, e.end);
                e.shadow
            })
            .collect()
    };
    let any = !gone.is_empty();
    for shadow in gone.into_iter().flatten() {
        crate::host::retire(shadow);
    }
    any
}

/// Why a taken buffer's or a buffer object's bytes go up from title
/// memory.
#[derive(Clone, Copy)]
pub(crate) enum Upload {
    /// Its initial data, or a write lock closed before its copy was made
    /// (a buffer object: its first use).
    First,
    /// A write lock closed.
    Written,
    /// A readback object's CPU write, found at a lock's close
    /// (`crate::copyback`, which counts it).
    Readback,
}

/// An upload of title memory to a copy in the card's memory, waiting for
/// the next submission ([`owned_sends`]): the caller copies `len` bytes
/// from `offset` in `upload` to `at` in `copy` ahead of the submission's
/// lists.
pub(crate) struct OwnedSend {
    pub(crate) copy: Arc<Shadow>,
    pub(crate) upload: ID3D12Resource,
    pub(crate) offset: u64,
    pub(crate) at: u64,
    pub(crate) len: u64,
    /// The upload arena it was cut from (`crate::staging::Piece`); none for
    /// a buffer of its own, which the caller retires once it is on the queue.
    arena: Option<usize>,
}

impl OwnedSend {
    /// Whether `upload` is a buffer of its own (retired by the caller).
    pub(crate) fn own_buffer(&self) -> bool {
        self.arena.is_none()
    }
}

/// The uploads waiting, and the upload memory they are cut from.
pub(super) struct Sends {
    sends: Vec<OwnedSend>,
    staging: crate::staging::Staging,
}

static OWNED_SENDS: Mutex<Sends> = Mutex::new(Sends {
    sends: Vec::new(),
    staging: crate::staging::Staging::new(
        "upload memory of buffer objects and taken buffers",
        true,
        crate::bufobj::upload_memory,
    ),
});

pub(crate) fn trim_uploads(finished: u64, now: u64) {
    let released = match OWNED_SENDS.try_lock() {
        Ok(mut sends) => sends.staging.trim(finished, now),
        Err(_) => return,
    };
    if !released.is_empty() {
        tracing::debug!(
            arenas = released.len(),
            "buffer objects: released idle upload arenas"
        );
    }
}

/// Whether [`OWNED_SENDS`] may hold any (asked at every submission).
static OWNED_WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Uploads of taken buffers' bytes since the start, by [`Upload`]: count
/// and bytes each, then those that found no upload buffer.
pub(crate) static OWNED_UPLOADS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// [`OWNED_SENDS`] taken for a copy's first upload ([`Upload::First`]) by
/// [`lookup`], with the piece of upload memory cut for it: under the table's
/// write lock, before the copy is stored in the table and before that lock
/// is let go. The caller stores the copy, lets the table go and queues the
/// upload ([`owned_upload_held`]). Another thread finds the copy only once
/// the table is let go, so its next submission ([`owned_sends`]) waits for
/// this lock and takes the upload, and a close's upload of the copy
/// ([`object_written`], [`taken_written`], [`readback_written`]) queues
/// behind it, with later bytes. A submission asks first whether any upload
/// waits ([`owned_sends_waiting`]): told so here, before the table is let
/// go.
///
/// The piece is cut here, before anything is stored: `Err` where upload
/// memory must be made first. The caller then stores nothing, lets both
/// locks go, makes it ([`crate::staging::Want::make`]) and tries the store
/// again with it (`made`), so that the copy is never in the table while its
/// first upload is not queued and [`OWNED_SENDS`] is free. What of `made`
/// is not used stays in it, for the caller to drop with no lock held.
///
/// The one place the two locks nest, in this order. Nothing done under
/// [`OWNED_SENDS`] takes the table's lock, waits for a thread that holds
/// it, or makes memory on the host: the cut from upload memory made
/// already, the store of the copy with what goes with it (the buffer
/// object's first use, the readback's note of its copy, the staged views'
/// change: locks of their own, under which nothing else is taken), the
/// read of title memory (it does not wait for a change of the mapping,
/// `crate::safecopy::read`), and the counts' and checks' own locks. Its
/// cost: the table's write lock, which every recording thread's
/// find waits for, is held while this waits for an upload under way on
/// another thread (a cut and a read of title memory), at a copy's first use
/// only; this copy's own bytes are read with the table let go.
pub(super) fn first_sends(
    len: u64,
    made: &mut Option<crate::staging::Made>,
) -> Result<(std::sync::MutexGuard<'static, Sends>, crate::staging::Piece), crate::staging::Want> {
    let mut sends = OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
    let piece = sends.staging.cut_from(len, made)?;
    OWNED_WAITING.store(true, Ordering::Release);
    Ok((sends, piece))
}

/// The least bytes of a buffer object whose later uploads take only what
/// changed: under it an asking of the kernel costs about what the copy does.
/// (Counted in the game: 24 MB a frame went up in 69 uploads, 7% of it
/// changed; 84% of it was in the 13 uploads of buffers over this.)
const PART_LEAST: u64 = 512 << 10;

/// What the kernel said of a buffer's writes, asked before its upload: the
/// asking, and the pages written with the asking that last found each.
pub(super) type Asked = (u64, Vec<(usize, u64)>);

/// The kernel's answer for the upload of `shadow`'s bytes at a write lock's
/// close; `None` where they go up whole whatever changed. Only a buffer
/// object's do not: nothing but its uploads writes its copy
/// (`crate::bufobj`), so what did not change is there already. Shaders write
/// a taken buffer's copy, and its upload puts the title's bytes back.
fn asked_for(shadow: &Shadow, why: Upload) -> Option<Asked> {
    let object = shadow.uploaded.as_ref()?;
    if !matches!(why, Upload::Written) || shadow.len < PART_LEAST || !object.in_class() {
        return None;
    }
    crate::watch::writes_fresh(shadow.start as usize, (shadow.start + shadow.len) as usize)
}

/// The part `[from, to)` of the `len` bytes at `start` that goes up, by
/// `asked`: from the first page written since the asking `went` to the last
/// (none written: an empty part). All of it with no answer, or where no
/// upload was asked about before (`went` is 0).
///
/// An upload asks before it reads, and notes its asking with the upload
/// queued, in one section of [`OWNED_SENDS`]. A write the asking did not see
/// is in a later one; one that another asker found first is in the journal
/// under that asking's number, which is higher than any upload's before it.
/// Two closes that ask in one order and queue in the other send nothing
/// less: the first to queue with the higher number read what both found.
pub(super) fn part_to_send(asked: Option<&Asked>, went: u64, start: u64, len: u64) -> (u64, u64) {
    let Some((_, pages)) = asked.filter(|_| went != 0) else {
        return (0, len);
    };
    const PAGE: u64 = crate::watch::PAGE as u64;
    let mut new = pages.iter().filter(|p| p.1 > went).map(|p| p.0 as u64);
    let Some(first) = new.next() else {
        return (0, 0);
    };
    let last = new.next_back().unwrap_or(first);
    (
        (first * PAGE).saturating_sub(start).min(len),
        ((last + 1) * PAGE).saturating_sub(start).min(len),
    )
}

/// The bytes of title memory under the copy `shadow` (a taken buffer's, a
/// buffer object's), now, into upload memory that goes to the copy on the
/// card ahead of the next submission's lists ([`owned_sends`];
/// `Host::small_send`). The piece is cut, the bytes read and the upload
/// queued in one section of [`OWNED_SENDS`]: a later upload holds later
/// bytes, whichever threads make them. Upload memory is made with the lock
/// let go (`crate::staging`): the submitting thread waits for this lock.
///
/// A big buffer object's go up only from the first page the title wrote
/// since the last upload to the last ([`part_to_send`]).
fn owned_upload(shadow: &Arc<Shadow>, why: Upload) {
    let asked = asked_for(shadow, why);
    let mut made: Option<crate::staging::Made> = None;
    loop {
        let mut sends = OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
        let went = shadow.went.load(Ordering::Relaxed);
        let part = part_to_send(asked.as_ref(), went, shadow.start, shadow.len);
        if part.0 == part.1 && shadow.len != 0 {
            nothing_new(sends, shadow, asked.as_ref().map_or(0, |a| a.0));
            drop(made);
            return;
        }
        match sends.staging.cut_from(part.1 - part.0, &mut made) {
            Ok(piece) => {
                if let Some((now, _)) = &asked {
                    shadow.went.store(went.max(*now), Ordering::Relaxed);
                }
                owned_upload_held(sends, piece, shadow, why, part);
                // (Made for another length: dropped unlocked.)
                drop(made);
                return;
            }
            Err(want) => {
                drop(sends);
                drop(made.take());
                match want.make() {
                    Some(m) => made = Some(m),
                    None => {
                        no_upload(shadow);
                        return;
                    }
                }
            }
        }
    }
}

/// No upload memory could be made for the copy `shadow`'s upload: its bytes
/// did not go up (counted; said once).
pub(super) fn no_upload(shadow: &Shadow) {
    if shadow.uploaded.is_some() {
        crate::bufobj::no_upload();
    } else if OWNED_UPLOADS[4].fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::warn!(
            start = format_args!("{:#x}", shadow.start),
            len = shadow.len,
            "taken buffer: its bytes could not go up to its copy, no upload buffer"
        );
    }
}

/// A write lock on the big buffer object under `shadow` closed with no page
/// of it written since its last upload, by the asking `now`: nothing goes up.
fn nothing_new(sends: std::sync::MutexGuard<'static, Sends>, shadow: &Arc<Shadow>, now: u64) {
    shadow.went.fetch_max(now, Ordering::Relaxed);
    let Some(object) = &shadow.uploaded else {
        return;
    };
    #[cfg(not(feature = "diagnostics"))]
    crate::bufobj::sent(object, crate::bufobj::Sent::Close, &[]);
    #[cfg(feature = "diagnostics")]
    {
        let mut beside = vec![0u8; shadow.len as usize];
        if !crate::host::read_title(shadow.start as *const u8, &mut beside) {
            beside.fill(0);
        }
        crate::bufobj::sent(object, crate::bufobj::Sent::Close, &beside);
        let went = shadow.went.load(Ordering::Relaxed);
        crate::sendstat::holds(shadow.id, shadow.start as usize, &beside, (0, 0), went);
        drop(sends);
        crate::sendstat::sent(shadow.start as usize, &beside, 0);
    }
    #[cfg(not(feature = "diagnostics"))]
    drop(sends);
}

/// [`owned_upload`] with [`OWNED_SENDS`] held already (`sends`) and the
/// piece of upload memory cut in that same section (`piece`, of the bytes
/// of `part` at least; for its first upload, of [`Shadow::first_upload`]).
/// `part` is what of the buffer goes up, from and to; all of it but for a
/// buffer object's.
pub(super) fn owned_upload_held(
    mut sends: std::sync::MutexGuard<'static, Sends>,
    piece: crate::staging::Piece,
    shadow: &Arc<Shadow>,
    why: Upload,
    part: (u64, u64),
) {
    let len = part.1 - part.0;
    let crate::staging::Piece {
        buffer: upload,
        offset,
        data,
        arena,
    } = piece;
    let sent = match why {
        Upload::First => shadow.first_upload(),
        Upload::Written | Upload::Readback => len,
    };
    // SAFETY: the upload memory's mapping, `sent` bytes at least, and
    // `sent` is no less than `len`.
    unsafe { std::ptr::write_bytes(data.add(len as usize), 0, (sent - len) as usize) };
    // SAFETY: the upload memory's mapping, `len` bytes at least.
    let into = unsafe { std::slice::from_raw_parts_mut(data, len as usize) };
    // What went up, for the count of what of it was new (`crate::sendstat`).
    #[cfg(feature = "diagnostics")]
    let mut went: Option<Vec<u8>> = None;
    match &shadow.uploaded {
        Some(object) => {
            let why = match why {
                Upload::First => crate::bufobj::Sent::First,
                Upload::Written | Upload::Readback => crate::bufobj::Sent::Close,
            };
            // Diagnostics builds' check hashes what goes up: read beside,
            // not from the upload memory (write-combined).
            #[cfg(feature = "diagnostics")]
            {
                let mut beside = vec![0u8; shadow.len as usize];
                if !crate::host::read_title(shadow.start as *const u8, &mut beside) {
                    beside.fill(0);
                }
                into.copy_from_slice(&beside[part.0 as usize..part.1 as usize]);
                crate::bufobj::sent(object, why, &beside);
                crate::sendstat::holds(
                    shadow.id,
                    shadow.start as usize,
                    &beside,
                    (part.0 as usize, part.1 as usize),
                    shadow.went.load(Ordering::Relaxed),
                );
                went = Some(beside);
            }
            #[cfg(not(feature = "diagnostics"))]
            {
                if !crate::host::read_title((shadow.start + part.0) as *const u8, into) {
                    into.fill(0);
                }
                crate::bufobj::sent(object, why, into);
            }
        }
        None => {
            // A readback object: what goes up is what the layer left on the
            // card, hashed beside (the upload memory is write-combined).
            if let Some(rb) = &shadow.readback {
                let mut beside = vec![0u8; len as usize];
                if !crate::host::read_title(shadow.start as *const u8, &mut beside) {
                    beside.fill(0);
                }
                into.copy_from_slice(&beside);
                crate::copyback::readbacks::sent_up(rb, &beside);
            } else {
                #[cfg(feature = "diagnostics")]
                {
                    let mut beside = vec![0u8; len as usize];
                    if !crate::host::read_title(shadow.start as *const u8, &mut beside) {
                        beside.fill(0);
                    }
                    into.copy_from_slice(&beside);
                    went = Some(beside);
                }
                // A page not readable reads as zeros.
                #[cfg(not(feature = "diagnostics"))]
                if !crate::host::read_title(shadow.start as *const u8, into) {
                    into.fill(0);
                }
            }
            if !matches!(why, Upload::Readback) {
                let i = why as usize * 2;
                OWNED_UPLOADS[i].fetch_add(1, Ordering::Relaxed);
                OWNED_UPLOADS[i + 1].fetch_add(len, Ordering::Relaxed);
            }
        }
    }
    sends.sends.push(OwnedSend {
        copy: shadow.clone(),
        upload,
        offset,
        at: part.0,
        len: sent,
        arena,
    });
    OWNED_WAITING.store(true, Ordering::Release);
    // With the uploads' lock let go: the submitting thread waits for it.
    #[cfg(feature = "diagnostics")]
    {
        drop(sends);
        if let Some(went) = went {
            crate::sendstat::sent(shadow.start as usize, &went, len);
        }
    }
}

/// Whether uploads of taken buffers or buffer objects wait for a
/// submission ([`owned_sends`]).
pub(crate) fn owned_sends_waiting() -> bool {
    OWNED_WAITING.load(Ordering::Acquire)
}

/// The uploads waiting, in the order they were made, taken by submission
/// `number`: the caller copies each ahead of the submission's lists and
/// retires the upload buffers of their own once they are on the queue. The
/// arenas they were cut from are used again once that submission has
/// finished.
pub(crate) fn owned_sends(number: u64) -> Vec<OwnedSend> {
    let mut s = OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
    OWNED_WAITING.store(false, Ordering::Release);
    let sends = std::mem::take(&mut s.sends);
    for send in &sends {
        send.copy.bytes_changed();
        s.staging.taken(send.arena, number);
    }
    sends
}
