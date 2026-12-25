//! Textures driven by the title's events: placed views, and texture
//! objects the title fills. Textures the host writes hold what the host
//! wrote (`crate::texture`), but for a lock of the title's that writes one
//! ([`lock_written`]).
//!
//! A texture the title places in memory and views with device method 0x230
//! changes only at an event of the title's: the view's creation
//! (`tex_init_loaded_q`, `tex_create`), its rewrite with another first
//! level, and the release of its memory (a placed chunk's release, the
//! pager's unmap). Here:
//!
//! - At a 0x230 call with a texture view ([`placed`]) the host texture
//!   holding exactly the levels the view shows is described (a registry
//!   entry by start address), or the entry's own is to be filled again for
//!   the same description and first level, and its upload is queued in
//!   event order. After the call the texture is made by the first that
//!   needs it ([`Hosted`]), and the levels' bytes are read from the address
//!   the view names and detiled into upload memory, by the layer's texture
//!   thread or by the drain that reaches the upload first ([`Late`]): the
//!   title keeps the memory a view names as it is until it releases it.
//! - A submission puts the queued copies on the host queue ahead of its
//!   lists (`Host::texture_send`, [`take`]), then makes the slots the events
//!   wrote. A slot that shows the same texture at other levels keeps
//!   showing it until every list that can read the slot is ordered after
//!   the new texture's copy ([`hold`], on every path that makes a slot).
//! - Every host view of such a record ([`lookup`]) is the entry's texture,
//!   found by address and description; no title memory is read for it.
//! - A release takes the entries starting in the range out, and the slots
//!   showing their textures are made null at the next drain. Releases: a
//!   placed chunk's, the pager's unmap, and a mip handle's release.
//!
//! A view of memory where a texture object lies (one the title created at
//! that address, or one the host writes) is not the registry's ([`takes`]):
//! its texture is the one `crate::resource::texture_at` makes for it, filled
//! at that object's events (below), or brought from the texture the host
//! writes there (`crate::texture::alias`).
//!
//! Streamed mip levels are held under handles (`crate::mips`), not in title
//! memory. A handle's shown texture is an entry of the registry keyed by
//! the handle (no address is a handle): [`lookup`], [`hold`] and [`linger`]
//! serve its views as any entry's; a texture given to a handle
//! before any drain sent its copies waits behind the entry until one does
//! ([`handle_shows`]). Its uploads and card copies
//! are `crate::mips`' own; no title memory is read for it. One host texture
//! may be the entry of several handles at once, or leave the registry and
//! come back under another handle (`crate::mips`, the kept textures): its
//! drain state (`ready`, `sent`) is the texture's and stays true, as nothing
//! writes it once a handle has shown it; `left` is the registry's, true
//! when the last entry holding it has left.
//!
//! Texture objects the title fills (resource objects: created at an
//! address, committed or in a heap, with no target, depth or unordered
//! flag) take their contents from the title's events too
//! (`crate::resource` `evented`), and so do the textures made for views
//! the title places at the memory of its own object there. A host copy of
//! such a texture is filled whole from its memory when it is made
//! ([`object_made`]: at its first use; when it has both a statement and a
//! slot of the view heap waiting for it, whichever comes second, [`feed`]
//! and `crate::descriptor` `WAITING`; the memory holds what the texture's
//! last event left, the initial data its creation tiled in for the first),
//! and again at each event:
//! the last Unmap of the Maps open on it after a lock that may have
//! written ([`object_unmapped`], the lock's mode left by the detour on
//! `tex_unlock`), and the video write-back. Video planes are texture
//! objects the decoder writes through pointers it keeps, with no lock: at
//! the player's write-back of a decoded set ([`video_written`], a detour on
//! `tex_bink_writeback_frame_planes`) each present plane is read whole at
//! its window-B address. Every such upload goes into the host copies of
//! the textures the title fills at the address (the title's own object and
//! the textures placed views of its memory show), ahead of the next
//! submission's lists (`Host::object_send`,
//! [`take_objects`]); from it a host copy is fed ([`serves`]). Until its
//! first event a host copy holds zeros.
//!
//! A texture whose contents are the host's (a target or unordered access
//! flag, or written by a host copy or resolve) is not filled from title
//! memory, with one exception: the title's lock that writes it. The last
//! Unmap of a lock whose mode may write (as `tex_unlock` states it) says the
//! texture's memory holds its contents then, whoever wrote it before; the
//! memory goes up whole into the texture's own host copy as for a texture
//! the title fills, and a host copy made after it is filled from it
//! ([`lock_written`]). The texture stays the host's otherwise.
//!
//! The registry's host textures are made in the copy state and leave each
//! drain in their resting state ([`Hosted::rest`]: shader read; for a
//! loaded handle's, shader read and copy source). No barrier of the title's
//! is passed to them and no list moves them, but for a loaded handle's
//! texture under a resource object of the title's (`crate::resource`
//! `at_handle`): a list moves that one for a use its resting state does
//! not hold, and back before it closes (`HostList::own_use`).
//!
//! The queue's lock protects the queue: upload memory is made with no lock
//! held and installed under the lock afterwards, what was decided before
//! decided again there ([`upload_then`]).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

use crate::descriptor::View;

mod doubt;
use doubt::*;
#[cfg(feature = "diagnostics")]
mod reuse;
pub(crate) use doubt::{nulled, shader_read};
#[cfg(feature = "diagnostics")]
pub(crate) use doubt::{nulled_naming, report};
mod objects;
#[cfg(feature = "diagnostics")]
use objects::*;
pub(crate) use objects::{
    Drained, ObjectUpload, object_created, object_made, object_mapped, object_released,
    object_told, object_unmapped, take, take_objects, trim_uploads,
};
pub use objects::{VideoSkip, unlocking, video_skipped, video_written};
#[cfg(feature = "diagnostics")]
pub(crate) use objects::{seen, serves};
mod shape;
mod shown;
mod upload;
use shape::{Footprints, address, footprints, hash_runs, runs, shape, union};
pub(crate) use shape::{Shape, handle_shape, placed_in, takes};
use shown::Counted;
use upload::*;

const BUFFER: u32 = 1;
/// The most upload bytes that wait for a submission; past it an event's
/// bytes are read and detiled at the drain instead.
const BOUND: u64 = 256 << 20;
/// Upload memory is cut from buffers of this size; a request over
/// [`OWN_UPLOAD`] gets a buffer of its own.
const ARENA: u64 = 32 << 20;
const OWN_UPLOAD: u64 = 8 << 20;
/// `D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`.
const PLACEMENT: u64 = 512;
/// The host's shader-read state for textures.
const SHADER_READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(
    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0,
);

/// How an event found the registry: no entry at its address, the same
/// description with another first level, another description, the same
/// description and first level.
const NEW: usize = 0;
const LEVELS: usize = 1;
const OTHER: usize = 2;
const AGAIN: usize = 3;
/// The kind of a host texture made for a mip handle (`crate::mips`), in
/// [`Hosted`]'s counts (no event's kind is [`AGAIN`]).
const MIP_HANDLE: usize = 3;

/// A host texture of the registry.
///
/// The event that makes it only describes it. The texture itself is made
/// by the first that needs it ([`Hosted::texture`]): the texture thread,
/// handed the event's upload at once, before it reads the bytes; or, if
/// they come first, the drain that sends the upload or a bind or copy that
/// makes a slot showing it. Nothing of the title's call needs it: the call
/// writes a record, and the levels' footprints follow from the
/// description. Placing a texture in a heap in the title's call took 3.5
/// ms of a 20 ms stretch of the title's serial thread where many views
/// were written (a kernel trace).
pub(crate) struct Hosted {
    /// The host's description of it.
    desc: D3D12_RESOURCE_DESC,
    /// The title's description it is made from ([`Shape`]'s).
    title: [u32; 14],
    /// The texture and its bytes on the card, once made; `None` inside:
    /// the host had no memory for it.
    made: OnceLock<Option<(ID3D12Resource, u64)>>,
    /// The kind of event that made it (not [`AGAIN`]), or [`MIP_HANDLE`].
    kind: usize,
    /// It has had a drain: it is in the shader-read state.
    ready: AtomicBool,
    /// The submission whose lists its first drain's copy went ahead of (0:
    /// not drained yet): a list of a submission before it may run before
    /// the copy ([`hold`]).
    sent: AtomicU64,
    /// Copies into it queued and not drained yet.
    queued: std::sync::atomic::AtomicU32,
    /// Its entry left the registry (released, or replaced by a later event
    /// at its address): a slot held for it is decided again ([`due`]). A
    /// mip handle's texture may be the entry of several handles at once, and
    /// leave and enter again (`crate::mips`, the kept textures): it has left
    /// when the last entry that held it has ([`Hosted::enter`],
    /// [`Hosted::leave`], under the registry's lock).
    left: AtomicBool,
    /// The registry's entries that hold it.
    entries: std::sync::atomic::AtomicU32,
    /// The state each drain leaves it in, where every slot showing it reads
    /// it: the shader-read state ([`SHADER_READ`]); with a copy source too
    /// for a loaded handle's texture ([`Hosted::for_loaded`]).
    rest: D3D12_RESOURCE_STATES,
    /// Diagnostics: the first title level from which every level's bytes
    /// were there at its last read that went into a copy
    /// (`crate::texlevels::NEVER_READ`, `NONE_THERE`), for `crate::texlevels`.
    #[cfg(feature = "diagnostics")]
    present: std::sync::atomic::AtomicU32,
}
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Hosted {}
// SAFETY: as above.
unsafe impl Sync for Hosted {}

/// Host textures of the registry alive, and their bytes; made and retired
/// by event kind (and those of mip handles), since the start.
static ALIVE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The same by what a texture takes of its heap: up to each of
/// [`SIZES`], then more; the count and the bytes.
static ALIVE_BY: [[AtomicU64; 2]; SIZES.len() + 1] =
    [const { [AtomicU64::new(0), AtomicU64::new(0)] }; SIZES.len() + 1];
/// The bounds of [`ALIVE_BY`]'s classes, in bytes. A texture placed at the
/// default alignment takes 64 KiB at least (`crate::texheap`).
const SIZES: [u64; 7] = [
    16 << 10,
    32 << 10,
    64 << 10,
    128 << 10,
    256 << 10,
    1 << 20,
    4 << 20,
];

/// The class of [`ALIVE_BY`] a texture of `bytes` is in.
fn size_class(bytes: u64) -> usize {
    SIZES
        .iter()
        .position(|&most| bytes <= most)
        .unwrap_or(SIZES.len())
}
static MADE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static RETIRED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Host textures of the registry made, by who needed them first
/// ([`Maker`]), and those the host had no memory for; those made with
/// another description than the one their footprints were worked out from
/// (must be 0).
static MADE_BY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static NOT_MADE: AtomicU64 = AtomicU64::new(0);
static MADE_UNLIKE: AtomicU64 = AtomicU64::new(0);

/// Who needed a registry texture first and so made it.
#[derive(Clone, Copy)]
pub(crate) enum Maker {
    /// The texture thread, before it reads the levels' bytes.
    Thread = 0,
    /// A drain: its upload, or the read the texture thread had not
    /// reached.
    Drain = 1,
    /// A bind or a copy that makes a slot showing it.
    Slot = 2,
}

