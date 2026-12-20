# Pipeline Make Module Layout (`crates/vectraseco-gpu/src/pipeline/make.rs` + `make/`)

`pipeline/make.rs` manages background host pipeline creation (`Pending`), worker scheduling, commit-headroom residency guards, compiler crash recovery, and the menu/world-load hold. It was split from one ~5,210-line file into a parent plus sibling modules (`Cache: NONE`; pure code motion, no logic change). Keep new code in the module that owns the topic.

## Layout

| Module | Owns |
| --- | --- |
| `pipeline/make.rs` | `Pending`, `Described`, key hashing (`key_of*`), `DONE` (`Condvar`), `ready`, `waiting`, `wait_for`, `wait`, `wait_budgeted`, `run_with_frame_budget`, `wait_lasting`, `until_made`, `claim`, `make_here`, `making_now`, `feeder`, `shared`, `queue`, `created`, and all `mod` / re-export lines. ~1,475 lines |
| `pipeline/make/commit.rs` | Graphics pipeline residency (`configure_graphics_pipeline_residency`), commit-headroom guard, `SystemCommit`, `PageFile`, and `page_file_growth`. ~518 lines |
| `pipeline/make/guard.rs` | `leave_out`, `warm-bad.txt` (`BAD_KEYS`), `Compile` / `amdxc64` crash guard (`WORKER_SLOT`/`COMPILING` thread-locals), `watch`, `lost`, and `preload_done`. ~614 lines |
| `pipeline/make/workers.rs` | `Queue`, `QUEUE`/`AVAILABLE`, `start`, `next`, `worker_count`, `memory_cap`, thread priority boost (`BOOSTED`/`PRIORITY_LOCKS`), `Making`, `spawn_worker_slot`, and `say_drained`. ~735 lines |
| `pipeline/make/hold.rs` | `WORLD_LOAD_*`, `render_phases_hooked`, `listed`, `quad_prewarm`, `HOLD`, `holding_input`, `wait_until_all_made`, `progress`, and `progress_panel`. ~444 lines |
| `pipeline/make/tests.rs` | Unit tests (`tests` and nested `leave_out_tests`). ~1,477 lines |

## Conventions (keep when adding code)

- **`Pending`, `DONE`, `ready`, and `wait_for` stay in `pipeline/make.rs`.** Submodules are descendants and access `Pending` fields without widening outside `make`.
- Preserve `pub` / `pub(crate)` re-exports in `pipeline/make.rs` (`configure_graphics_pipeline_residency`, `holding_input`, `wait_until_all_made`, `render_phases_hooked`).
- A private item that moved out and is used from another file is `pub(super)`; the parent imports it with `use <module>::{..}` (test-only names behind `#[cfg(test)]`). `thread_local!` items (`WORKER_SLOT`) and `Queue`/`SystemCommit`/`PageFile` fields used across files are `pub(super)` by hand.
- Code that moved into a submodule reaches siblings of `make` as `super::super::` (`blobs`, `created`, `manifest`, `samplers`).
- Keep `VSECO_*` env var lookups via `vectraseco_core::env::var*`, AMD workarounds (`is_amd()`), and Wine stack handling (`on_wine()`) unchanged.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace` (never `-p vectraseco-gpu` alone)
3. `cargo test -p vectraseco-gpu`: 698 pass, 42 ignored, same 740 test leaf names
4. `git diff --stat`: only `pipeline/make.rs` and `pipeline/make/*`
