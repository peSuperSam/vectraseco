//! With `VSECO_D3D12_DEBUG` on: which of the debug layer's messages are
//! kept, and which barriers a complaint about a texture's barriers is of.
//!
//! The layer names the texture and not the barrier (id 1417: a texture is
//! used behind a barrier that said, with SyncAfter NONE, that nothing in the
//! same `ExecuteCommandLists` call would). So each list's texture barriers
//! are noted as they are recorded ([`recorded`]), put together call by call
//! as the lists are sent ([`sent`]), and the ones of the texture a message
//! names are logged with the places in our code that recorded them
//! ([`explain`]). Nothing is noted with the switch off.

use std::collections::{HashMap, VecDeque};
use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{IUnknown, Interface};

use super::diag::d3d12_debug_on;

/// The messages left out: true of the layer by design, and so many (2.2
/// million in eight minutes of play) that they pushed errors out of the
/// queue. All are warnings.
const LEFT_OUT: [i32; 5] = [
    926,  // Several resources at one address: heaps are shared on purpose.
    989,  // CheckFeatureSupport has a newer form.
    1328, // A buffer's initial state is taken as COMMON.
    1356, // Lists of barriers alone.
    1380, // The small alignment was asked about and is not to be had.
];

/// Messages the queue keeps between two readings (its own default: 1,024).
const KEPT_MESSAGES: u64 = 1 << 16;

/// The id of the message [`explain`] is for.
const USED_AFTER_NONE: i32 = 1417;

/// Calls remembered for a texture, and textures remembered.
const CALLS: usize = 8;
const TEXTURES: usize = 4096;

/// Barriers noted of one list.
const HELD: usize = 1 << 14;

/// Different sequences of barriers logged in a run.
const LOGGED: usize = 64;

/// Sets what the queue leaves out and how much it keeps.
pub(super) fn filter(queue: &ID3D12InfoQueue) {
    let mut ids = LEFT_OUT.map(D3D12_MESSAGE_ID);
    let filter = D3D12_INFO_QUEUE_FILTER {
        DenyList: D3D12_INFO_QUEUE_FILTER_DESC {
            NumIDs: ids.len() as u32,
            pIDList: ids.as_mut_ptr(),
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the queue copies the filter; `ids` lives through the call.
    let set = unsafe {
        queue
            .SetMessageCountLimit(KEPT_MESSAGES)
            .and_then(|()| queue.AddStorageFilterEntries(&filter))
    };
    match set {
        Ok(()) => {
            tracing::info!(left_out = ?LEFT_OUT, "D3D12 debug layer: known warnings are left out")
        }
        Err(e) => {
            tracing::warn!(error = %e, "D3D12 debug layer: its messages could not be filtered")
        }
    }
}

/// Says so where the queue was full since the last reading: messages, errors
/// among them, were lost.
pub(super) fn lost(queue: &ID3D12InfoQueue) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    // SAFETY: a plain query.
    let now = unsafe { queue.GetNumMessagesDiscardedByMessageCountLimit() };
    if SAID.swap(now, Ordering::Relaxed) < now {
        tracing::warn!(
            in_all = now,
            "D3D12 debug layer: messages were lost, its queue was full"
        );
    }
}

/// One texture barrier as recorded: its texture, `[before, after]` of each
/// value, its subresources, and where in our code it was recorded.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Noted {
    pub(crate) resource: usize,
    pub(crate) sync: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) layout: [u32; 2],
    pub(crate) sub: [u32; 6],
    pub(crate) from: &'static Location<'static>,
}

/// The barriers of one texture in one call: each with its list's place among
/// the call's lists.
type Sequence = Vec<(usize, Noted)>;

#[derive(Default)]
struct Notes {
    /// The barriers of the lists recorded and not sent yet, by list.
    lists: HashMap<usize, Vec<Noted>>,
    /// The last calls that left a texture with SyncAfter NONE, by texture.
    calls: HashMap<usize, VecDeque<(Sequence, usize)>>,
    /// The sequences logged.
    logged: Vec<Sequence>,
}

static NOTES: Mutex<Option<Notes>> = Mutex::new(None);

fn notes() -> MutexGuard<'static, Option<Notes>> {
    NOTES.lock().unwrap_or_else(|e| e.into_inner())
}

/// A list by its identity, whichever of its interfaces it is held by.
fn identity(list: &impl Interface) -> usize {
    list.cast::<IUnknown>().map_or(0, |u| u.as_raw() as usize)
}

/// `barriers` were recorded into `list`.
pub(crate) fn recorded(list: &impl Interface, barriers: impl Iterator<Item = Noted>) {
    if d3d12_debug_on() {
        let mut notes = notes();
        let lists = &mut notes.get_or_insert_default().lists;
        let held = lists.entry(identity(list)).or_default();
        // (A list of ours that is opened elsewhere is never cleared.)
        if held.len() > HELD {
            held.clear();
        }
        held.extend(barriers);
    }
}