impl Hosted {
    /// For the levels of `shape`: described, not made yet. `None`: the
    /// description is no texture's.
    fn make(shape: &Shape, kind: usize) -> Option<Hosted> {
        crate::host::host()?;
        let desc = crate::resource::placed_host_desc(&shape.desc)?;
        Some(Hosted {
            desc,
            title: shape.desc,
            made: OnceLock::new(),
            kind,
            ready: AtomicBool::new(false),
            sent: AtomicU64::new(0),
            queued: Default::default(),
            left: AtomicBool::new(false),
            entries: Default::default(),
            rest: SHADER_READ,
            #[cfg(feature = "diagnostics")]
            present: std::sync::atomic::AtomicU32::new(crate::texlevels::NEVER_READ),
        })
    }

    /// Tests: described as nothing and never made.
    #[cfg(test)]
    fn unmade_for_test() -> Hosted {
        Hosted {
            desc: Default::default(),
            title: Default::default(),
            made: OnceLock::new(),
            kind: MIP_HANDLE,
            ready: AtomicBool::new(false),
            sent: AtomicU64::new(0),
            queued: Default::default(),
            left: AtomicBool::new(false),
            entries: Default::default(),
            rest: SHADER_READ,
            #[cfg(feature = "diagnostics")]
            present: std::sync::atomic::AtomicU32::new(crate::texlevels::NEVER_READ),
        }
    }

    /// For the levels of a mip handle's `shape` (`crate::mips`): described,
    /// not made yet. `None`: the description is no texture's.
    pub(crate) fn for_handle(shape: &Shape) -> Option<Arc<Hosted>> {
        Hosted::make(shape, MIP_HANDLE).map(Arc::new)
    }

    /// For a loaded handle's texture of `shape` (`crate::mips`): as
    /// [`Hosted::for_handle`], resting in the shader-read and copy-source
    /// states together, which a view and a copy out of it both read with
    /// no move (`crate::mips::level_image`).
    pub(crate) fn for_loaded(shape: &Shape) -> Option<Arc<Hosted>> {
        let mut hosted = Hosted::make(shape, MIP_HANDLE)?;
        hosted.rest = D3D12_RESOURCE_STATES(SHADER_READ.0 | D3D12_RESOURCE_STATE_COPY_SOURCE.0);
        Some(Arc::new(hosted))
    }

    /// The state each drain leaves it in ([`Hosted::rest`]).
    pub(crate) fn rest(&self) -> D3D12_RESOURCE_STATES {
        self.rest
    }

    /// The host's description of it.
    pub(crate) fn desc(&self) -> &D3D12_RESOURCE_DESC {
        &self.desc
    }

    /// A drain moved it to the shader-read state, ahead of a submission
    /// that is not yet the one readers may rely on ([`Hosted::set_sent`]
    /// is told that one): a mip handle's texture between its first upload
    /// and the completion of its level set.
    pub(crate) fn drained(&self) {
        self.ready.store(true, Relaxed);
    }

    /// Diagnostics: a read of `shape`'s levels at `address` for a copy into
    /// it found `missing` bytes of them not there: the first level from
    /// which all were there is noted ([`complete_from`]).
    #[cfg(feature = "diagnostics")]
    fn read_for_copy(&self, address: u64, shape: &Shape, missing: u64) {
        let present = if missing == 0 {
            shape.held
        } else {
            complete_from(address, shape)
        };
        self.present.store(present, Relaxed);
    }

    /// The texture, made now if none needed it before (`by`: who asks; one
    /// that asks while another makes it waits for that one's). `None`:
    /// the host had no memory for it, and has none at any later ask.
    pub(crate) fn texture(&self, by: Maker) -> Option<&ID3D12Resource> {
        self.made
            .get_or_init(|| {
                let _zone = vectraseco_tracy::zone!("texture events: a host texture for the placement");
                crate::host::host()?;
                let Some((texture, bytes)) = crate::resource::placed_host_texture(&self.title) else {
                    NOT_MADE.fetch_add(1, Relaxed);
                    return None;
                };
                // SAFETY: a plain query on a live resource.
                let made = unsafe { texture.GetDesc() };
                // What the footprints go by ([`footprints`]).
                let d = &self.desc;
                let unlike = (made.Dimension, made.Width, made.Height, made.DepthOrArraySize, made.MipLevels)
                    != (d.Dimension, d.Width, d.Height, d.DepthOrArraySize, d.MipLevels)
                    || (made.Format, made.SampleDesc.Count) != (d.Format, d.SampleDesc.Count);
                if unlike && MADE_UNLIKE.fetch_add(1, Relaxed) == 0 {
                    tracing::error!(
                        ?made,
                        described = ?d,
                        "texture events: a host texture was made with another description than the one its levels' \
                         footprints were worked out from (said once; counted)"
                    );
                }
                ALIVE[0].fetch_add(1, Relaxed);
                ALIVE[1].fetch_add(bytes, Relaxed);
                let sized = &ALIVE_BY[size_class(bytes)];
                sized[0].fetch_add(1, Relaxed);
                sized[1].fetch_add(bytes, Relaxed);
                MADE[self.kind].fetch_add(1, Relaxed);
                MADE_BY[by as usize].fetch_add(1, Relaxed);
                #[cfg(feature = "diagnostics")]
                reuse::made(&self.title, bytes);
                Some((texture, bytes))
            })
            .as_ref()
            .map(|(texture, _)| texture)
    }

    /// The texture if it was made.
    pub(crate) fn made(&self) -> Option<&ID3D12Resource> {
        self.made.get()?.as_ref().map(|(texture, _)| texture)
    }

    /// Its bytes on the card, if it was made.
    pub(crate) fn bytes(&self) -> Option<u64> {
        self.made.get()?.as_ref().map(|(_, bytes)| *bytes)
    }

    /// The host had no memory for it (it never will).
    pub(crate) fn unmade(&self) -> bool {
        matches!(self.made.get(), Some(None))
    }

    /// An entry of the registry holds it from now on.
    fn enter(&self) {
        self.entries.fetch_add(1, Relaxed);
        self.left.store(false, Relaxed);
    }

    /// An entry that held it left the registry: it has left with the last.
    fn leave(&self) {
        if self.entries.fetch_sub(1, Relaxed) <= 1 {
            self.entries.store(0, Relaxed);
            self.left.store(true, Relaxed);
        }
    }

    /// Whether it has had a drain (it is in the shader-read state).
    pub(crate) fn ready(&self) -> bool {
        self.ready.load(Relaxed)
    }

    /// Its drain is recorded: its copy went ahead of submission `number`'s
    /// lists (the first such number is kept).
    pub(crate) fn set_sent(&self, number: u64) {
        let _ = self.sent.compare_exchange(0, number, Relaxed, Relaxed);
        self.ready.store(true, Relaxed);
    }

    /// Whether every list that runs after a write of a slot now is ordered
    /// after its first copy: the copy is on the queue, and every submission
    /// sent before it has finished (the host's one queue runs them in
    /// order).
    fn copied_before_any_reader(&self) -> bool {
        let sent = self.sent.load(Relaxed);
        sent != 0 && crate::host::finished() + 1 >= sent
    }
}

impl Drop for Hosted {
    fn drop(&mut self) {
        // (One that left before any needed it was never made.)
        let Some(Some((texture, bytes))) = self.made.take() else {
            return;
        };
        ALIVE[0].fetch_sub(1, Relaxed);
        ALIVE[1].fetch_sub(bytes, Relaxed);
        let by = &ALIVE_BY[size_class(bytes)];
        by[0].fetch_sub(1, Relaxed);
        by[1].fetch_sub(bytes, Relaxed);
        RETIRED[self.kind].fetch_add(1, Relaxed);
        #[cfg(feature = "diagnostics")]
        reuse::gone(&self.title);
        // A running submission may still read it.
        // (Its release frees its memory and nothing else: off the relay's thread.)
        crate::host::retire_release(usize::try_from(bytes).unwrap_or(usize::MAX), texture);
    }
}

/// Events numbered in their order: an entry carries its last event's
/// number, so a doubt about an entry is settled by a later event at its
/// address (a new number there), whatever texture that event made.
static SERIAL: AtomicU64 = AtomicU64::new(1);

/// A texture the title placed, by its start address.
struct Entry {
    key: [u32; 14],
    /// The first level its last event showed.
    first: u32,
    /// Its last event's number ([`SERIAL`]) and kind ([`NEW`] and the others).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    serial: u64,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    kind: usize,
    shape: Arc<Shape>,
    hosted: Arc<Hosted>,
    /// For the check: the hash of the bytes read for its last upload, and
    /// the frame of its last event.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    hash: Option<blake3::Hash>,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    frame: u64,
    /// With the check: the title's return chain of its last event.
    #[cfg(feature = "diagnostics")]
    chain: [u64; crate::writers::DEPTH],
}

/// [`REGISTRY`]'s.
static SHOWN: shown::Filter = shown::Filter::new();

struct Registry {
    entries: BTreeMap<u64, Entry>,
    /// Title slots whose host slot shows a texture of the registry: by
    /// handle the view it was made from and the texture, and by address the
    /// handles.
    by_handle: Counted<Shown>,
    /// Title slots whose record a texture event wrote (device 0x230 through
    /// [`placed`]: the title's own view slot of the texture), with that
    /// record's key (`descriptor::record_key`). A record copied into a slot
    /// is not the slot's own ([`hold`]).
    written: crate::host::FastMap<u64, u64>,
    by_address: BTreeMap<u64, Vec<u64>>,
    /// Title slots whose host slot still shows a texture whose memory the
    /// title released ([`release`]): the view it was made from and the
    /// texture, until the slot is made again or made null ([`linger`]). The
    /// console's slot names the released memory until the title writes it.
    lingering: Counted<Shown>,
    /// By mip handle, in the order exchanged: the entries that wait behind
    /// the handle's entry until a drain has sent their texture's copies
    /// ([`handle_shows`], [`handle_sent`]).
    waiting: BTreeMap<u64, Vec<Entry>>,
    /// Where the check goes on.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    cursor: u64,
}

impl Registry {
    /// One whose slots `filter` counts.
    fn counted(filter: &'static shown::Filter) -> Registry {
        Registry {
            entries: BTreeMap::new(),
            by_handle: Counted::new(filter),
            written: Default::default(),
            by_address: BTreeMap::new(),
            lingering: Counted::new(filter),
            waiting: BTreeMap::new(),
            cursor: 0,
        }
    }

    /// The title slot `claim` is of is made from `view` of the texture
    /// `found` has, or (none) shows no texture of the registry.
    ///
    /// The one way a slot comes to the registry, and not in one step: it
    /// leaves before it comes back. The claim keeps [`forget_shown`] from
    /// taking it for absent meanwhile. One made again at the address it is
    /// at (a mip handle's at each change of its levels, thousands in a frame
    /// that loads much) stays where it is and is only written over.
    fn show(&mut self, claim: &shown::Claim<'_>, view: &View, found: &Found) {
        let handle = claim.handle();
        let (Ok((hosted, _)), View::Placed(_, resource, desc)) = (&found.texture, view) else {
            self.forget_slot(handle);
            return;
        };
        let at = address(desc);
        let mut words = [0; 10];
        words.copy_from_slice(&desc[..10]);
        let shown = Shown {
            address: at,
            key: crate::resource::placed_desc_key(resource),
            view: words,
            hosted: hosted.clone(),
        };
        if let Some(there) = self.by_handle.get_mut(handle)
            && there.address == at
        {
            // (A slot in `by_handle` is not in `lingering`.)
            *there = shown;
            return;
        }
        self.forget_slot(handle);
        self.by_handle.insert(handle, shown);
        self.by_address.entry(at).or_default().push(handle);
    }

