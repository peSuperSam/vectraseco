# Caching & Hashing Architecture

VectraSeco separates disk caching into **two independent layers** plus startup catalogs so shader translation changes and driver pipeline blobs do not corrupt each other.

---

## 1. Translated Shader Cache (`crates/vectraseco-gpu/src/shader_cache.rs`)

- **Purpose:** Cache translated `HostShader` records (`VSH1` format, version `3`) via `vectraseco-pipeline`'s content-addressed atomic store.
- **Keying:** Indexed by the **raw console container + full translator identity (`build()`)**, *not* by post-optimization IR:
  - `build()` computes a `BLAKE3` digest over every file registered in `vectraseco_shader::sources()`, `shader_cache.rs`, `loop_limit()`, `view_heap_limit` / `view_title_limit`, `host_uses_wave32()`, `bvh_fences`, `heap_first_lane`, `coherent_views`, `loop_exit`, `join_edges`, `host_float_bits`, `host_nvidia`, `NO_LIVE_QUADS`, `SHADER_OPT`, and every `SWITCHES` env variable.
  - Per entry key = `[build (32 B)] + [wave32 (1 B)] + [differs_by_diagnostics (1 B)] + [rules_for(container) (32 B)] + [raw console container bytes]`.
- **Invariant:** Any new module under `crates/vectraseco-shader/src/` outside `emit/by_hash/*.rs` and `emit/sites/table.rs` **must** be added to `vectraseco_shader::sources()`. Otherwise a rebuild could serve stale DXIL.

---

## 2. Driver PSO Blob Cache (`crates/vectraseco-gpu/src/pipeline/blobs.rs`)

- **Purpose:** Cache native `ID3D12PipelineState::GetCachedBlob()` outputs (`VICBLOB1` header with length + 16-byte BLAKE3 integrity checksum), written once asynchronously by a below-normal background writer thread.
- **Keying ([`blobs::name`](../../crates/vectraseco-gpu/src/pipeline/blobs.rs)):** Indexed by the **translated output**, computing `BLAKE3(kind || serialized_root_signature + sampler_places || translated_dxil_per_stage || graphics_state_text)`.
- **PR #376 Scoping Invariant (Windows):**
  - Native Windows blobs are strictly scoped under `blobs-windows-v1-<adapter_blake3>-<driver_version_hex>-<pix|plain>/`.
  - If adapter/driver identity cannot be queried (`Scope::NativeWindows(None)`), blobs stay in-memory only (bounded by `PIPELINE_BLOBS_MEMORY_MB`, default `1024 MiB`) and are never written to an unscoped directory.

---

## 3. Creation Catalog & Warm Manifest (`created.rs`, `manifest.rs`)

- **`created-pipelines.bin` (`VICPSOS1`) / `created-shaders.bin` (`VICPSHD1`):** Records the title's ~84k pipeline creation descriptions so subsequent launches prewarm pipelines during the main menu hold before gameplay begins.
- **`drawn-pipelines.txt` & `quad-pipelines.txt`:** Tracks pipelines actually used in draws so subsequent runs keep that active working set resident (subject to Windows commit headroom).
- **`warm-manifest-v1.bin` (`VICMAN01`):** Maps `title_pipeline_key -> blob_name` keyed by full build/runtime settings (`Parts`). When an entry matches and its blob already exists on disk, menu prewarming skips shader translation and root-signature reconstruction entirely (`Warm::Skip`).
