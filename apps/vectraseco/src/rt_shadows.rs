//! The lighting shaders read the RT local shadow atlas unpacked.
//!
//! With ray-traced local shadows above low, the title's denoise leaves
//! `g_CShadowMask_BankedFormat3ETargets[idx]` packed (6-bit square root of
//! the shadow, 2-bit penumbra) and binds it to t232, which its lighting
//! shaders read as `byte / 255`: blocky penumbras. Behind the frame's last
//! denoise pass we record a pass of ours that writes the unpacked shadow to
//! `g_CShadowMask_TraceResolveFormat3ETarget` (`vectraseco_gpu::rt_unpack`),
//! and where that was recorded the title's bind takes that target for t232.
//!
//! Ported from PengVIn's `rt_local_shadows.rs` (GPL-3.0-or-later), itself
//! from graphics.rt-local-shadows-unpack / -bind of Hufflez's Linux build.
//! The composite with the secondary (hair, non-BVH) pass is not ported.
//!
//! The sites are compared byte for byte; a build where any differs gets no
//! hook.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// The title's code runs that say this is the build the offsets are for.
const SITES: [(usize, &[u8]); 6] = [
    // `CShadowMask_Denoise`'s last transition and epilogue.
    (
        0x142bef3,
        &[
            0x8b, 0x05, 0x3f, 0x63, 0x91, 0x07, 0x48, 0x8d, 0x0d, 0x90, 0x61, 0x91,
            0x07, 0x48, 0x8d, 0x04, 0xc1, 0xeb, 0x07, 0x48, 0x8d, 0x05, 0xe3, 0x60,
            0x91, 0x07, 0x48, 0x8b, 0x00, 0x4c, 0x8b, 0x40, 0x08, 0x41, 0x0f, 0xb7,
            0x48, 0x12, 0xff, 0xc9, 0x66, 0x3b, 0x0d, 0x96, 0x7b, 0x51, 0x09, 0x73,
            0x2c, 0x0f, 0xb7, 0x48, 0x1c, 0x4c, 0x8d, 0x4c, 0x24, 0x30, 0x31, 0xd2,
            0x66, 0x41, 0x89, 0x49, 0x04, 0x48, 0x89, 0xf1, 0x8b, 0x40, 0x18, 0x41,
            0x89, 0x01, 0xc6, 0x86, 0xa4, 0x21, 0x01, 0x00, 0x01, 0x66, 0xc7, 0x44,
            0x24, 0x20, 0x03, 0x01, 0xe8, 0xb0, 0x0e, 0x99, 0x03, 0x90, 0x48, 0x83,
            0xc4, 0x78, 0x5b, 0x5d, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e,
            0x41, 0x5f, 0xc3,
        ],
    ),
    // `CShadowMask_BindGlobalResources`' pick of t232.
    (
        0x50d096d,
        &[
            0x8b, 0x05, 0xc5, 0x18, 0xc7, 0x03, 0x83, 0x3d, 0x26, 0x19, 0xc7, 0x03,
            0x00, 0x89, 0xcb, 0x48, 0x8d, 0x0d, 0x2d, 0x17, 0xc7, 0x03, 0x4c, 0x8d,
            0x05, 0x96, 0x17, 0xc7, 0x03, 0x48, 0x8d, 0x15, 0xff, 0x16, 0xc7, 0x03,
            0x49, 0x8b, 0x3c, 0xc0, 0x4c, 0x8b, 0x3c, 0xc1, 0x48, 0x8d, 0x04, 0xc2,
            0x4c, 0x8d, 0x05, 0x4c, 0x16, 0xc7, 0x03, 0x65, 0x48, 0x8b, 0x14, 0x25,
            0x58, 0x00, 0x00, 0x00, 0x4c, 0x0f, 0x45, 0xc0, 0x8b, 0x05, 0x75, 0x81,
            0xd3, 0x01, 0x4d, 0x8b, 0x30, 0x48, 0x8b, 0x04, 0xc2,
        ],
    ),
    // The same function's binds of the secondary pass.
    (
        0x50d0b18,
        &[
            0x80, 0x3d, 0x0a, 0x91, 0xc8, 0x03, 0x01, 0x75, 0x09, 0xf6, 0x05, 0xb8,
            0x9f, 0xca, 0x03, 0x01, 0x75, 0x69, 0x84, 0xdb, 0x75, 0x49, 0xe8, 0x2d,
            0x01, 0x00, 0x00, 0x0f, 0xb7, 0x15, 0xb8, 0x12, 0xc7, 0x03, 0x48, 0x85,
            0xd2, 0x74, 0x38, 0x89, 0xd7, 0xc1, 0xef, 0x02, 0x48, 0x39, 0x44, 0xfe,
            0x40, 0x74, 0x2c, 0x48, 0x89, 0x44, 0xfe, 0x40, 0x89, 0xd0, 0xb9, 0x01,
            0x00, 0x00, 0x00, 0x45, 0x31, 0xc0, 0x24, 0x03, 0xc4, 0xe2, 0xf9, 0xf7,
            0xc1, 0x48, 0x89, 0xf1, 0x48, 0x09, 0x46, 0x20, 0xe8, 0x43, 0xd1, 0xcc,
            0xff, 0x66, 0xc7, 0x84, 0x7e, 0x00, 0x62, 0x00, 0x00, 0x00, 0x00, 0x48,
            0x83, 0xc4, 0x28, 0x5b, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5e, 0x41, 0x5f,
            0xe9, 0xc7, 0x00, 0x00, 0x00, 0xe8, 0x06, 0xae, 0x50, 0x00, 0xe9, 0x38,
            0xfe, 0xff, 0xff, 0x0f, 0xb7, 0x15, 0x8c, 0x12, 0xc7, 0x03, 0x48, 0x85,
            0xd2, 0x74, 0x47, 0x48, 0x8b, 0x05, 0x2a, 0x15, 0xc7, 0x03, 0x89, 0xd7,
            0xc1, 0xef, 0x02, 0x48, 0x8b, 0x40, 0x08, 0x48, 0x8b, 0x40, 0x28, 0x48,
            0x39, 0x44, 0xfe, 0x40, 0x74, 0x2c, 0x48, 0x89, 0x44, 0xfe, 0x40, 0x89,
            0xd0, 0xb9, 0x01, 0x00, 0x00, 0x00, 0x45, 0x31, 0xc0, 0x24, 0x03, 0xc4,
            0xe2, 0xf9, 0xf7, 0xc1, 0x48, 0x89, 0xf1, 0x48, 0x09, 0x46, 0x20, 0xe8,
            0xd4, 0xd0, 0xcc, 0xff, 0x66, 0xc7, 0x84, 0x7e, 0x00, 0x62, 0x00, 0x00,
            0x00, 0x00, 0x0f, 0xb7, 0x15, 0x3b, 0x12, 0xc7, 0x03, 0x48, 0x85, 0xd2,
            0x0f, 0x84, 0x34, 0xff, 0xff, 0xff, 0x48, 0x8b, 0x05, 0x83, 0x14, 0xc7,
            0x03,
        ],
    ),
    // The write of `g_CRtShadows_Enabled`.
    (
        0x5b28134,
        &[
            0x88, 0x0d, 0xef, 0x1a, 0x23, 0x03,
        ],
    ),
    // A read of `g_CShadowMask_TracePairingEnabled`.
    (
        0x142b8d6,
        &[
            0x0f, 0xb6, 0x05, 0x2b, 0x79, 0x72, 0x05,
        ],
    ),
    // A read of the gfx context's open list.
    (
        0x32147,
        &[
            0x48, 0x8b, 0xb9, 0xc8, 0x27, 0x01, 0x00, 0x48, 0x89, 0xd3, 0x48, 0x89,
            0xce, 0x4c, 0x8d, 0xb1, 0x80, 0x27, 0x01, 0x00, 0x48, 0x85, 0xff, 0x75,
            0x0f, 0x4c, 0x89, 0xf1, 0xe8, 0xc8, 0x62, 0x15, 0x00, 0x48, 0x8b, 0xbe,
            0xc8, 0x27, 0x01, 0x00,
        ],
    ),
];

