# Resource Module Layout (`crates/vectraseco-gpu/src/resource.rs` + `resource/`)

`resource.rs` implements the D3D12x resource and heap hooks: backing memory (`Memory`, `Heap`, `Backing`, `use_allocator`), committed and placed creation, address lookup (`ADDRESSED`, `object_at`, `textures_at`), the host copies of title textures (`HostTexture`), depth/colour twins (`Twin`) and placed texture lookup (`texture_at`). It was split from one ~4,697-line file into a parent plus five sibling modules (`Cache: NONE`; pure code motion, no logic change). Keep new code in the module that owns the topic.

## Layout

| Module | Owns |
| --- | --- |
| `resource.rs` | `Memory`, `use_allocator` (`AllocRoutine`/`FreeRoutine`), `Heap`, `create_heap`, `Backing`, `Resource` and its `Drop`, `texture_memory`, `buffer_bytes`, `hand_out_resource`, `committed`, `create_committed3`, `create_at_address`, `at_handle`, `ADDRESSED`, `AtAddress`, `textures_at`, `object_at`, `describe_at`, `ObjectAt`, `placed_desc_from`..`placed_host_texture`, `create_placed`, the COM methods and `HEAP_FUNCTIONS` / `RESOURCE_FUNCTIONS`, plus every `mod` / re-export line. ~1,249 lines |
| `resource/desc.rs` | The IIDs, `HeapProperties`, `HeapDesc`, `ResourceDesc`, `AllocationInfo`, the format helpers (`element`, `texture_layout`, `footprint`, `pc_format`, `target_format`, `family`, `SRGB`, `view_format`, `DEPTH_FORMATS`, `mip_count`), `PlacedFootprint`, `subresource`, `copyable_footprints`, `allocation_info`, `ResourceDesc1`, `desc1_words`, `AllocationInfo1`, `allocation_info2` and `place`. Two stretches of the original file, joined. ~785 lines |
| `resource/twin.rs` | `stands_in`, `DEPTH_UNORDERED`, `depth_and_unordered`, `Twin`, `TWINS`, `PLANES`, `take_twin_copies`, `twin_resource`, `twin_plane_resource`, `twin_texture`. ~344 lines |
| `resource/host_texture.rs` | `HostTexture`, `Hosted`, `Creation` and `creation`/`evented`/`addressed`, `COPIES_MADE`, `alias_of`, `cast_at`, `made_for_views`, `title_fills`, `follow_locks`, `lock_excluded`, `host_waits`, `hosted`, `host_resource`, `host_copy`, `host_side`, `host_wrote`, `host_desc`, `host_texture`, and the diagnostics `Census` / `census` / `KINDS` / `SIZES` / `host_made` / `host_copy_fed`. ~1,378 lines |
| `resource/at_cache.rs` | `PLACED_TEXTURES`, `placed_bytes`, `placed_bytes_from`, `placed_desc_key`, `first_mip`, `texture_at`, `texture_at_table`, `TextureAtCache` and its `SEEN` thread-local (`VSECO_TEXTURE_AT_CACHE`), diagnostics `PLACED_RAW` / `PLACED_TWINS` / `placed_filler_twins`. ~268 lines |
| `resource/by_address.rs` | `ByAddress`: a table by memory address in 64 parts with a lock each (`TARGETS_AT`, `ADDRESSED`) |
| `resource/tests.rs` | The former three test modules (`texture_at_cache_tests`, `twin_copy_count_tests`, `resource_desc1_tests`) and two characterization modules for the format helpers and the host texture accessors. ~990 lines |

## Conventions (keep when adding code)

- **`Resource`, `Backing`, `Memory`, `Heap`, `committed`, `at_handle` and `ADDRESSED` stay in `resource.rs`**: they share the FFI layout, the `this.cast::<Resource>()` accesses and the address map.
- A child sees the parent's private items through `use super::*;`; a parent sees a child's items only if they are `pub(super)`. Widen visibility only where the compiler asks (check with `cargo check --workspace`, with and without `--features diagnostics`, and with `--tests`).
- Struct fields read by the parent or a sibling are `pub(super)` (`ResourceDesc`, `HeapDesc`, `Hosted`, `Twin::asked`, ...).
- External `crate::resource::*` paths are unchanged: `resource.rs` re-exports with `pub(crate) use`. Re-export only what something outside `resource` names; the diagnostics-only names (`Census`, `COPIES_MADE`, `HOST_TEXTURES`, `placed_filler_twins`, ...) carry `#[cfg(feature = "diagnostics")]` on the re-export too.
- `use desc::*;`, `use at_cache::*;` and `use host_texture::*;` in the parent bring the `pub(super)` items back into scope for the code that stayed and for the siblings.
- `tests.rs` is the former tail of the file: it opens with `use super::*;` and keeps the test modules as they were, so test leaf names are unchanged. Do not wrap it in another `mod tests`.
- Keep the `VSECO_TEXTURE_AT_CACHE` lookup in `at_cache.rs` unchanged.

## Validation per step

1. `cargo check --workspace --features diagnostics`
2. `cargo check --workspace`, and both again with `--tests`: no warnings beyond the three that predate the split (`test_fed`, `queued_bytes`, `test_upload` never used, in test builds)
3. `cargo test --workspace --no-fail-fast`, with and without `--features diagnostics` (two `vectraseco-core` logging tests already fail with diagnostics). `-p vectraseco-gpu` alone does not compile, since `vectraseco_shader::emit::host` needs a feature only the workspace build enables. Same pass/ignored counts and test leaf names as before the step.
4. `git diff --stat`: only `resource.rs` and `resource/*`
5. Offline gate (no in-game A/B): moved block diff-identical to the pre-split text (apart from `pub(super)`), the warning matrix unchanged, and for the whole file the `--profile local` build compared before and after (function symbols in the `.pdb`, `.text` size).
