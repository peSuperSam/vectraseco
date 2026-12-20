use super::*;
use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MockListPixOp {
    SetMarker(String),
    BeginEvent(String),
    EndEvent,
    Close,
}

const VTBL_SLOTS: usize = size_of::<ID3D12GraphicsCommandList7_Vtbl>() / size_of::<*const ()>();
const SLOT_ADD_REF: usize = 1;
const SLOT_RELEASE: usize = 2;
const SLOT_CLOSE: usize =
    offset_of!(ID3D12GraphicsCommandList_Vtbl, Close) / size_of::<*const ()>();
const SLOT_OM_SET_RENDER_TARGETS: usize =
    offset_of!(ID3D12GraphicsCommandList_Vtbl, OMSetRenderTargets) / size_of::<*const ()>();
const SLOT_SET_MARKER: usize =
    offset_of!(ID3D12GraphicsCommandList_Vtbl, SetMarker) / size_of::<*const ()>();
const SLOT_BEGIN_EVENT: usize =
    offset_of!(ID3D12GraphicsCommandList_Vtbl, BeginEvent) / size_of::<*const ()>();
const SLOT_END_EVENT: usize =
    offset_of!(ID3D12GraphicsCommandList_Vtbl, EndEvent) / size_of::<*const ()>();

#[repr(C)]
struct MockD3D12List {
    vtbl: *const [*const (); VTBL_SLOTS],
    refs: AtomicU32,
    ops: Arc<Mutex<Vec<MockListPixOp>>>,
    failures: Arc<Mutex<Vec<String>>>,
}

pub(crate) struct MockListLog {
    pub(crate) ops: Arc<Mutex<Vec<MockListPixOp>>>,
    pub(crate) failures: Arc<Mutex<Vec<String>>>,
}

static UNEXPECTED_MOCK_CALLS: AtomicU32 = AtomicU32::new(0);

impl MockListLog {
    pub(crate) fn assert_no_failures(&self) {
        let failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        assert!(
            failures.is_empty(),
            "mock D3D12 command list failures: {failures:?}"
        );
        assert_eq!(
            UNEXPECTED_MOCK_CALLS.load(Ordering::Relaxed),
            0,
            "unexpected D3D12 command list vtable call in unit test"
        );
    }
}

fn decode_wide_arg(metadata: u32, data: *const c_void, size: u32) -> Result<String, String> {
    if metadata != 0 {
        return Err(format!(
            "host list must forward UTF-16LE (metadata 0), got {metadata}"
        ));
    }
    if data.is_null() || size < 2 || !size.is_multiple_of(2) {
        return Err(format!(
            "invalid wide marker buffer: is_null={}, size={size}",
            data.is_null()
        ));
    }
    // SAFETY: checked non-null and even `size >= 2` matching UTF-16LE buffer.
    let units = unsafe { std::slice::from_raw_parts(data.cast::<u16>(), (size / 2) as usize) };
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    Ok(String::from_utf16_lossy(&units[..end]))
}

unsafe extern "system" fn mock_add_ref(this: *mut c_void) -> u32 {
    let obj = unsafe { &*this.cast::<MockD3D12List>() };
    obj.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn mock_release(this: *mut c_void) -> u32 {
    let obj = unsafe { &*this.cast::<MockD3D12List>() };
    let prev = obj.refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(unsafe { Box::from_raw(this.cast::<MockD3D12List>()) });
    }
    prev - 1
}

unsafe extern "system" fn mock_close(this: *mut c_void) -> windows::core::HRESULT {
    let obj = unsafe { &*this.cast::<MockD3D12List>() };
    obj.ops
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(MockListPixOp::Close);
    windows::core::HRESULT(0)
}

unsafe extern "system" fn mock_om_set_render_targets(
    _this: *mut c_void,
    _num: u32,
    _rtvs: *const D3D12_CPU_DESCRIPTOR_HANDLE,
    _single_handle: i32,
    _dsv: *const D3D12_CPU_DESCRIPTOR_HANDLE,
) {
}