    fn forget_slot(&mut self, handle: u64) {
        self.lingering.remove(&handle);
        let Some(Shown { address: at, .. }) = self.by_handle.remove(&handle) else {
            return;
        };
        if let Some(slots) = self.by_address.get_mut(&at) {
            slots.retain(|h| *h != handle);
            if slots.is_empty() {
                self.by_address.remove(&at);
            }
        }
    }

    /// The slots showing textures at addresses in `[start, end)` linger on
    /// them from here on; those slots, each with its texture.
    fn release_slots(&mut self, start: u64, end: u64) -> Vec<(u64, Arc<Hosted>)> {
        let addresses: Vec<u64> = self.by_address.range(start..end).map(|(a, _)| *a).collect();
        let mut unbind = Vec::new();
        for a in addresses {
            for handle in self.by_address.remove(&a).unwrap_or_default() {
                self.by_handle
                    .hand_over(handle, &mut self.lingering, |shown| {
                        unbind.push((handle, shown.hosted.clone()));
                        shown
                    });
            }
        }
        unbind
    }

    /// No entry at `address` after an event that makes none; the event is
    /// the address's last view write. The staged views' entries of the
    /// views written there before it end (`crate::descriptor::stage::left`).
    fn unplace(&mut self, address: u64) {
        self.remove_entry(address);
        crate::descriptor::stage::left(address, address + 1);
    }

    /// The entry at `address` leaves the registry, and those waiting
    /// behind it (a mip handle's, [`handle_shows`]).
    fn remove_entry(&mut self, address: u64) {
        if let Some(e) = self.entries.remove(&address) {
            e.hosted.leave();
        }
        if !self.waiting.is_empty()
            && let Some(waiting) = self.waiting.remove(&address)
        {
            for e in waiting {
                e.hosted.leave();
            }
        }
    }

    /// The starts of the entries whose range meets `[start, end)`.
    fn meeting(&self, start: u64, end: u64) -> Vec<u64> {
        let before = self
            .entries
            .range(..start)
            .next_back()
            .filter(|(a, e)| e.shape.meets(**a, start, end))
            .map(|(a, _)| *a);
        before
            .into_iter()
            .chain(self.entries.range(start..end).map(|(a, _)| *a))
            .collect()
    }
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

/// [`REGISTRY`]'s lock. In a Tracy build a wait for it is a zone, whose
/// number is the line of this file that held it.
#[track_caller]
fn registry_lock() -> std::sync::MutexGuard<'static, Option<Registry>> {
    if !vectraseco_tracy::ON {
        return REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    }
    static HOLDER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let line = std::panic::Location::caller().line();
    let g = REGISTRY.try_lock().unwrap_or_else(|_| {
        let zone = vectraseco_tracy::zone!("texture registry: wait for its lock");
        zone.value(HOLDER.load(Relaxed).into());
        REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
    });
    HOLDER.store(line, Relaxed);
    g
}

#[track_caller]
fn with_registry<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    let mut g = registry_lock();
    f(g.get_or_insert_with(|| Registry::counted(&SHOWN)))
}

/// Diagnostics, `crate::draw` `readable`: a stage binds `view` (a placed
/// view of the registry's): its levels against those its host texture has
/// bytes of (`crate::texlevels`).
#[cfg(feature = "diagnostics")]
fn drawn(view: &View, e: &Entry) {
    let View::Placed(_, _, desc) = view else {
        return;
    };
    let mips = e.shape.layout.desc.mips;
    let first = crate::resource::first_mip(desc);
    let end = if desc[5] == u32::MAX {
        mips
    } else {
        first.saturating_add(desc[5]).min(mips)
    };
    let held = e.shape.held;
    let shown = first.max(held);
    let present = e.hosted.present.load(Relaxed);
    let kind = if present == crate::texlevels::NEVER_READ {
        if e.hosted.ready() {
            crate::texlevels::NEVER
        } else {
            crate::texlevels::NOT_DRAINED
        }
    } else if present > shown {
        crate::texlevels::MISSING
    } else if e.hosted.ready() {
        crate::texlevels::FULL
    } else {
        crate::texlevels::NOT_DRAINED
    };
    let tex = || {
        let (width, height, slices, levels, format) =
            crate::resource::ResourceDesc::brief_of(&e.key);
        crate::texlevels::Tex {
            address: address(desc),
            bytes: e.shape.len,
            width,
            height,
            slices,
            mips: levels,
            format,
            registry: true,
        }
    };
    crate::texlevels::bound(kind, first < held, tex, (first, end), held, present);
}

/// Diagnostics, `crate::draw` `readable`: a stage binds a view of the
/// texture object `resource`: of a host copy the title's events feed,
/// whether pages were not there at its last fill (`crate::texlevels`). A
/// use of one no statement fed is counted by `crate::texture::used`.
#[cfg(feature = "diagnostics")]
pub(crate) fn drawn_object(resource: crate::object::This) {
    if resource.is_null() || !crate::resource::evented(resource) {
        return;
    }
    let Some((memory, desc)) = crate::resource::texture_memory(resource) else {
        return;
    };
    let missing = with_objects(|o| o.seen.get(&(resource as usize)).map_or(0, |s| s.missing));
    let kind = match crate::resource::host_copy_fed(resource) {
        Some(true) if missing > 0 => crate::texlevels::OBJ_MISSING,
        Some(true) => crate::texlevels::OBJ_FED,
        _ => return,
    };
    let (width, height, slices, mips, format) = desc.brief();
    let tex = || crate::texlevels::Tex {
        address: memory as u64,
        bytes: crate::resource::texture_layout(&desc)
            .and_then(|t| t.planes.first().map(|p| p.layout.size))
            .unwrap_or(0),
        width,
        height,
        slices,
        mips,
        format,
        registry: false,
    };
    crate::texlevels::bound(kind, false, tex, (0, mips), 0, 0);
}

/// Device method 0x230 wrote `view` (a texture view the registry takes,
/// [`takes`]): the levels it shows go up, into the host texture made for
/// them or into the entry's own. Called before the record is written, so a
/// copy of the record finds the entry.
pub(crate) fn placed(view: &View) {
    let View::Placed(false, resource, desc) = view else {
        return;
    };
    // (Thousands a second while the title streams: the profile's long
    // frames are runs of these.)
    let _zone = vectraseco_tracy::zone!("texture events: a view placed");
    let _one = EVENT.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(feature = "diagnostics")]
    let began = std::time::Instant::now();
    let address = address(desc);
    // A mip slot's texture object before its first levels: no memory
    // (`tex_mip_slot_texture_create_unplaced` 0x14501F1A0 views GPU
    // address 0, with 15 levels and 4095 slices, unclamped). The title
    // reads it only after the swap-in gave it a handle and wrote the view
    // again; until then its slot is null.
    if address == 0 {
        add(NO_MEMORY, 1);
        return;
    }
    // (A handle's views are `crate::mips::view`'s.)
    if crate::mips::is_handle(address) {
        return;
    }
    // A loaded texture of a resource's chunks is at a handle: a view in a
    // resource's chunk is counted (`crate::mips::arena_texture`, must be 0),
    // and served as before.
    if crate::pager::in_arena(address as usize, 1) {
        crate::mips::arena_texture(address, true, resource);
    }
    let key = crate::resource::placed_desc_key(resource);
    let first = crate::resource::first_mip(desc);
    let serial = SERIAL.fetch_add(1, Relaxed);
    let Some(shape) = shape(&key, first, false) else {
        add(NO_LAYOUT, 1);
        with_registry(|r| r.unplace(address));
        told(address);
        return;
    };
    #[cfg(feature = "diagnostics")]
    let mut others: Vec<(u64, u64)> = Vec::new();
    let (kind, refill) = with_registry(|r| {
        let found = match r.entries.get(&address) {
            Some(e) if e.key == key && e.first == first => (AGAIN, Some(e.hosted.clone())),
            Some(e) if e.key == key => (LEVELS, None),
            Some(_) => (OTHER, None),
            None => (NEW, None),
        };
        // Other entries this event's range meets, with their events.
        #[cfg(feature = "diagnostics")]
        {
            others = r
                .meeting(address, address + shape.len.max(1))
                .into_iter()
                .filter(|&a| a != address)
                .filter_map(|a| r.entries.get(&a).map(|e| (a, e.serial)))
                .collect();
            if !others.is_empty() {
                add(OVERLAPS, 1);
            }
        }
        found
    });
    add(EVENTS + kind, 1);
    let refilled = refill.is_some();
    let hosted = match refill {
        Some(h) => h,
        // (Described here; made by the first that needs it, [`Hosted`].)
        None => match Hosted::make(&shape, kind) {
            Some(h) => Arc::new(h),
            None => {
                add(REFUSED, 1);
                with_registry(|r| r.unplace(address));
                told(address);
                return;
            }
        },
    };
    if shape.footprints(&hosted.desc).is_none() {
        add(REFUSED, 1);
        with_registry(|r| r.unplace(address));
        told(address);
        return;
    }
    // (Its bytes are read after this call: `Late`.)
    let hash = None;
    let frame = crate::frame::current();
    #[cfg(feature = "diagnostics")]
    let chain = if check_on() {
        crate::writers::title_chain()
    } else {
        Default::default()
    };
    with_registry(|r| {
        if !refilled {
            hosted.enter();
            let replaced = r.entries.insert(
                address,
                Entry {
                    key,
                    first,
                    serial,
                    kind,
                    shape: shape.clone(),
                    hosted: hosted.clone(),
                    hash,
                    frame,
                    #[cfg(feature = "diagnostics")]
                    chain,
                },
            );
            if let Some(old) = replaced {
                old.hosted.leave();
            }
            told(address);
        } else if let Some(e) = r.entries.get_mut(&address)
            && Arc::ptr_eq(&e.hosted, &hosted)
        {
            (e.hash, e.frame, e.serial, e.kind) = (hash, frame, serial, kind);
            #[cfg(feature = "diagnostics")]
            {
                e.chain = chain;
            }
        }
        // Each overlap is followed until one of the two entries has a later
        // event or leaves; so are shown levels not there at the read.
        #[cfg(feature = "diagnostics")]
        {
            for &other in &others {
                follow(
                    OVERLAP,
                    other,
                    Some((address, serial)),
                    frame,
                    String::new(),
                );
            }
        }
        // Under the registry's lock: the queue's order is the registry's.
        hosted.queued.fetch_add(1, Relaxed);
        let late = Late::new(hosted, shape, address);
        with_queue(|q| {
            q.uploads.push(Pending {
                late: late.clone(),
                frame,
            })
        });
        let _zone = vectraseco_tracy::zone!("texture events: the placement handed to the reader");
        send_late(&late);
    });
    #[cfg(feature = "diagnostics")]
    add(EVENT_US, began.elapsed().as_micros() as u64);
}

