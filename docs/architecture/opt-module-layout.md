# Bitcode Opt Module Layout (`crates/vectraseco-shader/src/emit/bitcode/opt.rs` + `opt/`)

`opt.rs` runs the exact DXIL bitcode clean-up passes (`Module::optimise`). It was split conservatively from one ~12,048-line file into a parent plus sibling modules (`Cache: FULL`: every new file in `vectraseco_shader::sources()` changes the translator's key; pure code motion, the emitted DXIL is byte-identical). Keep new code in the module that owns the pass.

## Layout

| Module | Owns |
| --- | --- |
| `opt.rs` | The pass flags (`DEAD`..`ALL`), `Tree` / `dominates`, `Facts`, `mask`, `signed`, `resolve`, `map_operands`, `Effect` / `effect`, `may_end_lane`, and the `impl Module` core: `optimise`, `effects`, `reached`, `dominator_tree`; plus every `mod` line and the `use` lines that bring the siblings' names back into scope. ~469 lines |
| `opt/guarded_facts.rs` | Monotone guarded-demand `select` / `and` simplification (`GUARDED`); predates this split |
| `opt/simplify.rs` | `FloatNonNeg`, `ProofMemo`, `canonical_cmp`, `opposite`, `learn`, the float non-negativity proofs, the bitcast folds, `int_k` / `k`, `umin_args`, `is_undef`, `is_i1_not` and `simplify` (`FOLD`, `FACTS`). ~1,438 lines |
| `opt/zero_sign.rs` | `Module::drop_legacy_guards`: the zero tests of `v_mul_legacy_f32` that stand only for the sign of a zero no effect can tell, with the module-wide float facts and the backward walk it needs (`FOLD`; once, when the rounds have settled) |
| `opt/gvn.rs` | `UNIFORM_INDEX` / `NON_UNIFORM_INDEX`, `InstSet` and its key hashing, `heap_index_kinds` and `merge` (the CSE walk over the dominator tree). ~676 lines |
| `opt/hoist_licm.rs` | `HandleSig`, `NaturalLoop`, `LICM_CHEAP`, `is_speculatable_pure_call`, `class`, `hoist_handles`, `natural_loops`, `split_preheader`, `licm` (`HOIST`, `LICM`). ~941 lines |
| `opt/loads.rs` | `FixedFuncs`, `CoalesceHandle`, `stores_to_buffers`, `fixed_funcs`, `fixed_read`, `raw_buf_load_info`, `raw_load_mask`, `coalesce_handle_kind`, `decompose_raw_offset`, `coalesce_raw_loads` (`FIXED`, `LOADS`). ~461 lines |
| `opt/cfg.rs` | `Usage`, `UsageCall`, `factor_select_i1`, `prune`, `branch_on_plain_conditions`, `simplify_cfg`, `has_effect`, `drop_dead_insts`, `retype_float_phis`, `usage`, `drop_unused_tables`, `drop_unused_functions` (`DEAD`, `FOLD`). ~1,269 lines |
| `opt/tests.rs` | The former `mod tests` body (flattened), the `#[cfg(test)] impl Module` helpers (`bin_const_count`, `entry_table_base_stats`), `legacy_mul_fold_tests` and `hot_path_tests` (direct tests of `dominates`, `resolve`, `map_operands`, `mask` / `signed`, `effect`, `may_end_lane`, `has_effect`, `int_k` / `k`, `learn`). Registered in `aux_sources()` and `AUX`. ~7,250 lines |

## Conventions (keep when adding code)

- **Every new production file under `opt/` is listed once in `vectraseco_shader::sources()`** (`lib.rs`, alphabetical). **A test-only file** (`#[cfg(test)]` then `mod x;` on consecutive lines in the parent) goes in `aux_sources()` **and** `AUX` (`tests/sources.rs`), and raises the count asserted in `emit/by_hash.rs` (`aux.len()`).
- `Module::optimise`, `mod guarded_facts`, `Effect` / `effect` and `dominates` stay in `opt.rs`: they run the rounds and serve `guarded_facts.rs`, `bitcode.rs` and `pairs.rs`.
- A child sees the parent's private items through `use super::*;`; the parent and the siblings see a child's items only if they are `pub(super)`. Widen visibility only where the compiler asks. Names the tests use unqualified are imported in the parent under `#[cfg(test)]` (`InstSet`, `Lookup`, `inst_key_*`, `ProofMemo`, `opposite`); `canonical_cmp` is imported without it because `gvn.rs` uses it.
- Paths written `super::X` for something that lives in `bitcode` become `super::super::X` once the code sits in `opt/` (`Block` in `cfg.rs`).
- `opt::Usage` is not re-exported: nothing outside the module names the type.
- The test modules `legacy_mul_fold_tests` and `hot_path_tests` are children of `tests` now: their leaf names are unchanged, their full path gained `tests::`.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace`, and both again with `--tests`: no warnings beyond `test_fed`, `queued_bytes` and `test_upload` never used (test builds)
3. `cargo test --workspace --no-fail-fast`, with and without `--features diagnostics` (two `vectraseco-core` logging tests already fail with diagnostics): same pass / ignored counts and leaf names; `sources_holds_every_source_but_the_data_entries_once` and `core_reaches_scoped_only_at_known_sites` pass
4. `git diff --stat`: only `opt.rs`, `opt/*`, `lib.rs` (and, for a test file, `tests/sources.rs` and `by_hash.rs`)
5. The moved block is diff-identical to the text before the step (apart from `pub(super)` and the `super::` depth)
6. Corpus proof: `VSECO_SHADER_REPLACE=0 VSECO_HOST_MAX_WAVE=32` and `=64`, `vectraseco translate --jobs 8 --validate --list <corpus>` with `VSECO_EMIT_DUMP` set: the hash of every emitted DXIL and the normalised `--list` text equal those of the build before the first step (0 bytes different)
7. Offline gate for the hot paths: `--profile local` function names in the `.pdb` and the `.text` size before and after
