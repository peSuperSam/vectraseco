# AMD RDNA As-Built (`Cache: NONE` / translator PRs already in tree)

This page is the folded conclusion of the pre-VectraSeco AMD RDNA work (through Degrau 6B / 8C) and of the 2026-12 runtime `Cache: NONE` cycle. It is **not** a live execution plan.

Use it to avoid re-porting finished or rejected upstream PRs, and to keep shader follow-up surgical. The CPU/draw/pager table is in [GPU bindings](gpu-bindings-and-pso.md#4-runtime-cache-none-cycle-as-built-2026-12).

Related: [GPU bindings & PSO](gpu-bindings-and-pso.md), [shader translator](shader-translator.md), [benchmarking & RGP](benchmarking-and-profiling.md).

---

## Already in the tree — do not re-port

| Area | What shipped | Cache |
| --- | --- | --- |
| Copy / heaps | Fed-heap coalescing, early feed at 512 KiB, copy-queue uploads before `texture_send` | `NONE` |
| Ray tracing | BLAS index reuse (`Kept`); skip `compacted_size` queries on already-compacted updates | `NONE` |
| Root signature (AMD) | `constants_first` + `deny_unused_stages` (`#5401`); `SLOT_STRIDES` / `SLOT_SHIFTS` as `DATA_STATIC_WHILE_SET_AT_EXECUTE` (`#5497`) | `FULL` |
| Translator | Native `Ubfe`/`Ibfe` (`#5516`), cheaper `f32→f16` RNE (`#3825`), table-offset hoist (`#2805`) | `FULL` |
| Direct constants | `#3458` / `DirectConstant` (`SLOT_DIRECT_BASE = 128`): compile-time-fixed table CBVs promoted to root SRVs (`DirectMemo`, B1/B2/B3 padding + invalidation). Do **not** also port `PROMOTE_BINDINGS` / `VSH5`. | `FULL` |
| Queues / descriptors | True D3D12 compute queue (`VSECO_ASYNC_COMPUTE`, default on for AMD); pass-echo slot re-queue off (`VSECO_PASS_ECHO=1` restores the old path for A/B) | `NONE` |

After `#3458`, **generic translator PRs with measured AMD frame-time wins are exhausted**. Mean GPU time is shader execution on `amdxc64` (`gfx1200` and earlier RDNA), not copy-queue bubbles or barrier drains.

---

## Do not retry (audited, rejected or blocked)

| Upstream | Why it stays out |
| --- | --- |
| `#6317` (`UNIFIED_ROOTS` / `PROMOTE_TABLE_CBV`) | Review blocked: data-race / overwrite-under-read (`allow_at_close` in `defer_fill_known`). |
| `#5971` / `#3656` (SM 6.2 native `half`) | Signed-zero (`+0.0h * -1.0h`) on RDNA 4 `gfx1200`; author reported no frame-time win. |
| `#6234` (`[noinline]` RayQuery helpers) | `amdxc64` `ParseAddress` → device removed (`0x887A0020`) on RDNA 4. |
| `#6284`, `#1634`, `#6235` | Compile-speed or no measured FPS; `#1634` is a large `opt.rs` conflict with no GPU-time delta on the touched shader. |
| Opt-in `VSECO_SHADER_OPT` bits `HOIST` / `LICM` / extra `GUARDED` | Can raise VGPR pressure. Keep off the default mask unless an RGP A/B on a named shader shows a win. |
| `#5294` (`capped_base`) | Wine-heavy; tiny ALU save. Revisit only if RGP shows extra `s_min_u32` on a hot path. |

FidelityFX swapchain proxy (`#3624` / `VSECO_FSR_FG_PROXY`) **is in tree** (`Cache: NONE`). Unset defaults **on for AMD**. The swap chain is pinned to **3.1.x**; the generation is the newest the card has (**4.0.2** on an RX 9060 XT), but 3.1 on the RX 9070 line, whose XT was reported down as a 4.0 context was made on a 4.0 swap chain, and on Wine (`fsrfg::keeps_3_1`; `VSECO_FSR_FG_VERSION` names another). `fsrfg/card_tests.rs` measures a version against true middle frames, off the game: on an RX 9060 XT 3.1.6 was wrong at 8 to 10% of the pixels beside what moves, 4.0.2 at 1 to 2% in three frames of four (9% in the fourth), for up to 1 ms more of the card at 1080p. Hudless capture ring of 4 in `dlssfg::Pictures`. The F9 panel and the Vectra menu are prepared on the title thread (`overlay::prepare`) and composited in AMD's present callback so they show on real and generated frames. It does not change base FPS with FG off; measure FG by playing with FSR FG 2x, not `route: all`. Shadow crawl on cars/peds under 2x is the interpolator (geometry MVs, not a shader miss); 4.0.2 keeps the shadow in one piece where 3.1.6 doubles its edge. `VSECO_FSR_FG_PROXY=0` restores the layer's hand-driven generate-and-pace path.

Left for a later opt-in (not this cycle):

| Item | Why it waits |
| --- | --- |
| `VSECO_HEAP_DIRECT=1` | Not in tree. `written_sharded` was found faster on CPU-bound; default would stay off. |
| Sampler 16× by default (R5.3) | Visual GPU cost. Opt-in since 0.1.4: `visual_quality` above console raises the title's own anisotropic samplers to 16 (`sampler.rs` `anisotropy`), not comparison ones nor those compiled into a root signature. |

---

## Next shader work (compiler front, not runtime)

Further AMD GPU time is **per-shader**, not another bulk translator merge. Rank with RGP **Work duration** (not wall `Duration`), then ISA:

1. Compute dispatches at the VGPR cap with **scratch** (spill to memory) — occupancy is not the limiter when workgroup count is small.
2. Mesh/pixel pipelines in **wave64** with ~170 VGPRs and SGPR-to-VGPR `v_writelane_b32` in the prologue.
3. Confirm table-offset hoist (`#2805`) is a single `s_lshr` + fused `s_lshl2_add_u32`, not `(offset >> 5) << 2` in the hot prologue.
4. Watch root-signature SGPR pressure from `#3458` (each extra root SRV is 2 dwords). If hot shaders sit at ~100–105 SGPRs, promoting more views can spill the root table and lose the win.

Method: [RGP + `VSECO_CARD_TIMES`](benchmarking-and-profiling.md). Capture on a **steady** heavy frame; compare register/scratch/ISA, and use `route: all` + `play.log` for FPS. Do not A/B free-roam scenes or RGP captures taken under profiler memory overhead as absolute milliseconds.
