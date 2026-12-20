# RT Module Layout (`crates/vectraseco-gpu/src/rt.rs` + `rt/`)

`rt.rs` implements host D3D12 ray-tracing acceleration structures (`XboxBvhBuilder.dll` hooks) and triangle position copies. It was split from one ~6,916-line file into a parent plus sibling modules (`Cache: NONE`; pure code motion, no logic change). Keep new code in the module that owns the topic.

## Layout

| Module | Owns |
| --- | --- |
| `rt.rs` | `Structure`, `Kept`, `PostBuild`, `MAP`, `SLOTS`, `Live`, `Holds`, `Held`, slot constants/helpers (`SLOT_POOL`, `SLOT_INSTANCES`, `instances_view`, `is_positions_slot`), `pool_bytes`, `size_copied`, `released`, `structure`, `drop_unbuilt*`, and all `mod` / `use` / `pub(crate) use` lines. ~838 lines |
| `rt/pool.rs` | `Ready`, `Copies`, `make_ready`, `make_copies`, positions `Pool`/`Range`/`Runs`, `buffer` (`#[track_caller]`), atomic counters (`C`, `P`, `POS`, `TIER`), and `Refusal`. ~749 lines |
| `rt/memory.rs` | Prebuilt `Slab`/`Slabs`/`Lease`, title `Block`/`Blocks` (`block`, `freed`, `placed`, `window_opened`), and view-heap `Slots`/`Shown`/`SwapShown`/`Remake` (`show`, `heap_structures`, `walks_*`). ~938 lines |
| `rt/jobs.rs` | Builder hooks (`prebuild`, `built`, `rehydrated`, `copied`), `Job`, `Header`, `Described`, `describe`, `geometry`, `place_transforms`, and the `COPIES` thread-local. ~1,143 lines |
| `rt/build.rs` | `record_jobs`, `effective_build_flags`, `post_build`, `give_sizes`, instance arrays (`ARRAYS`, `instance_array`, `write_copies`), and barrier/signature helpers. ~1,210 lines |
| `rt/decode.rs` | Compute `Pass`/`RootShape`, embedded HLSL (`DECODE`, `POSITIONS`, `INSTANCES`, `TRIANGLES`, `COPY`), and diagnostics hit/position validation (`Made`, `Found`, `samples`, `find`, `intersect`). ~1,148 lines |
| `rt/report.rs` | Diagnostics periodic reporting (`positions_report`, `report`, `LAST`, `FAILURES_SEEN`). ~476 lines |
| `rt/tests.rs` | Unit tests (`unbuilt_rt_guard_defaults_to_radeon_only`, nested `indexed_table_tests` and `live_parts_tests`). ~526 lines |

## Conventions (keep when adding code)

- **`Structure`, `MAP`, `Live`, and `Holds` stay in `rt.rs`.** Submodules are descendants and access root types without widening outside `rt`.
- External `crate::rt::*` paths remain unchanged via `pub(crate) use` re-exports in `rt.rs` (`block`, `freed`, `window_opened`, `show`, `heap_structures`, `pool`, `counters`, `walks_bound`, `walks_unbuilt`, `built`, `copied`, `prebuild`, `rehydrated`, `Range`, `report`, and `POSITION_COUNTS_AT`).
- A private item that moved out and is used from another file is `pub(super)`; the parent imports it with `use <module>::{..}`. Names used only by tests are imported behind `#[cfg(test)]`, names used only by the diagnostics report behind `#[cfg(feature = "diagnostics")]`, and a name needed by both behind `#[cfg(any(test, feature = "diagnostics"))]` (two separate imports of one name would clash when both are on). Fields of `Ready`, `Copies`, `Range`, `Pool`, `Job`, `Geometry`, `Source`, `Made`, `Lease`, `Block`, `Blocks`, and `Slots` read from another file are `pub(super)` by hand.
- Code in `rt/*.rs` reaches the parent's items through `use super::*;`; a path that named `super::X` from a submodule of `rt` is `super::super::X`.
- Preserve `#[track_caller]` on `rt/pool.rs::buffer`.
- Keep `VSECO_RT_POSITIONS_MB` / `VSECO_DROP_UNBUILT_RT` (with `vectraseco_core::env::var` fallback) and `host_is_amd()` gating unchanged.
- `#[cfg(feature = "diagnostics")]` stays per-item on `report` and the diagnostics structs/counters.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace` (never `-p vectraseco-gpu` alone)
3. `cargo test -p vectraseco-gpu`: 698 pass, 42 ignored, same 740 test leaf names
4. `git diff --stat`: only `rt.rs` and `rt/*`
