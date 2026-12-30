//! Root arguments of a list: the roots a title sets, the root views and
//! constants a draw reads (moved out of `draw.rs` unchanged).

use super::*;

/// The host address of a root constant buffer view: its buffer's host
/// copy, or for a constant buffer not 256-byte aligned there (the console
/// needs 16) a copy in upload memory.
/// shortcut: a root view has no size; constant buffers are taken as 64 KiB
/// (cut at their buffer's end).
///
/// `size`: what the engine's setter stored for the view (0: nothing).
pub(super) fn root_view(list: &HostList, memo: &mut Memo, address: u64, size: u64) -> Option<u64> {
    // A root view at a null address: a buffer of zeros, what a null view
    // reads, and no copy of the memory from 0 on.
    if crate::shadow::in_null_page(address) {
        return crate::shadow::zeros();
    }
    let shadow = memo.find(address, 1, Asker::RootCbv)?;
    let len = shadow.left(address).min(1 << 16);
    let gpu = shadow.gpu(address);
    // Who asks: with the engine's size, it is what the reader may read.
    let ask = if size != 0 {
        Ask::sized(Who::RootCbv, size)
    } else {
        Ask::sizeless(Who::RootCbv)
    };
    if gpu % 256 == 0 {
        shadow.refresh(list, address, len, ask);
        return Some(gpu);
    }
    // Memory the GPU owns: from its host copy, on the card where the list
    // stands.
    if shadow.owned() {
        shadow.refresh(list, address, len, ask);
        if let Some(gpu) = list.card_constants(&shadow, address, len) {
            crate::host::CARD_CONSTANTS[6].fetch_add(1, Ordering::Relaxed);
            return Some(gpu);
        }
        crate::regions::refused(
            crate::regions::Refused::Constants,
            address as usize,
            len as usize,
        );
    }
    let (gpu, to) = list.scratch(len)?;
    list.defer_fill(
        to,
        address as *const u8,
        len as usize,
        crate::host::StepFrom::FillRoot,
    );
    Some(gpu)
}

/// The user-data dword `USER_VIEW_BIAS` of the root view at `slot` of
/// `roots`: the bytes it begins past 16 in the host copy `find` gives for
/// its address (`State::root_uav`, `State::root_srv`), or in a block
/// of `blocks` the list handed out (on 16 bytes in title memory and in the
/// list's upload memory alike).
/// shortcut: found again here, not taken from the list's slot.
pub(super) fn view_bias(
    roots: &[Root],
    blocks: &[UploadBlock],
    slot: u8,
    find: impl FnOnce(u64) -> Option<crate::shadow::Found>,
) -> u32 {
    let Some(&Root::View(address, _)) = roots.get(usize::from(slot)) else {
        return 0;
    };
    if blocks
        .iter()
        .any(|b| b.start <= address && address - b.start < b.len)
    {
        return (address & 15) as u32;
    }
    find(address).map_or(0, |s| (s.offset(address) & 15) as u32)
}

/// Brings a root shader resource view at `address` in `shadow` up to date
/// for a draw: with a `size` from the engine's setter (`crate::rootsize`)
/// that many bytes, copied whole at submission with nothing asked of the
/// guards (`Shadow::refresh_exact`); without one `len` bytes from there,
/// as root views always were. Counted either way (diagnostics).
fn refresh_root_srv(
    list: &HostList,
    shadow: &std::sync::Arc<crate::shadow::Shadow>,
    address: u64,
    size: u64,
    len: u64,
) {
    let left = shadow.left(address);
    if size != 0 {
        let len = size.min(left);
        #[cfg(feature = "diagnostics")]
        {
            crate::rootsize::used(false, address, size, len, left);
            crate::finals::view_bound(address as usize, len as usize);
        }
        shadow.refresh_exact(list, address, len, Ask::sized(Who::RootSrvSized, size));
        return;
    }
    #[cfg(feature = "diagnostics")]
    crate::rootsize::used(false, address, size, len, left);
    shadow.refresh(list, address, len, Ask::sizeless(Who::RootSrv));
}

