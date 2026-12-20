# Shadow Module Layout (`crates/vectraseco-gpu/src/shadow.rs` + `shadow/`)

`shadow.rs` manages the host copies of title buffers (`Shadow`), the `BUFFERS` registry, write-watch refreshes, GPU write copy-backs and the lookup/window fallbacks. It was split conservatively from one ~6,217-line file into a parent plus sibling modules (`Cache: NONE`; pure code motion, no logic change). Keep new code in the module that owns the topic.

## Layout

| Module | Owns |
| --- | --- |
| `shadow.rs` | `Shadow` and its `impl` (everything but the card methods), `Drop for Shadow`, the diagnostics `placement`, `Lines`, `Pending`, `Flights`, `merge_piece` / `store_runs` / `take_stored` / `outside`, `SMALL`, `MERGE_SETTLES`, `MAPPED*`, `RACE`, `window_mapped_for`, the live counters, `let_go_idle*`, `memory*`, `Entry` / `BUFFERS` / `Found` / `KEPT_ANSWERS`, `insert_entry`, `unregister*`, `find` / `found` / `lookup` / `missed` / `loose` (the six `#[track_caller]` entry points), `in_null_page`, `zeros*`, `view_extent`, `near`, the `padded_report` wrapper, plus every `mod` / re-export line. ~3,804 lines |
| `shadow/cold_skip.rs` | Cold-chunk journal verification; predates this split |
| `shadow/workers.rs` | The snapshot pool (`POOL`, `pooled`, `give_back`), `first_difference` / `last_difference`, `Workers`, `WideBatch`, the `WIDE_BEHIND` thread-local, `wide` / `wide_run`, `take_snapshots`, `find_all` / `find_pieces`, `back_line`, `merged_stats`, the diagnostics counters, and the AVX2 / scalar `changed_runs`. ~725 lines |
| `shadow/uploads.rs` | `Registered`, `register*`, `meets_registered`, `insert`, `let_go_object`, `object_written`, `taken_written`, `readback_written`, `let_go_taken`, `Upload`, `OwnedSend`, `Sends`, `OWNED_SENDS`, `OWNED_UPLOADS`, `trim_uploads`, `first_sends`, `owned_upload*`, `owned_sends*`. ~521 lines |
| `shadow/card.rs` | `Card`, `CARD_LEAST` / `CARD_MOST` / `CARD_BYTES` / `CARDED` / `CARD_STATS`, `card_stats`, `card_hash_bytes`, `card_for`, `card_dirty`, `joined`, `CardSpan`, `card_span_of`, `card_piece_of`, `PREPARED` / `preparing`, `RELAY_FETCHED` / `relay_fetched`, and the `impl Shadow` methods `carded`, `card_changed`, `card_sides`, `card_make_before`, `card_span`, `card_run`, `card_piece`, `opening`, `card_merge`, `card_merge_relay`. Four stretches of the original file, joined. ~472 lines |
| `shadow/padded.rs` | The `#[cfg(feature = "diagnostics")]` padded-buffer view tracking (`padded::seen`, `window_made`, `report`). The module's body only; `padded_report` stays in `shadow.rs` and calls `padded::report`. ~136 lines |
| `shadow/tests.rs` | The former `mod tests` body, then `window_reach_tests`, `grid_start_tests`, `retire_tests`, `idle_sweep_tests`, and the characterization modules for the workers, uploads and card helpers. ~849 lines |

## Conventions (keep when adding code)

- **`Shadow`, `BUFFERS`, `Entry`, `Found`, `KEPT_ANSWERS` and the six `#[track_caller]` functions stay in `shadow.rs`**, so `Location::caller()` resolves as before and the private fields of `Shadow` stay private to `shadow` and its children.
- Do not split `SMALL`, `MERGE_SETTLES`, `MAPPED*`, `RACE`, `merge_piece`, `store_runs`, `take_stored` or `outside` out of `shadow.rs`: they serve the windows, the snapshots and `copy_back_with`, not only the card.
- A child sees the parent's private items through `use super::*;`; the parent sees a child's items only if they are `pub(super)`. Widen visibility only where the compiler asks (`cargo check --workspace`, with and without `--features diagnostics`, and with `--tests`). `use workers::*;` / `use uploads::*;` / `use card::*;` in the parent bring those items back into scope.
- External `crate::shadow::*` paths are unchanged: `shadow.rs` re-exports with `pub(crate) use`, only what something outside `shadow` names. The diagnostics-only names (`wide_stats`, `gaps_stats`, `snap_stats`, `OWNED_UPLOADS`) carry `#[cfg(feature = "diagnostics")]` on the re-export too.
- The card methods live in a second `impl Shadow` in `card.rs`; `carded` and `card_changed` are on the copy and refresh path: re-check inlining (below) when touching them.
- `tests.rs` opens with `use super::*;` and keeps the test modules as they were; the former `mod tests` body is flattened into the file, so test leaf names are unchanged.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace`, and both again with `--tests`: no warnings beyond the three that predate the split (`test_fed`, `queued_bytes`, `test_upload` never used, in test builds)
3. `cargo test --workspace --no-fail-fast`, with and without `--features diagnostics` (two `vectraseco-core` logging tests already fail with diagnostics). `-p vectraseco-gpu` alone does not compile. Same pass/ignored counts and test leaf names as before the step.
4. `git diff --stat`: only `shadow.rs` and `shadow/*`
5. Offline gate (no in-game A/B): moved block diff-identical to the pre-split text (apart from `pub(super)`), the warning matrix unchanged, and, after the hot-path steps (`workers`, `uploads`, `card`), the `--profile local` build compared before and after: function symbols in the `.pdb` and the `.text` size.