/// The denoise's epilogue, which the jump replaces: `nop; add rsp,0x78;
/// pop rbx,rbp,rdi,rsi,r12,r13,r14,r15; ret`.
const EPILOGUE_AT: usize = 0x142_bf50;
const EPILOGUE: [u8; 18] = [
    0x90, 0x48, 0x83, 0xc4, 0x78, 0x5b, 0x5d, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e, 0x41,
    0x5f, 0xc3,
];
/// The pick of t232 and the three loads behind it.
const PICK_AT: usize = 0x50d_09ad;
const PICK: [u8; 17] = [
    0x4c, 0x0f, 0x45, 0xc0, 0x8b, 0x05, 0x75, 0x81, 0xd3, 0x01, 0x4d, 0x8b, 0x30, 0x48, 0x8b, 0x04,
    0xc2,
];

const RT_SHADOWS_ENABLED: usize = 0x8d5_9c29;
const TRACE_PAIRING: usize = 0x6b5_3208;
const TARGET_INDEX: usize = 0x8d4_2238;
const BANKED: usize = 0x8d4_2090;
const TRACE_RESOLVE: usize = 0x8d4_1ff0;
const CRT_TLS_INDEX: usize = 0x6e0_8b2c;
/// `g_CShadowMask_DenoiseHistoryState`: with 0 the title's denoise writes,
/// and its lighting reads, `TraceResolve` itself.
const HISTORY_STATE: usize = 0x8d4_22a0;
const SECONDARY_PASS: usize = 0x8d7_aae0;
/// The gfx context's open list.
const CONTEXT_LIST: usize = 0x1_27c8;