/// `list` is opened again: what it held is gone.
pub(crate) fn opened(list: &impl Interface) {
    if d3d12_debug_on()
        && let Some(notes) = notes().as_mut()
    {
        notes.lists.remove(&identity(list));
    }
}

/// `lists` go to a queue in one `ExecuteCommandLists` call.
pub(super) fn sent(lists: &[Option<ID3D12CommandList>]) {
    if !d3d12_debug_on() {
        return;
    }
    let mut notes = notes();
    let Some(notes) = notes.as_mut() else {
        return;
    };
    // (Copied, not taken: a list may be sent again with no reset.)
    let held: Vec<&[Noted]> = lists
        .iter()
        .map(|l| {
            let list = l.as_ref().map(identity);
            list.and_then(|l| notes.lists.get(&l))
                .map_or(&[][..], |n| n)
        })
        .collect();
    let left = left_with_none(&held);
    if notes.calls.len() > TEXTURES {
        notes.calls.clear();
    }
    for (texture, sequence) in left {
        let calls = notes.calls.entry(texture).or_default();
        if calls.len() == CALLS {
            calls.pop_front();
        }
        calls.push_back((sequence, lists.len()));
    }
}

/// Of the texture barriers of a call's `lists`: those of each texture that
/// one of them leaves with SyncAfter NONE, in the call's order.
fn left_with_none(lists: &[&[Noted]]) -> HashMap<usize, Sequence> {
    let mut textures: HashMap<usize, Sequence> = HashMap::new();
    for (at, list) in lists.iter().enumerate() {
        for noted in *list {
            textures
                .entry(noted.resource)
                .or_default()
                .push((at, *noted));
        }
    }
    textures.retain(|_, s| s.iter().any(|(_, n)| n.sync[1] == 0));
    textures
}

/// The texture a message names: `Resource 0x<address>:`.
fn texture_named(message: &str) -> Option<usize> {
    let (_, rest) = message.split_once("Resource 0x")?;
    let end = rest.find(|c: char| !c.is_ascii_hexdigit())?;
    usize::from_str_radix(&rest[..end], 16).ok()
}

/// Logs the barriers behind the message `text` of id `id`, each sequence of
/// them once in a run.
pub(super) fn explain(id: i32, text: &str) {
    if id != USED_AFTER_NONE {
        return;
    }
    let Some(texture) = texture_named(text) else {
        return;
    };
    let mut notes = notes();
    let Some(notes) = notes.as_mut() else {
        return;
    };
    let Some(calls) = notes.calls.get(&texture) else {
        tracing::warn!(
            "D3D12 debug layer: no barrier with SyncAfter NONE was noted of texture {texture:#x}"
        );
        return;
    };
    // Those with a barrier behind the one of SyncAfter NONE are the likely
    // ones; the others are logged where there is none (a use with no barrier).
    let followed = |s: &Sequence| s.iter().rev().skip(1).any(|(_, n)| n.sync[1] == 0);
    let any = calls.iter().any(|(s, _)| followed(s));
    for (sequence, lists) in calls.iter().filter(|(s, _)| !any || followed(s)) {
        // The same barriers of another texture, or in other lists, are the
        // same finding.
        let alike = |a: &Sequence, b: &Sequence| {
            a.len() == b.len()
                && a.iter().zip(b).all(|((_, a), (_, b))| {
                    let resource = b.resource;
                    Noted { resource, ..*a } == *b
                })
        };
        if notes.logged.len() == LOGGED || notes.logged.iter().any(|l| alike(l, sequence)) {
            continue;
        }
        tracing::warn!(
            "D3D12 debug layer: texture {texture:#x} in a call of {lists} lists: {}",
            text_of(sequence)
        );
        notes.logged.push(sequence.clone());
    }
}