/// The record of an event, of key `key` (as `crate::descriptor::host`
/// `HostHeap::mirror` reads it), is about to be written at `handle`: the
/// title's own slot of the texture ([`hold`]). Noted with the record
/// written under the lock every making holds over its read of the record
/// and its judgement (`crate::descriptor` `event_record`), so a making
/// that reads the record finds it noted, and one that reads the record
/// before finds the note before.
pub(crate) fn slot_writing(handle: u64, key: u64) {
    with_registry(|r| r.written.insert(handle, key));
}

/// The record of an event was written at `handle` ([`slot_writing`]): its
/// slot is made at the next drain, after the event's copy.
pub(crate) fn slot_written(handle: u64) {
    with_queue(|q| q.mirrors.push(handle));
}

/// A placed texture view the registry leaves at its 0x230 call, because a
/// texture object lies at its address (counted).
#[cfg(feature = "diagnostics")]
pub(crate) fn left(view: &View) {
    if let View::Placed(false, resource, desc) = view
        && resource[0] != BUFFER
    {
        match crate::resource::object_at(address(desc)) {
            Some(crate::resource::ObjectAt::HostWritten) => add(LEFT_HOST_WRITTEN, 1),
            Some(crate::resource::ObjectAt::Created) => add(LEFT_CREATED, 1),
            None => {}
        }
    }
}

/// The entry at `address` is another's, or none, from now on: a staged view
/// of it (`crate::descriptor::stage`) is made again at its next use.
fn told(address: u64) {
    crate::descriptor::stage::changed(address, address + 1);
}

/// Why [`lookup`] found no host texture for a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Miss {
    /// No entry at the view's address.
    NoEntry,
    /// An entry of another description (or a view that is not of a
    /// texture's levels).
    Other,
    /// The view names address 0: a mip slot's texture before it has memory
    /// ([`placed`]).
    NoMemory,
    /// The view is of a mip handle with no texture yet: its creation view,
    /// written before its reads (`crate::mips`).
    Creation,
}

/// Diagnostics, since the last line: copies drained by the frames from
/// their event (0, 1, 2, 3-4, 5-8, more), of an entry's first copy and of
/// a later one; the most frames; stage binds' picks of a registry texture
/// with a copy queued and not drained (its first, a later one), and picks
/// in all.
#[cfg(feature = "diagnostics")]
static WAITS: [[AtomicU64; 6]; 2] = [const { [const { AtomicU64::new(0) }; 6] }; 2];
#[cfg(feature = "diagnostics")]
static WAIT_MOST: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "diagnostics")]
static PICKS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Diagnostics: a copy drained `frames` after its event; `later`: the
/// entry had had a drain before (a refill).
#[cfg(feature = "diagnostics")]
fn waited(frames: u64, later: bool) {
    let bucket = match frames {
        0..=2 => frames as usize,
        3..=4 => 3,
        5..=8 => 4,
        _ => 5,
    };
    WAITS[usize::from(later)][bucket].fetch_add(1, Relaxed);
    WAIT_MOST.fetch_max(frames, Relaxed);
}

/// Diagnostics: a stage bind reads `view` (`crate::draw` `readable`): if
/// it is a registry texture with a copy queued and not drained, counted
/// (the copy goes ahead of the submission the bind's list is in, so the
/// draw reads it; what the count shows is how often a draw is recorded
/// between an event and its drain).
#[cfg(feature = "diagnostics")]
pub(crate) fn picked(view: &View) {
    let View::Placed(false, resource, desc) = view else {
        return;
    };
    if resource[0] == BUFFER {
        return;
    }
    let key = crate::resource::placed_desc_key(resource);
    let Some((ready, queued)) = with_registry(|r| {
        r.entries
            .get(&address(desc))
            .filter(|e| e.key == key)
            .map(|e| {
                drawn(view, e);
                (e.hosted.ready(), e.hosted.queued.load(Relaxed))
            })
    }) else {
        return;
    };
    PICKS[2].fetch_add(1, Relaxed);
    if queued > 0 {
        PICKS[usize::from(ready)].fetch_add(1, Relaxed);
    }
}

#[cfg(feature = "diagnostics")]
fn waits_report(frames: f64) {
    let w = WAITS
        .each_ref()
        .map(|k| k.each_ref().map(|n| n.swap(0, Relaxed) as f64 / frames));
    let most = WAIT_MOST.swap(0, Relaxed);
    let picks = PICKS.each_ref().map(|n| n.swap(0, Relaxed) as f64 / frames);
    let row = |k: &[f64; 6]| {
        format!(
            "{:.1}/{:.1}/{:.1}/{:.1}/{:.1}/{:.1}",
            k[0], k[1], k[2], k[3], k[4], k[5]
        )
    };
    tracing::debug!(
        "  texture events' copies per frame by frames from the event to the drain (0/1/2/3-4/5-8/more): an entry's \
         first {}, a later one {}; the most {most} frames; stage binds' picks of a registry texture {:.1}, of them \
         with a copy queued and not drained: its first {:.1}, a later one {:.1}",
        row(&w[0]),
        row(&w[1]),
        picks[2],
        picks[0],
        picks[1],
    );
}

/// Diagnostics: whether the registry's entry for `view` (at its address,
/// of its description) has had its first copy drained; `None`: no such
/// entry. Counts nothing, unlike [`lookup`].
#[cfg(feature = "diagnostics")]
pub(crate) fn peek_ready(view: &View) -> Option<bool> {
    let View::Placed(false, resource, desc) = view else {
        return None;
    };
    let key = crate::resource::placed_desc_key(resource);
    with_registry(|r| {
        r.entries
            .get(&address(desc))
            .filter(|e| e.key == key)
            .map(|e| e.hosted.ready())
    })
}

/// The host texture and view description for a record of the registry's
/// (`View::Placed`): the entry's at the view's address if it has the
/// view's description, with the view's levels moved to the host texture's
/// and clamped to the levels it holds. Else why not (counted): no entry, one
/// of another description, no memory (address 0, not counted here), a mip
/// handle with no texture yet.
pub(crate) fn lookup(view: &View) -> Result<(Arc<Hosted>, [u32; 10]), Miss> {
    with_registry(|r| find(r, view)).take()
}

/// What the registry has for a record ([`find`]): the texture and the view
/// words, or why none; counted when a slot or a view is made from it
/// ([`Found::take`]), not when it is only judged ([`hold`]).
pub(crate) struct Found {
    texture: Result<(Arc<Hosted>, [u32; 10]), Miss>,
    /// The count a miss adds to.
    miss: Option<usize>,
    /// The view's first level is not the entry's.
    clamped: bool,
}

impl Found {
    fn none(miss: Miss, count: Option<usize>) -> Found {
        Found {
            texture: Err(miss),
            miss: count,
            clamped: false,
        }
    }

    /// The texture and the view words, counted.
    pub(crate) fn take(self) -> Result<(Arc<Hosted>, [u32; 10]), Miss> {
        if self.clamped {
            add(CLAMPED, 1);
        }
        if let Some(count) = self.miss {
            add(count, 1);
        }
        self.texture
    }
}

/// [`lookup`], in the registry as it stands under its lock.
fn find(r: &Registry, view: &View) -> Found {
    let entry = match view {
        View::Placed(false, _, desc) => r.entries.get(&address(desc)),
        _ => None,
    };
    find_in(entry, view)
}

/// [`find`] in `entry`, the registry's at the view's address.
fn find_in(entry: Option<&Entry>, view: &View) -> Found {
    let View::Placed(false, resource, desc) = view else {
        return Found::none(Miss::Other, None);
    };
    let address = address(desc);
    if address == 0 {
        return Found::none(Miss::NoMemory, None);
    }
    let key = crate::resource::placed_desc_key(resource);
    let e = match entry {
        Some(e) if e.key == key => e,
        Some(_) => return Found::none(Miss::Other, Some(NO_TEXTURE_OTHER)),
        None if crate::mips::is_handle(address) => {
            return Found::none(Miss::Creation, Some(CREATION_NULL));
        }
        None => return Found::none(Miss::NoEntry, Some(NO_TEXTURE_NONE)),
    };
    let clamped = e.first != crate::resource::first_mip(desc);
    let Ok(mut words) = <[u32; 10]>::try_from(&desc[..10]) else {
        return Found {
            texture: Err(Miss::Other),
            miss: None,
            clamped,
        };
    };
    if e.shape.held > 0 && !from_level(&mut words, e.shape.base, e.shape.held, e.shape.levels) {
        return Found {
            texture: Err(Miss::Other),
            miss: Some(NO_TEXTURE_OTHER),
            clamped,
        };
    }
    Found {
        texture: Ok((e.hosted.clone(), words)),
        miss: None,
        clamped,
    }
}

/// Moves a texture view's levels (description words) to a host texture
/// whose level 0 is the title's level `base`, which has `levels` levels and
/// was filled from title level `held` on: the most detailed level and the
/// level count, clamped to the levels filled, and the minimum level clamp.
/// False for a view that is not of a texture.
fn from_level(w: &mut [u32; 10], base: u32, held: u32, levels: u32) -> bool {
    // Where the minimum level clamp is, by view dimension (1D, 1D array,
    // 2D, 2D array, 3D, cube, cube array); the most detailed level and the
    // level count are words 4 and 5 in all of them.
    let clamp_at = match w[1] {
        2 | 8 | 9 => 6,
        3 | 10 => 8,
        4 => 7,
        5 => 9,
        _ => return false,
    };
    let levels = levels.max(1);
    let (first, count) = (w[4], w[5]);
    let host_first = first.max(held).saturating_sub(base).min(levels - 1);
    w[5] = if count == u32::MAX {
        u32::MAX
    } else {
        first
            .saturating_add(count)
            .saturating_sub(base)
            .saturating_sub(host_first)
            .clamp(1, levels - host_first)
    };
    w[4] = host_first;
    let clamp = f32::from_bits(w[clamp_at]);
    w[clamp_at] = (clamp - base as f32).max(0.0).to_bits();
    true
}

/// The registry forgets what the title slot at `handle` shows, its lock
/// taken only if it may know the slot ([`shown::Filter`]).
///
/// The slot's own lock (`crate::descriptor::host` `HostHeap::mirror`) does
/// not keep [`hold`] out: title heaps may overlap, and the host heap of each
/// has its own lock for the same handle. So this may run beside a `hold` of
/// the slot, and is to do what it would do if it always took the registry's
/// lock. A slot comes to the registry only in `hold`, which claims it before
/// it takes that lock: not known here and not claimed, the lock taken now
/// would find nothing to forget and come before that `hold`'s. Claimed, this
/// takes the lock and waits its turn. Of the others that change the slot,
/// [`release`] moves it, and the move shows no moment without it;
/// [`slot_freed`] claims it, as it does more than take it out; [`lingered`]
/// only takes it out.
fn forget_shown(handle: u64) {
    if SHOWN.may_have(handle) {
        with_registry(|r| r.forget_slot(handle));
    }
}

/// The title slot at `handle`, noted by [`hold`] as showing the texture it
/// judged, was not made of it (the host had no memory for it, or the view
/// does not fit it): it reads null and shows no texture of the registry.
pub(crate) fn unshown(handle: u64) {
    forget_shown(handle);
}

