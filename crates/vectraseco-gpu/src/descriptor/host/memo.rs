pub(super) fn parse_copy_memo(raw: Option<&str>) -> bool {
    raw.map(str::trim).is_some_and(|v| {
        v.eq_ignore_ascii_case("1")
            || v.eq_ignore_ascii_case("on")
            || v.eq_ignore_ascii_case("true")
            || v.eq_ignore_ascii_case("yes")
    })
}

/// Whether opt-in per-list thread-local buffer copy memoization (`find_in_list`)
/// is enabled (`VSECO_COPY_MEMO`, default off / `0`; `1`/`on`/`true`/`yes` enables).
pub(crate) fn copy_memo() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_copy_memo(vectraseco_core::env::var("VSECO_COPY_MEMO").ok().as_deref());
        if on {
            tracing::info!("descriptor: VSECO_COPY_MEMO=1, per-list weak shadow copy memo enabled");
        }
        on
    })
}

/// Slots in a thread's per-list shadow lookup memo ([`CopyMemo`]).
const LIST_MEMO_SLOTS: usize = 64;

/// Direct-mapped per-list shadow lookup cache invalidated whenever the active
/// list, count of copy changes (`crate::descriptor::stage::copies`), or frame
/// counter (`crate::frame::current`) advances.
///
/// Stores `Weak<T>` rather than `Arc<T>` so thread-local slots never elevate
/// `Arc::strong_count` above 1 or pin idle streaming windows across threads
/// when a command list is closed or reset on another thread.
pub(super) struct CopyMemo<T> {
    list: usize,
    seq: u64,
    frame: u64,
    slots: Vec<Option<(u64, u64, std::sync::Weak<T>)>>,
    pub(super) filled: usize,
}

impl<T> Default for CopyMemo<T> {
    fn default() -> Self {
        Self {
            list: 0,
            seq: 0,
            frame: 0,
            slots: Vec::new(),
            filled: 0,
        }
    }
}

impl<T> CopyMemo<T> {
    fn clear(&mut self) {
        if self.filled > 0 {
            self.slots.iter_mut().for_each(|s| *s = None);
            self.filled = 0;
        }
        self.list = 0;
    }

    pub(super) fn clear_for(&mut self, list: usize) {
        if list == 0 || self.list == list {
            self.clear();
        }
    }

    fn slot_index(address: u64, len: u64) -> usize {
        let h =
            (address ^ (address >> 17) ^ len.rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        ((h >> 58) as usize) % LIST_MEMO_SLOTS
    }

    pub(super) fn get_or_insert_with(
        &mut self,
        list: usize,
        seq_before: u64,
        frame_before: u64,
        address: u64,
        len: u64,
        mut read_seq: impl FnMut() -> u64,
        mut read_frame: impl FnMut() -> u64,
        on_hit: impl FnOnce(&T),
        lookup: impl FnOnce(u64, u64) -> Option<std::sync::Arc<T>>,
    ) -> Option<std::sync::Arc<T>> {
        if self.list != list || self.seq != seq_before || self.frame != frame_before {
            self.clear();
            self.list = list;
            self.seq = seq_before;
            self.frame = frame_before;
        }
        if self.slots.is_empty() {
            self.slots.resize_with(LIST_MEMO_SLOTS, || None);
        }
        let i = Self::slot_index(address, len);
        if let Some((a, l, weak)) = &self.slots[i]
            && *a == address
            && *l == len
        {
            if let Some(arc) = weak.upgrade() {
                // Re-validate stage sequence and frame after upgrading the weak
                // handle: a concurrent stage::changed() between the initial
                // sequence read and the hit can leave the old Arc alive via
                // another list, so Weak::upgrade() alone cannot prove freshness.
                if read_seq() == seq_before && read_frame() == frame_before {
                    on_hit(&arc);
                    return Some(arc);
                }
                self.clear_for(list);
                drop(arc);
                return lookup(address, len);
            }
            // The cached target was evicted: clear the dead weak entry and fall
            // through to a fresh lookup.
            self.slots[i] = None;
            self.filled -= 1;
        }
        let found = lookup(address, len)?;
        // Only populate the cache if neither the stage sequence nor the frame
        // advanced while `lookup` ran; otherwise discard stale entries for this
        // list without caching a potentially superseded mapping.
        if read_seq() == seq_before && read_frame() == frame_before {
            if self.slots[i].is_none() {
                self.filled += 1;
            }
            self.slots[i] = Some((address, len, std::sync::Arc::downgrade(&found)));
        } else {
            self.clear_for(list);
        }
        Some(found)
    }
}

thread_local! {
    /// Address of the `HostList` whose draw/dispatch this thread is binding
    /// (`draw::State::bind`), or 0 outside a bind scope.
    pub(super) static MEMO_LIST: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Per-thread weak memo of `crate::shadow::find` lookups scoped to a single
    /// list, stage sequence, and frame.
    static COPY_MEMO: std::cell::RefCell<CopyMemo<crate::shadow::Shadow>> =
        std::cell::RefCell::new(CopyMemo::default());
}

/// RAII guard restoring [`MEMO_LIST`] when a bind scope exits.
/// Holds `None` when `VSECO_COPY_MEMO` is disabled so neither entry nor drop
/// touches `MEMO_LIST` TLS.
pub(crate) struct MemoScope(Option<usize>);

impl Drop for MemoScope {
    fn drop(&mut self) {
        if let Some(prev) = self.0 {
            MEMO_LIST.set(prev);
        }
    }
}

#[inline]
pub(super) fn memo_scope_with(list: usize, enabled: bool) -> MemoScope {
    if !enabled {
        return MemoScope(None);
    }
    let prev = MEMO_LIST.get();
    MEMO_LIST.set(list);
    MemoScope(Some(prev))
}

/// Scopes [`find_in_list`] lookups on this thread to `list` until dropped.
/// Returns a no-op guard without touching TLS when `VSECO_COPY_MEMO` is off.
#[inline]
pub(crate) fn memo_scope(list: usize) -> MemoScope {
    memo_scope_with(list, copy_memo())
}

/// Clears this thread's [`CopyMemo`] if it currently holds entries for `list`
/// (or unconditionally when `list == 0`).
#[inline]
pub(crate) fn clear_list_memo(list: usize) {
    if !copy_memo() {
        return;
    }
    COPY_MEMO.with(|m| m.borrow_mut().clear_for(list));
}

/// Looks up a title-memory shadow copy via the fed-heap fast path and this
/// thread's per-list weak [`CopyMemo`] while inside [`memo_scope`] and
/// `VSECO_COPY_MEMO=1`; falls back directly to [`crate::shadow::found`] without
/// touching TLS when `VSECO_COPY_MEMO` is off (default) or outside a bind scope.
#[track_caller]
pub(crate) fn find_in_list(address: u64, len: u64) -> Option<crate::shadow::Found> {
    use crate::shadow::Found;
    if !copy_memo() {
        return crate::shadow::found(address, len);
    }
    let list = MEMO_LIST.get();
    if list == 0 {
        return crate::shadow::found(address, len);
    }
    if let Some(fed) = crate::heapfeed::copy_holding(address, len) {
        return Some(Found::Lasting(fed));
    }
    let seq_before = crate::descriptor::stage::copies();
    let frame_before = crate::frame::current();
    let found = COPY_MEMO.with(|m| {
        m.borrow_mut().get_or_insert_with(
            list,
            seq_before,
            frame_before,
            address,
            len,
            crate::descriptor::stage::copies,
            crate::frame::current,
            |shadow| shadow.used_again(),
            crate::shadow::find,
        )
    });
    found.map(Found::Shared)
}