/// Binds host address `gpu` as the root SRV at `param`, or with none the
/// buffer of zeros (`crate::shadow::zeros`): what a null view reads. False
/// if there is nothing to bind.
pub(super) fn root_srv_at(
    sent: &mut Sent,
    list: &HostList,
    gpu: Option<u64>,
    param: u32,
    compute: bool,
) -> bool {
    let Some(gpu) = gpu.or_else(crate::shadow::zeros) else {
        return false;
    };
    // SAFETY: an open list; the address is in a buffer the list holds, or
    // in the buffer of zeros, which lives as long as the process.
    unsafe { sent.set(list, compute, param, Arg::Srv, gpu) };
    true
}

/// A kind of root argument a bind sends a host list ([`Sent`]).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Arg {
    Srv = 1,
    Cbv,
    Uav,
    Table,
    Constants,
}

/// One root parameter's argument as the host list has it.
#[derive(Default)]
struct Had {
    /// 0 while not known, else the [`Arg`].
    kind: u8,
    /// A view's address or a table's handle.
    value: u64,
    /// A block of constants.
    words: Vec<u32>,
}

/// Asks the processor for the first lines of a table just filled, and of its
/// layout, ahead of the draw that builds its list: the title's thread wrote
/// the table on another core, and the build waited at its records.
fn ahead_of_build(table: u64, layout: u64) {
    // Two records a line, about eleven a table: the processor fetches on by itself.
    for at in [layout, table, table + 64, table + 128, table + 192] {
        crate::ahead::line(at as *const u8);
    }
}

/// The root arguments the host list has, by bind point (graphics, compute)
/// and root parameter, as the binds sent them under the root signature set
/// there ([`State::host_roots`]): a bind sends an argument only if it is
/// another than the list has. A list keeps its root arguments from draw to
/// draw while the root signature stays, and vkd3d-proton does not compare
/// them: every set marks its parameter dirty, and the next draw sends the
/// driver what is dirty (the constants, the tables' offsets, the root
/// descriptors), equal or not.
///
/// Known from the root signature's set on ([`Sent::begin`]). Whatever else
/// sets root arguments on the list, a pass of the layer's, sets its own
/// root signature for them, after which the next bind sets the pipeline's
/// again (`State::host_compute_lost`, `State::set_again`). A dword written
/// alone into a block of constants leaves the block not known
/// ([`Sent::forget`]).
#[derive(Default)]
pub(super) struct Sent {
    had: [Vec<Had>; 2],
    /// The parameters under 64 set since the root signature, a bit each: at
    /// the others `had` holds what an earlier signature's was, so a new one
    /// drops them all at once. (A root signature holds 64 at the most.)
    since: [u64; 2],
}

impl Sent {
    /// A root signature was set at the bind point: none of its arguments is
    /// known.
    pub(super) fn begin(&mut self, compute: bool) {
        self.since[usize::from(compute)] = 0;
        // (None there but for a parameter no root signature has.)
        for h in self.had[usize::from(compute)].iter_mut().skip(64) {
            h.kind = 0;
        }
    }

    pub(super) fn forget(&mut self, compute: bool, param: u32) {
        if let Some(h) = self.had[usize::from(compute)].get_mut(param as usize) {
            h.kind = 0;
        }
    }

    fn at(&mut self, compute: bool, param: u32) -> &mut Had {
        let had = &mut self.had[usize::from(compute)];
        if had.len() <= param as usize {
            had.resize_with(param as usize + 1, Had::default);
        }
        let h = &mut had[param as usize];
        if param < 64 {
            let (since, bit) = (&mut self.since[usize::from(compute)], 1 << param);
            if *since & bit == 0 {
                *since |= bit;
                h.kind = 0;
            }
        }
        h
    }

