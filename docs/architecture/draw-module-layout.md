# Draw Module Layout (`crates/vectraseco-gpu/src/draw.rs` + `draw/`)

`draw.rs` records the host draw, dispatch and root state of a title command list (`State`). It was split from one ~10,700-line file into a parent plus sibling modules (`Cache: NONE`; pure code motion, no logic change). Keep new code in the module that owns the topic.

## Layout

| Module | Owns |
| --- | --- |
| `draw.rs` | `State` (fields untouched), `Memo`, `Scratch`, `UploadBlock`, `HeldResource`, the draw/dispatch/`execute_indirect` entry points, `clear`/`set_again`, and the long list builders (`table_lists`, `stage_lists`, `stand`, `list_entry`). ~5,180 lines |
| `draw/bind.rs` | `State::bind`: brings the host list up to date for a draw or dispatch |
| `draw/roots.rs` | Root arguments a title sets and the root views/constants a draw reads: `set_heaps`, `set_table_noted`, `set_view`, `set_constants`, direct-constant helpers |
| `draw/viewport.rs` | Viewports, scissors, blend factor, stencil reference, depth bounds, topology |
| `draw/heap.rs` | Heap picks (`Picks`, `Picked`, `Span`, `HEAP_PICKS`, `forget_heap`) and the diagnostic UAV view tracking (`Views`, `ViewKey`, `Bound`) |
| `draw/heap/watches.rs` | The heap pass's watched memory ranges (`Watches`) and which of them a pass's changes meet |
| `draw/diag.rs` | Diagnostics: `record_*`, `cells_*`, `draw_bytes`, `bytes_of`, `op_text`, `where_text`, `placements`, `trace`, `resolved_check`, `program_text` |
| `draw/report.rs` | Counters and diagnostics reports (draws, dispatches, drops, quad sample mask, heap pass, split reports) |
| `draw/tests.rs`, `draw/tests/*.rs` | Unit tests of the above (e.g. `picks_tests`, `slot_table_tests`, `lasts_mask_tests`) |

## Conventions (keep when adding code)

- **`State` fields stay private in `draw.rs`.** Submodules are descendants, so they already see them; do not widen field visibility.
- An item that leaves `draw.rs` and is used outside its new file is `pub(super)`. An item with callers outside `draw` is `pub(crate)` plus `pub(crate) use` in `draw.rs` (e.g. `forget_heap`, called from `descriptor.rs`).
- Fields of a moved type read from another file are `pub(super)` on those fields only (e.g. `Picks::slots`, `Span::from`).
- `#[cfg(feature = "diagnostics")]` / `#[cfg(not(...))]` stay on each item. `mod diag;` carries no cfg because `program_text` exists only in non-diagnostics builds; `diag.rs` items are imported into `draw.rs` under the cfg.
- `CELLS_READ` is the diagnostics thread-local and lives in `diag.rs`; `resolved_check::compare` is `pub(in crate::draw)`.
- Tests reach items that left `draw.rs` via `super::super::<module>::...`.
- `once!` sits at the top of `draw.rs`, above the `mod` lines.

## Performance note

`release`, `diag` and `tracy` profiles use thin LTO with default codegen units, and rustc splits codegen units per module. Moving a small hot function (`cache_*`, `set_*`, `Sent::set`, `root_view`, `view_bias`, `host_word`) can change inlining. After steps 1-5 an A/B of `release` with `route: all` showed no regression (34.38 → 35.16 FPS, 1% low 17.26 → 18.08). Steps `heap` and `diag` were not A/B-measured separately; `diag` is cold code. If a regression shows up, revert first and add `#[inline]` in a separate commit.

## Not split yet

The list builders in `draw.rs` (`stage_lists`, `stand`, `list_entry`, `repeat_checked`, `readable`; ~2,300 lines) were planned as `draw/lists.rs` in two commits. Do a throwaway move plus `cargo check` in both profiles first: those bodies were never read in full, and any edit beyond visibility and `use` means revert. `Memo::find` and the `diag` helpers are already `pub(super)` for it.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace` (never `-p vectraseco-gpu` alone: it fails on baseline because `prepare.rs` needs the `host` feature that only workspace unification enables)
3. `cargo test -p vectraseco-gpu`: 698 pass, 42 ignored, same test leaf names
4. `git diff --stat`: only `draw.rs` and `draw/*`