static BASE: AtomicUsize = AtomicUsize::new(0);
/// 1 while the last denoise was unpacked: only then does the bind take our
/// target.
static UNPACKED: AtomicU8 = AtomicU8::new(0);

/// A `grcRenderTarget*` to its resource (target +8: texture, texture +0x20:
/// resource).
///
/// # Safety
/// `target` is null or one of the title's render targets.
unsafe fn resource(target: usize) -> usize {
    if target == 0 {
        return 0;
    }
    // SAFETY: the caller's promise; the title's objects.
    unsafe {
        let texture = *((target + 8) as *const usize);
        if texture == 0 {
            0
        } else {
            *((texture + 0x20) as *const usize)
        }
    }
}

/// Called from the denoise's epilogue after the frame's last pass, with the
/// gfx context.
extern "win64" fn denoised(context: usize) {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's globals and its gfx context, at the offsets the
    // sites vouch for.
    let recorded = unsafe {
        let list = *((context + CONTEXT_LIST) as *const usize);
        let index = *((base + TARGET_INDEX) as *const u32) as usize;
        let history = *((base + HISTORY_STATE) as *const u32);
        if list == 0 || index >= 2 || history == 0 {
            false
        } else {
            let packed = resource(*((base + BANKED + index * 8) as *const usize));
            let target = resource(*((base + TRACE_RESOLVE) as *const usize));
            vectraseco_gpu::rt_unpack::record(list, packed, target)
        }
    };
    UNPACKED.store(u8::from(recorded), Ordering::Release);
}

/// Forward short jumps, patched once the code is whole.
#[derive(Default)]
struct Code {
    bytes: Vec<u8>,
    /// Where each jump's displacement lies.
    jumps: Vec<usize>,
}

impl Code {
    fn put(&mut self, bytes: &[u8]) -> &mut Self {
        self.bytes.extend_from_slice(bytes);
        self
    }
    fn mov_rax(&mut self, value: u64) -> &mut Self {
        self.put(&[0x48, 0xb8]).put(&value.to_le_bytes())
    }
    /// Jumps to the code's tail ([`Code::tail`]) if the byte at `at` is zero
    /// (`JE`) or not (`JNE`).
    fn unless(&mut self, at: u64, jump: u8) -> &mut Self {
        self.mov_rax(at).put(&[0x80, 0x38, 0x00]).put(&[jump, 0]);
        self.jumps.push(self.bytes.len() - 1);
        self
    }
    /// Ends the code with `tail`, where every jump lands.
    fn tail(mut self, tail: &[u8]) -> Vec<u8> {
        let here = self.bytes.len();
        for &at in &self.jumps {
            self.bytes[at] = i8::try_from(here - (at + 1)).expect("a short jump") as u8;
        }
        self.bytes.extend_from_slice(tail);
        self.bytes
    }
}

const JE: u8 = 0x74;
const JNE: u8 = 0x75;