    /// Sets the view at address `value`, or the table at handle `value`, at
    /// root parameter `param`, unless the list has it there.
    ///
    /// # Safety
    /// An open list with the root signature of `param` set; the address is
    /// in memory that lives until the list has run, the handle in the bound
    /// heap.
    pub(super) unsafe fn set(&mut self, list: &HostList, compute: bool, param: u32, kind: Arg, value: u64) {
        use crate::tablefill::{N, add};
        let table = kind == Arg::Table;
        let had = self.at(compute, param);
        if (had.kind, had.value) == (kind as u8, value) {
            add(
                if table {
                    N::RootTablesSame
                } else {
                    N::RootViewsSame
                },
                1,
            );
            return;
        }
        (had.kind, had.value) = (kind as u8, value);
        add(if table { N::RootTables } else { N::RootViews }, 1);
        let l = &list.list;
        // SAFETY: the caller's.
        unsafe {
            match (kind, compute) {
                (Arg::Srv, false) => l.SetGraphicsRootShaderResourceView(param, value),
                (Arg::Srv, true) => l.SetComputeRootShaderResourceView(param, value),
                (Arg::Cbv, false) => l.SetGraphicsRootConstantBufferView(param, value),
                (Arg::Cbv, true) => l.SetComputeRootConstantBufferView(param, value),
                (Arg::Uav, false) => l.SetGraphicsRootUnorderedAccessView(param, value),
                (Arg::Uav, true) => l.SetComputeRootUnorderedAccessView(param, value),
                (Arg::Table, false) => l.SetGraphicsRootDescriptorTable(
                    param,
                    D3D12_GPU_DESCRIPTOR_HANDLE { ptr: value },
                ),
                (Arg::Table, true) => l.SetComputeRootDescriptorTable(
                    param,
                    D3D12_GPU_DESCRIPTOR_HANDLE { ptr: value },
                ),
                (Arg::Constants, _) => unreachable!("constants use Sent::constants"),
            }
        }
    }

    /// Update the same per-list state used by begin and forget, returning
    /// the word range the caller must write at this bind point.
    pub(super) fn update_constants(
        &mut self,
        compute: bool,
        param: u32,
        values: &[u32],
    ) -> std::ops::Range<usize> {
        let had = self.at(compute, param);
        let previous = (had.kind == Arg::Constants as u8).then_some(had.words.as_slice());
        let range = constant_span(previous, values);
        if range.is_empty() {
            return range;
        }
        had.kind = Arg::Constants as u8;
        let changed = &values[range.clone()];
        if had.words.len() == values.len() {
            had.words[range.clone()].copy_from_slice(changed);
        } else {
            had.words.clear();
            had.words.extend_from_slice(values);
        }
        range
    }

    /// Sets the constants `values`, the whole of root parameter `param`,
    /// unless the list has them there.
    ///
    /// # Safety
    /// An open list with the root signature of `param` set; `values` covers
    /// the parameter.
    pub(super) unsafe fn constants(&mut self, list: &HostList, compute: bool, param: u32, values: &[u32]) {
        use crate::tablefill::{N, add};
        let range = self.update_constants(compute, param, values);
        if range.is_empty() {
            add(N::RootConstantsSame, 1);
            return;
        }
        let changed = &values[range.clone()];
        add(N::RootConstants, 1);
        let (l, count, offset) = (&list.list, changed.len() as u32, range.start as u32);
        // SAFETY: the caller covers the parameter. Words outside the span are
        // already set on this list for this signature and bind point.
        unsafe {
            if compute {
                l.SetComputeRoot32BitConstants(param, count, changed.as_ptr().cast(), offset);
            } else {
                l.SetGraphicsRoot32BitConstants(param, count, changed.as_ptr().cast(), offset);
            }
        }
    }
}

pub(super) fn constant_span(old: Option<&[u32]>, new: &[u32]) -> std::ops::Range<usize> {
    let Some(old) = old.filter(|v| v.len() == new.len()) else {
        return 0..new.len();
    };
    if old == new {
        return 0..0;
    }
    let first = old.iter().zip(new).position(|(a, b)| a != b).unwrap();
    let tail = old[first + 1..]
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    first..new.len() - tail
}

/// The bytes at `offset` of a buffer `width` long that a table's constant view's
/// root SRV may read in place: for a view of `filled` bytes, what its raw view in
/// a list read (`raw_at`, each source holds them on 256 bytes); for one read through
/// the heap view (`None`), on to the buffer's end, as that view reads.
pub(super) fn constants_in_place(width: u64, offset: u64, filled: Option<u32>) -> u64 {
    let room = width.saturating_sub(offset);
    filled.map_or(room, |size| room.min(u64::from(size).next_multiple_of(256)))
}

/// The title bytes (address, size) a root SRV of a table's constant entry reads
/// that holds `view`, for a shader reading `end` bytes: a constant view's, or a
/// buffer view's from its first element, as a list's raw read of its slot read
/// them (`list_entry`), no more than `end`. None for a view of another kind.
pub(super) fn direct_bytes(view: &View, end: u32) -> Option<(u64, u32)> {
    match *view {
        View::Constant(address, size) => Some((address, size)),
        _ => crate::descriptor::host::buffer_range(view)
            .map(|(address, len)| (address, len.min(u64::from(end)) as u32)),
    }
}

