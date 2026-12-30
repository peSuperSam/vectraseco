//! Zlib data already inflated, kept on disk: the title inflates the same
//! pieces of its files again and again as the streets around the player
//! change. A piece asked for a third time in a run is kept packed as LZ4
//! ([`super::lz4`]), and is served from there in later requests and runs:
//! unpacking that takes about half the processor time of inflating.
//!
//! Apart from the store of BCPack results ([`super::store`]), whose files and
//! format it does not touch, but with its keys: the file as the title opened
//! it (path, size, time), the place in it and the sizes. Pieces up to
//! [`LEAST`] bytes are not kept: there the request itself is the cost.
//!
//! **It only ever helps.** Nothing here makes a request fail or wait: a lock
//! somebody holds is taken for "not there"; a file that cannot be opened, read
//! or written turns the store, or the writing, off for the run; what does not
//! check is dropped and inflated from the title's file as before. A size read
//! from the disk is checked against the request and the file before it is used.
//!
//! **Size.** At most [`MOST`] bytes of data on a drive without seeks, and
//! [`MOST_SEEKING`] on any other, or `VSECO_DSTORAGE_CACHE_GB` where that is less (0: no store), and never the drive's last 10 GB
//! ([`Room`]). When it is full nothing more is kept. Where a file of the title
//! is found changed since its pieces were kept (an update), the store is
//! emptied at the next start.
//!
//! **Files**, in `inflated` of the storage cache: `data.bin`, the packed pieces one after
//! another, and `index.bin`, a record for each, written after its piece. Both
//! start with [`HEADER`]; another one empties both.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::hash::BuildHasherDefault;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use super::lz4::{self, Packer};
use super::store::{FileId, Key, KeyHasher, Room, read_all_at, write_all_at};
use super::{BCPACK, MEMORY_SOURCE, Request, ZLIB};

const MOST: u64 = 16 << 30;
/// On a spinning disk, or where Windows cannot tell: there each piece read
/// from here is one more seek.
const MOST_SEEKING: u64 = 8 << 30;
/// Pieces of more than this many bytes, and up to that many, are kept.
const LEAST: usize = 16 << 10;
const LARGEST: usize = 16 << 20;
/// The time a piece is asked for at which it is kept.
const SIGHT: u32 = 3;
/// Packed bytes a thread keeps room for from one read to the next.
const READ_KEPT: usize = 2 << 20;
/// Between two lines of what the store served.
const SAY_EVERY: Duration = Duration::from_secs(60);
/// Inflated bytes waiting to be packed.
const WAITING: u64 = 64 << 20;
/// The files' first bytes: what they are, and the version of all that
/// decides their bytes.
const HEADER: &[u8; 16] = b"vseco inflated1\0";
/// Key, place, packed length, inflated length, the packed bytes' sum, the
/// record's own.
const RECORD: usize = KEY + 8 + 4 + 4 + 4 + 4;
const KEY: usize = 48;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Loc {
    at: u64,
    packed: u32,
    len: u32,
    sum: u32,
}

type Index = HashMap<Key, Loc, BuildHasherDefault<KeyHasher>>;

struct Piece {
    key: Key,
    bytes: Vec<u8>,
}

struct Store {
    data: PathBuf,
    most: u64,
    index: RwLock<Index>,
    /// The size and time of each file with pieces here, by its path's hash.
    files: RwLock<HashMap<u64, (u64, u64)>>,
    queue: Mutex<VecDeque<Piece>>,
    wake: Condvar,
    waiting: AtomicU64,
    /// The index was read: pieces may be served.
    serving: AtomicBool,
    /// Pieces are taken.
    taking: AtomicBool,
    /// A file changed since: emptied at the next start.
    old: AtomicBool,
    seen: Seen,
    served: [AtomicU64; 2],
}

/// How often each piece was asked for in this run: by a hash of its key, a
/// tag of 24 bits and a count. A piece that meets another's place takes it.
struct Seen(Box<[AtomicU32]>);