unsafe extern "system" fn mock_set_marker(
    this: *mut c_void,
    metadata: u32,
    data: *const c_void,
    size: u32,
) {
    let obj = unsafe { &*this.cast::<MockD3D12List>() };
    match decode_wide_arg(metadata, data, size) {
        Ok(text) => obj
            .ops
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(MockListPixOp::SetMarker(text)),
        Err(err) => obj
            .failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(format!("SetMarker: {err}")),
    }
}

unsafe extern "system" fn mock_begin_event(
    this: *mut c_void,
    metadata: u32,
    data: *const c_void,
    size: u32,
) {
    let obj = unsafe { &*this.cast::<MockD3D12List>() };
    match decode_wide_arg(metadata, data, size) {
        Ok(text) => obj
            .ops
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(MockListPixOp::BeginEvent(text)),
        Err(err) => obj
            .failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(format!("BeginEvent: {err}")),
    }
}

unsafe extern "system" fn mock_end_event(this: *mut c_void) {
    let obj = unsafe { &*this.cast::<MockD3D12List>() };
    obj.ops
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(MockListPixOp::EndEvent);
}

unsafe extern "system" fn mock_unexpected(this: *mut c_void) -> usize {
    UNEXPECTED_MOCK_CALLS.fetch_add(1, Ordering::Relaxed);
    if !this.is_null() {
        let obj = unsafe { &*this.cast::<MockD3D12List>() };
        obj.failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push("unexpected D3D12 command list vtable call in unit test".to_owned());
    }
    0
}

const fn build_mock_vtbl() -> [*const (); VTBL_SLOTS] {
    let mut t = [mock_unexpected as *const (); VTBL_SLOTS];
    t[SLOT_ADD_REF] = mock_add_ref as *const ();
    t[SLOT_RELEASE] = mock_release as *const ();
    t[SLOT_CLOSE] = mock_close as *const ();
    t[SLOT_OM_SET_RENDER_TARGETS] = mock_om_set_render_targets as *const ();
    t[SLOT_SET_MARKER] = mock_set_marker as *const ();
    t[SLOT_BEGIN_EVENT] = mock_begin_event as *const ();
    t[SLOT_END_EVENT] = mock_end_event as *const ();
    t
}

#[repr(C)]
struct SyncVtbl([*const (); VTBL_SLOTS]);
unsafe impl Sync for SyncVtbl {}

static MOCK_VTBL: SyncVtbl = SyncVtbl(build_mock_vtbl());

