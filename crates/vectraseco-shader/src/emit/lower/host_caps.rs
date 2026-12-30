use crate::gfx10::{Dpp, Fields, NULL, Operand};
use crate::ir::{Inst, Program, Reg, Value};
use crate::native::HwStage;
use crate::structure::Structured;

/// The widest wave the host GPU runs (0: not known – no host-specific forms); see
/// [`set_host_max_wave`].
static HOST_MAX_WAVE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static HOST_IS_AMD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HOST_IS_INTEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tells the translator whether the host GPU is AMD (`VendorId == 0x1002`),
/// enabling AMD-only workarounds (such as BVH builder atomic UAV fences)
/// without affecting NVIDIA GPUs.
pub fn set_host_amd(on: bool) {
    HOST_IS_AMD.store(on, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
thread_local! {
    /// For tests on this thread: whether the host GPU is AMD's ([`host_is_amd`]),
    /// whatever [`set_host_amd`] said.
    pub(crate) static TEST_HOST_AMD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether [`set_host_amd`] said the host GPU is AMD.
pub fn host_is_amd() -> bool {
    #[cfg(test)]
    if let Some(amd) = TEST_HOST_AMD.get() {
        return amd;
    }
    HOST_IS_AMD.load(std::sync::atomic::Ordering::Relaxed)
}

/// Tells the translator whether the host GPU is Intel's (`VendorId == 0x8086`). It turns on
/// what an Arc card needs and nothing of AMD's: each AMD workaround asks [`host_is_amd`].
pub fn set_host_intel(on: bool) {
    HOST_IS_INTEL.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether [`set_host_intel`] said the host GPU is Intel's.
pub fn host_is_intel() -> bool {
    HOST_IS_INTEL.load(std::sync::atomic::Ordering::Relaxed)
}

/// `VSECO_COHERENT_VIEWS` (#1119): `1` on, `0` off; unset, on for an AMD
/// host only (a WGP's two CUs have separate vector caches; NVIDIA's SM does
/// not, and pays for globally coherent UAVs for nothing). The variable is
/// read once; the host is asked at each call (it is told when the device
/// is made).
pub fn coherent_views_enabled() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    let asked = *ASKED.get_or_init(|| match crate::env_var("VSECO_COHERENT_VIEWS").as_deref().map(str::trim) {
        Ok("0") => Some(false),
        Ok("1") => Some(true),
        _ => None,
    });
    asked.unwrap_or_else(host_is_amd)
}

/// Whether BVH builder (`is_spilled`) atomic instructions emit a UAV device
/// memory fence (`dx.op.barrier(2)`): on by default on AMD GPUs, off by default
/// on NVIDIA, and overrideable via `VSECO_BVH_FENCES=0|1`.
pub fn bvh_fences_enabled() -> bool {
    match crate::env_var("VSECO_BVH_FENCES").ok().as_deref().map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => HOST_IS_AMD.load(std::sync::atomic::Ordering::Relaxed),
    }
}

/// Whether pixel-shader `heap_handle` calls without `NonUniformResourceIndex`
/// scalarize non-constant indices with `dx.op.waveReadLaneFirst.i32` before
/// the view/sampler heap clamp: on by default on Windows AMD GPUs
/// (`HOST_IS_AMD && !on_wine()`), off on NVIDIA and under Wine (vkd3d-proton),
/// and overrideable via `VSECO_HEAP_FIRST_LANE=0|1`.
///
/// Table-backed descriptors come from `dx.op.rawBufferLoad.f32` (a VGPR).
/// On Windows `amdxc64.dll` (RDNA 2, RDNA 3, and RDNA 4 — #151, #636),
/// passing a non-scalar VGPR into `createHandleFromHeap(..., nonuniform=false)`
/// in pixel shaders (such as `d36148c34da53e8c` / `35dff73759428365`) can
/// miscompile into an out-of-bounds view-heap address and remove the device
/// (`0x887A0006`). Limited to pixel shaders so compute shaders keep per-lane indices intact.
///
/// The finished module then asks for the wave's maximum instead where every lane holds the
/// index alike (`Module::reduce_equal_first_lanes`): that costs the driver nothing where
/// the index is scalar already.
pub fn heap_first_lane_enabled() -> bool {
    heap_first_lane_for(
        host_is_amd(),
        super::super::on_wine(),
        crate::env_var("VSECO_HEAP_FIRST_LANE").ok().as_deref(),
    )
}

pub(in crate::emit) fn heap_first_lane_for(
    is_amd: bool,
    on_wine: bool,
    override_val: Option<&str>,
) -> bool {
    match override_val.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => is_amd && !on_wine,
    }
}

#[cfg(test)]
thread_local! {
    static TEST_HOST_FLOAT_BITS: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_test_host_float_bits(bits: Option<u32>) -> Option<u32> {
    TEST_HOST_FLOAT_BITS.replace(bits)
}

pub(crate) fn resolve_host_float_bits(raw_bits: Option<u32>, is_nvidia: bool, is_amd: bool) -> u32 {
    if is_nvidia {
        raw_bits.unwrap_or(0) & 0b111
    } else if is_amd {
        // On AMD RDNA 2/3/4, native FMax/FMin (bit 0) and med3 const-clamp (bit 2)
        // match the console's RDNA 2 ISA (excluding the degenerate (-0.0, +0.0) med3
        // constant pair). Bit 1 (legacy_mul) stays off on AMD.
        raw_bits.unwrap_or(0b101) & 0b101
    } else {
        0
    }
}

/// Bitmask of enabled host float fast-paths (bit 0: FMax/FMin, bit 1: legacy_mul,
/// bit 2: med3 clamp). On AMD, defaults to `0b101` (bits 0 & 2; bit 1 stays off;
/// `VSECO_HOST_FLOAT=0` rolls back); opt-in on NVIDIA via `VSECO_HOST_FLOAT=1` (or
/// bitmask `1..7`), defaulting to `0` so NVIDIA/other caches and lowering stay unchanged.
pub fn host_float_bits() -> u32 {
    #[cfg(test)]
    if let Some(bits) = TEST_HOST_FLOAT_BITS.get() {
        return bits & 0b111;
    }
    static ASKED: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    let bits = *ASKED.get_or_init(|| {
        crate::env_var("VSECO_HOST_FLOAT").ok().and_then(|v| {
            let s = v.trim();
            if s == "0" || s.eq_ignore_ascii_case("off") {
                Some(0)
            } else if s == "1" || s.eq_ignore_ascii_case("on") {
                Some(0b111)
            } else {
                s.parse::<u32>().ok().map(|b| b & 0b111)
            }
        })
    });
    resolve_host_float_bits(bits, host_nvidia(), host_is_amd())
}

#[cfg(test)]
thread_local! {
    /// For tests on this thread: [`host_uses_wave32`] as if the host's widest wave were 32
    /// lanes (`Some(true)`) or 64 (`Some(false)`), whatever [`set_host_max_wave`] said.
    pub(in crate::emit) static TEST_HOST_WAVE32: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the host GPU is NVIDIA's; see [`set_host_nvidia`].
static HOST_NVIDIA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    /// For tests on this thread: whether user-data rows add the host's zero
    /// ([`user_zero_wanted`]), whatever the host and the stage.
    pub(in crate::emit) static TEST_USER_ZERO: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// For tests on this thread: whether the host is NVIDIA's for [`user_zero_wanted`], whatever
    /// [`set_host_nvidia`] said (the stage still decides, as on a real host).
    pub(in crate::emit) static TEST_HOST_NVIDIA: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the host GPU is NVIDIA's: its graphics stages add the host's zero to their
/// user-data rows (`super::super::shader::USER_ZERO` says why), and `VSECO_HOST_FLOAT` acts only
/// there ([`host_float_bits`]).
pub fn set_host_nvidia(nvidia: bool) {
    HOST_NVIDIA.store(nvidia, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the host GPU is NVIDIA's ([`set_host_nvidia`]).
pub fn host_nvidia() -> bool {
    HOST_NVIDIA.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether a program of `stage` adds the host's zero to its user-data rows: on NVIDIA, in the
/// stages of a graphics pipeline (`super::super::shader::USER_ZERO`); compute programs and other
/// GPUs read their rows as before.
pub(super) fn user_zero_wanted(stage: HwStage) -> bool {
    #[cfg(test)]
    if let Some(wanted) = TEST_USER_ZERO.get() {
        return wanted;
    }
    #[cfg(test)]
    if let Some(nvidia) = TEST_HOST_NVIDIA.get() {
        return user_zero_for(nvidia, stage);
    }
    user_zero_for(host_nvidia(), stage)
}

/// [`user_zero_wanted`] on a host that is NVIDIA's (`nvidia`) or not.
pub(super) fn user_zero_for(nvidia: bool, stage: HwStage) -> bool {
    nvidia && stage != HwStage::Cs
}

/// The host GPU's `WaveLaneCountMax`: 32 lets console wave64 compute programs whose cross-lane
/// code stays inside 32-lane halves run in waves of 32 instead of being refused.
pub fn set_host_max_wave(lanes: u32) {
    HOST_MAX_WAVE.store(lanes, std::sync::atomic::Ordering::Relaxed);
}

thread_local! {
    /// See [`with_console_branches`].
    pub(super) static CONSOLE_BRANCHES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// See [`with_local_waves`].
    pub(super) static LOCAL_WAVES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// See [`with_idle_lds_reads`].
    pub(super) static IDLE_LDS_READS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// See [`with_local_waves_any`].
    pub(super) static LOCAL_ANY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// See [`with_made`].
    pub(super) static MADE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with console wave64 programs on 32-lane hosts lowered with their first-lane
/// reads of values made of scalars alone given as what the scalars make ([`super::super::made`]):
/// no wave operation and no exchange between the two host waves for those. Exact; asked for
/// per program (`super::super::by_hash`), so that every other program's translation stays as it is.
pub(in crate::emit) fn with_made<R>(f: impl FnOnce() -> R) -> R {
    let was = MADE.replace(true);
    let r = f();
    MADE.set(was);
    r
}

/// Whether [`with_made`] holds on this thread.
pub(in crate::emit) fn made_on() -> bool {
    MADE.get()
}

/// Runs `f` with the lowering of a program taken as the console runs it
/// ([`super::super::by_hash::Rule::ConsoleBranches`]): a console wave as two host waves that exchange,
/// with the rules that keep the exchanges (two group barriers each) to the values that do
/// depend on the other half. Those rules are only on here, so every other program is lowered
/// as before.
pub(in crate::emit) fn with_console_branches<R>(f: impl FnOnce() -> R) -> R {
    let was = CONSOLE_BRANCHES.replace(true);
    let r = f();
    CONSOLE_BRANCHES.set(was);
    r
}

/// As [`with_local_waves`], with every other use of a lane mask as a number
/// and every lane read and write taken per host wave too: the program runs
/// as it would on a console of 32-lane waves, lanes numbered 0..31 or
/// 32..63 by half. Right for code that only relies on what HLSL's wave
/// operations promise; a program that takes one wave to be its whole
/// thread group gets per-half results. The last resort for programs that
/// do not translate otherwise.
pub(in crate::emit) fn with_local_waves_any<R>(f: impl FnOnce() -> R) -> R {
    let was = LOCAL_ANY.replace(true);
    let r = with_local_waves(f);
    LOCAL_ANY.set(was);
    r
}

/// Runs `f` with (`on`) the LDS reads of lanes outside EXEC kept inside the group's memory:
/// such a lane reads dword 0, where it otherwise reads at whatever its address register
/// holds (the result is dropped either way; `Lower::ds`). For the programs
/// [`super::super::by_hash::idle_lds_reads`] names, so that every other program is lowered as
/// before.
pub(in crate::emit) fn with_idle_lds_reads<R>(on: bool, f: impl FnOnce() -> R) -> R {
    let was = IDLE_LDS_READS.replace(on);
    let r = f();
    IDLE_LDS_READS.set(was);
    r
}

/// Runs `f` with console wave64 programs on 32-lane hosts lowered with each
/// host wave as a wave of its own ("local"): no exchange between the two
/// halves of a console wave, so no barriers and no need for every lane to
/// reach the code. What HLSL's wave operations promise holds for any
/// division of the threads into waves, and the idiom the title's compute
/// programs use them for does not care which wave a thread is in: count or
/// sum over the wave, the first lane reserves that many slots with an atomic
/// add, every lane takes the base (`WaveReadLaneFirst`) plus its prefix.
/// Each lane still gets a slot of its own; only the order differs.
/// Only that idiom's operations are lowered this way: a lane mask read as
/// a number by anything but a bit count, a first-set-bit or `v_mbcnt`, and
/// lane reads and writes outside whole-wave sections, stop the translation.
/// shortcut: where a count or sum goes is not checked. A program that uses
/// a wave-wide result as data for the whole console wave (a tile's maximum,
/// say, with one wave per thread group) gets its half's result. It is used
/// only for programs that do not translate otherwise.
pub(in crate::emit) fn with_local_waves<R>(f: impl FnOnce() -> R) -> R {
    let was = LOCAL_WAVES.replace(true);
    let r = f();
    LOCAL_WAVES.set(was);
    r
}

/// The refusal of a descriptor load that no instruction uses.
pub(in crate::emit) const ONLY_DATA: &str = "a descriptor read only as data";

thread_local! {
    /// See [`with_measured_descriptors`].
    pub(super) static MEASURED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with eight-dword descriptor loads no instruction uses taken for 2D images
/// whose size the program reads (Trexies/VIwork c62ce6f6, 5b18c7ed: the title's
/// PS_PuddleDetect programs). Only for programs refused otherwise: a refused load is
/// harmless where nothing needs its dwords, and those programs must keep translating as
/// they did.
pub(in crate::emit) fn with_measured_descriptors<R>(f: impl FnOnce() -> R) -> R {
    let was = MEASURED.replace(true);
    let r = f();
    MEASURED.set(was);
    r
}

thread_local! {
    /// See [`with_lane_pairs`].
    pub(super) static LANE_PAIRS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// See [`with_quad_mask`].
    pub(super) static QUAD_MASK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// See [`with_lists`].
    pub(super) static LISTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with every table's constant view read through the lists
/// ([`super::super::translate_with_lists`]): none through a root SRV of its own ([`super::Direct`]).
pub(in crate::emit) fn with_lists<R>(f: impl FnOnce() -> R) -> R {
    let was = LISTS.replace(true);
    let r = f();
    LISTS.set(was);
    r
}

/// Runs `f` with pixel programs lowered as their quad mask variant
/// ([`super::super::translate_quad_masked`]): the program begins by killing the pixel
/// whose bit of the [`super::super::shader::USER_QUAD_MASK`] dword is clear, reads
/// `SV_Position` for it (declared if the program does not), and is not
/// depth-tested before it runs (a killed pixel must not write depth or
/// stencil). Every table's constant view is read through the lists
/// ([`with_lists`]): a quad mask stage has no other translation to fall back
/// to past the root signature's 64 dwords (`vectraseco-gpu`'s `host::bindings`).
/// Every other translation is as before.
pub(in crate::emit) fn with_quad_mask<R>(f: impl FnOnce() -> R) -> R {
    let was = QUAD_MASK.replace(true);
    let r = with_lists(f);
    QUAD_MASK.set(was);
    r
}

/// Runs `f` with console wave64 compute programs lowered as for a host of 64-lane waves and
/// then rewritten so that every host thread carries console lanes `n` and `n + 32`
/// ([`super::super::shader::Shader::pair_lanes`]): a host wave of 32 then is a whole console wave.
/// For the program as the console runs it (every branch on a lane mask taken by the wave,
/// [`crate::structure::structure_wide`]); other programs are refused by the rewrite.
pub(in crate::emit) fn with_lane_pairs<R>(f: impl FnOnce() -> R) -> R {
    let was = LANE_PAIRS.replace(true);
    let r = f();
    LANE_PAIRS.set(was);
    r
}

pub(in crate::emit) fn in_lane_pairs() -> bool {
    LANE_PAIRS.get()
}

/// Whether an instruction of this name samples with implicit derivatives, which the console
/// takes from the lanes of a quad (in a compute program: [`super::Lower::quad_lanes`]).
pub(super) fn implicit_derivatives(name: &str) -> bool {
    matches!(name, "image_sample" | "image_sample_o" | "image_sample_cl" | "image_sample_b" | "image_sample_b_cl")
}

/// Whether a `ds_swizzle_b32` of this offset reads within each quad: its 2-bit selectors, or
/// and/or/xor masks that keep a lane's quad bits (2..4) and change only the two below.
pub(super) fn quad_swizzle(offset: u32) -> bool {
    offset & 0x8000 != 0 || offset & 0x1C == 0x1C && offset & 0x380 == 0 && offset >> 10 & 0x1F < 4
}

/// The instructions of `p` (a program of `stage`) that read other lanes as the console's
/// lanes, by kind: a pixel program's reads within its quads (`ds_swizzle` and DPP quad
/// permutations: [`super::Lower::quad_read`]); a compute program's samples with implicit derivatives
/// ([`super::Lower::quad_lanes`]); its `ds_bpermute_b32` in a wave of 64 (each half on its own).
pub(in crate::emit) fn lane_reads(p: &Program, stage: HwStage, wave64: bool) -> [usize; 3] {
    let mut n = [0; 3];
    for inst in p.blocks.iter().flat_map(|b| &b.insts) {
        let name = inst.name();
        match (stage, &inst.fields) {
            (HwStage::Ps, Fields::Ds { offset0, offset1, .. }) if name == "ds_swizzle_b32" => {
                n[0] += usize::from(quad_swizzle(u32::from(*offset0) | u32::from(*offset1) << 8));
            }
            (HwStage::Ps, Fields::Valu(v)) => {
                n[0] += usize::from(matches!(v.dpp, Some(Dpp::Row { ctrl: 0..=0xFF, .. })));
            }
            (HwStage::Cs, _) if implicit_derivatives(name) => n[1] += 1,
            (HwStage::Cs, _) if wave64 && name == "ds_bpermute_b32" => n[2] += 1,
            _ => {}
        }
    }
    n
}

/// Whether lowering uses the forms for an adapter limited to 32 lanes.
pub fn host_uses_wave32() -> bool {
    // (lane pairs: lowered for waves of 64, which the pairing then makes of the host's)
    if LANE_PAIRS.get() {
        return false;
    }
    #[cfg(test)]
    if let Some(wave32) = TEST_HOST_WAVE32.get() {
        return wave32;
    }
    FORCED_WAVE32.get() || HOST_MAX_WAVE.load(std::sync::atomic::Ordering::Relaxed) == 32
}

thread_local! {
    /// See [`with_forced_wave32`].
    pub(super) static FORCED_WAVE32: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the host runs waves of 64 lanes as its widest, and so (AMD RDNA) waves of 32
/// too: a program may then also be translated with the forms for 32 lanes
/// ([`with_forced_wave32`]).
pub(in crate::emit) fn host_runs_wave64() -> bool {
    HOST_MAX_WAVE.load(std::sync::atomic::Ordering::Relaxed) == 64
}

/// Runs `f` (one program's translation) with the forms for a host of 32-lane waves, on a
/// host whose widest waves are 64 lanes: for a program that does not translate for 64
/// lanes. What it makes declares its wave size (`WaveSize(32)`, or 64 where it still needs
/// them), which such a host takes either way.
pub(in crate::emit) fn with_forced_wave32<R>(f: impl FnOnce() -> R) -> R {
    let was = FORCED_WAVE32.replace(true);
    let r = f();
    FORCED_WAVE32.set(was);
    r
}

pub(in crate::emit) fn reads_mask_as_data(st: &Structured, i: &Inst) -> bool {
    let is_mask = |v: Value| st.masks.contains_key(&v) || st.highs.contains_key(&v);
    let ops: Vec<&Operand> = match &i.fields {
        // A mask operation (its result a mask) is no data use.
        Fields::Sop { .. }
            if i.writes
                .iter()
                .any(|&(r, w)| matches!(r, Reg::S(_)) && is_mask(w)) =>
        {
            return false;
        }
        Fields::Sop { src, .. } => src.iter().collect(),
        Fields::Valu(v)
            if !matches!(i.name(), "v_cndmask_b32") && !i.name().contains("_co_ci_") =>
        {
            v.src.iter().collect()
        }
        _ => return false,
    };
    ops.into_iter().any(|op| match *op {
        Operand::Scalar { code, .. } if code != NULL => i.read(Reg::S(code)).is_some_and(is_mask),
        _ => false,
    })
}