impl Seen {
    fn new(bits: u32) -> Seen {
        Seen((0..1usize << bits).map(|_| AtomicU32::new(0)).collect())
    }

    /// Counts one more, and gives the count (up to 255).
    fn again(&self, key: &Key) -> u32 {
        let hash = key.mixed();
        let place = &self.0[hash as usize & (self.0.len() - 1)];
        let tag = (hash >> 40) as u32;
        let was = place.load(Relaxed);
        let count = if was >> 8 == tag { (was & 255) + 1 } else { 1 }.min(255);
        // (Two threads at once may count one: it is kept a sight later.)
        place.store(tag << 8 | count, Relaxed);
        count
    }
}

impl Store {
    fn new(dir: &Path, most: u64, seen_bits: u32) -> Store {
        Store {
            data: dir.join("data.bin"),
            most,
            index: RwLock::default(),
            files: RwLock::default(),
            queue: Mutex::default(),
            wake: Condvar::new(),
            waiting: AtomicU64::new(0),
            serving: AtomicBool::new(false),
            taking: AtomicBool::new(true),
            old: AtomicBool::new(false),
            seen: Seen::new(seen_bits),
            served: [const { AtomicU64::new(0) }; 2],
        }
    }

    fn stop_taking(&self) {
        self.taking.store(false, Relaxed);
        let left = std::mem::take(&mut *self.queue.lock().unwrap_or_else(|e| e.into_inner()));
        drop(left);
    }
}

static STORE: OnceLock<Store> = OnceLock::new();

/// Keeps inflated pieces in `dir` across runs. Read on a thread of its own.
pub(super) fn open(dir: &Path, cap: u64) {
    let most = cap.min(MOST);
    if most == 0 {
        return;
    }
    let dir = dir.join("inflated");
    if STORE.set(Store::new(&dir, most, 21)).is_err() {
        return;
    }
    let started = std::thread::Builder::new()
        .name("dstorage inflated".into())
        .spawn(move || {
            let Some(store) = STORE.get() else { return };
            // Behind all the title does: nothing waits for this thread.
            // SAFETY: the calling thread's pseudo-handle.
            unsafe {
                use windows_sys::Win32::System::Threading as w;
                w::SetThreadPriority(w::GetCurrentThread(), w::THREAD_PRIORITY_LOWEST);
            }
            match load(store, &dir) {
                Ok(files) => {
                    store.serving.store(true, std::sync::atomic::Ordering::Release);
                    write(store, files, &dir);
                }
                Err(error) => {
                    store.stop_taking();
                    tracing::warn!(dir = %dir.display(), %error, "inflated pieces: the store cannot be opened; everything is inflated as without it");
                }
            }
        });
    if started.is_err()
        && let Some(store) = STORE.get()
    {
        store.stop_taking();
    }
}

struct Files {
    data: std::fs::File,
    index: std::fs::File,
    data_end: u64,
    index_end: u64,
    /// The size the data stops at, on this drive.
    most: u64,
}

/// The size the store stops at, of the `most` asked for: less where the
/// drive pays for seeks, or may (`seeks`, as [`super::seek_penalty`] says).
fn most_on(most: u64, seeks: Option<bool>) -> u64 {
    if seeks == Some(false) {
        most
    } else {
        most.min(MOST_SEEKING)
    }
}

fn record(key: &Key, loc: Loc) -> [u8; RECORD] {
    let mut record = [0; RECORD];
    record[..KEY].copy_from_slice(key.bytes());
    record[KEY..KEY + 8].copy_from_slice(&loc.at.to_le_bytes());
    for (i, word) in [loc.packed, loc.len, loc.sum].iter().enumerate() {
        record[KEY + 8 + 4 * i..KEY + 12 + 4 * i].copy_from_slice(&word.to_le_bytes());
    }
    let own = zlib_rs::crc32::crc32(0, &record[..RECORD - 4]);
    record[RECORD - 4..].copy_from_slice(&own.to_le_bytes());
    record
}

