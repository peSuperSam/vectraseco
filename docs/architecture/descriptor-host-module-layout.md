# Descriptor Host Module Layout (`crates/vectraseco-gpu/src/descriptor/host.rs` + `descriptor/host/`)

`descriptor/host.rs` implements the host descriptor heaps behind the title's shader-visible heaps (`HostHeap`), slot mirroring, view creation, null fallbacks, and draw-bind diagnostics. It was split from one ~6,270-line file into a parent plus sibling modules (`Cache: NONE`; pure code motion, no logic change). Keep new code in the module that owns the topic.

## Layout

| Module | Owns |
| --- | --- |
| `descriptor/host.rs` | `once!` / `once_debug!` macros, `HostHeap` and both `impl HostHeap` blocks, `By`, `is_texture_view`, `view_stride`/`view_kind`/`view_elements`, `probe_view_limit`, `title_end`, `near_heaps`, `device_removed`, the slot counters, `give_back`, `IN_HEAP_PASS`, `HeapPassWalk`, and all `mod` / `use` / `pub(crate) use` lines. ~2,176 lines |
| `descriptor/host/stripes.rs` | Striped per-slot lock layout (`Stripes`); predates this split. ~81 lines |
| `descriptor/host/drawstat.rs` | `#[cfg(feature = "diagnostics")]` per-thread draw/bind counters and the frame line. ~351 lines |
| `descriptor/host/nulls.rs` | `NULL_KIND_*`, `null_kind_for`, `null_for`, `null_for_retired`, `write_null`, `Channels`, and the null view/UAV builders. ~351 lines |
| `descriptor/host/memo.rs` | `VSECO_COPY_MEMO` (`copy_memo`), `CopyMemo`, `MemoScope`, `memo_scope`, `clear_list_memo`, `find_in_list` (`#[track_caller]`), and the `MEMO_LIST`/`COPY_MEMO` thread-locals. ~218 lines |
| `descriptor/host/buffer_checks.rs` | `srv_desc`, `uav_desc`, `buffer_range`, `buffer_extent`, `buffer_copy*`, `Kept`, `raw_window`, `Shifts`, `write_shift`, `shifts_line`, `buffer_*view_ok`, `buffer_format_support`, `buffer_null`, `refusal`, `typeless_as_float`. ~592 lines |
| `descriptor/host/make_view.rs` | `buffer_srv*`, `buffer_uav`, `NotFed`, `fed_bytes`, `in_texture`, `view_words`, `fits`, `twin_uav`, `make`, `make_event*`, `placed_texture*`, `TextureUse`/`TextureSide`, `texture_use`, and the inline `texture_check` module. ~1,197 lines |
| `descriptor/host/tests.rs` | Unit tests (`cfg(test)`). ~1,451 lines |

## Conventions (keep when adding code)

- **`once!` and `once_debug!` stay at the top of `descriptor/host.rs`, above every `mod` line.** `macro_rules!` is textually scoped: a submodule declared above the macro cannot call it.
- **`HostHeap` and both `impl HostHeap` blocks stay in `descriptor/host.rs`.** They touch nearly every private field and are the per-draw hot path (`raw_at`, `raw_uav_at`, `heap_view`, `dynamic`, `set_shift`, `shift_of`). `give_back` stays beside them (called by `HostHeap::release`).
- External `crate::descriptor::host::*` paths remain unchanged: `pub(crate) mod drawstat;` is declared in `host.rs`, and `buffer_null`, `buffer_range`, `buffer_copy*`, `Shifts`, `copy_memo`, `memo_scope`, `clear_list_memo`, `find_in_list`, `in_texture`, `view_words`, `placed_texture`, `texture_use`, `TextureUse`, `TextureSide`, and `texture_check` are `pub(crate) use` re-exports there.
- Items that `descriptor/stage.rs` reaches through `super::host::` (`null_for`, `null_for_retired`, `write_shift`, `shifts_line`, `make`, `fed_bytes`, `NotFed`) are `pub(in crate::descriptor)` in their module and `pub(super) use` in `host.rs`, which keeps their original reach and no more.
- A private item that moved out and is used from `host.rs` is `pub(super)`; the parent names it with `use <module>::{..}`. Names used only by tests are imported behind `#[cfg(test)]`, names used only by diagnostics behind `#[cfg(feature = "diagnostics")]`, and a name needed by both behind `#[cfg(any(test, feature = "diagnostics"))]` (two imports of one name would clash when both are on). Fields and methods of `CopyMemo` and `Shifts` read from another file are `pub(super)` by hand.
- Submodules that read parent items start with `use super::*;` (as in `rt/*.rs`); `memo.rs` and `drawstat.rs` need none.
- Preserve `#[track_caller]` on `memo::find_in_list` and the `#[cfg(feature = "diagnostics")]` gates on `drawstat`, `texture_check`, `shifts_line`, and `made_how`.
- Keep `VSECO_COPY_MEMO`, `VSECO_VIEW_HEAP`, `VSECO_DESCRIPTOR_STRIPES`, and `VSECO_PASS_ECHO` (with their `OLYPORT_*` and `LARP_*` fallbacks) resolving exactly as before.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace` (never `-p vectraseco-gpu` alone)
3. `cargo test -p vectraseco-gpu`: 698 pass, 42 ignored, same 740 test leaf names
4. `git diff --stat`: only `descriptor/host.rs` and `descriptor/host/*`
5. Offline gate (no in-game A/B): moved blocks diff-identical to the pre-split text, `--tests` build matrix warning-free, hot-path inlining proof.
