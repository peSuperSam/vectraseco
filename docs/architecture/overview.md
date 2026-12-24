# VectraSeco Architecture Overview

This document maps the Rust workspace (`Cargo.toml` members `apps/*` and `crates/*`) and explains how subsystems interact at runtime and offline.

---

## Workspace Map

| Component | Entry Point | Responsibility |
| --- | --- | --- |
| `apps/vectraseco` | `apps/vectraseco/src/main.rs` | CLI front end: `run`, `translate`, `inspect`, `census`, `nv-profile`, `zip-logs`, runtime hooks & startup report |
| `apps/vectraseco-launcher` | `apps/vectraseco-launcher/src/main.rs` | Tauri + Vue desktop launcher: profile, env, cache, and spawn of `vectraseco.exe` |
| `vectraseco-core` | `crates/vectraseco-core/src/lib.rs` | Config paths, repo-root policy (`.vectraseco-root`), `VSECO_*` switch resolution, logging, localization |
| `vectraseco-pe` | `crates/vectraseco-pe/src/lib.rs` | Read-only PE32+/COFF inspection and import analysis (no executable patching) |
| `vectraseco-loader` | `crates/vectraseco-loader/src/lib.rs` | Native image loading, import binding, TLS/thread lifecycle, and watchdog heartbeat discovery |
| `vectraseco-hle` | `crates/vectraseco-hle/src/lib.rs` | Console OS/audio/input/DirectStorage APIs (`gameinput`, `xapu`, `acphal`, `dstorage`) and host pass-through policy |
| `vectraseco-gpu` | `crates/vectraseco-gpu/src/lib.rs` | Console GPU emulation on host D3D12: resources, descriptors, barriers, command lists, RT, PSO pool, and caches |
| `vectraseco-shader` | `crates/vectraseco-shader/src/lib.rs` | `DXBC`/`XDAT`/`XBCH` parsing, GFX10 ISA decoding, SSA IR, structurization, optimization, and DXIL SM 6.6 emission |
| `vectraseco-formats` | `crates/vectraseco-formats/src/lib.rs` | Pure format conversions (BCPack/BC7 with AVX2 fast paths, texture tiling, XMA) |
| `vectraseco-pipeline` | `crates/vectraseco-pipeline/src/lib.rs` | Content-addressed disk cache primitive (`blake3`-keyed atomic writes) |
| `vectraseco-game` | `crates/vectraseco-game/src/lib.rs` | Title build detection, container formats, `options.ini` settings, and game-specific hook definitions |
| `vectraseco-tracy` | `crates/vectraseco-tracy/src/lib.rs` | Optional Tracy profiler zones, frame marks, and plots (`--features tracy`) |

---

## Subsystem Dataflow

1. **Startup & Loading:** `apps/vectraseco` loads configuration through `vectraseco-core`, enforces `.vectraseco-root` safety (never writing derived caches inside the source tree), and hands the title executable to `vectraseco-loader` (informed by `vectraseco-pe` metadata).
2. **HLE & Runtime Calls:** Title OS/file/input/audio calls enter `vectraseco-hle`; GPU command queues, heaps, resources, and draw calls cross into `vectraseco-gpu`.
3. **Shader Translation & PSO Compilation:** On shader/pipeline use (or during menu warmup), `vectraseco-gpu` queries `shader_cache` (`vectraseco-pipeline`), invokes `vectraseco-shader` on cache misses, assembles host root signatures and PSOs in `pipeline::host`, and caches compiled driver blobs in `pipeline::blobs`.
4. **AMD RDNA as-built:** What already shipped on Windows AMD (copy queue, `#3458` direct constants, async compute, FSR FG proxy) and which upstream PRs must not be re-ported is recorded in [amd-rdna.md](amd-rdna.md). The 2026-12 runtime `Cache: NONE` cycle is folded into that page and [gpu-bindings-and-pso.md](gpu-bindings-and-pso.md).
5. **Verification Commands:**
   ```powershell
   cargo check --workspace --features diagnostics
   cargo test --workspace
   RUSTFLAGS="-C target-cpu=znver3" cargo build --profile local -p vectraseco
   ```
6. **Profile-guided build:** the compiler learns from a real lap which paths run. Needs `rustup component add llvm-tools`. Build the learning program, play the lap with it (it is slow), merge the counts it wrote every 30 s (all, or only the lap's: each file is named by the second it was written, UTC; the `default_*` ones are the build scripts'), and build with them. Where the shaders were already cached the lap hardly runs the translator, so add counts of `translate` runs of the learning program (`-weighted-input=2,...`). The counts fit only the same sources and the same compiler; functions changed since are built without them.
   ```powershell
   $env:RUSTFLAGS="-C target-cpu=x86-64-v3 -C profile-generate=$PWD\target\pgo\counts"
   cargo build --profile local --target-dir target\pgo -p vectraseco --features pgo-train
   llvm-profdata merge -o target\pgo\lap.profdata <the lap's vectraseco-*.profraw files>
   $env:RUSTFLAGS="-C target-cpu=x86-64-v3 -C profile-use=$PWD\target\pgo\lap.profdata"
   cargo build --profile local --target-dir target\game -p vectraseco
   ```
   A release takes it with `pack-release.ps1 -PgoProfile`.
