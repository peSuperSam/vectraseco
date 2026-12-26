# AGENTS.md — Engineering Rules for VectraSeco

VectraSeco is an independent Rust compatibility layer, focused on performance (GPL-3.0-or-later; origins in `NOTICE.md`). Keep every change focused, verified, and reversible.

---

## 1. Build, Test & Verification Commands

Run only the checks relevant to your edit, then run full regression checks before finishing. Report **only** commands actually executed after the final edit.

- **Workspace typecheck (diagnostics):** `cargo check --workspace --features diagnostics`
- **Workspace tests:** `cargo test --workspace` (or targeted crate tests while iterating)
- **Local optimized build (AMD/Ryzen):** `RUSTFLAGS="-C target-cpu=znver3" cargo build --profile local -p vectraseco`
- **Shader corpus A/B:** `vectraseco translate --jobs 8 <game_dir>` (check emitted DXIL count, replacements, `--validate` on sample shaders, and both `wave32` and `wave64` paths)
- **D3D12 validation:** `VSECO_D3D12_DEBUG=1` and `VSECO_D3D12_DRED=1` (required when editing resource bindings, barriers, RTs, or PSO creation)
- **Lints:** `cargo clippy --workspace -- -D warnings` (CI refuses warnings)
- **Launcher interface:** `npm --prefix apps/vectraseco-launcher/ui run typecheck`

---

## 2. Code Navigation (`codebase-memory-mcp`)

`codebase-memory-mcp.exe` (at repo root, gitignored) powers structural code search. **Query the graph before opening large files** (`emit/lower.rs`, `emit/bitcode/opt.rs`, `draw.rs`, `pipeline/make.rs`, `pipeline/host.rs`):

- `get_architecture` / `get_file_outline` — map symbols and line ranges
- `search_graph` / `search_code` — locate call sites and definitions
- `trace_path` — caller/callee impact analysis
- `index_repository` — refresh the graph after major module renames or structural refactors

---

## 3. Hard Invariants & Boundaries

### Always
- **PSO blob scoping (PR #376 in `blobs.rs`):** Preserve native Windows per-adapter, per-driver, and per-PIX scoping. `legacy_windows_blobs_are_ignored_and_incomplete_identity_reuses_only_memory` must pass.
- **Shader cache source tracking (`vectraseco-shader`):** Register any new source module under `crates/vectraseco-shader/src/` (outside `emit/by_hash/*.rs` and `emit/sites/table.rs`) in `vectraseco_shader::sources()` (`crates/vectraseco-shader/src/lib.rs`) so stale DXIL translations are never silently reused.
- **Env-var compatibility (`VSECO_*`, then the older prefixes):** Resolve new or renamed switches via `VSECO_*` first, falling back to the older prefixes, in the order of `crates/vectraseco-core/src/env.rs`, through the centralized helpers in `vectraseco-core` (`switch`, `config`) and `vectraseco-shader`. Ensure any translator switch hashed by `shader_cache.rs` resolves identically for all three prefixes in the cache key.
- **Platform gating:** Gate AMD-only (`is_amd()`) and Wine/Linux-only (`on_wine()`) workarounds cleanly so Windows NVIDIA behavior is never silently broken.
- **Repo file integrity:** Keep all `locales/*.json` as valid UTF-8 JSON.

### Never
- **Never** run `cargo fmt --all` or format untouched sections of legacy files; format only touched lines and verify `git diff --stat` has zero unrelated churn.
- **Never** commit binaries (`.exe`, `.dll`, `.pdb`, `.zip`), `codebase-memory-mcp.exe`, game dumps, proprietary SDKs, or trademarked game assets/titles.
- **Never** add permanent env-var sprawl without a clear plan to promote to default or remove.
- **Never** stack workarounds on top of a confirmed regression — revert first.

---

## 4. A/B Evidence Standards (Shader / GPU / Perf)

Every shader, GPU, or performance change must include:
- **Cache classification:** Explicitly tag the change as `Cache: NONE` (no DXIL/root-signature/cache-key impact) vs `Cache: PARTIAL` / `Cache: FULL` (touches `crates/vectraseco-shader/`, `shaders/`, `shader_cache.rs`, or `blobs.rs` keys).
- **Runtime performance proof (when targeting CPU/GPU bottlenecks):** Compare identical benchmark routes (`route: all`) reporting `avg FPS`, `median ms`, `1% low`, `p99 ms`, `gpu_busy`, draw count, and RGP/Tracy captures.

---

## 5. Documentation & Root Plan Hygiene

Read relevant docs before editing a subsystem (progressive disclosure):
- `docs/architecture/` — `overview.md`, `launcher.md`, `settings-menu.md`, `shader-translator.md`, `gpu-bindings-and-pso.md`, `caching-and-hashing.md`, `benchmarking-and-profiling.md`
- `docs/guides/` — User quickstart, `VSECO_*` env vars, controls, frame generation, and crash troubleshooting

**Root `.md` plans are temporary execution inputs, not permanent docs.** Once a root plan is implemented, delete the `.md` from the repository root and fold what shipped into the matching page under `docs/` (e.g., launcher work → `docs/architecture/launcher.md`).

---

## 6. Workflow & Definition of Done

Run work in closed cycles (**Implement → Test → Validate → Refine**) isolated to **one front per cycle**:
1. Architecture, planning, code mapping (`codebase-memory-mcp`), and docs (`AGENTS.md`, `docs/`).
2. Runtime, command submission, and auxiliary tools.
3. Shader compiler/optimizer and invariant/concurrency audits.

If a task requires crossing fronts or introducing a new env var, stop and ask before proceeding. Keep one focused change per commit so `git bisect` stays clean.

**Every final report must include:**
- Cache impact tag (`Cache: NONE`, `PARTIAL`, or `FULL`).
- Exact build, test, and validation commands executed after the final edit.
- Confirmation that `git diff --stat` contains zero unrelated formatting or binary churn.