/// Called from the t232 pick with the title's flags live: does what the
/// title did, and takes `&TraceResolve` for `&Banked[idx]` where the atlas
/// was unpacked.
fn bind_stub(enabled: u64, pairing: u64, unpacked: u64, tls_index: u64) -> Vec<u8> {
    let mut c = Code::default();
    c.put(&[0x4d, 0x89, 0xc6]) // mov r14, r8          (&TraceResolve)
        .put(&[0x4c, 0x0f, 0x45, 0xc0]) // cmovne r8, rax (the title's pick)
        .unless(enabled, JE)
        .unless(pairing, JNE)
        .unless(unpacked, JE)
        .put(&[0x4d, 0x89, 0xf0]); // mov r8, r14
    let mut tail = vec![0x48, 0xb8];
    tail.extend_from_slice(&tls_index.to_le_bytes());
    tail.extend_from_slice(&[0x8b, 0x00]); // mov eax, [rax]
    tail.extend_from_slice(&[0x4d, 0x8b, 0x30]); // mov r14, [r8]
    tail.extend_from_slice(&[0x48, 0x8b, 0x04, 0xc2]); // mov rax, [rdx + rax*8]
    tail.push(0xc3);
    c.tail(&tail)
}

/// Jumped to from the denoise's epilogue (rsp 16-aligned, bpl = pass, rsi =
/// gfx context): calls `hook` after the frame's last pass (bpl ==
/// `*secondary & 1`) with RT local shadows on, then ends as the title did.
fn epilogue_stub(secondary: u64, enabled: u64, pairing: u64, hook: u64) -> Vec<u8> {
    let mut c = Code::default();
    c.put(&[0x50]) // push rax
        .mov_rax(secondary)
        .put(&[0x0f, 0xb6, 0x00]) // movzx eax, byte [rax]
        .put(&[0x83, 0xe0, 0x01]) // and eax, 1
        .put(&[0x40, 0x38, 0xe8]) // cmp al, bpl
        .put(&[JNE, 0]);
    c.jumps.push(c.bytes.len() - 1);
    c.unless(enabled, JE)
        .unless(pairing, JNE)
        .put(&[0x48, 0x89, 0xf1]) // mov rcx, rsi
        .put(&[0x48, 0x83, 0xec, 0x28]) // sub rsp, 0x28
        .mov_rax(hook)
        .put(&[0xff, 0xd0]) // call rax
        .put(&[0x48, 0x83, 0xc4, 0x28]); // add rsp, 0x28
    let mut tail = vec![0x58]; // pop rax
    tail.extend_from_slice(&EPILOGUE[1..]);
    c.tail(&tail)
}

/// Whether `bytes` begin with `mov r64, gs:[0x58]`, the title's load of its
/// TLS array.
fn tls_load(bytes: &[u8]) -> bool {
    matches!(
        bytes,
        [0x65, 0x48 | 0x4c, 0x8b, modrm, 0x25, 0x58, 0, 0, 0, ..] if modrm & 0xc7 == 0x04
    )
}

/// Whether the image's run `found` is the title's `site`. The loader turns
/// each TLS load into `call thunk; nop4` where the image's TLS index is not 0
/// (`vectraseco_loader` `tls`), so there either form is the title's.
fn holds(found: &[u8], site: &[u8]) -> bool {
    if found.len() != site.len() {
        return false;
    }
    let mut i = 0;
    while i < site.len() {
        if tls_load(&site[i..]) && matches!(found[i..i + 9], [0xe8, _, _, _, _, 0x0f, 0x1f, 0x40, 0])
        {
            i += 9;
        } else if found[i] == site[i] {
            i += 1;
        } else {
            return false;
        }
    }
    true
}

/// The first site the image does not hold, if any.
fn differs(image: &[u8]) -> Option<usize> {
    SITES
        .iter()
        .find(|&&(at, site)| {
            !image
                .get(at..at + site.len())
                .is_some_and(|found| holds(found, site))
        })
        .map(|&(at, _)| at)
}