/// The record's key and place, if it checks and lies in `data_len` bytes.
fn read_record(record: &[u8], data_len: u64) -> Option<(Key, Loc)> {
    let word = |at: usize| Some(u32::from_le_bytes(record.get(at..at + 4)?.try_into().ok()?));
    let loc = Loc {
        at: u64::from_le_bytes(record.get(KEY..KEY + 8)?.try_into().ok()?),
        packed: word(KEY + 8)?,
        len: word(KEY + 12)?,
        sum: word(KEY + 16)?,
    };
    let whole = zlib_rs::crc32::crc32(0, &record[..RECORD - 4]) == word(RECORD - 4)?
        && loc.at >= HEADER.len() as u64
        && loc.at.checked_add(u64::from(loc.packed))? <= data_len
        && loc.len as usize <= LARGEST
        && loc.packed < loc.len;
    whole.then_some((Key::from_bytes(record[..KEY].try_into().ok()?), loc))
}

/// Opens the two files, emptied if they are another version's, and reads the
/// index.
fn load(store: &Store, dir: &Path) -> std::io::Result<Files> {
    std::fs::create_dir_all(dir)?;
    let open = |name: &str| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            // Others may read; a second process does not write it.
            .share_mode(1)
            .open(dir.join(name))
    };
    let (data, index) = (open("data.bin")?, open("index.bin")?);
    let most = most_on(store.most, super::seek_penalty(&data));
    let start = HEADER.len() as u64;
    let ours = |file: &std::fs::File| {
        let mut found = [0; HEADER.len()];
        read_all_at(file, &mut found, 0).is_ok() && found == *HEADER
    };
    if !(ours(&data) && ours(&index)) {
        for file in [&index, &data] {
            file.set_len(0)?;
            write_all_at(file, HEADER, 0)?;
        }
        tracing::info!(dir = %dir.display(), "inflated pieces: a new store");
        return Ok(Files {
            data,
            index,
            data_end: start,
            index_end: start,
            most,
        });
    }
    let data_len = data.metadata()?.len();
    let mut records = vec![0; (index.metadata()?.len() - start) as usize];
    read_all_at(&index, &mut records, start)?;
    let (mut map, mut files) = (Index::default(), HashMap::new());
    let (mut data_end, mut bad) = (start, 0u64);
    let whole = records.chunks_exact(RECORD);
    let index_end = start + (whole.len() * RECORD) as u64;
    for r in whole {
        let Some((key, loc)) = read_record(r, data_len) else {
            bad += 1;
            continue;
        };
        data_end = data_end.max(loc.at + u64::from(loc.packed));
        files.insert(key.file().0, (key.file().1, key.file().2));
        map.insert(key, loc);
    }
    // Torn ends (a run that was killed) are written over.
    index.set_len(index_end)?;
    data.set_len(data_end)?;
    tracing::info!(
        dir = %dir.display(),
        pieces = map.len(),
        mb = data_end >> 20,
        cap_mb = most >> 20,
        bad,
        "inflated pieces: the store is read"
    );
    *store.index.write().unwrap_or_else(|e| e.into_inner()) = map;
    *store.files.write().unwrap_or_else(|e| e.into_inner()) = files;
    Ok(Files {
        data,
        index,
        data_end,
        index_end,
        most,
    })
}

/// When the writer said last how much the store served, and the count then.
#[derive(Default)]
struct Said {
    served: u64,
    at: Option<Instant>,
}

impl Said {
    /// Whether it is to say so `now`: once in [`SAY_EVERY`], if more was served.
    fn due(&mut self, served: u64, now: Instant) -> bool {
        let due = served != self.served && self.at.is_none_or(|at| now.duration_since(at) >= SAY_EVERY);
        if due {
            *self = Said { served, at: Some(now) };
        }
        due
    }
}