/// `sequence` in words, the values in hex as `d3d12.h` has them.
fn text_of(sequence: &Sequence) -> String {
    let mut text = String::new();
    for (at, n) in sequence {
        let file = n.from.file().rsplit(['/', '\\']).next().unwrap_or_default();
        text.push_str(&format!(
            "[list {at}, {file}:{}: sync {:#x}->{:#x} access {:#x}->{:#x} layout {}->{} sub {:?}] ",
            n.from.line(),
            n.sync[0],
            n.sync[1],
            n.access[0],
            n.access[1],
            n.layout[0] as i32,
            n.layout[1] as i32,
            n.sub,
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn noted(resource: usize, sync: [u32; 2]) -> Noted {
        Noted {
            resource,
            sync,
            access: [0, 0],
            layout: [2, 3],
            sub: [0; 6],
            from: Location::caller(),
        }
    }

    /// A call's barriers are put together by texture across its lists, in
    /// order, and only textures left with SyncAfter NONE are kept.
    #[test]
    fn a_calls_barriers_are_put_together_by_texture() {
        let first = [noted(1, [1, 0]), noted(2, [1, 1])];
        let last = [noted(2, [1, 0x20]), noted(1, [0, 1])];
        let left = left_with_none(&[&first, &[], &last]);
        assert_eq!(left.len(), 1);
        let places: Vec<_> = left[&1].iter().map(|(at, n)| (*at, n.sync)).collect();
        assert_eq!(places, [(0, [1, 0]), (2, [0, 1])]);
        assert!(text_of(&left[&1]).contains("[list 2, validation.rs:"));
    }

    #[test]
    fn a_messages_texture_is_read() {
        let text = "ExecuteCommandLists: Resource 0x000002937A4F86B0:'title texture 0x28e9885a9c0 32x16', subresource [0]";
        assert_eq!(texture_named(text), Some(0x2937_A4F8_6B0));
        assert_eq!(texture_named("no texture"), None);
    }

    /// The layer itself: a texture used behind SyncAfter NONE in one call is
    /// told, and what is left out is not. Run alone: the host is made with
    /// the debug layer on.
    #[test]
    #[ignore = "requires D3D12 with the debug layer (Graphics Tools); run alone"]
    fn the_filter_is_taken_and_errors_still_come() {
        // SAFETY: set before the host is made, on the one test thread that uses it.
        unsafe { std::env::set_var("VSECO_D3D12_DEBUG", "1") };
        let host = super::super::host().expect("a D3D12 host");
        let _ = host.log_messages();
        let queue = host.messages.as_ref().expect("the debug layer's messages");
        // SAFETY: plain calls on the live queue; the texts end in a zero.
        unsafe {
            assert_eq!(queue.GetMessageCountLimit(), KEPT_MESSAGES);
            for id in [LEFT_OUT[0], USED_AFTER_NONE] {
                queue
                    .AddMessage(
                        D3D12_MESSAGE_CATEGORY_EXECUTION,
                        D3D12_MESSAGE_SEVERITY_ERROR,
                        D3D12_MESSAGE_ID(id),
                        windows::core::s!("Resource 0x10:'a test'"),
                    )
                    .expect("a message");
            }
            assert_eq!(queue.GetNumStoredMessages(), 1);
        }
        assert!(host.log_messages().is_some());
    }

    /// A real violation: the message names the texture by the address the
    /// barriers were noted with, so its barriers are found. Run alone.
    #[test]
    #[ignore = "requires D3D12 with the debug layer (Graphics Tools); run alone"]
    fn the_barriers_behind_a_message_are_found() {
        use crate::barriers::{self, Texture};
        const NO_ACCESS: u32 = 0x8000_0000;
        // SAFETY: set before the host is made, on the one test thread that uses it.
        unsafe { std::env::set_var("VSECO_D3D12_DEBUG", "1") };
        let host = super::super::host().expect("a D3D12 host");
        let desc = D3D12_RESOURCE_DESC1 {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 32,
            Height: 16,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        // SAFETY: plain object creation; one list recorded, closed and sent.
        unsafe {
            let device = host
                .device
                .cast::<ID3D12Device10>()
                .expect("ID3D12Device10");
            let made = |layout| {
                let mut texture: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource3(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        layout,
                        None,
                        None,
                        None,
                        &mut texture,
                    )
                    .expect("a texture");
                texture.expect("a texture")
            };
            let texture = made(D3D12_BARRIER_LAYOUT_COPY_SOURCE);
            let into = made(D3D12_BARRIER_LAYOUT_COPY_DEST);
            let source = barriers::ACCESS_COPY_SOURCE;
            let copy = barriers::SYNC_COPY;
            // Two lists of one call: the first leaves the texture with
            // SyncAfter NONE, the second copies from it.
            let mut leases = Vec::new();
            let mut lists = Vec::new();
            for (sync, access) in [
                ([copy, 0], [source, NO_ACCESS]),
                ([copy, copy], [source, source]),
            ] {
                let (lease, list) = crate::allocators::create(0, &host.device).expect("a list");
                let layout = [D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32; 2];
                barriers::record_textures(&list, &[Texture::own(&texture, sync, access, layout)]);
                if sync[1] != 0 {
                    list.CopyResource(&into, &texture);
                }
                list.Close().expect("a closed list");
                lists.push(Some(list.cast::<ID3D12CommandList>().expect("a list")));
                leases.push(lease);
            }
            let _ = host.log_messages();
            sent(&lists);
            host.queues[0].ExecuteCommandLists(&lists);
            // The layer looks at a call's barriers as the queue comes to it,
            // and ends the process if a texture goes before it knows the
            // call is done, which a fence tells it.
            let fence: ID3D12Fence = device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .expect("a fence");
            host.queues[0].Signal(&fence, 1).expect("a signal");
            fence
                .SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default())
                .expect("the card's end");
            let said = host.log_messages();
            println!("{said:?}");
            let texture = texture.as_raw() as usize;
            let notes = notes();
            let notes = notes.as_ref().expect("notes");
            assert!(notes.calls.contains_key(&texture), "the barriers are noted");
            let said = said.expect("the layer's error");
            assert_eq!(texture_named(&said), Some(texture));
            assert_eq!(notes.logged.len(), 1);
            println!("{}", text_of(&notes.logged[0]));
        }
    }
}