/// Installs both hooks. Call before the title runs.
pub fn install(base: usize, size: usize) {
    static DONE: OnceLock<()> = OnceLock::new();
    if DONE.set(()).is_err() {
        return;
    }
    // SAFETY: the mapped image, readable over its size.
    let image = unsafe { std::slice::from_raw_parts(base as *const u8, size) };
    if let Some(at) = differs(image) {
        tracing::warn!(
            "hook: none for this build (RT local shadow unpack, +{at:#x} differs): penumbras stay as the title draws them"
        );
        return;
    }
    BASE.store(base, Ordering::Release);
    let enabled = (base + RT_SHADOWS_ENABLED) as u64;
    let pairing = (base + TRACE_PAIRING) as u64;
    let epilogue = epilogue_stub(
        (base + SECONDARY_PASS) as u64,
        enabled,
        pairing,
        denoised as *const () as u64,
    );
    let bind = bind_stub(
        enabled,
        pairing,
        UNPACKED.as_ptr() as u64,
        (base + CRT_TLS_INDEX) as u64,
    );
    // The bind first: alone it changes nothing, since nothing is marked
    // unpacked without the other.
    // SAFETY (both): the bytes were compared above and are compared again as
    // they are written; no title code runs yet.
    let placed = unsafe {
        vectraseco_loader::call_stub(base + PICK_AT, &PICK, &bind)
            .and_then(|()| vectraseco_loader::jump_stub(base + EPILOGUE_AT, &EPILOGUE, &epilogue))
    };
    match placed {
        Ok(()) => tracing::info!("hook: RT local shadow unpack"),
        Err(e) => tracing::warn!("hook: RT local shadows are not unpacked: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_patched_runs_lie_in_checked_sites() {
        for (at, patched) in [(EPILOGUE_AT, &EPILOGUE[..]), (PICK_AT, &PICK[..])] {
            assert!(
                SITES.iter().any(|&(site, bytes)| {
                    at.checked_sub(site)
                        .and_then(|from| bytes.get(from..from + patched.len()))
                        == Some(patched)
                }),
                "{at:#x}"
            );
        }
    }

    /// The history state is where the bind's `cmp dword [rip+x], 0` looks.
    #[test]
    fn the_history_state_is_the_one_the_bind_compares() {
        let (at, bytes) = SITES[1];
        assert_eq!(bytes[6..8], [0x83, 0x3d]);
        let disp = i32::from_le_bytes(bytes[8..12].try_into().unwrap());
        assert_eq!((at + 13) as i64 + i64::from(disp), HISTORY_STATE as i64);
    }

    #[test]
    fn every_jump_lands_on_the_tail() {
        let bind = bind_stub(1, 2, 3, 4);
        let tail = bind.len() - 20;
        let epilogue = epilogue_stub(1, 2, 3, 4);
        let restore = epilogue.len() - 18;
        assert_eq!(bind[tail..tail + 2], [0x48, 0xb8]);
        assert_eq!(epilogue[restore], 0x58);
        for (code, lands, jumps) in [(&bind, tail, 3), (&epilogue, restore, 3)] {
            let found = (0..code.len() - 1)
                .filter(|&i| {
                    (code[i] == JE || code[i] == JNE) && i + 2 + code[i + 1] as usize == lands
                })
                .count();
            assert_eq!(found, jumps);
        }
    }

    /// Executable copies of the stubs, run as the title would.
    fn placed(stub: &[u8]) -> *const u8 {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc,
        };
        // SAFETY: a fresh page of ours, never freed.
        unsafe {
            let page = VirtualAlloc(
                std::ptr::null(),
                0x1000,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            )
            .cast::<u8>();
            assert!(!page.is_null());
            std::ptr::copy_nonoverlapping(stub.as_ptr(), page, stub.len());
            page
        }
    }

    #[test]
    fn the_bind_stub_takes_our_target_only_where_the_atlas_was_unpacked() {
        let (banked, resolve) = (0x1111u64, 0x2222u64);
        let tls_index = 1u32;
        let slots = [10u64, 20u64];
        for (history, enabled, pairing, unpacked, want) in [
            (1u32, 1u8, 0u8, 1u8, resolve), // unpacked
            (0, 1, 0, 0, resolve),          // no history: the title's own
            (1, 1, 0, 0, banked),
            (1, 0, 0, 1, banked),
            (1, 1, 1, 1, banked),
        ] {
            let code = placed(&bind_stub(
                &raw const enabled as u64,
                &raw const pairing as u64,
                &raw const unpacked as u64,
                &raw const tls_index as u64,
            ));
            // As the title has them: r8 = &TraceResolve, rax = &Banked[idx],
            // which its flags pick with a denoise history.
            let (picked, at_tls): (u64, u64);
            // SAFETY: the stub reads the bytes above, `*r8` and
            // `[rdx + rax*8]`, writes only registers and returns.
            unsafe {
                std::arch::asm!(
                    "cmp {history:e}, 0",
                    "call {code}",
                    code = in(reg) code,
                    history = in(reg) history,
                    inout("r8") &raw const resolve => _,
                    inout("rax") &raw const banked => at_tls,
                    in("rdx") slots.as_ptr(),
                    out("r14") picked,
                );
            }
            assert_eq!(picked, want, "{history} {enabled} {pairing} {unpacked}");
            assert_eq!(at_tls, 20);
        }
    }

    static SEEN: AtomicUsize = AtomicUsize::new(0);
    extern "win64" fn seen(context: usize) {
        SEEN.store(context, Ordering::SeqCst);
    }

    #[test]
    fn the_epilogue_stub_calls_the_hook_and_returns_as_the_title_did() {
        for (secondary, pass, enabled, pairing, called) in [
            (0u8, 0u8, 1u8, 0u8, true),
            (1, 1, 1, 0, true),
            (1, 0, 1, 0, false), // the first of two passes
            (0, 0, 0, 0, false),
            (0, 0, 1, 1, false),
        ] {
            SEEN.store(0, Ordering::SeqCst);
            let code = placed(&epilogue_stub(
                &raw const secondary as u64,
                &raw const enabled as u64,
                &raw const pairing as u64,
                seen as *const () as u64,
            ));
            let kept: u64;
            // SAFETY: the frame the title's epilogue undoes (eight pushes and
            // 0x78 bytes under a return address), entered by a jump.
            unsafe {
                std::arch::asm!(
                    "call 2f",
                    "jmp 3f",
                    "2:",
                    "push r15", "push r14", "push r13", "push r12",
                    "push rsi", "push rdi", "push rbp", "push rbx",
                    "sub rsp, 0x78",
                    "mov rsi, 0x1234",
                    "mov bpl, {pass}",
                    "mov r12, 0",
                    "jmp {code}",
                    "3:",
                    code = in(reg) code,
                    pass = in(reg_byte) pass,
                    inout("r12") 0x5555u64 => kept,
                    clobber_abi("win64"),
                );
            }
            assert_eq!(kept, 0x5555, "the epilogue restores what it saved");
            let want = if called { 0x1234 } else { 0 };
            assert_eq!(SEEN.load(Ordering::SeqCst), want, "{secondary} {pass} {enabled} {pairing}");
        }
    }

    /// Rewrites the TLS loads in the sites as the loader does.
    fn redirect_tls(image: &mut [u8]) -> usize {
        let mut done = 0;
        for (at, site) in SITES {
            for i in 0..site.len() {
                if tls_load(&site[i..]) {
                    image[at + i..at + i + 9]
                        .copy_from_slice(&[0xe8, 1, 2, 3, 4, 0x0f, 0x1f, 0x40, 0]);
                    done += 1;
                }
            }
        }
        done
    }

    /// A redirected TLS load is the title's; any other change is not.
    #[test]
    fn a_site_is_held_with_its_tls_load_redirected() {
        let (at, site) = SITES[1];
        let mut image = vec![0u8; at + site.len()];
        for (at, bytes) in &SITES[..2] {
            if let Some(into) = image.get_mut(*at..*at + bytes.len()) {
                into.copy_from_slice(bytes);
            }
        }
        assert!(holds(&image[at..], site));
        let load = (0..site.len()).find(|&i| tls_load(&site[i..])).unwrap();
        image[at + load..at + load + 9].copy_from_slice(&[0xe8, 9, 9, 9, 9, 0x0f, 0x1f, 0x40, 0]);
        assert!(holds(&image[at..], site), "redirected");
        image[at + load + 8] = 1;
        assert!(!holds(&image[at..], site), "another instruction there");
        image[at + load + 8] = 0;
        image[at] ^= 1;
        assert!(!holds(&image[at..], site), "another byte elsewhere");
    }

    /// The hooks go into an image holding the sites.
    #[test]
    fn both_hooks_are_placed_in_an_image_of_the_build() {
        let mut image = vec![0u8; SECONDARY_PASS + 0x1000];
        for (at, bytes) in SITES {
            image[at..at + bytes.len()].copy_from_slice(bytes);
        }
        redirect_tls(&mut image);
        install(image.as_mut_ptr() as usize, image.len());
        assert_eq!(image[PICK_AT], 0xE8, "the pick calls its stub");
        assert_eq!(image[EPILOGUE_AT], 0xE9, "the epilogue jumps to its stub");
        // Left allocated: its pages' protection was changed and restored.
        std::mem::forget(image);
    }

    #[test]
    fn an_image_of_another_build_gets_no_hook() {
        assert_eq!(differs(&[0; 64]), Some(SITES[0].0));
    }
}