/// The writer: packs each piece handed over and puts it in the files, then
/// where it is found.
fn write(store: &Store, mut files: Files, dir: &Path) {
    let mut room = Room::new();
    let mut packer = Packer::new();
    let mut packed = Vec::new();
    let mut said = Said::default();
    loop {
        let piece = {
            let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
            let piece = queue.pop_front();
            if piece.is_none() {
                let waited = store.wake.wait_timeout(queue, SAY_EVERY);
                drop(waited);
            }
            piece
        };
        if store.old.load(Relaxed) {
            // The header goes, so the next start makes a new store. What
            // is there is served on: its keys name the files as they were.
            let _ = write_all_at(&files.index, &[0; HEADER.len()], 0);
            store.stop_taking();
            tracing::info!("inflated pieces: the title's files have changed; the store is emptied at the next start");
            return;
        }
        let Some(Piece { key, bytes }) = piece else {
            let served = store.served[0].load(Relaxed);
            // (Also woken for each piece handed over, whose turn is the next.)
            if said.due(served, Instant::now()) {
                tracing::info!(
                    served,
                    served_mb = store.served[1].load(Relaxed) >> 20,
                    store_mb = files.data_end >> 20,
                    "inflated pieces: served from the store in this run"
                );
            }
            if !store.taking.load(Relaxed) {
                // Nothing more comes, but the line above.
                std::thread::sleep(SAY_EVERY);
            }
            continue;
        };
        let result = put(store, &mut files, &mut room, &mut packer, &mut packed, key, &bytes, || {
            crate::modules::storage::disk_free(dir)
        });
        store.waiting.fetch_sub(bytes.len() as u64, Relaxed);
        match result {
            Ok(true) => {}
            Ok(false) => {
                store.stop_taking();
                tracing::info!(
                    mb = files.data_end >> 20,
                    "inflated pieces: the store is full, or its drive nearly so; nothing more is kept"
                );
            }
            Err(error) => {
                store.stop_taking();
                tracing::warn!(%error, "inflated pieces: a write failed; nothing more is kept in this run");
            }
        }
    }
}

/// Packs and stores one piece. False: there is no room for it.
#[allow(clippy::too_many_arguments)]
fn put(
    store: &Store,
    files: &mut Files,
    room: &mut Room,
    packer: &mut Packer,
    packed: &mut Vec<u8>,
    key: Key,
    bytes: &[u8],
    free: impl FnOnce() -> Option<u64>,
) -> std::io::Result<bool> {
    let known = |index: &Index| index.contains_key(&key);
    if known(&store.index.read().unwrap_or_else(|e| e.into_inner())) {
        return Ok(true);
    }
    packed.clear();
    // One that hardly shrinks would be read whole for little.
    if !packer.pack(bytes, bytes.len() / 10 * 9, packed) {
        return Ok(true);
    }
    let len = packed.len() as u64;
    if files.data_end + len > files.most || !room.allows(files.data_end, len, free) {
        return Ok(false);
    }
    let loc = Loc {
        at: files.data_end,
        packed: packed.len() as u32,
        len: bytes.len() as u32,
        sum: zlib_rs::crc32::crc32(0, packed),
    };
    write_all_at(&files.data, packed, loc.at)?;
    write_all_at(&files.index, &record(&key, loc), files.index_end)?;
    files.data_end += len;
    files.index_end += RECORD as u64;
    let (path, size, time) = key.file();
    // (Only this thread writes it; nearly every piece is of a file it has.)
    let has = store.files.read().unwrap_or_else(|e| e.into_inner()).get(&path) == Some(&(size, time));
    if !has {
        store.files.write().unwrap_or_else(|e| e.into_inner()).insert(path, (size, time));
    }
    store.index.write().unwrap_or_else(|e| e.into_inner()).insert(key, loc);
    Ok(true)
}

thread_local! {
    /// This thread's own handle on the data, and the packed bytes last read.
    static READER: RefCell<(Option<std::fs::File>, Vec<u8>)> = const { RefCell::new((None, Vec::new())) };
}

/// A request for a piece the store could have or keep.
pub(super) struct Wanted {
    store: &'static Store,
    key: Key,
    keep: bool,
}