/// Builds a standalone [`HostList`] backed by an in-memory COM vtable so
/// list PIX marker/depth/close unit tests never create a hardware D3D12 device.
pub(crate) fn mock_host_list() -> (HostList, MockListLog) {
    let ops = Arc::new(Mutex::new(Vec::new()));
    let failures = Arc::new(Mutex::new(Vec::new()));
    let raw = Box::into_raw(Box::new(MockD3D12List {
        vtbl: &raw const MOCK_VTBL.0,
        refs: AtomicU32::new(2),
        ops: Arc::clone(&ops),
        failures: Arc::clone(&failures),
    }));
    let list = unsafe { ID3D12GraphicsCommandList::from_raw(raw.cast()) };
    let list7 = unsafe { ID3D12GraphicsCommandList7::from_raw(raw.cast()) };
    let host_list = HostList {
        list,
        list7,
        compute: false,
        deferred: Mutex::default(),
        held_lately: std::array::from_fn(|_| std::sync::atomic::AtomicUsize::new(0)),
        scratch: Mutex::default(),
        named: Mutex::default(),
        entries: Mutex::default(),
        away: Mutex::default(),
        has_away: std::sync::atomic::AtomicBool::new(false),
        has_barrier: std::sync::atomic::AtomicBool::new(false),
        title_barrier_run: std::sync::atomic::AtomicBool::new(false),
        title: false,
        dirty: std::sync::atomic::AtomicBool::new(false),
        twins: Mutex::default(),
        pass_state: std::sync::atomic::AtomicBool::new(false),
        uses_changed: std::sync::atomic::AtomicU64::new(0),
        texture_writes: std::sync::atomic::AtomicU64::new(0),
        prelude: OnceLock::new(),
        behind: OnceLock::new(),
        leases: Mutex::new([None, None, None]),
        pipelines: Mutex::default(),
        budget: OnceLock::new(),
        card_budget: OnceLock::new(),
        indirect_args: Mutex::default(),
        card_constants: Mutex::default(),
        card_reads: Mutex::default(),
        rt_read: std::sync::atomic::AtomicBool::new(false),
        rt_write: std::sync::atomic::AtomicBool::new(false),
        repeat: std::sync::atomic::AtomicU8::new(0),
        hudless: std::sync::atomic::AtomicU64::new(0),
        card_fills: Mutex::default(),
        card_declared: Mutex::default(),
        card_closed: Mutex::default(),
        id: std::sync::atomic::AtomicU64::new(fresh_id()),
        refresh_epoch: std::sync::atomic::AtomicU64::new(0),
        card_writes: std::sync::atomic::AtomicU64::new(0),
        _alive: Counted::new(),
        queries: crate::query::OnList::default(),
        zones: crate::cardzones::OnList::default(),
        notes: Mutex::default(),
        pix_depth: AtomicU32::new(0),
        #[cfg(feature = "diagnostics")]
        stamps: OnceLock::new(),
        #[cfg(feature = "diagnostics")]
        barrier_marks: Mutex::default(),
    };
    (host_list, MockListLog { ops, failures })
}

#[test]
fn host_list_pix_depth_tracks_scopes_and_balances_unclosed_begins_on_close() {
    let (host_list, log) = mock_host_list();
    assert_eq!(host_list.pix_depth(), 0);

    // Unmatched EndEvent at depth 0 is a no-op and never underflows.
    host_list.pix_end_event();
    assert_eq!(host_list.pix_depth(), 0);
    assert!(log.ops.lock().unwrap().is_empty());

    host_list.pix_begin_event("Frame");
    host_list.pix_set_marker("Checkpoint");
    host_list.pix_begin_event("GBuffer");
    host_list.pix_begin_event("Opaque");
    assert_eq!(host_list.pix_depth(), 3);

    // Close one inner scope explicitly, leaving 2 unclosed BeginEvents.
    host_list.pix_end_event();
    assert_eq!(host_list.pix_depth(), 2);

    // Closing the HostList emits 2 matching EndEvents right before Close
    // and resets pix_depth to 0.
    host_list.close();
    assert_eq!(host_list.pix_depth(), 0);
    log.assert_no_failures();
    assert_eq!(
        *log.ops.lock().unwrap(),
        vec![
            MockListPixOp::BeginEvent("Frame".to_owned()),
            MockListPixOp::SetMarker("Checkpoint".to_owned()),
            MockListPixOp::BeginEvent("GBuffer".to_owned()),
            MockListPixOp::BeginEvent("Opaque".to_owned()),
            MockListPixOp::EndEvent,
            MockListPixOp::EndEvent,
            MockListPixOp::EndEvent,
            MockListPixOp::Close,
        ]
    );
}

#[test]
fn skippable_after_steps_guards_barriers_queries_and_preserves_untouched() {
    let (mut host_list, _log) = mock_host_list();
    assert!(!host_list.is_title());
    assert!(host_list.untouched());
    assert!(host_list.skippable_after_steps());

    host_list.mark_title();
    assert!(host_list.is_title());

    // Buffer/global barriers guard `skippable_after_steps()` without altering
    // `untouched()` (so `list.rs` cut/end_at_write/taking keep main's semantics).
    host_list.noted_barrier();
    assert!(host_list.untouched());
    assert!(!host_list.skippable_after_steps());

    host_list.clear();
    assert!(host_list.skippable_after_steps());

    // Occlusion query activity guards `skippable_after_steps()` without altering
    // `untouched()`, and clears on query reset.
    host_list.queries().mark_touched_for_test();
    assert!(host_list.untouched());
    assert!(!host_list.skippable_after_steps());

    crate::query::reset(&host_list);
    assert!(host_list.skippable_after_steps());
}