/// The title slot at `handle` shows no texture of the registry any more.
pub(crate) fn not_shown(handle: u64) {
    forget_shown(handle);
    not_held(handle);
}

/// The record at `handle` names a view that is not the registry's, or none:
/// a hold of the slot for a registry texture is over.
pub(crate) fn not_held(handle: u64) {
    if HOLDING.load(Relaxed) > 0
        && let Some(h) = held().remove(&handle)
    {
        HOLDING.fetch_sub(1, Relaxed);
        h.given_up(GAVE_UP_OTHER_VIEW);
    }
}

/// The view a title slot's host slot was made from, when it shows a
/// texture of the registry: the view's address, its resource description
/// key and its view description words; and the texture.
struct Shown {
    address: u64,
    key: [u32; 14],
    view: [u32; 10],
    hosted: Arc<Hosted>,
}

/// What a slot showed when its host slot is to be made from a record of the
/// registry ([`hold`]): the texture it is to show (a refill, or a copy of a
/// record of the same entry); nothing of the registry (never made, made
/// null, a creation view's null, a view that is not the registry's); a
/// texture of the registry, but the record is not the slot's own (copied
/// into it) and does not name the mip handle the slot shows; another texture (another dimension, format, slices or
/// description); the same texture at the same address (at other levels: an
/// in-place swap or drop; at the same levels: dropped and loaded again, or
/// released and placed again, since the slot was made), at another address
/// (a fresh range).
const SHOWED_SAME: usize = 0;
const SHOWED_NOTHING: usize = 1;
const SHOWED_COPIED: usize = 2;
const SHOWED_OTHER: usize = 3;
const SHOWED_IN_PLACE: usize = 4;
const SHOWED_MOVED: usize = 5;
#[cfg(feature = "diagnostics")]
const SHOWED: usize = 6;

/// Why a hold ended without its flip: the slot shows nothing of the
/// registry now (made null since; made from its record at once); its record is copied or of
/// another texture now; its record names a view that is not the registry's,
/// or none; the texture it waited for left the registry; its record names
/// again the view the slot shows (written back); the drain's making of a due
/// slot found it still held (no shader-visible heap at the handle: none of
/// the others, so 0).
const GAVE_UP_NOTHING: usize = 0;
const GAVE_UP_OTHER: usize = 1;
const GAVE_UP_OTHER_VIEW: usize = 2;
const GAVE_UP_NO_TEXTURE: usize = 3;
const GAVE_UP_REVERTED: usize = 4;
const GAVE_UP_NOT_MADE: usize = 5;

/// A title slot whose host slot keeps showing the texture it showed
/// ([`hold`]).
struct Held {
    /// The record it is held from (the key `crate::descriptor::host`'s
    /// `made` has for it) and the texture that record shows.
    key: u64,
    hosted: Arc<Hosted>,
    /// Submissions started and the frame when the hold began.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    started: u64,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    frame: u64,
    /// The drain is making it now ([`due`]).
    due: bool,
    /// It showed nothing when the hold began: its making once the copy
    /// runs first is its flip, as the others' is.
    nothing: bool,
}

impl Held {
    /// Counted as a flip.
    fn flipped(&self) {
        add(FLIPS, 1);
        #[cfg(feature = "diagnostics")]
        {
            let subs = crate::host::started().saturating_sub(self.started);
            let frames = crate::frame::current().saturating_sub(self.frame);
            add(HELD_SUBMISSIONS, subs);
            add(HELD_FRAMES, frames);
            HELD_MOST[0].fetch_max(subs, Relaxed);
            HELD_MOST[1].fetch_max(frames, Relaxed);
        }
    }

    fn given_up(&self, why: usize) {
        add(GIVEN_UP + why, 1);
    }
}

static HELD: Mutex<BTreeMap<u64, Held>> = Mutex::new(BTreeMap::new());
/// How many [`HELD`] has: with none, a making does not take its lock.
static HOLDING: AtomicU64 = AtomicU64::new(0);
/// Diagnostics, since the last line: the most submissions and frames a
/// slot was held for.
#[cfg(feature = "diagnostics")]
static HELD_MOST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn held() -> std::sync::MutexGuard<'static, BTreeMap<u64, Held>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// What [`hold`] decided for a making of a registry record.
pub(crate) enum Hold {
    /// The slot keeps showing what it shows.
    Keep,
    /// The slot is made from the record now, of what the registry had for
    /// it when that was decided ([`Found`]); with a texture of the registry
    /// to show, counted once it is made ([`slot_made`]).
    Make(Option<Making>, Found),
}

/// A making [`hold`] let through: what the slot showed (`SHOWED_SAME` and
/// the others), and whether a list that may run before the new texture's
/// copy was unfinished then (`early`; `Some(true)`: the copy was not sent
/// and nothing was running on the card, so no list could read the slot
/// before it).
#[derive(Clone, Copy)]
pub(crate) struct Making {
    class: usize,
    early: Option<bool>,
    /// Diagnostics (`crate::texlevels::exposed`): the slot's handle; the
    /// first submission whose lists the new texture's copy goes ahead of;
    /// for "another texture", whether the slot's old view is the new one
    /// but for its address, and its old texture still in the registry; for
    /// "nothing", what the slot was made from before; the new view's
    /// address, first level and description, and the address the slot
    /// showed.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    diag: MakingSeen,
}

#[cfg(not(feature = "diagnostics"))]
type MakingSeen = ();
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
struct MakingSeen {
    handle: u64,
    before_sub: u64,
    moved: Option<bool>,
    before: u8,
    address: u64,
    first: u32,
    key: [u32; 14],
    old_address: Option<u64>,
}

/// Whether a write that shows `new` in a slot now comes before every list
/// that can read the slot is ordered after its copy: `None` if not; else
/// whether nothing runs on the card (the copy not sent yet, every
/// submission started has finished).
fn exposure(new: &Hosted) -> Option<bool> {
    (!new.copied_before_any_reader()).then(|| crate::host::finished() >= crate::host::started())
}

/// Counts a write that came while a list could run before the copy (a
/// making or a hold begun), apart when nothing ran.
fn exposed(class: usize, early: Option<bool>) {
    match early {
        Some(false) => add(EXPOSED + class, 1),
        Some(true) => add(IDLE + class, 1),
        None => {}
    }
}

/// A making [`hold`] let through made the slot from a texture of the
/// registry (`crate::descriptor::host` `HostHeap::mirror`): counted, once.
pub(crate) fn slot_made(m: Making) {
    add(SLOT_MADE + m.class, 1);
    exposed(m.class, m.early);
    #[cfg(feature = "diagnostics")]
    if m.early == Some(false) && m.class != SHOWED_SAME {
        let d = m.diag;
        let in_flight = crate::texlevels::in_flight(d.handle, d.before_sub);
        let name = || {
            let (width, height, slices, mips, format) =
                crate::resource::ResourceDesc::brief_of(&d.key);
            format!(
                "{:#x} first level {} of {width}x{height}x{slices} format {format} levels {mips}; the slot showed {}",
                d.address,
                d.first,
                d.old_address
                    .map_or("nothing of the registry".to_owned(), |a| format!(
                        "a texture at {a:#x}"
                    )),
            )
        };
        crate::texlevels::exposed(m.class, false, d.moved, d.before, in_flight, name);
    }
}

/// Diagnostics: the first submission whose lists `new`'s copy goes ahead
/// of: its drain's, or the next one if it has not been drained.
#[cfg(feature = "diagnostics")]
fn copy_before(new: &Hosted) -> u64 {
    match new.sent.load(Relaxed) {
        0 => crate::host::started() + 1,
        sent => sent,
    }
}

/// Whether a slot's view `old` (its resource description key and view
/// words) is `new` but for its address: the same description and view
/// (dimension, format, slices, first level). A fresh range's swap-in names
/// the texture so: a fresh -> fresh load's swap-in view the previous level
/// count over the new range, a fresh -> in-place load's at the new base, a
/// drop to fresh's the submit view's levels over the new range; the old
/// memory stays mapped until the release view two frames on.
/// At the same address it is the view the slot shows, written again
/// for a host texture made since: a drop and a load back to the levels
/// shown, both before the slot was made from the drop's record (the title
/// swaps one texture twice in a frame), or before the drop's
/// hold ended.
fn same_but_place(
    old_key: &[u32; 14],
    old: &[u32; 10],
    new_key: &[u32; 14],
    new: &[u32; 16],
) -> bool {
    // The dimensions [`same_texture`] takes: 2D, 2D array, 3D, cube, cube
    // array.
    old_key == new_key
        && old[0] == new[0]
        && old[1] == new[1]
        && matches!(new[1], 4 | 5 | 8 | 9 | 10)
        && (!matches!(new[1], 5 | 10) || (old[6], old[7]) == (new[6], new[7]))
        && crate::resource::first_mip(old) == crate::resource::first_mip(new)
}