/// The store's interest in a request: zlib alone, from a file, of a size
/// that pays.
pub(super) fn wanted(request: &Request, file: Option<&FileId>) -> Option<Wanted> {
    let size = request.destination_size as usize;
    if request.options & (ZLIB | BCPACK | MEMORY_SOURCE) != ZLIB || size <= LEAST || size > LARGEST {
        return None;
    }
    Some(Wanted::of(STORE.get()?, Key::of(file?, request)))
}

impl Wanted {
    fn of(store: &'static Store, key: Key) -> Wanted {
        let count = store.seen.again(&key);
        // The first sight of a piece asks whether its file is still the one
        // the store knows.
        if count == 1
            && let Ok(files) = store.files.try_read()
        {
            let (path, size, time) = key.file();
            if files.get(&path).is_some_and(|&known| known != (size, time)) && !store.old.swap(true, Relaxed) {
                store.wake.notify_one();
            }
        }
        Wanted {
            store,
            key,
            keep: count >= SIGHT && store.taking.load(Relaxed),
        }
    }

    /// Gives `then` the piece's packed form, if it is kept and checks.
    /// `then` says whether it was served: one that was not is forgotten.
    pub(super) fn serve(&self, size: usize, then: impl FnOnce(&Packed<'_>) -> bool) -> bool {
        let store = self.store;
        if !store.serving.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        let Some(loc) = store.index.try_read().ok().and_then(|index| index.get(&self.key).copied()) else {
            return false;
        };
        let served = loc.len as usize <= size
            && READER.with_borrow_mut(|(file, bytes)| {
                if file.is_none() {
                    // (Its writer has it open.)
                    *file = OpenOptions::new().read(true).share_mode(1 | 2).open(&store.data).ok();
                }
                let Some(file) = file else { return false };
                let need = loc.packed as usize;
                if bytes.len() < need {
                    bytes.resize(need, 0);
                } else if bytes.len() > READ_KEPT && need <= READ_KEPT {
                    // (A rare large piece's memory is not held for good.)
                    *bytes = vec![0; need];
                }
                let bytes = &mut bytes[..need];
                read_all_at(file, bytes, loc.at).is_ok()
                    && zlib_rs::crc32::crc32(0, bytes) == loc.sum
                    && then(&Packed {
                        block: bytes,
                        len: loc.len as usize,
                    })
            });
        if served {
            store.served[0].fetch_add(1, Relaxed);
            store.served[1].fetch_add(u64::from(loc.len), Relaxed);
            #[cfg(feature = "diagnostics")]
            super::again::served(self.key.mixed(), loc.packed, loc.len);
        } else if let Ok(mut index) = store.index.try_write() {
            index.remove(&self.key);
        }
        served
    }

    /// The piece's bytes, just inflated, are kept if it is their time and
    /// there is room for them in the queue.
    pub(super) fn keep(&self, bytes: &[u8]) {
        let (store, n) = (self.store, bytes.len() as u64);
        if !self.keep || bytes.len() <= LEAST {
            return;
        }
        if store.waiting.fetch_add(n, Relaxed) + n > WAITING {
            store.waiting.fetch_sub(n, Relaxed);
            return;
        }
        let piece = Piece {
            key: self.key,
            bytes: bytes.to_vec(),
        };
        if let Ok(mut queue) = store.queue.try_lock()
            && store.taking.load(Relaxed)
        {
            queue.push_back(piece);
            drop(queue);
            store.wake.notify_one();
        } else {
            store.waiting.fetch_sub(n, Relaxed);
        }
    }
}

/// A piece as the store keeps it. (One kept in memory would be this too.)
pub(super) struct Packed<'a> {
    block: &'a [u8],
    len: usize,
}

impl Packed<'_> {
    /// Into the first bytes of `out`: how many.
    pub(super) fn unpack(&self, out: &mut [u8]) -> Option<usize> {
        lz4::unpack(self.block, out.get_mut(..self.len)?)?;
        Some(self.len)
    }
}

