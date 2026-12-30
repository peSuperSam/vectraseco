# GPU Bindings, Deferred Lists & PSO Compilation (`vectraseco-gpu`)

## 1. Hybrid Binding & Resource Model (`pipeline/host.rs`, `draw.rs`; module map in [Draw Module Layout](draw-module-layout.md))

VectraSeco uses **D3D12 Shader Model 6.6 directly indexed heaps** paired with root constants, root descriptors, and a software indirection table (`SLOT_TABLES`) for dynamic descriptor tables:

- **Direct Heap Indexing:** Every host `RootSignature` sets `D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED` and `SAMPLER_HEAP_DIRECTLY_INDEXED`. Shaders index `ResourceDescriptorHeap[]` / `SamplerDescriptorHeap[]` directly, reading host-maintained metadata buffers at `t<SLOT_STRIDES=255>` (stride/typed integer bits) and `t<SLOT_SHIFTS=253>` (16-byte alignment bias / `SHIFT_STRUCTURE`), both flagged `DATA_STATIC_WHILE_SET_AT_EXECUTE`.
- **User Data (`b0, space 0`):** Stage root constants (`user_data_dwords`), placed first in the root signature on AMD (`constants_first`) so hot constants stay in user-data SGPRs. Unused graphics stages are denied (`deny_unused_stages`).
- **Root Buffers & Immediate Samplers:** Console root CBVs/SRVs map to root descriptors `b<i>` / `t<i>` (`ROOT_CBV_SPACE = 1`), immediate samplers become `D3D12_STATIC_SAMPLER_DESC` (`s<n>, space 0`), and root UAVs become 1-descriptor tables.
- **Direct Constant Promotion (`SLOT_DIRECT_BASE = 128`):** Table constant views accessed solely at compile-time-fixed offsets (up to 16 per stage) are promoted to direct root SRVs (`DirectConstant`), bypassing indirection.
- **Table Lists (`t<SLOT_TABLES=252>`):** Remaining `RootType::Table` view tables resolve per bind in `State::table_lists` in `draw.rs` (`stage_lists`), which writes host heap slot IDs (or `CONSTANTS_IN_HEAP` / `BYTES_IN_HEAP` offsets into `heap_view_slot()`) into upload scratch memory.

---

## 2. Deferred Command-List Translation (`list/thin.rs`)

- Title recording threads append D3D12 list calls and copied descriptors into compact word streams (`CHUNK = 384` words) when `DEFER_LISTS` is enabled (default ON; supports `auto`).
- Up to **8** worker threads translate streams into real `ID3D12GraphicsCommandList` objects concurrently while the game keeps recording; `queue.rs` drains pending translations before `ExecuteCommandLists`.

---

## 3. PSO Worker Pool, Priorities & Frame Pacing (`pipeline/make.rs`)

- Because the title creates ~60k–84k pipelines during startup/world load, `make.rs` defers compilation into a priority queue (`QUEUE`) drained by `larp-pipelines-*` / `vectraseco-pipelines-*` workers:
  - **Worker Count:** `default_workers_for` scales to `(logical * 3 / 4).clamp(2, 24)` capped by `memory_cap(ram_gib)` (`<=16 GiB -> 4`, `<=24 GiB -> 6`, `<=32 GiB -> 12`, `<=64 GiB -> 16`, `>64 GiB -> 24`) to prevent OOM from concurrent driver shader compiles (~400–600 MB each). On AMD, default workers cap at 8 (`#208` `amdxc64` crash mitigation) unless overridden via `PRELOAD_THREADS`.
  - **CPU Priority & Priority Inheritance:** Workers execute at `THREAD_PRIORITY_BELOW_NORMAL` during gameplay (`RAISE_IN_HOLD_DEFAULT = false`) to avoid starving render threads. If a draw/dispatch waits on a pipeline currently being built by a worker, `boost_maker` / `boost_on_pop` temporarily raises that worker to `THREAD_PRIORITY_NORMAL` until `after_made`.
  - **Compiler SEH Guard (`compiler_guard.rs` / `seh_guard.c`):** On Windows x86_64 MSVC AMD, `Create*PipelineState` calls run inside a structured exception wrapper so `amdxc64` crashes are caught cleanly without terminating the process silently.

