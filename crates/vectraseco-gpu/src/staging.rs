//! Upload memory for bytes the CPU sends to buffers in the card's memory.
//! A user cuts a piece of `n` bytes, writes the bytes into it, and queues a
//! copy out of it; the submission that takes the copy marks the piece taken
//! by its number. Pieces are cut from arenas of [`ARENA`] bytes, and an arena
//! is cut from again once nothing waits in it and the highest submission
//! that took a piece of it has finished. A piece of more than
//! [`ARENA_PIECE_MOST`] bytes is an upload buffer of its own, which the
//! caller retires once its copy is on a queue.
//!
//! Each user keeps its own [`Staging`] behind its own lock (the buffer
//! objects' uploads, `crate::shadow`; the fed heap, `crate::heapfeed`):
//! pieces are cut only under it, and a piece is written by the thread it was
//! cut for alone.
//!
//! The lock protects the arenas; the host's call that makes upload memory is
//! made with no lock held, since the submitting thread waits for the users'
//! locks. So [`Staging::cut`] never makes memory: where no arena has room
//! and none is free, or the piece is a buffer of its own, it says what is
//! wanted ([`Want`]). The user lets its lock go, has it made
//! ([`Want::make`]), takes the lock again and cuts the piece from what was
//! made ([`Staging::cut_with`]). An arena made by a thread that another
//! thread's arena overtook meanwhile is a spare. Idle spares go back
//! after the load ([`Staging::trim`]).
//!
//! What the users keep for it: a piece's bytes are read after its copy has
//! its place in the queue, or in the same section of the user's lock, the cut
//! included, so that a later copy holds later bytes whichever threads make
//! them; and a submission takes a copy only with its bytes there.

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::host;

/// Bytes of an upload arena.
const ARENA: u64 = 16 << 20;
/// An upload of more than this gets a buffer of its own.
const ARENA_PIECE_MOST: u64 = 4 << 20;
/// Default idle retention window for spare upload arenas (60 s, avoiding
/// churn during brief pauses; `VSECO_STAGING_IDLE_MS` overrides).
const IDLE_MS: u64 = 60_000;

fn parse_idle_ms(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .map(|ms| ms.clamp(1_000, 600_000))
        .unwrap_or(IDLE_MS)
}

fn idle_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        parse_idle_ms(
            vectraseco_core::env::var("VSECO_STAGING_IDLE_MS")
                .ok()
                .as_deref(),
        )
    })
}

/// Upload memory cut for one upload: the CPU writes the piece, and the
/// copy of the submission that takes it reads it.
pub(crate) struct Piece {
    pub(crate) buffer: ID3D12Resource,
    /// Where the piece begins in `buffer`.
    pub(crate) offset: u64,
    /// Where the CPU writes it (`buffer`'s mapping at `offset`).
    pub(crate) data: *mut u8,
    /// The arena it was cut from; none for a buffer of its own.
    pub(crate) arena: Option<usize>,
}

/// One arena of upload memory.
struct Arena {
    buffer: ID3D12Resource,
    data: *mut u8,
    /// Bytes cut since it was last (re)started.
    used: u64,
    usage: Usage,
}

#[derive(Default)]
struct Usage {
    /// Pieces cut and not yet taken by a submission.
    waiting: u32,
    /// The highest submission that took a piece of it: it is used again
    /// once that one has finished and nothing waits in it.
    sent_in: u64,
    idle_since: Option<u64>,
}

impl Usage {
    fn reusable(&self, finished: u64) -> bool {
        self.waiting == 0 && self.sent_in <= finished
    }

    fn expired(&mut self, finished: u64, now: u64) -> bool {
        self.reusable(finished)
            && now.saturating_sub(*self.idle_since.get_or_insert(now)) >= idle_ms()
    }
}

