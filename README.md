# VectraSeco

[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**VectraSeco** is an independent Xbox Series compatibility layer, focused on performance, running natively on Windows from user-supplied game files.

**This repository contains no game files, executables, or art, sound and text assets.** The `.hlsl` files in `shaders/replace/` are replacements for shaders of the game: part of them is the translator's output for the game's own programs turned into HLSL, and part is written by hand from it (see `shaders/replace/README.md`). You must supply your own unpacked copy of the game. It is not affiliated with or endorsed by the game's developer or publisher.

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

| PC | Settings | Average FPS | 1% low | Median frame time |
| --- | --- | --- | --- | --- |
| Ryzen 7 5800X3D, RX 9060 XT, 16 GB RAM | 1080p, FSR Quality, no frame generation | 35.6 | 17.5 | 27.5 ms |

Built-in benchmark route `all` (204 seconds), average of the 3 latest runs from the older log block (2026-12-17 to 2026-12-18) with the shader cache already built. Results on other PCs will differ.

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
