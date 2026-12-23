//! Textures' first uploads on the copy queue ([`Host::texture_send`]).
//!
//! AMD's driver takes about 2.6 us to record a texture upload in a list of
//! the graphics queue and about 0.5 us in one of the copy queue (measured
//! 2026-12-22, RX 9060 XT), and a frame that streams has hundreds. A texture
//! that no drain has sent is in no list yet, and its memory is one that no
//! submission uses any more (`crate::texheap`), so nothing on the graphics
//! queue has to run before its uploads. Every other upload, and the copies
//! between textures, stay on the graphics queue.
//!
//! A texture is made in the common state, where the copy queue takes it and
//! leaves it. The drain's own list then moves it to the state it rests in,
//! on the graphics queue, which goes behind the copies first
//! ([`Host::behind_copies`]).

use super::*;

/// The fewest levels a drain sends this way: the second list and the wait
/// cost about what recording eight of them saves.
const FEWEST: usize = 16;

/// Whether textures' first uploads go to the copy queue on this host: where
/// it was measured, AMD's driver on Windows.
fn here(host: &Host) -> bool {
    static HERE: OnceLock<bool> = OnceLock::new();
    *HERE.get_or_init(|| host.is_amd() && !on_wine())
}

/// Whether nothing on the graphics queue names `hosted` yet, and it is of a
/// kind the copy queue takes.
fn fresh(hosted: &crate::texevents::Hosted) -> bool {
    let d = hosted.desc();
    let written = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
        | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL
        | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    !hosted.ready() && d.SampleDesc.Count <= 1 && (d.Flags & written).0 == 0
}

/// Which uploads of a drain go ahead on the copy queue, told of what the
/// drain does in its order: one that writes a level the drain has used
/// before stays behind that use.
#[derive(Default)]
pub(super) struct Early {
    used: FastSet<(usize, u32)>,
    /// Per upload told of, in order: whether it goes ahead.
    ahead: Vec<bool>,
    levels: usize,
}

impl Early {
    pub(super) fn upload(
        &mut self,
        hosted: &crate::texevents::Hosted,
        levels: impl Iterator<Item = u32>,
    ) {
        self.takes(std::ptr::from_ref(hosted) as usize, fresh(hosted), levels);
    }

    pub(super) fn copy(
        &mut self,
        hosted: &crate::texevents::Hosted,
        levels: impl Iterator<Item = u32>,
    ) {
        self.uses(std::ptr::from_ref(hosted) as usize, levels);
    }

    fn takes(&mut self, texture: usize, fresh: bool, levels: impl Iterator<Item = u32>) {
        let (mut ahead, mut count) = (fresh, 0);
        for level in levels {
            ahead &= self.used.insert((texture, level));
            count += 1;
        }
        self.levels += if ahead { count } else { 0 };
        self.ahead.push(ahead);
    }

    fn uses(&mut self, texture: usize, levels: impl Iterator<Item = u32>) {
        self.used.extend(levels.map(|level| (texture, level)));
    }

    /// Per upload, whether it goes ahead: none where they are too few.
    fn plan(mut self) -> Vec<bool> {
        if self.levels < FEWEST {
            self.ahead.fill(false);
        }
        self.ahead
    }

    /// The copy queue's list, open, and which uploads it takes; no list
    /// where it takes none.
    pub(super) fn open(self, host: &Host) -> (Option<Small>, Vec<bool>) {
        let mut ahead = self.plan();
        let list = (here(host) && ahead.contains(&true))
            .then(|| host.copy_list())
            .flatten();
        if list.is_none() {
            ahead.fill(false);
        }
        (list, ahead)
    }
}

/// Records the upload of one level of `texture` from its bytes in `buffer`.
///
/// # Safety
/// An open list, a live texture and buffer that stay so until the list has
/// run, a level of the texture and a footprint of it inside the buffer.
pub(super) unsafe fn upload_level(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    buffer: &ID3D12Resource,
    (level, footprint): (u32, D3D12_PLACED_SUBRESOURCE_FOOTPRINT),
) {
    // SAFETY: borrowed pointers, which the call does not keep; the rest is
    // the caller's.
    unsafe {
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: level,
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
    }
}

impl Host {
    /// Sends `early`'s list ([`Early::open`]) to the copy queue ahead of
    /// submission `number`, under the submission lock, and puts the graphics
    /// queue behind it.
    pub(super) fn early_send(&self, number: u64, (lease, list): Small) {
        // SAFETY: an open list of ours; the caller keeps what it names until
        // submission `number` has finished.
        let sent = unsafe {
            crate::submitzones::host(|| -> windows::core::Result<()> {
                list.Close()?;
                self.copy_queue.ExecuteCommandLists(&[Some(list.cast()?)]);
                Ok(())
            })
        };
        if let Err(e) = sent {
            fail(format_args!(
                "textures' uploads could not be sent on the copy queue ({e})"
            ));
        }
        keep_copy(number, (lease, list));
        COPY_COUNTS[COPY_LIST_COUNT].fetch_add(1, Ordering::Relaxed);
        COPIES_UNSIGNALLED.store(true, Ordering::Relaxed);
        self.behind_copies(crate::queues::GRAPHICS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_textures_uploads_go_ahead() {
        let mut e = Early::default();
        e.takes(1, true, 0..10);
        e.takes(2, false, 0..10);
        e.takes(3, true, 0..10);
        assert_eq!(e.plan(), [true, false, true]);
    }

    #[test]
    fn few_levels_stay_on_the_graphics_queue() {
        let mut e = Early::default();
        e.takes(1, true, 0..FEWEST as u32 - 1);
        e.takes(2, false, 0..10);
        assert_eq!(e.plan(), [false, false]);
    }

    #[test]
    fn an_upload_stays_behind_an_earlier_use_of_its_level() {
        let mut e = Early::default();
        // Levels copied from another texture, then uploads of the others
        // and of one of them.
        e.uses(1, 4..8);
        e.takes(1, true, 0..4);
        e.takes(1, true, 7..9);
        // A level uploaded twice, and a third time.
        e.takes(2, true, 0..20);
        e.takes(2, true, 3..4);
        e.takes(2, true, 3..4);
        assert_eq!(e.plan(), [true, false, true, false, false]);
    }
}