/// A user's arenas.
pub(crate) struct Staging {
    // Keep indices stable while queued pieces still refer to them.
    arenas: Vec<Option<Arena>>,
    /// The arena pieces are cut from now.
    current: Option<usize>,
    /// The name its arenas are given on the host.
    name: &'static str,
    /// Whether its arenas go in the card's memory on AMD's Windows driver
    /// too ([`allocate_staging`]).
    card: bool,
    /// Told of every upload buffer made: whether an arena, and its bytes.
    made: fn(bool, u64),
}

// SAFETY: a piece of an arena's mapping is written only by the thread it was
// cut for, and pieces lie apart; D3D12 objects are free-threaded.
unsafe impl Send for Staging {}

impl Staging {
    /// No arenas yet. `name`: what its arenas are called on the host;
    /// `card`: whether they go in the card's memory on AMD's Windows driver
    /// too; `made`: told of each upload buffer made (whether an arena, bytes).
    pub(crate) const fn new(name: &'static str, card: bool, made: fn(bool, u64)) -> Staging {
        Staging {
            arenas: Vec::new(),
            current: None,
            name,
            card,
            made,
        }
    }

    /// Upload memory for `len` bytes: from an arena, or a buffer of its own
    /// over [`ARENA_PIECE_MOST`]. Makes nothing: where that takes upload
    /// memory not yet made, what is wanted, which the caller makes with its
    /// lock let go and cuts from with [`Staging::cut_with`].
    pub(crate) fn cut(&mut self, len: u64) -> Result<Piece, Want> {
        let (name, card, made) = (self.name, self.card, self.made);
        let want = |own| Want {
            len,
            own,
            name,
            card,
            made,
        };
        if len > ARENA_PIECE_MOST {
            return Err(want(true));
        }
        let piece = len.max(1).next_multiple_of(16);
        if !self.has_room(piece) {
            let finished = crate::host::finished();
            let free = self
                .arenas
                .iter()
                .position(|a| a.as_ref().is_some_and(|a| a.usage.reusable(finished)));
            let Some(i) = free else {
                return Err(want(false));
            };
            self.arenas[i].as_mut().unwrap().used = 0;
            self.current = Some(i);
        }
        Ok(self.cut_current(piece))
    }