/// Whether the host slot of the title slot at `handle`, about to be made
/// from the record `key` naming `view` (a record of the registry's,
/// [`takes`]), keeps showing what it shows instead (`crate::descriptor::
/// host` `HostHeap::mirror`, every path that makes a slot: the drain's,
/// a bind's (`for_draw`), a copy's).
///
/// The host writes a slot from the CPU, and the root signatures declare
/// their tables' descriptors volatile: a list reads the slot when it runs.
/// A list of a submission sent before the copy into the new texture can run
/// after the write and before the copy: it would read the new texture
/// unfilled and in the copy state. Such a write waits while the slot shows
/// the same texture at other levels, or at the same levels at another
/// address or in a host texture made since (the title's own slot rewritten
/// by a mip swap-in or drop, a fresh range's swap-in, a drop and a load
/// back, [`same_but_place`]), which every list can read:
/// the slot is held on it
/// until the new texture's copy is on the queue and every submission sent
/// before it has finished ([`Hosted`]'s `sent`); then the drain makes it
/// ([`due`]). A slot that showed nothing is held as it is in the same way:
/// the title's lists sent before the write do not bind it, but a program
/// that picks its textures by index reads whatever slot its data names, and
/// no list's binds show which. The new texture is a piece of a heap that
/// stays (`crate::texheap`) and holds what the texture before it held, so
/// read before its copy it shows that texture's texels: seen by the user as
/// textures flashing garbage where they load in, in a driven run with
/// nothing kept and the heaps not growing (`crate::cardmem`), 1.8 such
/// makings a frame, and not with them held. A slot that showed another
/// texture, or a record copied into it, is made at once, as the console's
/// write is: a slot of another texture is the title's to reuse once no list
/// reads it, and every list sent after the write is ordered after the copy.
///
/// A record at the mip handle the slot shows (`crate::mips`) is not such a
/// write, whoever wrote it: a handle names one texture, so the slot shows
/// that texture at another residency, and it is held as the title's own
/// slot is. The layer makes every slot showing a handle again when the
/// handle's texture is exchanged (`Host::mips_send`), the copied entries of
/// the title's tables among them (`crate::descriptor` `copy_simple`), from
/// records the title did not write then: lists sent before read those slots,
/// and made at once they read the new texture before the copy of the levels
/// it keeps.
///
/// What a slot shows includes a texture whose memory the title released
/// since ([`linger`]): the console's slot names that memory until this
/// write. A record with no texture yet (a creation view's) leaves such a
/// slot as it is. A slot the title freed since shows nothing
/// ([`slot_freed`]): the record written there next is another view's, and
/// is made as from nothing. (Until the title's pool has the slot back its
/// host slot keeps what it showed at the free: [`freed_held`], asked before
/// this.)
///
/// The slot is made of the texture judged here ([`Hold::Make`]'s
/// [`Found`]), read under the same lock: a mip handle's texture is
/// exchanged by a storage worker (`crate::mips` `complete`) or made the
/// entry by a drain ([`handle_sent`]), and a second reading after the
/// decision could find the next one with no hold. A mip handle's texture
/// that no drain has sent waits behind its entry and is not found here
/// ([`handle_shows`]).
///
/// A slot made is noted under that texture in the same step (by handle and
/// by address, [`Registry`]'s `by_handle`), or as showing nothing of the
/// registry when there is none. So a change of the registry comes either
/// before the judgement, which sees it, or after the note, and finds the
/// slot: an exchange of a mip handle's texture ([`handle_shows`],
/// [`handle_sent`]) makes it again ([`slots_showing_batch`]), and a release lets
/// it linger on the texture ([`release`]), both under the lock over the
/// made keys (`crate::descriptor::host` `HostHeap::remake`,
/// `HostHeap::unmake_shown`), which the making holds until the slot is
/// written. A making that finds the texture cannot be shown takes the note
/// back ([`unshown`]).
pub(crate) fn hold(handle: u64, key: u64, view: &View, for_draw: bool) -> Hold {
    let View::Placed(false, resource, desc) = view else {
        return Hold::Make(None, Found::none(Miss::Other, None));
    };
    if HOLDING.load(Relaxed) > 0
        && let Some(h) = held().get(&handle)
        && h.key == key
        && !h.due
    {
        if for_draw {
            add(HELD_BINDS, 1);
        }
        return Hold::Keep;
    }
    let address = address(desc);
    let new_key = crate::resource::placed_desc_key(resource);
    // Before the lock is taken, and until it is let go ([`forget_shown`]).
    let claim = SHOWN.claim(handle);
    let (texture, found) = with_registry(|r| {
        // What the slot is made of if it is made: read under the lock the
        // decision is taken under.
        let entry = r.entries.get(&address);
        let texture = find_in(entry, view);
        // What the slot shows: a texture of the registry, or one whose
        // memory the title released since (`released`), which the slot
        // shows until it is made again or its lists have finished.
        let (showing, released) = match r.by_handle.get(&handle) {
            Some(s) => (Some((s, &s.hosted)), false),
            None => (r.lingering.get(&handle).map(|s| (s, &s.hosted)), true),
        };
        let Some(new) = entry
            .filter(|e| e.key == new_key)
            .map(|e| e.hosted.clone())
        else {
            let released = released && showing.is_some();
            // (Kept on the released texture; else made null.)
            if !released {
                r.show(&claim, view, &texture);
            }
            return (texture, Err(released));
        };
        let own = r.written.get(&handle) == Some(&key);
        // The record names the mip handle the slot shows: the same texture
        // by its name, the slot's own record or not.
        let same_mip_handle = |s: &Shown| s.address == address && crate::mips::is_handle(address);
        let class = match showing {
            None => SHOWED_NOTHING,
            Some((_, old)) if Arc::ptr_eq(old, &new) => SHOWED_SAME,
            Some((s, _)) if !own && !same_mip_handle(s) => SHOWED_COPIED,
            Some((s, _)) if same_texture(&s.key, &s.view, &new_key, desc) => {
                if s.address == address {
                    SHOWED_IN_PLACE
                } else {
                    SHOWED_MOVED
                }
            }
            // (At the same address too: the texture's levels dropped and
            // loaded again, or its memory released and given out again for
            // the same view, since the slot was made. The record names the
            // view the slot shows, of a host texture made since and not
            // filled yet.)
            Some((s, _)) if same_but_place(&s.key, &s.view, &new_key, desc) => {
                if s.address == address {
                    SHOWED_IN_PLACE
                } else {
                    SHOWED_MOVED
                }
            }
            Some(_) => SHOWED_OTHER,
        };
        if released && showing.is_some() {
            add(
                LINGER_MADE + usize::from(matches!(class, SHOWED_IN_PLACE | SHOWED_MOVED)),
                1,
            );
        }
        // Judged on the entry's texture while a newer one of the handle
        // waits for the drain that sends it ([`handle_shows`]).
        #[cfg(feature = "diagnostics")]
        if !r.waiting.is_empty() && r.waiting.contains_key(&address) {
            add(HANDLE_MADE_WAITING, 1);
        }
        // The same texture at two residencies, a volume's ([`same_texture`]).
        if desc[1] == 8 && matches!(class, SHOWED_IN_PLACE | SHOWED_MOVED) {
            add(VOLUME_SAME, 1);
        }
        #[cfg(feature = "diagnostics")]
        let diag = {
            let shown = showing.map(|(s, _)| s);
            let moved = matches!(class, SHOWED_OTHER | SHOWED_MOVED)
                .then_some(shown)
                .flatten()
                .and_then(|s| {
                    (s.address != address && same_but_place(&s.key, &s.view, &new_key, desc)).then(
                        || {
                            r.entries.get(&s.address).is_some_and(|e| {
                                showing.is_some_and(|(_, o)| Arc::ptr_eq(o, &e.hosted))
                            })
                        },
                    )
                });
            MakingSeen {
                handle,
                before_sub: copy_before(&new),
                moved,
                before: if own {
                    crate::texlevels::BEFORE_OWN
                } else {
                    crate::texlevels::BEFORE_COPIED
                },
                address,
                first: crate::resource::first_mip(desc),
                key: new_key,
                old_address: shown.map(|s| s.address),
            }
        };
        #[cfg(not(feature = "diagnostics"))]
        let diag = ();
        // Held on what it shows (below), or made of `texture` and noted so.
        let early = if class == SHOWED_SAME {
            None
        } else {
            exposure(&new)
        };
        let keep =
            early.is_some() && matches!(class, SHOWED_IN_PLACE | SHOWED_MOVED | SHOWED_NOTHING);
        if !keep {
            r.show(&claim, view, &texture);
        }
        (texture, Ok((new, class, early, keep, diag)))
    });
    drop(claim);
    let mut held = if HOLDING.load(Relaxed) > 0 {
        Some(held())
    } else {
        None
    };
    let (new, class, early, keep, diag) = match found {
        Ok(found) => found,
        Err(released) => {
            // No texture to show: the making reads null (and counts why),
            // unless the slot shows a released texture: then it keeps it,
            // as the console's slot names memory with nothing loaded yet,
            // until its lists have finished ([`linger`]) or a record with
            // a texture comes.
            if let Some(h) = held.as_mut().and_then(|h| h.remove(&handle)) {
                HOLDING.fetch_sub(1, Relaxed);
                h.given_up(GAVE_UP_NO_TEXTURE);
            }
            if released {
                add(LINGER_KEPT, 1);
                return Hold::Keep;
            }
            return Hold::Make(None, texture);
        }
    };
    if keep {
        let held = held.get_or_insert_with(self::held);
        match held.get_mut(&handle) {
            Some(h) => {
                if !Arc::ptr_eq(&h.hosted, &new) {
                    add(HELD_NEWER, 1);
                }
                (h.key, h.hosted, h.due) = (key, new, false);
                h.nothing &= class == SHOWED_NOTHING;
            }
            None => {
                held.insert(
                    handle,
                    Held {
                        key,
                        hosted: new,
                        started: crate::host::started(),
                        frame: crate::frame::current(),
                        due: false,
                        nothing: class == SHOWED_NOTHING,
                    },
                );
                HOLDING.fetch_add(1, Relaxed);
                exposed(class, early);
                #[cfg(feature = "diagnostics")]
                if early == Some(false) {
                    let in_flight = crate::texlevels::in_flight(handle, diag.before_sub);
                    crate::texlevels::exposed(class, true, diag.moved, 0, in_flight, String::new);
                }
            }
        }
        if for_draw {
            add(HELD_BINDS, 1);
        }
        return Hold::Keep;
    }
    if let Some(h) = held.as_mut().and_then(|h| h.remove(&handle)) {
        HOLDING.fetch_sub(1, Relaxed);
        match class {
            SHOWED_IN_PLACE | SHOWED_MOVED => h.flipped(),
            SHOWED_NOTHING if h.nothing => h.flipped(),
            SHOWED_NOTHING => h.given_up(GAVE_UP_NOTHING),
            // (The same texture: a later record names what it waited for.)
            SHOWED_SAME => h.flipped(),
            _ => h.given_up(GAVE_UP_OTHER),
        }
    }
    Hold::Make(Some(Making { class, early, diag }), texture)
}

/// Whether a slot's view `old` (its resource description key and view
/// words) and the view `new` written there are one texture at two
/// residencies: the same view dimension (2D, 2D array, 3D, cube, cube
/// array), format and slices; the same resource description, or one with
/// its levels shifted (a cube's rewrite passes the description shifted right
/// by the first level); other levels shown. Of
/// the title's own slot, such a pair is a mip swap-in or drop: a slot the
/// title frees and gives to another texture of the same description shows
/// nothing from the free on ([`slot_freed`]), and is not compared.
///
/// The dimensions are those the title's level rewrite writes
/// (`desc_rewrite_texture_srv_mip_range`, and the layer's `rewrite_view`
/// in its place: 2D, 2D array, 3D, cube), with the cube array. A volume's
/// depth is in the slices' half-word of the description, which a shifted
/// description halves: a volume is the same texture only with its
/// description unshifted. No rewrite writes a 1D view, and the level a 1D
/// view shows is not read (`crate::resource::first_mip`): 1D views are not
/// compared.
fn same_texture(
    old_key: &[u32; 14],
    old: &[u32; 10],
    new_key: &[u32; 14],
    new: &[u32; 16],
) -> bool {
    let dimension = new[1];
    if old[0] != new[0] || old[1] != dimension || !matches!(dimension, 4 | 5 | 8 | 9 | 10) {
        return false;
    }
    // Arrays: the first slice (face) and the count.
    if matches!(dimension, 5 | 10) && (old[6], old[7]) != (new[6], new[7]) {
        return false;
    }
    // The description's words but size and levels: dimension, alignment,
    // format, samples, layout, flags; slices (the low half of word 7).
    if [0, 2, 3, 8, 9, 10, 11, 12]
        .iter()
        .any(|&i| old_key[i] != new_key[i])
        || old_key[7] & 0xFFFF != new_key[7] & 0xFFFF
    {
        return false;
    }
    if old_key == new_key {
        return crate::resource::first_mip(old) != crate::resource::first_mip(new);
    }
    let (old_levels, new_levels) = (old_key[7] >> 16, new_key[7] >> 16);
    let (big, small, shift) = if old_levels > new_levels {
        (old_key, new_key, old_levels - new_levels)
    } else {
        (new_key, old_key, new_levels.saturating_sub(old_levels))
    };
    // Width (word 4; word 5 its high half) and height (word 6).
    (1..16).contains(&shift)
        && big[5] == 0
        && small[5] == 0
        && (big[4] >> shift).max(1) == small[4]
        && (big[6] >> shift).max(1) == small[6]
}

