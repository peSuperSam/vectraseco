# Lowering Module Layout (`crates/vectraseco-shader/src/emit/lower.rs` + `lower/`)

`lower.rs` lowers structured GFX10 IR into DXIL bitcode (`lower()` and `Lower<'a>`). Blocks were moved out of the ~18,048-line file as pure code motion (`Cache: FULL`: every new file in `vectraseco_shader::sources()` changes the translator's key; the emitted DXIL is byte-identical). Seven method groups of `impl<'a> Lower<'a>` moved into child modules (each file reopens `impl<'a> Lower<'a>` and sees the private fields and items of `lower.rs` through `use super::*`); the rest of `impl` stays in `lower.rs`.

## Layout

| Module | Owns |
| --- | --- |
| `lower.rs` | `Lowered`, `Parts`, `Stop`, `lower()`, `Direct`, `Readers`, `Fixed`, `Walked`, `struct Lower<'a>`, the wave / LDS pre-analysis, the 16-bit layout, the rest of `impl<'a> Lower<'a>` (`new`, `run`, `inst`, `make`, `valu`, `dpp`, `valu_op`, `integer`, `compare`, `lane` and the flat / DS glue), `NEEDS` with `take_needs` / `need`, the five `#[path]` children (`intersect`, `rayquery`, `halves`, `perm`, `meshcounts`), and the `mod` / re-export lines for the files below. ~6,150 lines |
| `lower/host_caps.rs` | Host capabilities and lowering modes: `HOST_MAX_WAVE`, `HOST_IS_AMD`, `HOST_NVIDIA`, the `set_host_*` / `host_*` getters, `coherent_views_enabled`, `bvh_fences_enabled`, `heap_first_lane_*`, `host_float_bits` / `resolve_host_float_bits`, the user-zero rules, the thread-locals `CONSOLE_BRANCHES`, `LOCAL_WAVES`, `IDLE_LDS_READS`, `LOCAL_ANY`, `MADE`, `MEASURED`, `LANE_PAIRS`, `QUAD_MASK`, `LISTS`, `FORCED_WAVE32` with their `with_*` wrappers, `lane_reads`, `reads_mask_as_data`. In `sources()`. ~454 lines |
| `lower/tests.rs` | `f16_bits_rne_model`, `rcp_rounded_bits` and the test modules `rne_tests`, `rcp_tests`, `color_output_tests`, `int_image_load_tests`, `walked_tests`, `norm_quotient_tests`, `table_preshift_tests`. In `aux_sources()` and `AUX`. ~1,371 lines |
| `lower/image_buffer.rs` | `image`, `image_load_read_as_int`, `cube_direction`, `buffer_atomic`, `buffer` (`pub(super)`). In `sources()`. ~1,547 lines |
| `lower/export_loop.rs` | `export`, `emit_indices`, `unnamed_row`, `exit`, the loop-limit helpers, `edge`, `live_edges`, `fill_phis`, `fill_round`. In `sources()`. ~987 lines |
| `lower/wave_ds.rs` | `wave_base` through `lds_float_pick`: lane / thread ids, exchanges, guards, spans, quad reads, mesh prologue, `ds` and the LDS float helpers. In `sources()`. ~1,980 lines |
| `lower/mem_views.rs` | `inputs` through `mask_dword` and `smem` through `heap_slot`: stage inputs, memory loads, scalar memory, descriptor tables, heap slots. In `sources()`. ~2,972 lines |
| `lower/alu_helpers.rs` | `operand`, `f16_operand`, `fsrc`, `src`, the f16 / bfe / med3 / mul helpers, `boolean`, `lowered`, `atom`. In `sources()`. ~786 lines |
| `lower/wide_ops.rs` | `src64`, `f64_pair`, `f64_to_f32_bits`, `join64`, `split64`, the `half_*` readers and writers, `valu16`, `valu16_op`, `cvt_norm16`, `packed16`. In `sources()`. ~797 lines |
| `lower/sop_interp.rs` | `sop`, `add_sub_carry`, `scc_in`; `interp`, `per_vertex`, `interpolated`, `eval_channel`, `vertex_input`, `low_half`. In `sources()`. ~847 lines |

## Conventions (keep when adding code)

- **Every new production file under `lower/` is listed once in `vectraseco_shader::sources()`** (`lib.rs`, alphabetical). **A test-only file** (`#[cfg(test)]` then `mod x;` on consecutive lines in the parent) goes in `aux_sources()` **and** `AUX` (`tests/sources.rs`), and raises the count asserted in `emit/by_hash.rs` (`aux.len()`, 7 now).
- `lower.rs` re-exports `host_caps` items with the visibility they had before the move (`pub use`, `pub(crate) use`, `pub(super) use`; test-only ones under `#[cfg(test)]`), so `emit/mod.rs`, `alike.rs`, `by_hash.rs`, `shader.rs` and `buffer_tests.rs` keep their `lower::X` paths. Items only `lower.rs` uses are imported with a private `use host_caps::{...}`. Items re-exported as `pub(super)` are `pub(in crate::emit)` in `host_caps.rs` (a `pub(super)` there would reach only `lower`).
- `NEEDS` stays in `lower.rs` next to `take_needs` / `need`; it is the one thread-local of the old block that `host_caps.rs` does not own.
- `super::X` written for something in `emit` becomes `super::super::X` inside every `lower/*.rs` file moved from `lower.rs` (`on_wine`, `by_hash`, `loop_report`, `HostShader`).
- Methods moved into a child file are `pub(super)` so `lower.rs` and sibling files can still call them.
- **`core_reaches_scoped_only_at_known_sites` matches lines by file name** (`emit/lower.rs`). Blocks containing `alike::`, `own_bits::`, `rayquery::`, `counted::`, `plan::`, `self.synthetic(`, `.bvh(`, `self.indexed_read(`, `self.perm_constant(`, `self.perm_dynamic(`, `.pair_lanes(`, `dx_code(`, `Lower::new` / `run` / `inst` / `valu_op` / `integer` or `branch_regions` must stay in `lower.rs` unless `expected_refs` is changed with the owner's approval.
- The five `#[path]` children and `opt/guarded_facts.rs` are not touched by this split (`SCOPED` stays as is).

## Validation per step

1. `cargo check --workspace --features diagnostics`; `cargo check --workspace`, and both with `--tests`: same warnings as before
2. `cargo test --workspace --no-fail-fast`, with and without `--features diagnostics`: same pass / ignored counts and leaf names (two `vectraseco-core` logging tests already fail with diagnostics)
3. `git diff --stat`: only `lower.rs`, `lower/*`, `lib.rs` (and, for a test file, `tests/sources.rs` and `by_hash.rs`)
4. The moved block is diff-identical to the text before the step (apart from visibility and the `super::` depth)
5. Corpus proof: `VSECO_SHADER_REPLACE=0 VSECO_HOST_MAX_WAVE=32` and `=64`, `vectraseco translate --jobs 8 --validate --list <corpus>` with `VSECO_EMIT_DUMP` set: the hash of every emitted DXIL and the normalised `--list` text equal the baseline (0 bytes different)

## Where to look (find the file before reading)

| If you change... | Open |
| --- | --- |
| Host wave size, AMD / NVIDIA / Wine switches, `VSECO_*` lowering flags | `lower/host_caps.rs` |
| Image sampling / loads, typed and raw buffers, buffer atomics | `lower/image_buffer.rs` |
| Pixel / vertex / mesh exports, block exits, loop limits, phis | `lower/export_loop.rs` |
| Lane ids, wave exchanges, guards, quad reads, `ds_*`, LDS float min / max | `lower/wave_ds.rs` |
| Stage inputs, memory and scalar loads, descriptor tables, heap slots | `lower/mem_views.rs` |
| Operand reads, f16 / bit-field / min-max helpers, lane-mask atoms | `lower/alu_helpers.rs` |
| f64, half and packed-16 VALU | `lower/wide_ops.rs` |
| Scalar ALU (`s_*`), interpolation, barycentrics | `lower/sop_interp.rs` |
| Dispatch (`inst`, `make`), `valu`, `valu_op`, `integer`, `compare`, `new`, `run` | `lower.rs` (use `get_code_snippet`, never read the whole file) |
| Unit tests | `lower/tests.rs` |