    /// Upload memory for `len` bytes from `made` (a [`Want`]'s, made with
    /// no lock held): a buffer of its own is the piece; an arena is added
    /// to the arenas, becomes the current one if that has no room for the
    /// piece, and the piece is cut from the current one. `Err(made)`, with
    /// nothing changed, where `made` cannot hold the piece (an arena for a
    /// piece over [`ARENA_PIECE_MOST`], a buffer of its own shorter than
    /// `len`): never for the `len` of the [`Want`] it was made for. The
    /// caller drops it with its lock let go.
    pub(crate) fn cut_with(&mut self, len: u64, made: Made) -> Result<Piece, Made> {
        if made.own {
            if made.len < len {
                return Err(made);
            }
            return Ok(Piece {
                buffer: made.buffer,
                offset: 0,
                data: made.data,
                arena: None,
            });
        }
        if len > ARENA_PIECE_MOST {
            return Err(made);
        }
        let arena = Some(Arena {
            buffer: made.buffer,
            data: made.data,
            used: 0,
            usage: Usage::default(),
        });
        let i = self
            .arenas
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.arenas.len());
        if i == self.arenas.len() {
            self.arenas.push(arena);
        } else {
            self.arenas[i] = arena;
        }
        let piece = len.max(1).next_multiple_of(16);
        if !self.has_room(piece) {
            self.current = Some(i);
        }
        Ok(self.cut_current(piece))
    }

    /// [`Staging::cut_with`] of `made` where there is some and it holds the
    /// piece, else [`Staging::cut`]. What of `made` is not used stays in it,
    /// for the caller to drop with its lock let go.
    pub(crate) fn cut_from(&mut self, len: u64, made: &mut Option<Made>) -> Result<Piece, Want> {
        match made.take().map(|m| self.cut_with(len, m)) {
            Some(Ok(piece)) => Ok(piece),
            Some(Err(m)) => {
                *made = Some(m);
                self.cut(len)
            }
            None => self.cut(len),
        }
    }

    fn has_room(&self, piece: u64) -> bool {
        self.current
            .is_some_and(|i| self.arenas[i].as_ref().unwrap().used + piece <= ARENA)
    }

    /// A piece of `piece` bytes (on 16) from the current arena, which has
    /// room for it.
    fn cut_current(&mut self, piece: u64) -> Piece {
        let i = self.current.expect("an arena with room is current");
        let a = self.arenas[i].as_mut().unwrap();
        let at = a.used;
        a.used += piece;
        a.usage.waiting += 1;
        a.usage.idle_since = None;
        // SAFETY: inside the arena's mapping (`ARENA` bytes).
        Piece {
            buffer: a.buffer.clone(),
            offset: at,
            data: unsafe { a.data.add(at as usize) },
            arena: Some(i),
        }
    }

    /// A piece cut from arena `arena` (a [`Piece`]'s) is taken by
    /// submission `number`: the arena is used again once that one has
    /// finished. Nothing for a buffer of its own.
    pub(crate) fn taken(&mut self, arena: Option<usize>, number: u64) {
        if let Some(i) = arena {
            let usage = &mut self.arenas[i].as_mut().unwrap().usage;
            usage.waiting = usage.waiting.saturating_sub(1);
            usage.sent_in = usage.sent_in.max(number);
        }
    }

    /// Takes spare arenas no upload has used for a while. Keep the current
    /// arena ready for the next cut. The caller drops the returned buffers
    /// outside its lock.
    pub(crate) fn trim(&mut self, finished: u64, now: u64) -> Vec<ID3D12Resource> {
        let mut released = Vec::new();
        for (i, slot) in self.arenas.iter_mut().enumerate() {
            if Some(i) != self.current
                && slot
                    .as_mut()
                    .is_some_and(|a| a.usage.expired(finished, now))
            {
                released.push(slot.take().unwrap().buffer);
            }
        }
        released
    }

    /// Where the CPU writes arena `i`.
    #[cfg(test)]
    pub(crate) fn test_data(&self, i: usize) -> *mut u8 {
        self.arenas[i].as_ref().unwrap().data
    }

    /// Submission `number` has finished, for a test whose submissions the
    /// host does not know.
    #[cfg(test)]
    pub(crate) fn test_finished(&mut self, number: u64) {
        for a in self.arenas.iter_mut().flatten() {
            if a.usage.sent_in == number {
                a.usage.sent_in = 0;
            }
        }
    }
}

/// Upload memory a [`Staging::cut`] wants made: an arena, or a buffer of
/// its own of `len` bytes.
pub(crate) struct Want {
    len: u64,
    own: bool,
    name: &'static str,
    card: bool,
    made: fn(bool, u64),
}

/// Allocates CPU-written, GPU-read staging memory.
///
/// Under Wine/Proton (`prefer_card == true`) while local card memory stays within
/// the placeable budget (`within_budget() == true`, i.e. `cardmem::may_place`,
/// `<= 80%` of the active local VRAM budget), prefers a card-mapped buffer
/// (`D3D12_HEAP_TYPE_GPU_UPLOAD` / ReBAR, matching `host::scratch_buffer` and
/// `descriptor::host`) and falls back to a standard `UPLOAD` buffer when
/// unavailable or out of VRAM. In vkd3d-proton (`libs/vkd3d/memory.c`), once
/// any buffer is allocated on `GPU_UPLOAD_HEAP`, automatic `UPLOAD -> ReBAR`
/// promotion is disabled (`has_used_gpu_upload_heap = 1`) and subsequent
/// `UPLOAD` allocations lose `VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT`; requesting
/// `card_mapped_buffer` directly keeps write-only staging arenas in ReBAR VRAM
/// instead of stranding upload reads across PCIe, while the `cardmem::may_place`
/// guard keeps VRAM-constrained (e.g. 8 GiB) adapters on host `UPLOAD` memory
/// once local usage nears budget.
///
/// On native Windows, AMD's driver leaves `UPLOAD` memory in the PC's, and
/// the card reads every upload over the bus: measured 2026-12-25, a 480x272
/// copy of 8-byte texels on a busy card took 186 us from there and 2 us from
/// card memory the CPU maps. There the arenas of a user that asks for it
/// ([`Staging::new`]'s `card`) go in the card's memory, under the same budget.
/// Buffers of their own do not: they are made for one upload each, and the
/// making costs more than the reading. Other cards on Windows
/// (`prefer_card == false`) keep the `UPLOAD` path, not measured there.
fn allocate_staging<T>(
    prefer_card: bool,
    within_budget: impl FnOnce() -> bool,
    try_card: impl FnOnce() -> Option<T>,
    try_upload: impl FnOnce() -> Option<T>,
) -> Option<T> {
    if prefer_card && within_budget() {
        try_card().or_else(try_upload)
    } else {
        try_upload()
    }
}