/// The held slots whose texture's copy now runs before every list that can
/// read them, or whose texture left the registry, marked due: the drain
/// makes each again (`Host::texture_send`, at every submission), and
/// [`hold`] decides it from its record.
pub(crate) fn due() -> Vec<u64> {
    let mut due = Vec::new();
    if HOLDING.load(Relaxed) > 0 {
        let mut held = held();
        due.extend(
            held.iter_mut()
                .filter(|(_, h)| h.hosted.left.load(Relaxed) || h.hosted.copied_before_any_reader())
                .map(|(&handle, h)| {
                    h.due = true;
                    handle
                }),
        );
    }
    due
}

/// Slots that show a texture whose memory the title released: the
/// submission whose lists were the last sent when the drain heard of it,
/// the frame then, the slot and the texture.
static LINGER: Mutex<Vec<(u64, u64, u64, Arc<Hosted>)>> = Mutex::new(Vec::new());
static LINGERING: AtomicU64 = AtomicU64::new(0);

/// Frames a slot keeps a released texture: the title's own wait between a
/// range's last view and its free (`g_frame_render_counter + 2`).
const LINGER_FRAMES: u64 = 2;

/// The slot at `handle` shows `hosted`, whose memory the title released
/// (the drain ahead of submission `number`, `Host::texture_drain`). The
/// console's slot goes on naming that memory until the title writes the
/// slot again, and a list that picks the slot by index reads the old
/// texture till then. So the host slot keeps the texture (the layer's own
/// copy): until it is made from a record ([`hold`] takes the released
/// texture for what the slot shows, and a record of the same texture is
/// held on it until its copy runs before every reader), or else until
/// submission `number` and every one before it have finished and
/// [`LINGER_FRAMES`] frames have gone by ([`lingered`]).
pub(crate) fn linger(handle: u64, hosted: Arc<Hosted>, number: u64) {
    add(LINGER_BEGUN, 1);
    LINGER.lock().unwrap_or_else(|e| e.into_inner()).push((
        number,
        crate::frame::current(),
        handle,
        hosted,
    ));
    LINGERING.fetch_add(1, Relaxed);
}

/// The slots of [`linger`] whose time is over (`finished`: the last
/// submission finished), with the texture each showed: the drain makes
/// each null if it still shows it and its linger is still over then
/// ([`linger_over`]). One held on its released texture stays
/// until its hold ends (the flip makes it), and so does one the title freed
/// until `crate::slotfree` gives it back ([`slot_returning`] makes it); one
/// made from a record since is not among them.
pub(crate) fn lingered(finished: u64) -> Vec<(u64, Arc<Hosted>)> {
    if LINGERING.load(Relaxed) == 0 {
        return Vec::new();
    }
    let frame = crate::frame::current();
    let holding = (HOLDING.load(Relaxed) > 0).then(held);
    let mut over = Vec::new();
    {
        let mut all = LINGER.lock().unwrap_or_else(|e| e.into_inner());
        // A freed slot held on it stays until its hold ends ([`freed_held`]).
        let freed_holding = (FREED_COUNT.load(Relaxed) > 0).then(freed);
        let freed_held = |handle: &u64| {
            freed_holding
                .as_ref()
                .is_some_and(|f| f.contains_key(handle))
        };
        let mut i = 0;
        while i < all.len() {
            let (number, since, handle, _) = &all[i];
            if *number <= finished
                && since + LINGER_FRAMES <= frame
                && !holding.as_ref().is_some_and(|h| h.contains_key(handle))
                && !freed_held(handle)
            {
                let (_, _, handle, hosted) = all.swap_remove(i);
                over.push((handle, hosted));
            } else {
                i += 1;
            }
        }
    }
    drop(holding);
    if over.is_empty() {
        return over;
    }
    LINGERING.fetch_sub(over.len() as u64, Relaxed);
    with_registry(|r| {
        over.retain(|(handle, hosted)| {
            if r.lingering
                .get(handle)
                .is_some_and(|s| Arc::ptr_eq(&s.hosted, hosted))
            {
                r.lingering.remove(handle);
            }
            // One made again since shows what the registry records for it:
            // another texture, or this one again (a slot freed and given to
            // another view of a texture still loaded, [`slot_freed`]).
            !r.by_handle.contains_key(handle)
        });
    });
    over
}

/// Whether the linger of the slot at `handle`, over by [`lingered`], is
/// still over: the slot is not held ([`hold`]), not held as freed
/// ([`freed_held`]), and shows no texture of the registry. [`lingered`]
/// decides with no making kept out, and the drain makes the slot null
/// later; asked again by that null under the lock every making holds over
/// its judgement (`crate::descriptor::host` `HostHeap::unmake_shown`), so a
/// hold begun or a making of a registry texture between the two keeps the
/// slot. Lock order: the registry's, then [`HELD`]'s, then [`FREED`]'s.
pub(crate) fn linger_over(handle: u64) -> bool {
    with_registry(|r| {
        !r.by_handle.contains_key(&handle)
            && !(HOLDING.load(Relaxed) > 0 && held().contains_key(&handle))
            && !(FREED_COUNT.load(Relaxed) > 0 && freed().contains_key(&handle))
    })
}

/// A making of the slot at `handle` off a bind found its record as the slot
/// was made (`crate::descriptor::host` `HostHeap::mirror`): the title wrote
/// back the view the slot shows, and a hold of the slot for another record
/// is over.
pub(crate) fn record_as_made(handle: u64) {
    if HOLDING.load(Relaxed) > 0
        && let Some(h) = held().remove(&handle)
    {
        HOLDING.fetch_sub(1, Relaxed);
        h.given_up(GAVE_UP_REVERTED);
    }
}

/// After the drain made the due slot at `handle` again: one still due was
/// not made (no shader-visible heap has the handle: every other making
/// ends the hold), and the hold is given up.
pub(crate) fn tried(handle: u64) {
    let mut held = held();
    if held.get(&handle).is_some_and(|h| h.due)
        && let Some(h) = held.remove(&handle)
    {
        HOLDING.fetch_sub(1, Relaxed);
        h.given_up(GAVE_UP_NOT_MADE);
    }
}

/// Diagnostics: the drain's makings of due slots took `us`.
pub(crate) fn flips_took(_us: u64) {
    add(FLIP_US, _us);
}

/// The title gave the placed chunk `[start, start + len)` (window-B
/// address) back to the pager (`crate::streamed::released`).
pub(crate) fn released(start: usize, len: usize) {
    let _ = release(start as u64, len as u64, RELEASES);
}

/// GPU memory `[at, at + len)` of the streaming allocator's arena went
/// back (`crate::pager`: a release of GPU chunks, or the mip code's unmap).
/// Called with the allocator's lock held: this takes the lock of the
/// staged views' entries, then two locks of its own, and calls nothing
/// else.
pub fn unmapped(at: usize, len: usize) {
    let _ = release(at as u64, len as u64, UNMAPS);
}

/// The title is giving the view slot at `handle` back to its pool of
/// single views (`crate::descriptor` `view_slot_freeing`, before the free):
/// it is no texture's slot from here on. The pool gives out the slot freed
/// last, with no frame count, so
/// the record written there next is as a rule another texture's, and while
/// the title streams often one of the same description: compared with what
/// the slot showed ([`same_texture`], [`same_but_place`]) it would pass for
/// that texture at another residency. So the slot shows nothing of the
/// registry from here on, its record is no longer its own, and a hold of it
/// ([`hold`]) is over.
///
/// The title waits for no GPU work at the free itself: a streamed
/// resource's slots go once the streamer's keep-alive has run out, the
/// frames that drew it finished; a material's parameter change and the mip
/// record3 release free one with frames in flight, whose lists pick the
/// slot by an index in their data, some of them recorded after the free.
/// The console's slot names the old memory
/// for them until it is written again. So a slot that showed a texture of
/// the registry, or a released one, keeps showing it ([`freed_held`]) while
/// `crate::slotfree` keeps the slot from the title's pool, which it does
/// until those lists have run; it ends the hold just before it gives the
/// slot back ([`slot_returning`]). Where `desc_view_pool_free` is not
/// detoured this is never called.
pub(crate) fn slot_freed(handle: u64) {
    let began = crate::host::started();
    let frame = crate::frame::current();
    // The slot leaves the maps before it is noted as freed: a teardown
    // beside this is to come before both or after both ([`forget_shown`]).
    let claim = SHOWN.claim(handle);
    let showed = with_registry(|r| {
        r.written.remove(&handle);
        let lingering = r.lingering.get(&handle).map(|s| s.hosted.clone());
        let shows = r.by_handle.get(&handle).map(|s| s.hosted.clone());
        r.forget_slot(handle);
        // (One released before is with the drain or lingers already.)
        if let Some(hosted) = &shows {
            with_queue(|q| q.unbind.push((handle, hosted.clone())));
        }
        let showed = shows.or(lingering);
        // Under the registry's lock: a making judges the slot under it too.
        let mut freed = freed();
        if freed.contains_key(&handle) {
            // Freed again while held back from the pool: the title freed
            // it twice (must be 0).
            add(FREED_RENEWED, 1);
        } else if let Some(hosted) = &showed {
            freed.insert(
                handle,
                Freed {
                    began,
                    frame,
                    showed: hosted.clone(),
                },
            );
            FREED_COUNT.fetch_add(1, Relaxed);
            add(FREED_BEGUN, 1);
        }
        showed.is_some()
    });
    drop(claim);
    if showed {
        add(FREED_SHOWING, 1);
    }
    if HOLDING.load(Relaxed) > 0
        && let Some(h) = held().remove(&handle)
    {
        HOLDING.fetch_sub(1, Relaxed);
        h.given_up(GAVE_UP_OTHER_VIEW);
        add(FREED_HELD, 1);
    }
}

/// `crate::slotfree` is about to give the slot at `handle` back to the
/// title's pool: the lists that may pick it by an index from before the
/// free have run. A hold of it ([`slot_freed`]) ends, and its host slot is
/// made from its record, which names no view (null), before the texture it
/// showed is let go. After the push the pool may give the slot to a view on
/// any thread, whose making finds no hold and is made as from nothing.
pub(crate) fn slot_returning(handle: u64) {
    if FREED_COUNT.load(Relaxed) == 0 {
        return;
    }
    let Some(f) = freed().remove(&handle) else {
        return;
    };
    FREED_COUNT.fetch_sub(1, Relaxed);
    add(FREED_ENDED, 1);
    #[cfg(feature = "diagnostics")]
    {
        let subs = crate::host::started().saturating_sub(f.began);
        let frames = crate::frame::current().saturating_sub(f.frame);
        add(FREED_SUBMISSIONS, subs);
        add(FREED_FRAMES, frames);
        FREED_MOST[0].fetch_max(subs, Relaxed);
        FREED_MOST[1].fetch_max(frames, Relaxed);
    }
    crate::descriptor::mirror_now(handle);
    drop(f);
}

/// A title slot the title freed ([`slot_freed`]) while it showed a texture
/// of the registry or a released one: its host slot keeps showing that
/// texture ([`freed_held`]) until `crate::slotfree` gives the slot back to
/// the title's pool ([`slot_returning`]).
struct Freed {
    /// Submissions started and the frame at the free.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    began: u64,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    frame: u64,
    /// The texture the slot shows, kept alive while it does.
    #[allow(dead_code)]
    showed: Arc<Hosted>,
}

