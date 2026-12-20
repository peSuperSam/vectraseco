# Host Module Layout (`crates/vectraseco-gpu/src/host.rs` + `host/`)

`host.rs` holds the host GPU device state (`Host`), the host command list (`HostList`) and the glue between them. It was split from one ~23,400-line file into a parent plus sibling modules (`Cache: NONE`; pure code motion, no logic change). Keep new code in the module that owns the topic.

## Layout

| Module | Owns |
| --- | --- |
| `host.rs` | `Host` and `HostList` struct definitions, the clock/id helpers (`now_ms`, `tick`, `moment`, `fresh_id`, `long_ago`), host RAM floor checks, the `HOST` cell (`host()`, `host_if_initialized`), early buffers, `transition`, `try_enter_sweep`/`SweepGuard`, buffer dedup helpers, and every `mod` line. ~2,800 lines |
| `host/device.rs` | Device creation and capability checks: required shader caps, ray-query/ray-tracing tier, mesh shaders, barycentrics, adapter pick helpers |
| `host/alloc.rs` | Card memory allocation (`impl Host`) |
| `host/memio.rs` | Title/host memory reads and writes (`read*`, `write_mapped`, `copy_mapped`, `NtWriteVirtualMemory`, `on_wine`) |
| `host/diag.rs` | D3D12 debug layer / GBV switches, `Gone` (device-removed reporting), buffer/texture notes, shown-window watch |
| `host/meter.rs` | Frame meter (`Meter`, `Headline`, `Plots`), card clock (`CardClock`) and presents-ahead accounting |
| `host/present.rs` | `Presenter`, back-buffer transitions, `impl Host` present paths |
| `host/window.rs` | Swap chain format/flags, client size and DPI, window liveness, borderless/windowed state |
| `host/planes.rs` | Plane passes (`PlanePass`, `PlanePipeline`, `record_plane_pass`, `record_twin_copy`) |
| `host/retire.rs` | Retirement: registering/idle-retire gates, `SubmitWindow`, `Retired`, the COM reaper |
| `host/scratch.rs` | Scratch buffers and chunk pools (`Scratch`, `Counted`, `Spare`, `CardConstPool`) |
| `host/card_compare.rs` | Card compare/fetch work: `CardWork`, `CardPlan`, `CardRange`, inflight fetch slots, compare/fetch root signatures |
| `host/deferred.rs` | Deferred list execution: `Step`, `Deferred`, `Reuse`, `SentObjects`, `FastMap`/`FastSet`, `HostList::run_deferred` |
| `host/copies.rs` | Title copy handling: `Small`/`CopyList`, `CopyClass`/`CopyUp`/`CopyRef`, `Spans`, `copy_runs`, and the copy `impl Host` (`small_list` … `card_sent`) |
| `host/copy_stream.rs` | Streams a single run directly when the input already proves its order and disjointness |
| `host/list.rs` | `impl HostList` and its `Drop`, plus `Repeat`, `Named`, `legal_for`, `use_class` (the `HostList` struct stays in `host.rs`) |
| `host/flights.rs` | Card flight state: `late`, `FetchMark`, `Flight`, `Sent`, `Declared`/`Closed`, card order planning, `late_signal`, release ranges, settle helpers |
| `host/relay.rs` | Relay worker and card waits: `relay_wait`, `RelayFetch`, `relay_worker`, `relay_hand_back`, `late_line`, `wait_long`, `wait_card` |
| `host/card_exec.rs` | Card execution methods (`impl Host`, `card_ready` … `card_back`) |
| `host/sendprep.rs` | Group-wise submission pipelining (split of a large title submission at safe closed prefixes); predates this split |
| `host/tests.rs`, `host/tests/{execution,tail,unit}.rs` | Unit tests of the host (cfg(test)) |
| `host/compare_landing_tests.rs`, `host/wait_test_support.rs`, `host/pix_test_support.rs` | Test-only support (`compare_landing_tests` is mounted by `#[path]` from `host.rs`) |

## Conventions (keep when adding code)

- **`Host` and `HostList` fields stay in `host.rs`.** Submodules are descendants, so they already see private fields; do not widen field visibility.
- A private method or field that moved out and is used from another file becomes `pub(super)`. An item with callers outside `host` is `pub(crate)` plus `pub(crate) use` in `host.rs`.
- A re-export used only by tests is `#[cfg(test)]`; one used only with diagnostics is `#[cfg(feature = "diagnostics")]` (check both profiles). Do not leave an unused `use module::*;` (it warns).
- `thread_local!` items and tuple fields (`Retired(pub(super) ..)`, `Spans.0`) are not covered by a blanket visibility pass: set `pub(super)` by hand.
- When a cut range touches a neighbouring `mod`/`#[path]` declaration (as `compare_landing_tests` did), check the moved block for `mod ` before committing.
- Tests that depend on the file name (`Location::caller`) must be checked after a move.

## Performance note

`release`, `diag` and `tracy` profiles use thin LTO with default codegen units, and rustc splits codegen units per module, so moving a small hot function can change inlining. An A/B of `release` with `route: all` (D3D12 debug off) showed no regression outside historical noise: new 35.29 FPS / median 27.647 ms / 1% low 17.50 against baseline `c196dae` 36.65 / 26.685 / 18.20; a later run on the final commit gave 36.49 / 26.881 / 18.50. If a regression shows up, revert the step first and add `#[inline]` in a separate commit.

## Not done

`host/submit.rs` (former optional step 18) was not extracted; whatever it would have covered stays in `host.rs`. Decide separately if it is worth it.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace` (never `-p vectraseco-gpu` alone: it fails on baseline because `prepare.rs` needs the `host` feature that only workspace unification enables)
3. `cargo test -p vectraseco-gpu`: 698 pass, 42 ignored, same 740 test leaf names
4. `git diff --stat`: only `host.rs` and `host/*`