impl Want {
    /// Made in plain memory kept for the run; `buffer` stands for it.
    #[cfg(test)]
    pub(crate) fn test_make(self, buffer: ID3D12Resource) -> Made {
        let len = if self.own { self.len } else { ARENA };
        Made {
            buffer,
            data: vec![0u8; len as usize].leak().as_mut_ptr(),
            own: self.own,
            len,
        }
    }

    /// Makes it on the host, with no lock of the user's held (the host's
    /// call may wait). `None` if the host made no upload buffer.
    pub(crate) fn make(self) -> Option<Made> {
        let host = host()?;
        let bytes = if self.own { self.len } else { ARENA };
        let (buffer, data) = allocate_staging(
            crate::host::on_wine() || (self.card && !self.own && host.is_amd()),
            || crate::cardmem::may_place(bytes),
            || host.card_mapped_buffer(crate::hostmem::Pool::Upload, bytes),
            || host.upload_buffer(crate::hostmem::Pool::Upload, bytes),
        )?;
        if !self.own {
            let name = self.name;
            crate::host::name(&buffer, || name.into());
        }
        (self.made)(!self.own, bytes);
        Some(Made {
            buffer,
            data,
            own: self.own,
            len: bytes,
        })
    }
}

/// Upload memory made for a [`Want`], for [`Staging::cut_with`].
pub(crate) struct Made {
    buffer: ID3D12Resource,
    data: *mut u8,
    own: bool,
    len: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spare_waits_for_every_piece_and_its_last_submission() {
        let mut usage = Usage {
            waiting: 1,
            sent_in: 12,
            idle_since: None,
        };
        let limit = idle_ms();
        assert!(!usage.expired(12, 0));
        assert!(!usage.expired(12, limit));
        usage.waiting = 0;
        usage.sent_in = 14;
        assert!(!usage.expired(13, 2 * limit));
        let idle_since = 3 * limit;
        assert!(!usage.expired(14, idle_since));
        assert!(!usage.expired(14, idle_since + limit - 1));
        assert!(usage.expired(14, idle_since + limit));
    }

    #[test]
    fn parse_idle_ms_clamps_and_defaults() {
        assert_eq!(parse_idle_ms(None), IDLE_MS);
        assert_eq!(parse_idle_ms(Some("")), IDLE_MS);
        assert_eq!(parse_idle_ms(Some("bogus")), IDLE_MS);
        assert_eq!(parse_idle_ms(Some("0")), 1_000);
        assert_eq!(parse_idle_ms(Some("500")), 1_000);
        assert_eq!(parse_idle_ms(Some("5000")), 5_000);
        assert_eq!(parse_idle_ms(Some(" 60000 ")), 60_000);
        assert_eq!(parse_idle_ms(Some("9999999")), 600_000);
    }