#[cfg(test)]
mod tests {
    use super::super::lz4::tests::{Dice, sample};
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("vseco-inflated-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn key(file: u64, time: u64, offset: u64) -> Key {
        let mut bytes = [0; KEY];
        for (i, word) in [file, 1_000_000, time, offset].iter().enumerate() {
            bytes[8 * i..8 * i + 8].copy_from_slice(&word.to_le_bytes());
        }
        Key::from_bytes(bytes)
    }

    fn opened(dir: &Path, most: u64) -> (&'static Store, Files) {
        let store: &'static Store = Box::leak(Box::new(Store::new(dir, most, 12)));
        let files = load(store, dir).unwrap();
        store.serving.store(true, Relaxed);
        (store, files)
    }

    fn put_one(store: &Store, files: &mut Files, key: Key, bytes: &[u8], free: Option<u64>) -> bool {
        let (mut room, mut packed) = (Room::new(), Vec::new());
        put(store, files, &mut room, &mut Packer::new(), &mut packed, key, bytes, || free).unwrap()
    }

    fn served(store: &'static Store, key: Key, size: usize) -> Option<Vec<u8>> {
        // (Each test has files of its own.)
        READER.with_borrow_mut(|r| r.0 = None);
        let mut out = vec![0; size];
        let mut n = None;
        let wanted = Wanted { store, key, keep: false };
        wanted.serve(size, |packed| {
            n = packed.unpack(&mut out);
            n.is_some()
        });
        out.truncate(n?);
        Some(out)
    }

    const FREE: Option<u64> = Some(1 << 40);

    #[test]
    fn what_was_served_is_said_once_a_minute_and_only_if_more_was() {
        let (mut said, start) = (Said::default(), Instant::now());
        let steps = [(0, 0), (1, 5), (2, 9), (60, 64), (61, 65), (62, 65), (200, 65), (201, 66)];
        let due = steps.map(|(s, served)| said.due(served, start + Duration::from_secs(s)));
        assert_eq!(due, [false, true, false, false, true, false, false, true]);
        assert!(!said.due(67, start + Duration::from_secs(260)));
        assert!(said.due(67, start + Duration::from_secs(261)));
    }

    #[test]
    fn pieces_are_served_again_after_a_restart() {
        let folder = Folder::new("restart");
        let mut dice = Dice(3);
        let pieces: Vec<Vec<u8>> = (0..12).map(|i| sample(&mut dice, 20_000 + i * 30_011)).collect();
        {
            let (store, mut files) = opened(&folder.0, MOST);
            for (i, bytes) in pieces.iter().enumerate() {
                assert!(put_one(store, &mut files, key(1, 5, i as u64), bytes, FREE));
                assert!(served(store, key(1, 5, i as u64), bytes.len()).as_ref() == Some(bytes));
            }
            // Killed while it wrote: a torn record and data nobody names.
            write_all_at(&files.index, &[7; 30], files.index_end).unwrap();
            write_all_at(&files.data, &[7; 999], files.data_end).unwrap();
        }
        let (store, mut files) = opened(&folder.0, MOST);
        for (i, bytes) in pieces.iter().enumerate() {
            // A larger destination takes it; a smaller one does not.
            assert!(served(store, key(1, 5, i as u64), bytes.len() + 9).as_ref() == Some(bytes));
        }
        assert_eq!(served(store, key(1, 6, 0), 1 << 20), None);
        assert_eq!(served(store, key(1, 5, 0), pieces[0].len() - 1), None);
        assert!(put_one(store, &mut files, key(1, 5, 99), &pieces[3], FREE));
        assert!(served(store, key(1, 5, 99), pieces[3].len()).as_ref() == Some(&pieces[3]));
    }

