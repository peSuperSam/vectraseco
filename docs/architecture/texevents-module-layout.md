# Texevents Module Layout (`crates/vectraseco-gpu/src/texevents.rs` + `texevents/`)

`texevents.rs` implements the texture-event registry (`Registry`, `Hosted`), slot placement/linger/freed tracking, sharded detile uploads, title texture-object upload tracking, the integrity checks and counters, and mip streaming diagnostics (`mips`). It was split from one ~5,619-line file into a parent plus sibling modules (`Cache: NONE`; pure code motion, no logic change). Keep new code in the module that owns the topic.

## Layout

| Module | Owns |
| --- | --- |
| `texevents.rs` | Module doc, core constants (`BUFFER`, `BOUND`, `ARENA`, `OWN_UPLOAD`, `PLACEMENT`, `SHADER_READ`), `Hosted`, `Maker`, `Entry`, `Registry` (`REGISTRY`, `with_registry`), slot resolution (`drawn*`, `placed`, `lookup`, `Found`), holds/linger/freed (`Held`, `hold`, `linger*`, `Freed`, `freed*`, `handle_*`, `slots_showing_batch`, `upload_memory`, `release`, `ours`), and all `mod` / `use` / `pub use` / `pub(crate) use` lines. ~2,265 lines |
| `texevents/shape.rs` | `address`, `takes`, `Shape`, `Footprints`, `footprints`, `runs`, `placed_in`, `handle_shape`, `union`, `hash_runs`, `unaligned_blocks`, `SHAPES`, `shape`, `make_shape`. ~336 lines |
| `texevents/upload.rs` | `Pending`, `Late`, `Bytes`, `read_late`, `texevent_threads_for` (`VSECO_TEXEVENT_THREADS`), `texevent_shard_for`, `send_late`, `Arena`, `Queue`, `Want`, `Made`, `Cut`, `make_upload`, `upload_then`, `QUEUE`, `with_queue`, `EVENT`, the `READ` thread-local, `Reader`, `with_runs`, `not_there`, `complete_from`. ~566 lines |
| `texevents/objects.rs` | `VideoSkip`, `video_skipped`, `video_written`, `unlocking`, `ObjectUpload`, `Fill`, `Filled`, `Fed`, `Open`, `Objects` (`OBJECTS`, `with_objects`), `Seen`, `object_*`, `lock_written`, `feed*`, `stated`, `video_plane`, `serves`, `fed_check`, `take_objects`, `Upload`, `Drained`, `take`, and one `thread_local!`. ~1,122 lines |
| `texevents/shown.rs` | The filter of the slots that already show a placement's texture (`Filter`, `Claim`, `Counted`) |
| `texevents/reuse.rs` | Diagnostics only: textures made whose description was let go shortly before |
| `texevents/doubt.rs` | `shader_read`, `check_on`, `check`, `Doubt`/`Doubts`, `follow`, `settle`, the inline `at` counters module, `add`, `nulled`, `nulled_naming`, `report`. ~830 lines |
| `texevents/mips.rs` | `#[cfg(feature = "diagnostics")]` mip streaming telemetry (`Globals`, `hooked`, `asked`, `queued`, `eligible`, `swapped`, `lowered`, `expiring`, `released`, `record_made`, `band_set`, `frame`, `report`) and its `EXPIRING` thread-local. ~500 lines |
| `texevents/tests.rs` | Unit tests (`cfg(test)`), including the characterization tests for `takes`, `take`, `take_objects`, `object_told` and `serves`. ~89 lines |

## Conventions (keep when adding code)

- **`Registry`, `Hosted`, and the `placed` / `hold` / `linger` / `Freed` lifecycle stay in `texevents.rs`.** They interleave the `REGISTRY`, `HELD`, `LINGER` and `FREED` mutexes on the per-draw and per-drain paths; splitting them would open dozens of private fields.
- `pub mod mips;` stays declared in `texevents.rs` (behind `#[cfg(feature = "diagnostics")]`): `apps/vectraseco` reaches `vectraseco_hle::texevents::mips::*`, which re-exports `vectraseco_gpu::texevents`.
- External `crate::texevents::*` paths remain unchanged. The parent re-exports `pub use objects::{VideoSkip, unlocking, video_skipped, video_written}`, `pub(crate) use shape::{Shape, handle_shape, placed_in, takes}`, `pub(crate) use doubt::{nulled, shader_read}` (and `nulled_naming`, `report` with diagnostics), and `pub(crate) use objects::{Drained, ObjectUpload, object_created, object_made, object_mapped, object_released, object_told, object_unmapped, take, take_objects}` (plus `seen` and `serves` with diagnostics: both exist only in diagnostics builds).
- A private item that moved out and is used by the parent or a sibling is `pub(super)` in its module. The counters of `doubt::at` are `pub(in crate::texevents)` (a `pub(super)` there would reach only `doubt.rs`) and are re-exported with `pub(super) use at::*;`. Fields of `Shape`, `Footprints`, `Queue`, `Pending`, `Late`, `Objects`, `Seen` that the parent reads are `pub(super)` by hand.
- The parent names what it needs with `use <module>::{..}` / `use <module>::*;`; `use objects::*;` is `#[cfg(feature = "diagnostics")]` because only the diagnostics build reads those items outside the explicit re-exports. Siblings start with `use super::*;` (as in `rt/*.rs`).
- `serves`, `seen` and `fed_check` are diagnostics-only and keep their `#[cfg(feature = "diagnostics")]`; keep `#[inline]` on `doubt::add`.
- Keep the `VSECO_TEXEVENT_THREADS` lookup through `vectraseco_core::env::var` unchanged in `upload.rs`.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace` (never `-p vectraseco-gpu` alone), and both again with `--tests`: no warnings beyond the three that predate the split (`test_fed`, `queued_bytes`, `test_upload` never used, in test builds)
3. `cargo test -p vectraseco-gpu`: 703 pass, 42 ignored, 745 test leaf names (the 740 of the pre-split baseline plus the 5 characterization tests)
4. `git diff --stat`: only `texevents.rs` and `texevents/*`
5. Offline gate (no in-game A/B): moved blocks diff-identical to the pre-split text, `--tests` build matrix warning-free, hot-path inlining proof.
