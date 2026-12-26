# Benchmarking & Profiling Guide

All shader, GPU, and frame-pacing optimizations in **VectraSeco** must be backed by reproducible A/B measurements rather than guesswork.

---

## 1. Automated In-Game Route Benchmark (`results.csv`)

1. Launch the game via the runtime folder (`bin\launch.ps1` / `user.env`).
2. Wait for startup pipeline compilation to finish (and run once cleanly so warmup caches settle if testing runtime FPS rather than cold compile).
3. Pause (ESC), open **Vectra** → **Benchmark** → **Start benchmark**, and let all scripted routes complete without touching inputs.
4. Inspect `<runtime>\data\benchmark\results.csv` alongside the newest `<runtime>\logs\vectraseco-play-*.log` (a leftover `play.log` is still valid; while the game is running, `tracing` may still write `.err` and merge on exit).
5. Always compare **matching routes and draw density** (`draws/frame`, `avg FPS`, `median ms`, `1% low`, `0.1% low`, `p99 ms`, `avg_gpu_busy`, `dropped_total`, and `preparing` ms). Session files are `logs\vectraseco-play-YYYYMMDD-HHMMSS.log` (a leftover `play.log` is still read). **FSR FG off** for a base-FPS `route: all`; FG 2x is a play test, not this table.

---

## 2. Offline Shader Corpus Translation & Validation

Before running the game after any `vectraseco-shader` edit:

```powershell
# Verify DXIL validation on sample shaders
$env:VSECO_SHADER_OPT = "639"
.\target\local\vectraseco.exe translate --jobs 8 --validate "<game_dir>\game_scarlett_master.exe"

# Benchmark full corpus translation speed + replacement count
.\target\local\vectraseco.exe translate --jobs 8 "<game_dir>"
```

Confirm:
- Identical (or intentionally explained) count of emitted VS/PS/CS/MS DXIL shaders
- `0` refused replacements and `0` unexpected untranslated regressions
- Wall-time delta across identical input paths

---

## 3. RGP & Tracy Profiling

- **Radeon GPU Profiler (RGP):** Capture a steady heavy frame (`Ctrl+Alt+C`) with RGP attached; inspect `Frame summary` (CPU vs GPU bound), `Most expensive events` (Duration vs Work duration), and `Pipelines` (VGPRs, SGPRs, scratch memory, occupancy, ISA). Rank GPU shaders by **Work duration**; do not treat profiler wall time as FPS. What to look for on AMD after `#3458` is in [AMD RDNA as-built](amd-rdna.md).
- **Tracy:** Build with `--profile tracy -p vectraseco --features tracy` to capture CPU zone timelines (`draw: bind`, `shader: translate`, `pipeline: wait until made`, `thin::worker`).

---

## 4. Microbenchmarks (`cargo test`)

### DirectStorage Submit Capacity Replay

Measures `Lanes::submit` vector allocation churn and critical-section hold latency (p50/p99) without storage I/O contention:

```powershell
cargo test --release -p vectraseco-hle --lib benchmark_submit_capacity_with_real_commands -- --ignored --nocapture --test-threads=1
```

---

## 5. Official `route: all` series (2026-12-15 / 16)

Warm cache, FG off, DRED on, 1920×1080, desktop `VectraSeco\` on a Ryzen 7 5800X3D + RX 9060 XT 16 GB + 16 GB RAM. Compare matching `route: all` rows only. As-built code: [GPU bindings](gpu-bindings-and-pso.md#4-runtime-cache-none-cycle-as-built-2026-12).

| When | Cycle | avg FPS | 1% low | Notes |
| --- | --- | --- | --- | --- |
| 15/12 10:55 | baseline | 35.28 | 13.79 | before runtime edits |
| 15/12 18:13 | R1.3 SwapShown | 36.20 | 14.56 | 1026 ms PSO hitch in-route |
| 15/12 18:38 | R2.2 | 35.61 | 17.42 | |
| 16/12 06:08 | R2.3 CardConstPool | 36.42 | 17.82 | |
| 16/12 06:27 | R3.1 PageBits | 36.35 | 18.65 | |
| 16/12 06:48 | **R3.2 pager / 16T** | **36.61** | **18.24** | best avg on this PC |
| 16/12 07:10 | R3.3 sendprep 512 | 35.40 | 17.44 | **reverted** to 96 |
| 16/12 07:38 | R5.1 lasts_mask | 36.18 | 18.01 | **kept** (CPU-bound boxes) |

R4 FSR FG proxy and R5.2 `prepare-shaders` are not `route: all` rows. FG 2x is a play test (`vectraseco-play-*.log` + feel).

---

## 6. CPU and stability findings (Tracy, 2026-12-19)

Same PC and settings as section 5. One full `route: all` capture (204 s, 6,605 frames), recorded before the [CPU stability cycle](gpu-bindings-and-pso.md#5-cpu-stability-cycle-as-built-2026-12-19) changes. Tracy adds its own cost: compare these values with each other, not with `results.csv`.

- **Average frame:** about 31 ms, with the GPU working about 24 ms and idle about 7 ms, waiting for the CPU.
- **Worst 1% of frames:** about 65 ms against about 35 ms for their neighbours, while GPU work barely moves (29 against 27 ms). The drops come from the CPU and repeat in the same parts of the route, mainly 79-95 s.
- **Texture creation goes with the drops.** Fewer than 20 textures in the first 20 ms of a frame: almost no delay. 60-120: +5.8 ms. More than 120: +12.2 ms, and 20.6% of those frames are in the worst 1%. This is a correlation, not a proven cause.
- **Volume:** about 187k textures and 685k pieces per route.

CPU time per frame, in ms:

| Zone | Neighbouring frames | Worst 1% |
| --- | --- | --- |
| `pieces::make` | 4.2 | 13.2 |
| Texture creation (`Hosted::texture`) | 2.8 | 12.4 |
| `Host::texture_send` | 2.5 | 10.0 |
| `Host::mips_send` (inside `texture_send`) | 1.5 | 6.0 |
| `release_held` (includes `execute_late`) | 2.8 | 6.3 |

A/B runs, alternated, three runs per side, means:

| Test | avg FPS | 1% low | Result |
| --- | --- | --- | --- |
| Translator threads at normal priority / default | 35.1 / 35.0 | 17.5 / 18.8 | **reverted** |
| `VSECO_DSTORAGE_WORKERS=2` / default (4) | 35.8 / 36.0 | 18.1 / 19.0 | no gain, default kept |

The same executable varies by up to about 1.7 FPS between runs, so `route: all` cannot show a cut of a few tenths of a millisecond. Measure those by zone in Tracy, before and after. Pass judgement on `1% low` only from alternated runs.