/// Where a host list's root SRVs of table constant views read
/// ([`State::direct_constants`]), by (address, size, end): resolved once per
/// list refresh epoch (`HostList::refresh_key`, as `Seen` is). A copy made on
/// the card holds the bytes as the list stood: kept only until the list
/// records something that may write memory (`HostList::card_writes`).
#[derive(Default)]
pub(super) struct DirectMemo {
    pub(super) list: (u64, u64),
    pub(super) at: crate::host::FastMap<(u64, u32, u32), Option<u64>>,
    writes: u64,
    pub(super) copies: crate::host::FastMap<(u64, u32, u32), Option<u64>>,
}

impl DirectMemo {
    /// The most answers either map keeps: a long list of distinct views cannot grow them past it.
    pub(super) const MOST: usize = 2048;

    /// What `list` (its refresh key), at `writes` writes, resolved `key` to, if it did.
    pub(super) fn get(&mut self, list: (u64, u64), writes: u64, key: (u64, u32, u32)) -> Option<Option<u64>> {
        if self.list != list {
            self.list = list;
            self.at.clear();
            self.copies.clear();
        }
        if self.writes != writes {
            self.writes = writes;
            self.copies.clear();
        }
        self.at.get(&key).or_else(|| self.copies.get(&key)).copied()
    }

    pub(super) fn put(&mut self, key: (u64, u32, u32), gpu: Option<u64>, copy: bool) {
        let map = if copy { &mut self.copies } else { &mut self.at };
        // Full: found again as a miss is, so forgetting changes no answer.
        if map.len() >= Self::MOST {
            map.clear();
        }
        map.insert(key, gpu);
    }
}

fn set(roots: &mut Vec<Root>, slot: u32, root: Root) {
    let slot = slot as usize;
    if roots.len() <= slot {
        roots.resize(slot + 1, Root::None);
    }
    roots[slot] = root;
}

impl State {
    pub(crate) fn set_heaps(&mut self, heaps: &[This]) {
        self.heaps = [0; 2];
        self.heap_tables = Default::default();
        for &h in heaps {
            if !h.is_null() {
                let samplers = crate::descriptor::heap(h).samplers();
                self.heaps[usize::from(samplers)] = h as usize;
            }
        }
    }

    fn roots(&mut self, compute: bool) -> &mut Vec<Root> {
        if compute {
            &mut self.compute
        } else {
            &mut self.graphics
        }
    }

    /// The title binds the view table at `handle` at root parameter `slot`:
    /// the slot takes what describes it (`crate::tablefill`). A table the
    /// thread has just filled is a new table with that fill's layout,
    /// whatever the slot had. With no fill before it, the address the slot
    /// had last is the table it had (the title binds a table again with no
    /// fill only within the list it filled it in) and nothing changes;
    /// another address is a persistent table's or nothing described it,
    /// and a slot nothing described asks again at its next bind (the
    /// persistent tables are read once the title has made them).
    pub(crate) fn set_table(&mut self, compute: bool, slot: u32, handle: u64) {
        self.set_table_noted(compute, slot, handle, crate::tablefill::noted(handle));
    }

    pub(crate) fn set_table_noted(
        &mut self,
        compute: bool,
        slot: u32,
        handle: u64,
        noted: Option<u64>,
    ) {
        let slots = &mut self.table_slots[usize::from(compute)];
        let s = slot as usize;
        if slots.len() <= s {
            slots.resize_with(s + 1, SlotTable::default);
        }
        let at = &mut slots[s];
        at.used = true;
        if let Some(layout) = noted {
            ahead_of_build(handle, layout);
            // (Whether the list of the fill before stands: a build from it.)
            at.built.prior = at.built.made;
            (at.table, at.described, at.built.made) = (handle, Described::Transient(layout), false);
        } else if at.table != handle || at.described == Described::None {
            (at.table, at.described, at.built.made) =
                (handle, crate::tablefill::unfilled(handle), false);
        }
        set(self.roots(compute), slot, Root::Table(handle));
    }

    pub(crate) fn set_view(&mut self, compute: bool, slot: u32, address: u64, size: u64) {
        set(self.roots(compute), slot, Root::View(address, size));
    }

