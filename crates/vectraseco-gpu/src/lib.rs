//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

#[cfg(feature = "aftermath")]
mod aftermath;
mod ahead;
mod allocators;
pub mod antilag;
#[cfg(feature = "diagnostics")]
mod argstat;
mod askwhy;
mod barriers;
mod bufobj;
pub mod bvh;
mod byteviews;
pub mod capture;
pub mod rt_unpack;
pub mod cardmem;
pub mod console;
#[cfg(feature = "diagnostics")]
mod constcheck;
pub mod copyback;
mod copyheaps;
#[cfg(feature = "diagnostics")]
mod copystat;
pub mod dlss;
pub mod dlssfg;
/// The programs of the title's depth of field, listed; nothing acts on them yet.
pub mod dof;
pub mod ffx;
pub mod framewaits;
pub mod fsr;
mod fsrfg;
pub mod heapfeed;
mod heaps;
mod hostmem;
mod made;
pub mod mfg;
/// Streamed mip levels on the card, under handles (in the title's memory's place).
pub mod mips;
mod mvfg;
mod ownedslab;
pub mod pager;
/// What ends the host's render passes, counted.
#[cfg(feature = "diagnostics")]
mod passes;
#[cfg(feature = "diagnostics")]
pub mod passrec;
pub mod pieces;
mod pix;
mod poolheap;
/// Diagnostics: what each host descriptor shows, and those that show a destroyed object.
mod shows;
pub mod slfg;
/// The title's freed view slots, held back from its pool while lists in flight can name them.
pub mod slotfree;
mod sparse;
mod submitzones;
/// Diagnostics: the slots a material's texture-index table names, by what each names.
#[cfg(feature = "diagnostics")]
pub mod tableslots;
mod texheap;
/// The diagnostics build's counting allocator, for the binary to wrap its
/// own in.
#[cfg(feature = "diagnostics")]
pub use copystat::{Counting, allocator_holds, title_block};
pub mod descriptor;
pub mod device;
mod draw;
mod perf_flags;
pub use perf_flags::opt_fence_wait;
pub mod cardzones;
pub mod dxgi;
pub mod fence;
mod fillclose;
mod finals;
mod formatviews;
pub mod frame;
mod halves;
pub mod hdr;
mod host;
pub(crate) mod hudless;
pub mod hwinfo;
mod indirect;
pub mod list;
#[cfg(feature = "diagnostics")]
mod loopreport;
mod memory;
#[cfg(feature = "diagnostics")]
mod nullviews;
pub mod nvapi;
pub mod object;
mod output_mode;
pub mod overlay;
#[cfg(feature = "diagnostics")]
mod pickwatch;
pub mod pipeline;
pub mod planes;
pub mod prepare;
mod primitive;
pub mod query;
pub mod queue;
mod queues;
pub mod rayregen;
mod record_stats;
pub mod reflex;
pub mod regions;
mod residency;
pub mod resource;
pub mod root;
pub mod rootsize;
mod rt;
mod safecopy;
mod sampler;
#[cfg(feature = "diagnostics")]
mod sendstat;
mod sessionwatch;
pub mod shader_cache;
pub mod shader_replace;
mod shadow;
pub mod sharpen;
pub mod signature;
#[cfg(feature = "diagnostics")]
mod skinstat;
mod staging;
mod stall;
pub mod streamed;
pub mod tablefill;
mod tally;
mod tdr;
pub mod texevents;
#[cfg(feature = "diagnostics")]
mod texlevels;
mod texture;
#[cfg(feature = "diagnostics")]
mod tilestat;
mod titleviews;
mod vmcalls;
mod watch;
pub mod wcdemand;
pub mod wcheap;
#[cfg(feature = "diagnostics")]
mod writers;

pub use host::{
    WindowMessageHandler, alt_enter, dispatch_presenter_message, on_alt_enter, on_every_report,
    on_failure, on_frame_thread, on_presenter_message, on_report, set_borderless,
};
pub use hostmem::title_wc_heap;
pub use output_mode::{set_default_present_cap, set_present_size};
pub use sampler::ask_finer_filter;
pub use titleviews::title_memory_view;
/// For the runtime's changes of mapping (`vectraseco-hle` xmem): `f`, a call
/// that maps (`unmap` false) or takes away (true) a view of title memory,
/// timed with our own memory-map calls in diagnostics builds.
pub fn mapping_call<T>(unmap: bool, f: impl FnOnce() -> T) -> T {
    let _zone = if unmap {
        vectraseco_tracy::zone!("title memory: unmap a view")
    } else {
        vectraseco_tracy::zone!("title memory: map a view")
    };
    vmcalls::timed(f, |_| {
        if unmap {
            vmcalls::Vm::Unmap
        } else {
            vmcalls::Vm::Map
        }
    })
}
/// The runtime's memory-map calls other than mapping a view into a
/// placeholder and taking one away ([`mapping_call`]).
#[derive(Clone, Copy)]
pub enum MappingCall {
    /// Splitting a placeholder around a range before mapping a view there,
    /// or joining the placeholders a range lies over.
    Split,
}
/// For the runtime's other memory-map calls: `f`, a call of kind `kind`,
/// timed with our own memory-map calls in diagnostics builds; `ok` says
/// whether it did what it was asked (a split that failed is counted apart).
pub fn mapping_call_of<T>(
    kind: MappingCall,
    f: impl FnOnce() -> T,
    ok: impl FnOnce(&T) -> bool,
) -> T {
    let _zone = match kind {
        MappingCall::Split => vectraseco_tracy::zone!("title memory: split a placeholder"),
    };
    vmcalls::timed(f, |r| match kind {
        MappingCall::Split if ok(r) => vmcalls::Vm::Split,
        MappingCall::Split => vmcalls::Vm::SplitFailed,
    })
}
/// Diagnostics, for the runtime's changes of mapping: counts `n` under
/// `what` (0 scattered mappings, 1 their pages, 2 their runs of addresses
/// that follow one another, 3 pages mapped where they are shown already,
/// 4 placeholder splits not made as the range was known to be one
/// placeholder, 5 of those mappings failing all the same).
pub fn mapping_note(what: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_note(what, n);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (what, n);
}
/// Where a change of title memory's mapping comes from ([`mapping_change`]).
#[derive(Clone, Copy)]
pub enum MappingOrigin {
    /// `XMemMapPhysicalPages` called by `XMemMapPhysicalPagesScatter`, page
    /// by page.
    Scatter,
    /// `XMemMapPhysicalPages` called by the title, returning to `at`; the
    /// title's image is at `image` (0 unknown).
    Title { at: usize, image: usize },
}
/// Diagnostics: one change of title memory's mapping from `origin`, mapping
/// (`map`) or clearing `pages` pages.
pub fn mapping_change(origin: MappingOrigin, map: bool, pages: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_change(origin, map, pages);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (origin, map, pages);
}
pub use watch::{
    ViewShort, kernel_write_begins, kernel_wrote, title_memory_reading, title_memory_remapped,
    title_memory_remapping, title_memory_view_again, title_memory_view_call, title_memory_view_cut,
    title_memory_view_short,
};

pub mod hud_layout;
