# VectraSeco Documentation Hub

Welcome to the **VectraSeco** documentation — an independent compatibility layer, focused on performance (`GPL-3.0-or-later`; origins in `NOTICE.md`).

> **No game files included:** This repository contains no game files, dumps, or art, sound and text assets. Its replacement shaders derive in part from the game's: see [NOTICE.md](../NOTICE.md). You must supply your own unpacked Xbox Series copy of the title.

---

## Architecture & Engineering (`docs/architecture/`)

| Document | Scope |
| --- | --- |
| **[Workspace Overview](architecture/overview.md)** | Crate map (`vectraseco-*`, `apps/vectraseco`, `apps/vectraseco-launcher`) and cross-subsystem dataflow |
| **[Desktop Launcher](architecture/launcher.md)** | Tauri v2 + Vue launcher, `vectraseco.exe` contract, session logs (`vectraseco-play-*.log`), cache lock, and window sections |
| **[Shader Translator & IR](architecture/shader-translator.md)** | `DXBC/XDAT/XBCH` → GFX10 ISA → `ir::Program` → `bitcode::Module` → `opt` → DXIL SM 6.6 |
| **[GPU Bindings, Lists & PSO Pool](architecture/gpu-bindings-and-pso.md)** | SM 6.6 direct heaps, `SLOT_TABLES`, `SLOT_DIRECT_BASE`, `thin.rs`, `make.rs`, and the 2026-12 runtime `Cache: NONE` as-built |
| **[Draw Module Layout](architecture/draw-module-layout.md)** | `draw.rs` and its `draw/*` submodules (`bind`, `roots`, `viewport`, `heap`, `diag`, `report`, `tests`), visibility and cfg conventions |
| **[Host Module Layout](architecture/host-module-layout.md)** | `host.rs` and its `host/*` submodules (`device`, `meter`, `retire`, `scratch`, `card_compare`, `deferred`, `copies`, `list`, `flights`, `relay`, `card_exec`, ...), visibility and cfg conventions |
| **[AMD RDNA As-Built](architecture/amd-rdna.md)** | Shipped AMD work, FSR FG proxy, rejected translator PRs, and per-shader RGP follow-up (not a live plan) |
| **[Caching & Hashing](architecture/caching-and-hashing.md)** | `shader_cache.rs` (`VSH1`), `blobs.rs` (`VICBLOB1`), `created.rs`, and `manifest.rs` |
| **[Benchmarking & Profiling](architecture/benchmarking-and-profiling.md)** | Automated route benchmarks (`results.csv`), RGP captures, Tracy, and microbenchmarks |

---

## User Guides & Reference (`docs/guides/`)

Numbers such as `#376` in the guides are issues and pull requests of the upstream project (see [NOTICE.md](../NOTICE.md)), not of this repository.

| Guide | What It Covers |
| --- | --- |
| **[Setup & Quick Start](guides/quickstart.md)** | Runtime folder layout, game folder setup, `series-s` / `series-x`, and save migration |
| **[Environment Variables & CLI](guides/environment-variables.md)** | `vectraseco.exe` subcommands and `VSECO_*` switches (with fallback to the older prefixes) |
| **[Controls, Input & Mods](guides/controls-and-input.md)** | Raw mouse/keyboard, [`controls.example.ini`](guides/controls.example.ini), DualSense, and `mods\` |
| **[Recommended Settings](guides/recommended-settings.md)** | `options.ini` tuning per VRAM tier (8 GB, 12 GB, 16 GB+) |
| **[Frame Generation](guides/frame-generation.md)** | FSR FG, DLSS FG, and third-party frame-gen setup notes |
| **[Troubleshooting & Crashes](guides/troubleshooting.md)** | Exit codes (`0x887A0005`, `0xC0000005`, `0x887A0006`), DRED, and log bundling |
| **[FAQ](guides/faq.md)** | UMA memory behavior, resolution defaults, and common build/runtime questions |
| **[Weather Fix](guides/weather.md)** | Optional build `1.0.2.1` story-season and weather-lock workaround |
| **[Windows Launchers](launchers/README.md)** | Ready-to-use `.bat` launcher templates |