    #[test]
    fn allocate_staging_gates_card_mapped_on_wine_budget_and_falls_back_to_upload() {
        let mut fallback_called = false;
        let got = allocate_staging(
            true,
            || true,
            || Some("card_mapped"),
            || {
                fallback_called = true;
                Some("upload")
            },
        );
        assert_eq!(got, Some("card_mapped"));
        assert!(
            !fallback_called,
            "fallback must not run when card-mapped allocation succeeds"
        );

        let got = allocate_staging(true, || true, || None, || Some("upload"));
        assert_eq!(got, Some("upload"));

        let got: Option<&str> = allocate_staging(true, || true, || None, || None);
        assert_eq!(got, None);

        // Over local VRAM budget under Wine: must skip card-mapped and stay on host UPLOAD.
        let mut card_called = false;
        let got = allocate_staging(
            true,
            || false,
            || {
                card_called = true;
                Some("card_mapped")
            },
            || Some("upload"),
        );
        assert_eq!(got, Some("upload"));
        assert!(
            !card_called,
            "over-budget Wine path must not try card-mapped allocation"
        );

        // Native Windows: must neither query the Wine budget gate nor try card-mapped.
        let mut budget_called = false;
        let mut card_called = false;
        let got = allocate_staging(
            false,
            || {
                budget_called = true;
                true
            },
            || {
                card_called = true;
                Some("card_mapped")
            },
            || Some("upload"),
        );
        assert_eq!(got, Some("upload"));
        assert!(
            !budget_called,
            "native Windows path must not query the Wine budget gate"
        );
        assert!(
            !card_called,
            "native Windows path must not try card-mapped allocation"
        );
    }

    #[test]
    #[ignore = "requires D3D12 upload buffers"]
    fn trimming_a_spare_preserves_the_indices_of_queued_uploads() {
        let mut staging = Staging::new("test upload", false, |_, _| {});
        let make = || {
            Want {
                len: ARENA_PIECE_MOST,
                own: false,
                name: "test upload",
                card: false,
                made: |_, _| {},
            }
            .make()
            .unwrap()
        };
        let first = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        for _ in 1..ARENA / ARENA_PIECE_MOST {
            let piece = staging.cut(ARENA_PIECE_MOST).ok().unwrap();
            staging.taken(piece.arena, 7);
        }
        let active = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        assert_eq!(first.arena, Some(0));
        assert_eq!(active.arena, Some(1));

        assert!(staging.trim(7, IDLE_MS).is_empty());
        staging.taken(first.arena, 8);
        assert!(staging.trim(7, IDLE_MS * 2).is_empty());
        assert!(staging.trim(8, IDLE_MS * 3).is_empty());
        let released = staging.trim(8, IDLE_MS * 4);
        assert_eq!(released.as_slice(), &[first.buffer]);
        assert!(staging.arenas[0].is_none());
        staging.taken(active.arena, 9);
        let _ = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        assert_eq!(staging.arenas.len(), 2);
        assert_eq!(staging.arenas[1].as_ref().unwrap().usage.sent_in, 9);
    }

    #[test]
    #[ignore = "requires D3D12 upload buffers"]
    fn arenas_go_on_the_card_on_amd_for_a_user_that_asks_and_own_buffers_do_not() {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_GPU_UPLOAD,
        };
        if crate::host::on_wine() || !host().unwrap().is_amd() {
            return;
        }
        for (card, len, on_card) in [
            (true, 4096, true),
            (false, 4096, false),
            (true, ARENA_PIECE_MOST + 1, false),
        ] {
            let mut staging = Staging::new("test upload", card, |_, _| {});
            let made = staging.cut(len).err().unwrap().make().unwrap();
            let piece = staging.cut_with(len, made).ok().unwrap();
            let mut heap = D3D12_HEAP_PROPERTIES::default();
            // SAFETY: a live buffer in a heap of its own or of ours.
            unsafe { piece.buffer.GetHeapProperties(Some(&mut heap), None) }.unwrap();
            assert_eq!(heap.Type == D3D12_HEAP_TYPE_GPU_UPLOAD, on_card);
        }
    }
}
