# Mouse Module Layout (`crates/vectraseco-hle/src/modules/gameinput/mouse.rs` + `mouse/`)

`mouse.rs` implements PC Mouse & Keyboard emulation (`ControlsMode`, `LiveStore`/`controls.ini`, `Profile`, Raw Input capture, `handle_window_message`, `LookFilter`, `DragSticks` and `mnk_pad`). Only the unit tests (~39% of the original ~6,008-line file) were extracted (`Cache: NONE`; pure code motion, no logic change). The production code stays in one file: it shares ~35 global atomics plus `STORE`, `LOOK_FILTER`, `DRAG` and `THREAD_HIDDEN_BY_HWND` across config, capture and `mnk_pad`.

## Layout

| Module | Owns |
| --- | --- |
| `mouse.rs` | All production MnK code: `ControlsMode`, `AutoCenterMode`, the global atomics, `CONTROLS`, `Bindings`/`LiveStore`/`Profile`, the `os_*` Win32 bridges and the `#[cfg(all(windows, test))]` OS mocks beside them (`MockOsOp`, `MockOsState`, `MOCK_OS`, `with_mock_os`), `set_capture`, `handle_window_message`, `LookFilter`, `DragSticks`, `mnk_pad`, plus `#[cfg(test)] mod tests;` and the `isolate_store_for_test` re-export. ~3,653 lines |
| `mouse/tests.rs` | `MOUSE_TEST_LOCK`, `StoreTestGuard`, `isolate_store_for_test`, all unit tests (INI, presets, profiles, bindings, driving, flight, drag, `controls_candidates`) and the Windows capture tests with `MockOsGuard` / `CaptureStateReset`. 78 test leaf names, unchanged by the split. ~2,357 lines |

## Conventions (keep when adding code)

- **Keep the production MnK code in `mouse.rs`** until an active MnK cycle justifies a split. The natural cut then is `mouse/config.rs` (INI, `LiveStore`, profiles) and `mouse/capture.rs` (Raw Input, cursor, `handle_window_message`); it needs `pub(super)` on dozens of atomics.
- The OS mocks stay in `mouse.rs`: the `os_*` bridges branch on `#[cfg(test)]` into them, and `tests.rs` (a child) sees them as private parent items.
- `#[cfg(test)] pub(crate) use tests::isolate_store_for_test;` stays in `mouse.rs` for `settings/extra.rs` (`mouse::isolate_store_for_test`). `StoreTestGuard` is not re-exported: nobody outside names it.
- `tests.rs` is the former `mod tests { .. }` body, so test paths stay `mouse::tests::<name>`. Do not wrap it in another `mod tests`.
- `include_str!` paths in `tests.rs` are relative to `mouse/` (one level deeper than `mouse.rs`).
- Keep the `VSECO_*` lookups (and `VSECO_CONTROLS_INI` through `vectraseco_core::config::env_path`) unchanged.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace`, and both again with `--tests`: no warnings beyond the three that predate the split (`test_fed`, `queued_bytes`, `test_upload` never used, in test builds)
3. `cargo test --workspace` (use `--no-fail-fast` with `--features diagnostics`: two `vectraseco-core` logging tests already fail there). `cargo test -p vectraseco-hle` alone does not compile, since `vectraseco_shader::emit::host` needs a feature only the workspace build enables. Same pass/ignored counts and test leaf names as before.
4. `git diff --stat`: only `mouse.rs` and `mouse/*`
5. Offline gate (no in-game A/B): moved block diff-identical to the pre-split text, `--tests` build matrix warning-free.
