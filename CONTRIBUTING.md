# Contributing to VectraSeco

Please read **[AGENTS.md](AGENTS.md)** and **[docs/architecture/overview.md](docs/architecture/overview.md)** before modifying code.

## Core Rules

1. **Keep changes focused and verifiable:** One architectural or bugfix change per commit/branch so `git bisect` stays clean.
2. **Protect Windows NVIDIA + AMD parity:** Gate vendor-specific workarounds cleanly (`is_amd()`, `on_wine()`).
3. **Follow shader & PSO cache invariants:**
   - Preserve native Windows PSO blob scoping in `crates/vectraseco-gpu/src/pipeline/blobs.rs` (PR #376).
   - Register any new shader translator source module in `vectraseco_shader::sources()` (`crates/vectraseco-shader/src/lib.rs`).
   - State `Cache: NONE`, `Cache: PARTIAL`, or `Cache: FULL` on shader/GPU edits.
4. **Support `VSECO_*` with `OLYPORT_*` and `LARP_*` fallback:** Route new/existing env switches through `vectraseco-core` (`env`, `switch`, `config`) or `vectraseco_shader::env_var*`.
5. **Back performance claims with A/B data:** Provide reproducible `vectraseco translate`, `D3D12 Debug Layer`/`DRED`, or `benchmark/results.csv` + RGP numbers.
6. **Zero binaries or game assets:** Never commit `.exe`, `.dll`, `.pdb`, `codebase-memory-mcp.exe`, game dumps, or keys. Licensed under **GPL-3.0-or-later**.