### Known Runtime Bottlenecks Affecting `1% low` / `p99`

1. **Per-draw CPU table list cost (`draw.rs`):** Dense 12k–17k draw frames pay per-draw `table_lists` / descriptor shadow validation and root constant packing on CPU. The `lasts_mask` / `dirty_mask` / `own_table_cache` fast-path (below) skips `stand()` when the table already stands; it does not remove the rest of the bind work.
2. **Synchronous `ready()` waits (`make.rs`):** When `waits_for_all()` is active (when title watchdog heartbeat is hooked), an uncompiled or non-resident PSO causes either synchronous `claim()` + `make_here()` on the game thread or blocking on the global `DONE` `Condvar`. Non-lasting `quad_mask` variants avoid this via `SkipQuadVariant` fallback to the base PSO.

Shipped AMD queue/binding work, the 2026-12 runtime cycle, and rejected bulk ports are listed in [AMD RDNA as-built](amd-rdna.md). Do not re-introduce `PROMOTE_BINDINGS` / `VSH5` on top of `#3458`.

---

## 4. Runtime `Cache: NONE` cycle (as-built, 2026-12)

Folded from the root `grok_runtime_perf_plan.md` (deleted). **Cache: NONE.** No `vectraseco-shader`, `shader_cache.rs`, or `blobs.rs` keys. Hardware of the official `route: all` series: Ryzen 7 5800X3D 16T, RX 9060 XT 16 GB, 16 GB RAM, 1920×1080, FG off. Numbers: [benchmarking](benchmarking-and-profiling.md#5-official-route-all-series).

| Cycle | What shipped | Keep / skip |
| --- | --- | --- |
| R1.1 | `ownedslab.rs`: `CreateHeap` / drop of replaced heaps outside `Mutex<Slabs>` | keep |
| R1.2 | `LAYOUT_SHADER_RESOURCE` stays exact (DCC/HTILE) via `bracket_in_list`; no `VSECO_KEEP_SRV_LAYOUT` switch | already default |
| R1.3 | `rt.rs` `SwapShown` (`prev_holds` / `prev_span` / `build_gen`); `xmem.rs` low-4 GiB `MEM_RESERVE` cushion | keep |
| R2.1 | `descriptor.rs` `READ_SPINS = 2048` then `sleep(1ms)` | skip `yield_now` on 16T |
| R2.2 | `card_copy_before` / `card_copy_after` on `card_constants_padded` | keep |
| R2.3 | `CardConstPool` + `CARD_CONST_SPARE` 32 MiB | keep |
| R3.1 | `watch.rs` `PageBits` (64 KiB radix); `titleviews.rs` seqlock for `shown()` | keep (`is_view` holes still `VirtualQuery`) |
| R3.2 | pager `WarmPool` LIFO, 64 MiB cap on ≤16 GiB RAM; `texevent` workers 2 on ≤16T; dstorage staging floor | keep |
| R3.3 | `sendprep` floor 512 on ≤16T | **reverted to 96** (regressed 36.61/18.24 → 35.40/17.44). Override `VSECO_SEND_AS_PREPARED_MIN_WEIGHT`. Dynamic LPT / Opus pool / `SubmitCopies` TLS not in this tree |
| R5.1 | `draw.rs` `lasts_mask` + `dirty_mask(now)` + `own_table_cache` before `stand()` | **kept** (CPU-bound boxes; GPU-bound noise vs R3.2 on this PC). No `PromotedStageCache` |
| R5.2 | `vectraseco.exe prepare-shaders` + launcher **Pré-aquecer shaders** | keep (UX, zero FPS). Same cache keys as Play. [launcher.md](launcher.md) |
| R5.3 | sampler 16× / mip-bias | **not shipped.** Sampler already `anisotropy.clamp(1,16)` when the title asks aniso. Visual opt-in later, default off |

FSR FG proxy and HEAP_DIRECT: [AMD RDNA](amd-rdna.md). Env: [environment variables](../guides/environment-variables.md).

---

## 5. CPU stability cycle (as-built, 2026-12-19)

Goal: fewer frame-time spikes through small cuts, not a higher peak FPS. **Cache: NONE** for every row. Measurements behind it: [benchmarking](benchmarking-and-profiling.md#6-cpu-and-stability-findings-tracy-2026-12-19). The gain in ms is measured only where the row says so. The first row was checked in one in-game route; the others have passed the tests but not an in-game run.

| Where | What shipped |
| --- | --- |
| `host/copies.rs` `Host::mips_send` | State moves are recorded in groups (`CopyGroups`): one `ResourceBarrier` call per group, then its copies in their order. A group closes only when a needed move touches a texture that a waiting copy already uses. Textures are found by map, not by a scan |
| `host/copies.rs` | `FastSet` / `FastMap` for the per-send sets and maps |
| `pieces.rs` `make`, `texevents.rs` `placed` | The overlap search only feeds counters: `#[cfg(feature = "diagnostics")]` |
| `descriptor.rs` `create_placed_srv` | `texevents::left` (a second `object_at`, two global mutexes) only counts: `#[cfg(feature = "diagnostics")]` |
| `descriptor.rs` `shape_of`, `words_for` | A placed view is normalized once, where its record is written (`create_placed_srv`, `create_placed_uav`, `write_mip_view`). `shape_of` expects normalized words and checks them with `debug_assert_eq!`. `words_for` borrows the view and clones it only for the views' table |
| `texheap.rs` `texture` | Returns the piece's bytes with the texture, so `Hosted::texture` asks the driver for no second `GetResourceAllocationInfo` |
| `draw/roots.rs` | `Shadow::offset(address)` in place of `gpu(address) - GetGPUVirtualAddress()`: every `Shadow` is built with its buffer's base address |
| `draw.rs` constant views | The `NAMED` mutex is taken only when the debug log line is enabled |
| `draw.rs` `stand`, `draw/roots.rs` `ahead_of_build` | An entry's record is read once for `bytes_word` and `list_entry`; the first lines of a table just filled are prefetched when it is bound. In game (one recording each): that read 1.90 -> 0.26 ms a frame of processor time, all of the table lists 35.1 -> 32.0 |
| `draw.rs` `PENDING`, `look_up_put_off` | An entry the building stage does not read is put off: null slot, work owed. The first bind of a stage that reads it looks it up and writes the list anew. Counted in Route 3: 48% of the entries looked up were read by no bind. A stage that may read any entry (`TablePlan::whole`, replaced shaders) has all looked up. It rests on every program naming each table entry it reads: a scan of the title's translated programs found no read outside them. Not measured in the game. **Cache: NONE** |

Second round (2026-12-19; tests only, not run in the game). **Cache: NONE** for every row but the last:

| Where | What shipped |
| --- | --- |
| `draw.rs` `execute_indirect` | The pipeline is resolved once (`prepare_with`); the argument buffer and the command signature are borrowed, not counted |
| `draw.rs` `constant_views` | A raw view of constants in a host copy on the card is made once per list and place, then found |
| `descriptor.rs` `Heap::index` | Shift in place of a division |
| `resource/by_address.rs` | `TARGETS_AT` and `ADDRESSED` in 64 parts with a lock each. Whoever holds an address's part holds off its removal, so a texture still leaves the table before it is freed |
| `texevents/shown.rs` | A slot that already shows a placement's texture is not written again |
| `texevents.rs` `Drop for Hosted`, `host/retire.rs` | Textures are destroyed by the reaper thread, in batches within its byte budget |
| `host.rs` `HAS_EARLY`, `host/relay.rs`, `host/card_exec.rs`, `host/flights.rs` | No lock when nothing waits, a reused `Vec`, `FastSet` / `FastMap` |
| `pipeline/make/workers.rs` `SLOWEST` | Log line "pipelines: among the slowest made" after a batch: total ms, driver ms, shaders |
| `texevents/reuse.rs` | Diagnostics only: how many textures made have the description of one let go at most 60 frames before |
| `emit/rayquery.rs`, nine files of `shaders/replace/` | Committed-hit getters are read only after a hit (undefined otherwise). **Changes shaders: cache rebuild** |

Third round (2026-12-24, for 0.1.4). **Cache: NONE**. In game, three laps of one route each, frame generation off, with the profile learned again: 34.8 -> 36.7 FPS on average, 1% low 20.8 -> 22.0, the heavy last two minutes 30.1 -> 31.5 FPS. The rows were not measured apart from each other, nor from the new profile:

| Where | What changed |
| --- | --- |
| `shadow.rs` `Found::Lasting`, `Held`; `heapfeed.rs` `lasting`; `pieces.rs` `LARGE_COPIES` | The fed heap's host copy and those of the large piece buffers last for the run, so an ask names them with no reference count and no lock. All recording threads wrote those few counts |
| `heapfeed.rs` `count_held`, `QUEUED_BYTES`; `tally.rs` | Counts written under a lock already held, or by one thread alone, take no locked instruction. Totals stay exact |
| `draw/heap/watches.rs` | The heap pass's watched ranges lie in one flat list, and a table of marks (64 KiB blocks) tells most of them off. In the model: 1.1 ms a look -> 0.25 |
| `draw/heap.rs` `Picks::published` | The list of copies to refresh is changed in place, not built again after any change |
| `ahead.rs`, `descriptor/stage.rs` `seek`, `draw.rs` `ahead_of_entries` | Memory the next table entries' look-ups and the heap pass's next copies read is prefetched. It never decides a result |

Fourth round (2026-12-26, for 0.1.4). **Cache: NONE**. Not measured in game yet:

| Where | What changed |
| --- | --- |
| `heapfeed.rs`, `heapfeed/later.rs` | An announcement takes its place in the queue under the feed's lock and copies its bytes after it; a submission waits for the bytes of the copies it takes. A frame's 7,700 announcements held that lock for about 6 ms, copying. Outside the game, on the same code with a frame's counts and upload memory on the card: 625 -> 578 million cycles a frame over 14 threads. `heapfeed/order_tests.rs` checks that the card ends with the last bytes announced |
| `heapfeed/direct.rs`, `shadow.rs` `fed_mapped`, `host/alloc.rs` `mapped_uav_buffer_in_heap` | On AMD under Windows, with `GPUUploadHeapSupported`, the fed heap's host copy lies in card memory the processor writes, and an announcement writes its bytes there: no upload block, no copy on the queue. It rests on the rule the copy queue already rested on: the title keeps the bytes a submitted list will still read. No such memory, no room for it, another vendor or Wine: the copy path as before. Outside the game, one announcement (debug build): 256 B 626 -> 416 ns, 4 KB 914 -> 518, 64 KB 14.6 -> 6.0 us. Its locks are of 4 KB of the heap each, all of a write's taken together: with 64 KB, a frame's 12,000 announcements cost 6 threads 25.3 ms of processor, now 15.9, and 12 threads 48.1, now 27.1 (`what_a_block_costs`; one thread 3.3 and 3.4) |
| `descriptor.rs` `same_shape` | Two view shapes are compared without a call |
| `vectraseco-formats` `xma.rs` `eight_to_i16` | Eight samples at once, the same bits |
| `vectraseco-hle` `dstorage/inflated.rs`, `dstorage/lz4.rs` | A zlib piece of 16 KB to 16 MB asked for a third time in a run is kept as LZ4 in `inflated` of the storage cache (16 GB at most on an SSD, 8 GB on another drive, 10 GB of the drive left free). On 173 MB of the game's files: 33% of the inflated size, unpacked at 2.1 GB/s on one thread, against about 1.0 GB/s for zlib. Any error only turns it off |

Visual round (2026-12-26, for 0.1.4). **Cache: NONE**. Not checked in game yet:

| Where | What changed |
| --- | --- |
| `barriers.rs` `Wait::WindowsAfter`, `draw.rs` `WINDOW_CULLING` | A global barrier (compute UAV writes -> anything) after `CS_DistanceWindowEmissivesCulling`, two dispatches a frame: the title records none there, and its lists feed later indirect draws |
| `dlss.rs` `LastRun`, `fsr.rs` | More than a second since the last upscaler dispatch that ran: the next one resets the history, for DLSS, FSR and DittoSR, and tells frame generation the same |
| `dlssfg.rs` `Making`, `fsr_made` | FSR's frame generation context is made on a thread of its own, one at a time, and taken at a later present; until then the title's frames are presented as they are. Measured outside the game with nothing kept by the driver: made in 6.8 and 8.4 s, the longest frame beside it 27 and 17 ms (`fsrfg/card_tests.rs`) |
| `rayregen.rs`, `draw.rs` `execute_indirect` | Option `ray_regeneration`, off by default. Before the first of the title's two spatial filters of a reflection (by program hash) in a frame, its half-size noisy light goes through AMD's denoiser 1.2.1 and is copied back in its place. `rayregen/convert.hlsl` puts the title's textures in AMD's form. The context is made on a thread of its own (some 4 s the first time); until then, and where anything needed is missing, the title's reflection stands. Measured outside the game with a made scene in the title's form: 12.4 -> 26.0 dB at roughness 0.10, 9.4 -> 31.0 at 0.25, 8.8 -> 33.1 at 0.45, 1.05 to 1.4 ms of an RX 9060 XT at 640x360 (`rayregen/card_tests.rs`) |
| `descriptor/stage.rs` `copies`, `texture_changed` | Two counts of changes: a texture's change makes only the staged views of its address again, and no longer empties what every draw state keeps of `shadow::find` (its memo, the recorded vertex and index buffers). In play the median was 21 changes a frame and 282 at the 99th percentile |
| `antilag.rs` `before_present` | Anti-Lag 2 beside FSR frame generation on AMD's swap chain. The end-of-frame mark is made without the tick's lock, as the tick may be asleep in the driver's delay waiting for that frame |

A copy handed out as `Lasting` must never be let go: only a piece buffer that `State::settle` cannot end belongs in `LARGE_COPIES`.

A new path that writes a `View::Placed` record must normalize it first (`placed_desc_key`, `normalize_placed_desc`). Otherwise equal views get different shape numbers in release builds, where the assert is off.

Tried and not kept: normal priority for the translator threads (`list/thin.rs`). The average was equal and the 1% low was worse in all three A/B pairs.

Not kept as tried: the thread that records the ray-tracing phase (`phase_queue.rs`) at the priority of the title's jobs (10) while it does. Three laps each: the heavy stretch 31.5 -> 32.1 FPS, but the 1% low 22.0 -> 21.5 and the 0.1% low 19.0 -> 17.2. Priority 9 is in the fourth round.

Fourth round (2026-12-25, for 0.1.4). **Cache: NONE**. In game, three laps of the same route, frame generation off, with the profile learned again: 36.7 -> 38.7 FPS on average, 1% low 22.0 -> 23.2, the heavy last two minutes 31.5 -> 34.0 FPS. The rows were not measured apart from each other, nor from the new profile, and the laps were run at different hours:

| Where | What changed |
| --- | --- |
| `list/thin.rs` `Front::recent`, `put_each`; `host/deferred.rs` `Names`; `draw.rs` `Scratch::viewed` | A recording holds an object bound again and again once, and its buffers are used again. In the model: 108 references and requests for memory -> 24 |
| `descriptor.rs` `STRIPES` | 4,096 record stripes, eight to a line of memory, in place of 64 of a line each: threads seldom meet at one |
| `descriptor.rs` `constants`; `draw/roots.rs` `direct_constants` | A constant view's address and size are read from its record, with no `View` made |
| `phase_queue.rs` `hurried` | The thread that records the ray-tracing phase has priority 9 while it does |
| `vectraseco-hle` `dsp/convolution.rs` `Ahead` | The late part of a long reverb is worked ahead for eight blocks at once. Out of the near caches 1.6 to 2.7 times faster; with the data near and the shared cache disputed it can be slower |
| `host/meter.rs` `PcMemory` | The `hitch:` line says the PC's free memory and what was read from disk since the present before |

Seen once, cause not found: a device removal (0x887A0006) 8 minutes into play with this round's learning build. Not seen again in a session of 68 minutes and three laps.