    pub(crate) fn set_constants(&mut self, compute: bool, slot: u32, values: &[u32], offset: u32) {
        let roots = self.roots(compute);
        let s = slot as usize;
        if !matches!(roots.get(s), Some(Root::Constants(_))) {
            set(roots, slot, Root::Constants(Vec::new()));
        }
        if let Root::Constants(c) = &mut roots[s] {
            let end = offset as usize + values.len();
            if c.len() < end {
                c.resize(end, 0);
            }
            c[offset as usize..end].copy_from_slice(values);
        }
    }

    /// The user-data value of a root argument, as translated shaders read
    /// it: a table's byte offset in its heap, a constant's value.
    pub(super) fn user_value(&self, compute: bool, slot: u8, root: RootType, dword: u32) -> u32 {
        match (self.roots_ref(compute).get(usize::from(slot)), root) {
            (Some(Root::Table(handle)), RootType::Table) => match self.heap_of(*handle) {
                Some(heap) => {
                    let byte_off = (handle - heap.start) as u32;
                    // Host no-wrap invariant relied on by `vectraseco-shader`'s pre-shifted
                    // `RootType::Table` base offset (`total <= 0x0100_0000`).
                    debug_assert!(
                        byte_off <= u32::MAX - 0x0100_0000,
                        "descriptor table byte offset {byte_off:#x} risks u32 wrap with 16 MiB static table offset"
                    );
                    byte_off
                }
                None => {
                    once!(
                        handle = format_args!("{handle:#x}"),
                        "descriptor table: outside the bound heaps, read as 0"
                    );
                    0
                }
            },
            (Some(Root::Constants(c)), RootType::Constants) => {
                c.get(dword as usize).copied().unwrap_or(0)
            }
            // The host's own ([`Self::host_word`]): no root argument.
            (_, RootType::Other(_)) => 0,
            _ => {
                once!(
                    slot,
                    ?root,
                    "root argument: a shader reads one the title did not set, it reads 0"
                );
                0
            }
        }
    }