/// By title slot. Lock order: the registry's lock, and [`HELD`]'s and
/// [`LINGER`]'s, before this one; none of the layer's is taken under it.
static FREED: Mutex<BTreeMap<u64, Freed>> = Mutex::new(BTreeMap::new());
/// How many [`FREED`] has: with none, a making does not take its lock.
static FREED_COUNT: AtomicU64 = AtomicU64::new(0);
/// Diagnostics, since the last line: the most submissions and frames a
/// freed slot was held for.
#[cfg(feature = "diagnostics")]
static FREED_MOST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn freed() -> std::sync::MutexGuard<'static, BTreeMap<u64, Freed>> {
    FREED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the host slot of the title slot at `handle` keeps showing what
/// it showed when the title freed the slot ([`slot_freed`]), instead of
/// being made from the record there now, naming `view` (none: no view, as
/// after the free). Asked by every making that would change the slot,
/// before anything else is judged.
///
/// While the hold stands `crate::slotfree` keeps the slot from the title's
/// pool, so the record names no view and the slot is kept: lists that pick
/// it by an index from before the free may still run, and the console's
/// slot names the old memory for them. A view there would be the title's
/// write into a slot it freed (counted, must be 0): the hold ends and the
/// slot is made from it, as the console's slot shows it from the write on.
pub(crate) fn freed_held(handle: u64, view: Option<&View>, for_draw: bool) -> bool {
    if FREED_COUNT.load(Relaxed) == 0 {
        return false;
    }
    let mut all = freed();
    if !all.contains_key(&handle) {
        return false;
    }
    if view.is_some() {
        all.remove(&handle);
        FREED_COUNT.fetch_sub(1, Relaxed);
        add(FREED_WRITTEN, 1);
        return false;
    }
    if for_draw {
        add(FREED_BINDS, 1);
    }
    true
}

/// The mip handle `handle` was released (`crate::mips::release`): its
/// entry leaves, and the slots showing its texture show a released texture
/// from here on ([`linger`]).
pub(crate) fn handle_released(handle: u64) {
    let _ = release(handle, 1, HANDLE_RELEASES);
}

/// The mip handle `handle` (`crate::mips`) shows `hosted`, of `shape`, of
/// description `key` from title level `first` on, from now on (its
/// exchange, queued behind the texture's copies under the ops queue's
/// lock). `hosted` may be the entry of other handles already, or one that
/// left the registry and is kept (`crate::mips`, the kept textures): it is
/// in the registry again.
///
/// What a making finds at the handle ([`find`], [`hold`]) is the entry's
/// texture. A storage worker exchanges at any time, a drain's among them:
/// after the drain took the queued ops (`Host::mips_send`) the new
/// texture's copies go ahead of the next submission's lists, not this one's,
/// and a slot this drain made of it (a record the events wrote, a slot made
/// again, a due flip) would be read by this submission's lists unfilled and
/// in the copy state, with no hold if it showed nothing or another texture.
/// So a texture no drain has sent ([`Hosted::set_sent`]) does not replace
/// the entry: it waits behind it ([`Registry`]'s `waiting`), and makings go
/// on showing the entry's texture, whose copies are ahead of every list
/// sent from here on, until the drain that sends the new texture's copies
/// makes it the entry ([`handle_sent`]) and then the slots that show the
/// handle again ([`slots_showing_batch`]) under [`hold`], which keeps each on the
/// old texture until the new one's copy runs before every list that can
/// read it. A making on a bind or a copy shows the older texture too: the
/// slot it writes is read by every list that names it, those of a
/// submission in its drain among them.
///
/// A texture already sent (a kept one drained before) replaces the entry
/// at once, and those waiting before it are passed over; so does any
/// texture at a handle with no entry yet (its first: no older texture to
/// show; the records written before it are its creation view, null).
/// Either way a staged view of the handle is made again at its next use.
pub(crate) fn handle_shows(
    handle: u64,
    key: [u32; 14],
    first: u32,
    shape: Arc<Shape>,
    hosted: Arc<Hosted>,
) {
    let serial = SERIAL.fetch_add(1, Relaxed);
    let frame = crate::frame::current();
    let replaced = with_registry(|r| {
        let waits = hosted.sent.load(Relaxed) == 0 && r.entries.contains_key(&handle);
        hosted.enter();
        let entry = Entry {
            key,
            first,
            serial,
            kind: LEVELS,
            shape,
            hosted,
            hash: None,
            frame,
            #[cfg(feature = "diagnostics")]
            chain: Default::default(),
        };
        if waits {
            r.waiting.entry(handle).or_default().push(entry);
            add(HANDLE_WAITED, 1);
            return false;
        }
        if let Some(old) = r.entries.insert(handle, entry) {
            old.hosted.leave();
        }
        if let Some(passed) = r.waiting.remove(&handle) {
            add(HANDLE_PASSED, passed.len() as u64);
            for e in passed {
                e.hosted.leave();
            }
        }
        true
    });
    if replaced {
        told(handle);
    }
}

/// A drain sent `hosted`'s copies ahead of its submission's lists
/// (`Host::mips_send`, after [`Hosted::set_sent`] and before it makes the
/// slots showing `handle` again): if it waits behind the handle's entry
/// ([`handle_shows`]), it is the entry from now on, and those that waited
/// before it, exchanged earlier and never shown, are passed over. One
/// that waits behind it stays, for the drain that sends it.
pub(crate) fn handle_sent(handle: u64, hosted: &Arc<Hosted>) {
    let made = with_registry(|r| {
        let Some(waiting) = r.waiting.get_mut(&handle) else {
            return false;
        };
        let Some(at) = waiting.iter().position(|e| Arc::ptr_eq(&e.hosted, hosted)) else {
            return false;
        };
        let mut ahead: Vec<Entry> = waiting.drain(..=at).collect();
        if waiting.is_empty() {
            r.waiting.remove(&handle);
        }
        let Some(entry) = ahead.pop() else {
            return false;
        };
        add(HANDLE_PASSED, ahead.len() as u64);
        for e in ahead {
            e.hosted.leave();
        }
        // (The handle's entry leaves only at its release, which takes
        // those waiting with it.)
        let Some(shown) = r.entries.get_mut(&handle) else {
            entry.hosted.leave();
            return false;
        };
        std::mem::replace(shown, entry).hosted.leave();
        add(HANDLE_SENT, 1);
        true
    });
    if made {
        told(handle);
    }
}

/// Collects every distinct title slot showing a texture at any of `addresses`,
/// preserving first-seen order without repeating duplicate addresses or slots.
fn collect_slots_showing(addresses: &[u64], by_address: &BTreeMap<u64, Vec<u64>>) -> Vec<u64> {
    let mut seen_addrs = crate::host::FastSet::default();
    let mut seen_slots = crate::host::FastSet::default();
    let mut out = Vec::new();
    for &address in addresses {
        if !seen_addrs.insert(address) {
            continue;
        }
        if let Some(entries) = by_address.get(&address) {
            for &slot in entries {
                if seen_slots.insert(slot) {
                    out.push(slot);
                }
            }
        }
    }
    out
}

/// All distinct title slots whose host slot shows a texture at any of
/// `addresses`, gathered under one registry lock.
pub(crate) fn slots_showing_batch(addresses: &[u64]) -> Vec<u64> {
    if addresses.is_empty() {
        return Vec::new();
    }
    with_registry(|r| collect_slots_showing(addresses, &r.by_address))
}

/// `len` bytes of the upload memory the registry's copies are cut from: the
/// buffer, the offset in it, where the CPU writes them (`crate::mips`).
pub(crate) fn upload_memory(len: u64) -> Option<(ID3D12Resource, u64, *mut u8)> {
    upload_then(len, |_| true, |_, cut| cut)
}

/// The memory `[start, start + len)` holds no texture any more: the entries
/// starting there leave the registry, their queued uploads are dropped,
/// and the slots showing textures of the range show released textures from
/// here on ([`linger`], from the next drain). The entries removed.
fn release(start: u64, len: u64, why: usize) -> u64 {
    if len == 0 {
        return 0;
    }
    add(why, 1);
    let end = start.saturating_add(len);
    // The staged views' entries of every view written of the range end,
    // whether or not the registry has an entry there.
    crate::descriptor::stage::left(start, end);
    with_registry(|r| {
        let gone: Vec<u64> = r.entries.range(start..end).map(|(a, _)| *a).collect();
        for a in &gone {
            r.remove_entry(*a);
            told(*a);
        }
        add(REMOVED, gone.len() as u64);
        if r.entries
            .range(..start)
            .next_back()
            .is_some_and(|(a, e)| e.shape.meets(*a, start, end))
        {
            add(OVERLAP_LEFT, 1);
        }
        let unbind = r.release_slots(start, end);
        with_queue(|q| {
            // Before the memory goes: a read of it that has not ended is
            // thrown away (`read_late`), and none starts.
            let mut freed = 0;
            for p in q
                .uploads
                .iter()
                .filter(|p| (start..end).contains(&p.late.address))
            {
                let mut state = p.late.state();
                match std::mem::replace(&mut *state, Bytes::Dropped) {
                    Bytes::Dropped => continue,
                    Bytes::Read(_, bytes) => freed += bytes,
                    Bytes::Waiting | Bytes::Reading => {}
                }
                drop(state);
                p.late.settled.notify_all();
                add(DROPPED, 1);
            }
            q.bytes = q.bytes.saturating_sub(freed);
            q.unbind.extend(unbind);
        });
        gone.len() as u64
    })
}

/// A write of the layer's own into title memory `[at, at + len)`
/// (`crate::watch::writing`): an entry whose range it meets is counted and
/// uploaded again at the next drain. `at` may be the pager's CPU window.
pub(crate) fn ours(at: usize, len: usize) {
    if len == 0 {
        return;
    }
    for from in [Some(at), crate::streamed::alias(at)].into_iter().flatten() {
        let (start, end) = (from as u64, (from as u64).saturating_add(len as u64));
        with_registry(|r| {
            let hit = r.meeting(start, end);
            if hit.is_empty() {
                return;
            }
            with_queue(|q| {
                for a in hit {
                    let Some(e) = r.entries.get(&a) else { continue };
                    add(OWN_WRITES, 1);
                    // Followed until the entry has a later event or leaves.
                    #[cfg(feature = "diagnostics")]
                    follow(
                        OWN_WRITE,
                        (a, e.serial),
                        None,
                        crate::frame::current(),
                        format!("write {start:#x}+{:#x}", end - start),
                    );
                    e.hosted.queued.fetch_add(1, Relaxed);
                    // (Read at the drain, after the write.)
                    q.uploads.push(Pending {
                        late: Late::new(e.hosted.clone(), e.shape.clone(), a),
                        frame: crate::frame::current(),
                    });
                }
            });
        });
    }
}

/// Diagnostics: mip streaming followed per mip slot, and the title's
/// stream-memory state, from the detours in `apps/larp` `hooks.rs`
/// (`mip_counts`). A mip slot is named by the title's index (the u16 at
/// texinfo+6, an index into `g_tex_mip_slots`). Read in the title's code.
/// A level here is a
/// level count, as the title keeps them (more is finer; 0 none).
#[cfg(feature = "diagnostics")]
pub mod mips;

#[cfg(test)]
mod tests;
