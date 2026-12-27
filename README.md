# VectraSeco

[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**VectraSeco** is an independent Xbox Series compatibility layer, focused on performance, running natively on Windows from user-supplied game files.

**This repository contains no game files, executables, or art, sound and text assets.** The `.hlsl` files in `shaders/replace/` are replacements for shaders of the game: part of them is the translator's output for the game's own programs turned into HLSL, and part is written by hand from it (see `shaders/replace/README.md`). You must supply your own unpacked copy of the game. It is not affiliated with or endorsed by the game's developer or publisher.

## Launcher

![The launcher's Home, with Play, the console profile and what is new](docs/images/launcher-home.png)

| Settings start from a goal | Support starts from the problem |
| --- | --- |
| ![Settings](docs/images/launcher-settings.png) | ![Support](docs/images/launcher-support.png) |

The pictures use example data. The launcher speaks English, Spanish and Portuguese.

---

## Documentation Hub

See **[docs/README.md](docs/README.md)** for the full index:

- **Architecture & Internals (`docs/architecture/`):**
  - [Workspace Overview](docs/architecture/overview.md)
  - [Shader Translator & IR (`vectraseco-shader`)](docs/architecture/shader-translator.md)
  - [GPU Bindings, Deferred Lists & PSO Pool (`vectraseco-gpu`)](docs/architecture/gpu-bindings-and-pso.md)
  - [Caching & Hashing](docs/architecture/caching-and-hashing.md)
  - [Benchmarking & Profiling](docs/architecture/benchmarking-and-profiling.md)
- **User Guides (`docs/guides/`):**
  - [Setup & Quick Start](docs/guides/quickstart.md)
  - [CLI & Environment Variables (`VSECO_*`)](docs/guides/environment-variables.md)
  - [Controls, Mouse & Keyboard, DualSense & Mods](docs/guides/controls-and-input.md)
  - [Recommended Settings](docs/guides/recommended-settings.md)
  - [Frame Generation](docs/guides/frame-generation.md)
  - [Troubleshooting & Crashes](docs/guides/troubleshooting.md)
  - [Windows Launchers](docs/launchers/README.md)

---

## Benchmark

| Version | Average FPS | 1% low | 0.1% low |
| --- | --- | --- | --- |
| 0.1.1 | 34.2 | 13.5 | 8.2 |
| 0.1.2 | 34.3 | 14.5 | 10.3 |
| 0.1.3 | 36.6 | 19.4 | 12.8 |
| 0.1.4 | **43.0** | **24.3** | **19.3** |

From 0.1.3 to 0.1.4: about 17% more FPS on average and a 25% higher 1% low, which is where stutter shows.

- **PC:** Ryzen 7 5800X3D, RX 9060 XT 16 GB, 16 GB RAM, Windows 11.
- **Settings:** Series X profile, 1080p, FSR Quality, no frame generation.
- **Method:** the built-in benchmark (ESC > Vectra > Benchmark) over the same three recorded camera routes, about 8 minutes a run, at a sunny noon, on 2026-12-23 for 0.1.1 to 0.1.3 and on 2026-12-27 for 0.1.4, the latter with a voice call open on the PC. Each figure is the mean of two runs with the shader cache already built (0.1.1 had one more run before them, not counted, as its cache was new). All four versions are the generic Windows build.
- **Limits:** this is one PC, and results on others will differ. Two runs of the same version were up to 2.1 FPS apart. Rare long frames remain: the first 0.1.3 run had two of about 0.4 seconds, so its 0.1% low was 8.3 against 17.3 in the second.

---

## Building from Source

```powershell
cargo check --workspace --features diagnostics
cargo test --workspace
RUSTFLAGS="-C target-cpu=znver3" cargo build --profile local -p vectraseco
```

- Output binary: `target\local\vectraseco.exe` (or `target\release\vectraseco.exe` with `cargo build --release -p vectraseco`).
- Shader corpus check:
  ```powershell
  $env:VSECO_SHADER_OPT = "639"
  .\target\local\vectraseco.exe translate --jobs 8 --validate "<game_dir>\game_scarlett_master.exe"
  .\target\local\vectraseco.exe translate --jobs 8 "<game_dir>"
  ```

---

## Credits & License

- Derived from larpcity/larp and [VIctory](https://github.com/Marvisak/VIctory), with community contributions from the AMD/RDNA and Windows compatibility ecosystem. Origins and named contributors: see [NOTICE.md](NOTICE.md).
- Licensed under **[GPL-3.0-or-later](LICENSE)**.