    /// The title address of the ray-tracing structure the view at dword `dword` of the
    /// descriptor table of root parameter `slot` names (`crate::bvh::structure_view`).
    pub(super) fn structure_view_address(&self, compute: bool, slot: u8, dword: u32) -> Option<u64> {
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
            return None;
        };
        crate::descriptor::view(table + u64::from(dword) * 4)
            .as_ref()
            .and_then(crate::bvh::structure_view)
    }

    /// A user-data dword the host computes for a translated shader
    /// (`vectraseco_shader::emit::USER_MEMORY_BASE`, `USER_VIEW_ADDRESS`).
    pub(super) fn host_word(
        &self,
        compute: bool,
        kind: u32,
        slot: u8,
        dword: u32,
        memory: Option<&crate::memory::Ready>,
    ) -> u32 {
        use vectraseco_shader::emit::{
            USER_GROUP_BASE, USER_MEMORY_BASE, USER_QUAD_MASK, USER_VIEW_ADDRESS, USER_VIEW_BIAS,
            USER_ZERO,
        };
        // Set between the parts of a large dispatch (`group_base`).
        if kind == USER_GROUP_BASE {
            return 0;
        }
        // Added to the row of every other user-data read (`USER_ZERO`).
        if kind == USER_ZERO {
            return 0;
        }
        // The pixels of the quad the draw enables ([`State::quad_pipeline`]).
        if kind == USER_QUAD_MASK {
            return self.quad_bits;
        }
        if kind == USER_MEMORY_BASE {
            return memory.map_or(0, |m| m.base);
        }
        if kind == USER_VIEW_BIAS {
            // ([`view_bias`]; a bind takes it with the list's memo,
            // `State::bind`.)
            return view_bias(self.roots_ref(compute), &self.upload_blocks, slot, |a| {
                crate::descriptor::host::find_in_list(a, 1)
            });
        }
        if kind.wrapping_sub(vectraseco_shader::emit::sites::USER_RTAS)
            < u32::from(vectraseco_shader::emit::sites::RTAS_VIEWS)
        {
            // The host structure view a ray query traces (`bind` binds it); the shader
            // does not read the dword.
            return 0;
        }
        if kind != USER_VIEW_ADDRESS && kind != USER_VIEW_ADDRESS + 1 {
            once!(
                kind,
                "host value: a shader reads one this build does not know, it reads 0"
            );
            return 0;
        }
        // The title address of the buffer view at that dword of the table,
        // or of the ray-tracing structure a view names (the passes that walk
        // structures read the view's address dwords as numbers).
        let view = match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4),
            _ => None,
        };
        let address = view
            .as_ref()
            .and_then(|view| {
                crate::descriptor::host::buffer_range(view)
                    .map(|range| range.0)
                    .or_else(|| crate::bvh::structure_view(view))
            })
            .unwrap_or(0);
        if address == 0 {
            once!(slot, dword, view = ?view, "buffer view address: a shader takes it of a view that is not there, it reads 0");
        }
        if kind == USER_VIEW_ADDRESS {
            address as u32
        } else {
            (address >> 32) as u32
        }
    }

    pub(super) fn roots_ref(&self, compute: bool) -> &Vec<Root> {
        if compute {
            &self.compute
        } else {
            &self.graphics
        }
    }

    /// Binds a root UAV: a raw unordered access view of the title buffer's
    /// host copy from `address` on, as a one-view table (a null view
    /// without an address, without a host copy shaders can write, or at an
    /// address not on 16 bytes). With `writes`, what the shader stored is copied
    /// back into title memory when the list has run. False if the draw
    /// must be dropped.
    /// shortcut: a root view has no size: the view, the refresh and the
    /// copy back cover all that is left of the title's buffer.
    pub(super) fn root_uav(
        &mut self,
        list: &HostList,
        address: Option<u64>,
        param: u32,
        compute: bool,
        writes: bool,
    ) -> bool {
        const UNORDERED: i32 = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;
        let find = |a: u64| {
            let s = crate::descriptor::host::find_in_list(a, 1)?;
            let flags = s.host_shape().1;
            if flags.0 & UNORDERED == 0 {
                once!("root UAV: of a buffer whose host copy shaders cannot write");
                return None;
            }
            Some(s.shared())
        };
        let ready = |a: u64, s: &std::sync::Arc<crate::shadow::Shadow>| {
            let len = s.left(a);
            #[cfg(feature = "diagnostics")]
            crate::rootsize::used(true, a, 0, len, s.left(a));
            s.refresh(list, a, len, Ask::sizeless(Who::RootUav));
            if writes {
                s.gpu_writes(list, a, len);
            }
        };
        let heap = match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        };
        let Some((heap, host)) = heap.and_then(|h| Some((h, h.host()?))) else {
            once!("draw: dropped, a root UAV without a bound view heap");
            return false;
        };
        let key = (std::ptr::from_ref(heap) as usize, address.unwrap_or(0), 0);
        let (index, shadow) = match self.root_uav_slots.get(&key) {
            Some((index, shadow)) => (*index, address.zip(shadow.clone())),
            None => {
                let shadow = address.and_then(|a| find(a).map(|s| (a, s)));
                let Some(index) = host.dynamic(1) else {
                    return false;
                };
                #[cfg(feature = "diagnostics")]
                crate::descriptor::host::drawstat::add(
                    crate::descriptor::host::drawstat::SLOTS_ROOT_UAVS,
                    1,
                );
                self.dynamic.push((key.0, index, 1));
                if let Some((a, s)) = &shadow {
                    let offset = s.offset(*a);
                    // Raw views start on 16 bytes: from the 16 bytes
                    // below, and the shader adds the rest to its offsets
                    // (`vectraseco_shader::emit::USER_VIEW_BIAS`).
                    let bias = offset & 15;
                    let len = s.left(*a);
                    host.raw_uav_at(index, &s.buffer, offset - bias, len + bias);
                }
                if shadow.is_none() {
                    host.null_raw_uav_at(index);
                    #[cfg(feature = "diagnostics")]
                    if let Some(a) = address {
                        use crate::descriptor::host::buffer_null as w;
                        crate::nullviews::path(crate::nullviews::PATH_ROOT);
                        crate::nullviews::made_null(if crate::shadow::find(a, 1).is_some() {
                            w::NOT_WRITABLE
                        } else {
                            w::NO_COPY
                        });
                    }
                }
                self.root_uav_slots
                    .insert(key, (index, shadow.as_ref().map(|(_, s)| s.clone())));
                (index, shadow)
            }
        };
        if let Some((a, s)) = &shadow {
            ready(*a, s);
        }
        let handle = host.gpu_handle(index);
        // SAFETY: an open list; the slot is in the bound view heap.
        unsafe { self.sent.set(list, compute, param, Arg::Table, handle.ptr) };
        true
    }

    /// Where root SRV `d` of a stage reads its table's constant entry
    /// (`vectraseco_shader::emit::DirectConstant`): the bytes a table's list would
    /// read there ([`direct_bytes`], [`table_constants`]), `d.end` bytes
    /// readable, found once per host list refresh epoch ([`DirectMemo`]); none (the buffer of
    /// zeros) for no view, the null view, a view of no buffer, or no memory for
    /// the bytes (said once).
    pub(super) fn direct_constants(
        &mut self,
        list: &HostList,
        compute: bool,
        d: vectraseco_shader::emit::DirectConstant,
    ) -> Option<u64> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(d.table_param))
        else {
            return None;
        };
        // The entry as a table's list finds it (`stage_lists`, `list_entry`): in the bound
        // view heap, before its end.
        let heap = match self.heaps[0] {
            0 => return None,
            h => crate::descriptor::heap(h as This),
        };
        let host = heap.host()?;
        heap.index(table)?;
        if d.entry >= entries_in(heap, table) {
            return None;
        }
        use crate::descriptor::Constants as Named;
        let named = match crate::descriptor::constants(table + u64::from(d.entry) * 32)? {
            Named::Whole(address, size) => Some((address, size)),
            Named::Other(view) => {
                // Diagnostics: another view's record at an entry read as constants
                // (`list_entry`).
                #[cfg(feature = "diagnostics")]
                drawstat::add(
                    drawstat::CONSTANTS_OTHER_RECORD,
                    u64::from(!matches!(view, View::Constant(..))),
                );
                direct_bytes(&view, d.end)
            }
        };
        let Some((address, size)) = named else {
            once!(
                "table constant view: its root SRV's entry holds a view of no buffer, it reads zeros"
            );
            return None;
        };
        if address == 0 || size == 0 {
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::CONSTANTS_NULL, 1);
            return None;
        }
        let key = (address, size, d.end);
        if let Some(gpu) = self.direct.get(list.refresh_key(), list.card_writes(), key) {
            return gpu;
        }
        let at = table_constants(list, host, &mut self.memo, address, size);
        let found = at.and_then(|at| self.direct_place(list, d, at, address, size));
        let Some((gpu, copy)) = found else {
            once!("table constant view: no memory for its root SRV's bytes, it reads zeros");
            return None;
        };
        self.direct.put(key, Some(gpu), copy);
        Some(gpu)
    }

    /// [`Self::direct_constants`]'s place of `size` bytes at `address`, read at `at`,
    /// and whether they are a copy of them as the list stands.
    fn direct_place(
        &mut self,
        list: &HostList,
        d: vectraseco_shader::emit::DirectConstant,
        at: Constants,
        address: u64,
        size: u32,
    ) -> Option<(u64, bool)> {
        let (buffer, offset, filled, card, copy) = match at {
            Constants::InHeap(units) => {
                #[cfg(feature = "diagnostics")]
                {
                    list.heap_constants(address, size, self.pipeline);
                    // As a list's heap view entry is (`crate::constcheck::read_past`).
                    let pipeline = self.pipeline;
                    crate::constcheck::read_past(
                        (pipeline, d.table_param, d.entry * 8),
                        address,
                        size,
                        d.end,
                        0,
                        || {
                            crate::pipeline::host_pipeline(pipeline as This)
                                .and_then(|p| {
                                    p.stages
                                        .iter()
                                        .find(|s| s.plan.direct.contains(&d))
                                        .map(|s| s.shader.hash.to_string())
                                })
                                .unwrap_or_else(|| "?".to_owned())
                        },
                    );
                }
                // (The heap view is a raw view of the card buffer from its start.)
                (
                    crate::heapfeed::card_buffer()?.0,
                    u64::from(units) * 16,
                    None,
                    false,
                    false,
                )
            }
            Constants::At(buffer, offset, card) => (buffer, offset, Some(size), card, false),
            Constants::Copied(buffer, offset) => (buffer, offset, Some(size), true, true),
        };
        let end = u64::from(d.end);
        // SAFETY: a live buffer.
        let (width, gpu) = unsafe { (buffer.GetDesc().Width, buffer.GetGPUVirtualAddress()) };
        if end <= constants_in_place(width, offset, filled) {
            return Some((gpu + offset, copy));
        }
        // Read past those, of bytes on the card: the view's copied there, then zeros.
        if card {
            once!(
                "table constant view: its root SRV is read past its bytes on the card, they are copied with zeros after"
            );
            let padded = self
                .memo
                .find(address, u64::from(size), Asker::Constants)
                .and_then(|shadow| {
                    list.card_constants_padded(&shadow, address, u64::from(size).min(end), end)
                });
            return match padded {
                Some((buffer, at)) => {
                    // SAFETY: a live buffer.
                    Some((unsafe { buffer.GetGPUVirtualAddress() } + at, true))
                }
                // shortcut: the list's copy buffer is full. In place, the bytes past the view
                // are the buffer's, not zeros: better than no constants at all.
                None => {
                    once!(
                        "table constant view: no room to copy what its root SRV reads past its bytes, they are the buffer's"
                    );
                    (offset + end <= width).then_some((gpu + offset, copy))
                }
            };
        }
        // Read past those: its bytes, then zeros, in the list's scratch memory, filled from
        // title memory as `table_constants` fills at the last (the heap view's come here
        // only past their buffer's end).
        // shortcut: the bytes between the view's size and its 256-byte rounding read zeros
        // here, the buffer's bytes in a list; fill them too if a title is found to read there.
        once!(
            "table constant view: its root SRV is read past what a list read in place, it is copied"
        );
        let (gpu, to) = list.scratch(end)?;
        // SAFETY: `end` bytes of the list's scratch memory, which it holds until its reset.
        unsafe { std::ptr::write_bytes(to, 0, end as usize) };
        list.defer_fill(
            to,
            address as *const u8,
            u64::from(size).min(end) as usize,
            crate::host::StepFrom::FillTable,
        );
        Some((gpu, false))
    }

    /// The host address a root SRV at `address` is bound at
    /// ([`root_srv_at`]): of its bytes in a block the list handed out
    /// (`UploadBlock`: the block's bytes in this host list's upload memory,
    /// no copy of title memory, nothing to bring up to date), or in the
    /// title buffer's host copy, brought up to date and held by the list
    /// ([`refresh_root_srv`]); from the 16 bytes below for a shader that
    /// adds the rest (`vectraseco_shader::emit::USER_VIEW_BIAS`). None, for
    /// zeros: a null address, no host copy, or an address not on 16 bytes
    /// of a shader that adds nothing (its every read would be shifted).
    ///
    /// A root descriptor, not a view: the title binds a root SRV at every
    /// draw by its address alone, and a descriptor is that address in the
    /// host copy, with no slot taken and no view made for a bind. Nothing
    /// bounds the shader's reads; the copy reaches to its buffer's end.
    /// shortcut: a root view has no size; without the engine's
    /// (`crate::rootsize`) all that is left of its buffer is brought up to
    /// date. (Root views were taken as 1 MiB: 1,452 of the 2,021 mesh vertex
    /// streams of a cutscene frame reach further, and what lay past the
    /// first megabyte was never brought up to date - meshes without bodies,
    /// exploded triangles.)
    pub(super) fn root_srv(&mut self, list: &HostList, address: u64, size: u64, biased: bool) -> Option<u64> {
        #[cfg(feature = "diagnostics")]
        let null = |why: u8| {
            crate::nullviews::path(crate::nullviews::PATH_ROOT);
            crate::nullviews::made_null(why);
        };
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::buffer_null;
        if crate::shadow::in_null_page(address) {
            return None;
        }
        let (gpu, offset) = if self.in_upload_block(address) {
            let Some((_, offset, gpu, _)) = self.upload_view(list, address) else {
                #[cfg(feature = "diagnostics")]
                null(buffer_null::NO_COPY);
                return None;
            };
            (gpu, offset)
        } else {
            let Some(s) = self.memo.find(address, 1, Asker::RootSrv) else {
                #[cfg(feature = "diagnostics")]
                null(buffer_null::NO_COPY);
                return None;
            };
            refresh_root_srv(list, &s, address, size, s.left(address));
            (s.gpu(address), s.offset(address))
        };
        match (biased, offset & 15) {
            (true, bias) => Some(gpu - bias),
            (false, 0) => Some(gpu),
            (false, _) => {
                once!(
                    address = format_args!("{address:#x}"),
                    "root SRV: not on 16 bytes, it reads zeros"
                );
                #[cfg(feature = "diagnostics")]
                null(buffer_null::ROOT_OFF_16);
                None
            }
        }
    }
}