    #[test]
    fn a_damaged_piece_is_dropped_and_a_damaged_record_ignored() {
        let folder = Folder::new("damage");
        let bytes = sample(&mut Dice(8), 60_000);
        {
            let (store, mut files) = opened(&folder.0, MOST);
            for i in 0..3 {
                assert!(put_one(store, &mut files, key(1, 5, i), &bytes, FREE));
            }
            let first = store.index.read().unwrap()[&key(1, 5, 0)];
            write_all_at(&files.data, &[1, 2, 3, 4], first.at + 50).unwrap();
            assert_eq!(served(store, key(1, 5, 0), 60_000), None);
            assert!(!store.index.read().unwrap().contains_key(&key(1, 5, 0)));
            let second = HEADER.len() as u64 + RECORD as u64;
            write_all_at(&files.index, &[0xFF; 8], second + KEY as u64 + 8).unwrap();
        }
        let (store, _files) = opened(&folder.0, MOST);
        assert_eq!(store.index.read().unwrap().len(), 2);
        assert!(served(store, key(1, 5, 2), 60_000) == Some(bytes));
    }

    #[test]
    fn only_a_drive_without_seeks_gets_the_larger_store() {
        assert_eq!(most_on(MOST, Some(false)), MOST);
        assert_eq!(most_on(MOST, Some(true)), MOST_SEEKING);
        assert_eq!(most_on(MOST, None), MOST_SEEKING);
        // What the user asked for stays the most, on any drive.
        assert_eq!(most_on(1 << 30, None), 1 << 30);
    }

    #[test]
    fn a_store_that_was_full_takes_more_under_a_larger_cap() {
        let folder = Folder::new("larger");
        let bytes = sample(&mut Dice(5), 100_000);
        let (store, mut files) = opened(&folder.0, 90_000);
        let mut kept = 0;
        while put_one(store, &mut files, key(1, 1, kept), &bytes, FREE) {
            kept += 1;
            assert!(kept < 100);
        }
        drop(files);
        let (store, mut files) = opened(&folder.0, 900_000);
        assert!(put_one(store, &mut files, key(1, 1, kept), &bytes, FREE));
        for i in 0..=kept {
            assert_eq!(served(store, key(1, 1, i), bytes.len()).as_deref(), Some(&bytes[..]));
        }
    }

    #[test]
    fn it_stops_at_its_cap_and_at_the_drives_last_ten_gigabytes() {
        let folder = Folder::new("room");
        let bytes = sample(&mut Dice(4), 100_000);
        let (store, mut files) = opened(&folder.0, 90_000);
        assert!(!put_one(store, &mut files, key(1, 1, 0), &bytes, Some(10 << 30)));
        assert!(!put_one(store, &mut files, key(1, 1, 0), &bytes, None));
        let mut kept = 0;
        while put_one(store, &mut files, key(1, 1, kept), &bytes, FREE) {
            kept += 1;
            assert!(kept < 100);
        }
        assert!(files.data_end <= 90_000);
        assert_eq!(store.index.read().unwrap().len() as u64, kept);
    }

    #[test]
    fn a_piece_is_kept_at_its_third_sight_and_a_changed_file_is_noticed() {
        let folder = Folder::new("sight");
        let (store, mut files) = opened(&folder.0, MOST);
        let bytes = sample(&mut Dice(6), 40_000);
        for sight in 1..=3 {
            Wanted::of(store, key(9, 1, 0)).keep(&bytes);
            assert_eq!(store.queue.lock().unwrap().len(), usize::from(sight == 3));
        }
        let piece = store.queue.lock().unwrap().pop_front().unwrap();
        assert!(put_one(store, &mut files, piece.key, &piece.bytes, FREE));
        assert!(served(store, key(9, 1, 0), 40_000) == Some(bytes));
        Wanted::of(store, key(9, 1, 7));
        Wanted::of(store, key(8, 2, 0));
        assert!(!store.old.load(Relaxed));
        Wanted::of(store, key(9, 2, 0));
        assert!(store.old.load(Relaxed));
    }

    #[test]
    fn a_folder_that_cannot_be_made_only_turns_it_off() {
        let folder = Folder::new("denied");
        let file = folder.0.join("a file");
        std::fs::write(&file, b"x").unwrap();
        let store = Store::new(&file, MOST, 4);
        assert!(load(&store, &file).is_err());
    }
}