#[repr(C)]
struct MockUnknown {
    vtbl: *const [*const (); 3],
    refs: Arc<AtomicU32>,
}

unsafe extern "system" fn mock_unk_qi(
    this: *mut c_void,
    iid: *const windows::core::GUID,
    ppv: *mut *mut c_void,
) -> windows::core::HRESULT {
    if !iid.is_null() && unsafe { *iid == windows::core::IUnknown::IID } {
        let obj = unsafe { &*this.cast::<MockUnknown>() };
        obj.refs.fetch_add(1, Ordering::Relaxed);
        unsafe { *ppv = this };
        windows::core::HRESULT(0)
    } else {
        unsafe { *ppv = std::ptr::null_mut() };
        windows::Win32::Foundation::E_NOINTERFACE
    }
}

unsafe extern "system" fn mock_unk_add_ref(this: *mut c_void) -> u32 {
    let obj = unsafe { &*this.cast::<MockUnknown>() };
    obj.refs.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn mock_unk_release(this: *mut c_void) -> u32 {
    let obj = unsafe { &*this.cast::<MockUnknown>() };
    let prev = obj.refs.fetch_sub(1, Ordering::AcqRel);
    if prev == 1 {
        drop(unsafe { Box::from_raw(this.cast::<MockUnknown>()) });
    }
    prev - 1
}

#[repr(C)]
struct SyncUnkVtbl([*const (); 3]);
unsafe impl Sync for SyncUnkVtbl {}

static MOCK_UNK_VTBL: SyncUnkVtbl = SyncUnkVtbl([
    mock_unk_qi as *const (),
    mock_unk_add_ref as *const (),
    mock_unk_release as *const (),
]);

fn mock_unknown() -> (windows::core::IUnknown, Arc<AtomicU32>) {
    let refs = Arc::new(AtomicU32::new(1));
    let raw = Box::into_raw(Box::new(MockUnknown {
        vtbl: &raw const MOCK_UNK_VTBL.0,
        refs: Arc::clone(&refs),
    }));
    let unk = unsafe { windows::core::IUnknown::from_raw(raw.cast()) };
    (unk, refs)
}

#[test]
fn keep_pipeline_holds_both_objects_and_tracks_first_bind_independently_of_keep() {
    let (host_list, _log) = mock_host_list();
    let (pso1, pso1_refs) = mock_unknown();
    let (root1, root1_refs) = mock_unknown();
    let (pso2, pso2_refs) = mock_unknown();
    let (root2, root2_refs) = mock_unknown();
    let (root3, root3_refs) = mock_unknown();

    // First bind holds both PSO and root signature and returns true.
    assert!(host_list.keep_pipeline(&pso1, &root1));
    assert!(host_list.kept_for_test(&pso1));
    assert!(host_list.kept_for_test(&root1));
    assert_eq!(pso1_refs.load(Ordering::Relaxed), 2);
    assert_eq!(root1_refs.load(Ordering::Relaxed), 2);

    // Repeat bind returns false and adds no extra COM references.
    assert!(!host_list.keep_pipeline(&pso1, &root1));
    assert_eq!(pso1_refs.load(Ordering::Relaxed), 2);
    assert_eq!(root1_refs.load(Ordering::Relaxed), 2);

    // An earlier `keep(&pso2)` must NOT hide `pso2` from first-bind
    // tracking (`used_pipeline`), nor double-retain `pso2`, and still
    // retains `root2`.
    host_list.keep(&pso2);
    assert_eq!(pso2_refs.load(Ordering::Relaxed), 2);
    assert!(host_list.keep_pipeline(&pso2, &root2));
    assert_eq!(pso2_refs.load(Ordering::Relaxed), 2);
    assert_eq!(root2_refs.load(Ordering::Relaxed), 2);
    assert!(!host_list.keep_pipeline(&pso2, &root2));

    // Even when `pso1` was already bound, a new `root3` is still held.
    assert!(!host_list.keep_pipeline(&pso1, &root3));
    assert!(host_list.kept_for_test(&root3));
    assert_eq!(root3_refs.load(Ordering::Relaxed), 2);

    // Reset releases all held refs and clears first-bind state.
    host_list.clear();
    assert_eq!(pso1_refs.load(Ordering::Relaxed), 1);
    assert_eq!(root1_refs.load(Ordering::Relaxed), 1);
    assert_eq!(pso2_refs.load(Ordering::Relaxed), 1);
    assert_eq!(root2_refs.load(Ordering::Relaxed), 1);
    assert_eq!(root3_refs.load(Ordering::Relaxed), 1);
    assert!(!host_list.kept_for_test(&pso1));

    assert!(host_list.keep_pipeline(&pso1, &root1));
    assert_eq!(pso1_refs.load(Ordering::Relaxed), 2);
    assert_eq!(root1_refs.load(Ordering::Relaxed), 2);
}

#[test]
fn sent_objects_dedupes_reuses_handles_reentrancy_panic_and_reuse_bound() {
    // Unused guard never allocates or borrows TLS.
    {
        let _empty = super::SentObjects::new();
    }

    // Dedupe across multiple lists in one submission.
    let list_a = [0x1000usize, 0x2000, 0x1000];
    let list_b = [0x2000usize, 0x3000];
    let mut seen = Vec::new();
    {
        let mut sent = super::SentObjects::new();
        for &id in list_a.iter().chain(list_b.iter()) {
            if sent.insert(id) {
                seen.push(id);
            }
        }
    }
    assert_eq!(seen, vec![0x1000, 0x2000, 0x3000]);

    // Capacity is retained in TLS (zero realloc on steady-state reuse) and cleared.
    let tls_cap = super::SENT_OBJECTS.with(|c| {
        let s = c.borrow();
        assert!(s.is_empty());
        s.capacity()
    });
    assert!(
        tls_cap >= 3,
        "expected retained capacity across submissions, got {tls_cap}"
    );

    // Re-entrancy inside callbacks never panics on RefCell borrow and isolates sets.
    {
        let mut outer = super::SentObjects::new();
        assert!(outer.insert(0x4000));
        {
            let mut inner = super::SentObjects::new();
            assert!(inner.insert(0x4000));
        }
        assert!(!outer.insert(0x4000));
    }

    // Panic while guard is live drops the dirty set instead of polluting TLS.
    let panicked = std::panic::catch_unwind(|| {
        let mut sent = super::SentObjects::new();
        assert!(sent.insert(0xDEAD));
        panic!("simulated callback panic");
    });
    assert!(panicked.is_err());
    {
        let mut sent = super::SentObjects::new();
        assert!(sent.insert(0xDEAD));
    }

    // Oversized capacity above KEEP_BYTES is dropped by `Reuse::reuse()`.
    let over_limit = (super::KEEP_BYTES / std::mem::size_of::<usize>()) + 1024;
    {
        let mut sent = super::SentObjects::new();
        assert!(sent.insert(0x1));
        sent.0.as_mut().unwrap().reserve(over_limit);
        assert!(
            sent.0.as_ref().unwrap().capacity() * std::mem::size_of::<usize>()
                > super::KEEP_BYTES
        );
    }
    let trimmed_cap = super::SENT_OBJECTS.with(|c| c.borrow().capacity());
    assert_eq!(
        trimmed_cap, 0,
        "expected Reuse::reuse() to drop allocation > KEEP_BYTES"
    );
}
