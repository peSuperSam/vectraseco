# Notice: origins, contributors and licensing

VectraSeco is licensed under **GPL-3.0-or-later** (see [LICENSE](LICENSE)). It is derived from the following projects, and from the community contributions listed below. This file is the single place where those origins are credited; keep it up to date when contributed work is added or moved.

## Derived from

- **larpcity/larp** (GPL-3.0-or-later), the project VectraSeco started from.
- **[VIctory](https://github.com/Marvisak/VIctory)** (GPL-3.0-or-later).
- Community work from the AMD/RDNA and Windows compatibility ecosystem.

## Contributors credited by name

These credits were previously kept as comments next to the code. They live here now.

| Contributor | Work | Where it was noted |
| --- | --- | --- |
| mihalij | Gamepad tap handling, from larpcity/larp#3596 | `crates/vectraseco-hle/src/modules/gameinput/taps.rs` |
| byburak3525 | Keyboard tap review, from larpcity/larp#3364 | `crates/vectraseco-hle/src/modules/gameinput/taps.rs` |
| vodka | Pager LIFO pool (`24c529a`, larpcity/larp#6758); a finding recorded in `docs/architecture/amd-rdna.md` | `crates/vectraseco-gpu/src/pager.rs` |
| QuantumOracle | Filter of the texture slots a placement shows, from skuza-oss/vodka#4088 (`be442fa`, GPL-3.0) | `crates/vectraseco-gpu/src/texevents/shown.rs` |
| slashkeyvalue (vodka-rdna), FrancescoGrazioso | Committed-hit getters of a ray query read only after a hit, from vodka `6a18028` and `d6710c4` (PR #2060, GPL-3.0) | `crates/vectraseco-shader/src/emit/rayquery.rs`, `shaders/replace/` |
| [clancy-larp](https://github.com/ka1qux/clancy-larp) (`87084edf`, GPL-3.0-or-later), VIctory Bogdy v2.4.0 (ByBogdy), hodenbaer | A sampler's secondary level bias added to the first (idea; the code is ours) | `crates/vectraseco-gpu/src/sampler.rs` |
| [clancy-larp](https://github.com/ka1qux/clancy-larp) (`e942f829`, GPL-3.0-or-later), ExzoTikStyle (larpcity/larp#239), ka1qux | The upscaler's history started anew after a second without a dispatch (idea; the code is ours) | `crates/vectraseco-gpu/src/dlss.rs`, `fsr.rs` |
| [clancy-larp](https://github.com/ka1qux/clancy-larp) (`af36e197`, GPL-3.0-or-later), larp `e06dad522` | A wait after the culling of the distant windows' lights (idea; the code is ours) | `crates/vectraseco-gpu/src/barriers.rs`, `draw.rs` |
| [clancy-larp](https://github.com/ka1qux/clancy-larp) (`b01d5820`, GPL-3.0-or-later) | Changes of textures counted apart from those of buffers (idea; the code is ours) | `crates/vectraseco-gpu/src/descriptor/stage.rs` |
| AMD, FidelityFX SDK Ray Regeneration (denoiser 1.2.1) | The layout of the denoiser's calls (no SDK file is included; its DLL is AMD's, under AMD's licence) | `crates/vectraseco-gpu/src/rayregen.rs` |
| AMD, [Anti-Lag 2 SDK](https://github.com/GPUOpen-LibrariesAndSDKs/AntiLag2-SDK) (MIT) | The layout of the driver's calls (no SDK file is included) | `crates/vectraseco-gpu/src/antilag.rs` |
| vodka | Raw views of a table's constants found again within a list (idea; `draw.rs` there, GPL-3.0) | `crates/vectraseco-gpu/src/draw.rs` |
| [PengVIn](https://radicle.network/nodes/iris.radicle.network/rad%3Az2K8fticzSEZb5PF9YDFk2GHY3V3b) (`bd66bed`, v0.3.0, GPL-3.0-or-later) | The title's entry pool and constants heap running dry: where, and the overflow's bitmap and places in the title's allocator (its `at_pool.rs`, `constant_heap.rs`); the memory behind them is laid out differently here. Keeping the blocks of streamed texture reads instead of clearing new ones (its `spare.rs`). The RT local shadow denoisers' missing 1/9 (its `rt_shadow_denoise.rs`). The low GI temporal resolve's history age (its `temporal_resolve.rs`). Drawing an icon of our own in the title's pause menu (its `pengvin_menu/icon.rs`; the drawing itself is ours). Showing a page of our own in the title's Settings page: its functions, the rows' layout and function tables, the questions and the events (its `pengvin_menu/page.rs`, `item.rs`, `menu.rs`, `accept.rs`; the rows of named values, the tabs and the texts are ours). Writing a value's name in place of its number: the function that gives a part of the screen its text, the three texts of a choice and the members of a part (its `pengvin_menu/hook.rs`, `rows.rs`; the code is ours) | `apps/vectraseco/src/arenas.rs`, `crates/vectraseco-game/src/hooks.rs`, `crates/vectraseco-gpu/src/mips/spare.rs`, `crates/vectraseco-hle/src/settings/pause/icon.rs`, `crates/vectraseco-hle/src/settings/pause/page.rs`, `crates/vectraseco-hle/src/settings/pause/page/item.rs`, `crates/vectraseco-hle/src/settings/pause/page/names.rs`, `crates/vectraseco-shader/src/emit/by_hash/code.rs` |
| maraciuca, ProcyonVan | OptiScaler + MFG Unlocker method (pack: [chelugrasu/larpcity_mfg](https://github.com/chelugrasu/larpcity_mfg)) | `docs/guides/frame-generation.md` |
| Kassadd, javi | Entry in the title's pause menu that opens the settings, and the shared script-event hook, from larpcity/larp#2530 (`2116141`, GPL-3.0-or-later) | `crates/vectraseco-hle/src/scriptevents.rs`, `crates/vectraseco-hle/src/settings/pause.rs`, `crates/vectraseco-hle/src/settings/pause/resources.rs` |

Other upstream references once recorded in source comments: larpcity/larp#2837 (deferral A/Bs, `list/thin/adapt.rs`) and larpcity/larp#1008 (sampler Wine behaviour, `pipeline/samplers.rs`).

## AMD's FidelityFX DLLs in the installer

`VectraSeco-Setup.exe` puts AMD's signed `amd_fidelityfx_*_dx12.dll` files of the FidelityFX SDK in `bin\fsr`, unchanged. They are AMD's, not under this project's GPL:

Copyright (C) Advanced Micro Devices, Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Fonts in the launcher

Anton and Plus Jakarta Sans, under the SIL Open Font License 1.1, through the `@fontsource` packages.

## Not affiliated

VectraSeco contains no game files, executables, or art, sound and text assets from the game. The `.hlsl` files in `shaders/replace/` are replacements for shaders of the game: part of them is the translator's output for the game's own programs turned into HLSL, and part is written by hand from it (see `shaders/replace/README.md`). It is not affiliated with or endorsed by the game's developer or publisher.

## Provenance notes moved out of source comments

These notes sat in code comments (project, commit or author the code was adapted from, as they were written). They live here now; the comments keep only the technical text.

- `apps/vectraseco/src/fgtools.rs`: "(OptiScaler 0.9.5; maraciuca and ProcyonVan's settings)."
- `apps/vectraseco/src/hooks.rs`: "Darner's native output profile (GPL-3.0-or-later). Verify the mode, scale" / "94 MiB (exact Darner 1440p)" / "128 MiB (exact Darner 4K S)" / "Ported from Victory-xmem's `crates/victory-loader/src/range_allocator.rs`" / "(upstream PR #466, by vMohammad24, GPL-3.0-or-later; ported 2026-12-06):"
- `apps/vectraseco/src/mods.rs`: "Darner's packaged layout uses `mfg-unlocker\` (not only `mfg\`)."
- `apps/vectraseco/src/nvprofile.rs`: "Ported from Darner (`nvprofile.rs`, GPL-3.0-or-later)."
- `apps/vectraseco/src/run.rs`: "VIctory-NVIDIA every run on an RTX 5060 Laptop that ended at"
- `crates/vectraseco-game/src/hooks.rs`: "from Victory-xmem (`crates/victory-loader/src/range_allocator.rs`," / "upstream PR #466, by vMohammad24, GPL-3.0-or-later; ported 2026-12-06):" / "The places and globals are ToLIManl/VIctory-Hydra's (ecbd78be7, "Stage 14"); the code here is ours."
- `crates/vectraseco-game/src/prompts/font.rs`: "Ported from Darner (tyr0nsur/Darner, crates/darner-game/src/prompts/font.rs, GPL-3.0-or-later)."
- `crates/vectraseco-gpu/d3d12ma/seh_guard.c`: "AMD compiler guard adapted from iceboerg00/larp-amd fdfe2bd (GPL-3.0)" / "via VGLALALA/vodka-rdna bbd26617. Keep the complete SEH frame in C:"
- `crates/vectraseco-gpu/src/antilag.rs`: "Ported from `eikkapine/jaxe` snapshot `amd` `09023980`, via RedHex"
- `crates/vectraseco-gpu/src/byteviews.rs`: "(From iceboerg00/larp-amd 05e41403.)"
- `crates/vectraseco-gpu/src/descriptor/host.rs`: "the stride; 0 for any other view. (VIctory 4243a96a, by cool_fox" / "Port of iceboerg00/larp-amd (45cc4f60): replacement shaders (`shader-replace`)"
- `crates/vectraseco-gpu/src/descriptor/host/make_view.rs`: "Ported from ReVIctory c8e29fa (staticman256, 2026-12-03," / "victory-gpu/src/descriptor/host.rs)."
- `crates/vectraseco-gpu/src/descriptor/host/stripes.rs`: "Adapted from Darner 710852a (descriptor/host.rs), based on ReVIctory"
- `crates/vectraseco-gpu/src/descriptor/host/tests.rs`: "mark leaves the stride as it was. (After cool_fox 9a6c829d6.)"
- `crates/vectraseco-gpu/src/draw.rs`: "Buffer and texture empties share [`Lasts::Counts`] here (vodka splits them)."
- `crates/vectraseco-gpu/src/draw/viewport.rs`: "Draw the legacy frontend projection on its authored canvas (Darner / DexNom)."
- `crates/vectraseco-gpu/src/hdr.rs`: "Ported from Darner (`host/hdr.rs`, GPL-3.0-or-later)."
- `crates/vectraseco-gpu/src/host/scratch.rs`: "two size classes like vodka `60e4ffd`, capped at [`CARD_CONST_SPARE_MOST`]."
- `crates/vectraseco-gpu/src/host/sendprep.rs`: "Default split floor (pre-R3.3). Vodka's 512 on ≤16T cut CPU/GPU overlap"
- `crates/vectraseco-gpu/src/hudless.rs`: "copy. Mirrors `victory-gpu`'s `streamline.rs` hudless capture." / "blake3's first 16 hex digits), as `victory-gpu` names the same draw."
- `crates/vectraseco-gpu/src/list/thin.rs`: "The design is ReVictory's thin lists (`victory_gpu::list::thin`), made" / "Default ON in VODKA (benchmarked +6.8% city FPS, 100% GPU util); opt out via `LARP_DEFER_LISTS=0`/`off`." / "Batch-aware submission drain (VODKA Wave 8): closes and marks every front"
- `crates/vectraseco-gpu/src/overlay.rs`: "buffer (after Darner's see-through pass, host/overlay.rs)."
- `crates/vectraseco-gpu/src/overlay/painted.rs`: "VIctory and Darner (`painted/*`)."
- `crates/vectraseco-gpu/src/overlay/painted/canvas.rs`: "Ported from the author's own panel (crates/darner-gpu/src/host/blend.rs, their Darner branch)."
- `crates/vectraseco-gpu/src/overlay/painted/paint.rs`: "Ported from the author's own panels for VIctory and Darner (their `hud.rs`): the palette."
- `crates/vectraseco-gpu/src/pager.rs`: "Warm pool cap on hosts with more than 16 GiB of RAM (`vodka` `WARM_CAP_NORMAL`)."
- `crates/vectraseco-gpu/src/pipeline/compiler_guard.rs`: "Narrow port of iceboerg00/larp-amd fdfe2bd (GPL-3.0) via" / "VGLALALA/vodka-rdna bbd26617 (v1.2.3). Only the D3D12 call is in SEH."
- `crates/vectraseco-gpu/src/pipeline/make.rs`: "without waking a worker. Ported from RedHex, from eikkapine/jaxe"
- `crates/vectraseco-gpu/src/pipeline/make/guard.rs`: "(`warm-bad.txt` beside the pipeline blobs). Ported from RedHex's" / "`pipeline/known.rs`, from eikkapine/jaxe amd 09023980: recorded entries"
- `crates/vectraseco-gpu/src/pipeline/make/workers.rs`: "the title's programs (taken from the Darner fork, `0a7cc751e`)."
- `crates/vectraseco-gpu/src/pipeline/samplers.rs`: "The same idea as Darner's static sampler order (TrustNo1/Darner,"
- `crates/vectraseco-gpu/src/rt.rs`: "for its first build (vodka-rdna 48c2cb4, SousaTrashBin 747eec1)."
- `crates/vectraseco-gpu/src/slfg.rs`: "frame generation backend, ported from Darner (`darner-gpu::streamline`,"
- `crates/vectraseco-gpu/src/texevents/upload.rs`: "vodka `3ab56a9`: keep the texture pool at 2 workers on <=16T so" / "Ported from MrEikka/jaxe & VictoryX-dev/Revive#107 (GPL-3.0-or-later)."
- `crates/vectraseco-gpu/src/watch.rs`: "elsewhere; `0`: off). Ported from the Darner fork (`DARNER_GUARD_HOT`," / "copy took alone (the fork larp-amd's bound, c6dc4d8c:"
- `crates/vectraseco-hle/src/mapmouse.rs`: "Ported from Darner (`crates/darner-hle/src/mousehook.rs` and" / "`modules/gameinput.rs`, GPL-3.0, TrustNo1, git.gtahub.st/trustno1/Darner,"
- `crates/vectraseco-hle/src/modules/bink.rs`: "code written anew for VIctory's loader), as carried in" / "CuteBooty/victory-8gb and lobomfz/VIctory-xmem (0a4aadf, 25b1a09);" / "the `VICTORY_` switches renamed `LARP_` for this tree."
- `crates/vectraseco-hle/src/modules/dstorage.rs`: "`vodka-rdna` `ff63505` / `#80`."
- `crates/vectraseco-hle/src/modules/gameinput.rs`: "Ported from Darner / Zettrox's `cgbj-controller-hold.patch` (Z-ROX), GPL-3.0."
- `crates/vectraseco-hle/src/modules/gameinput/bench.rs`: "The benchmark of the F10 menu (larp-amd): a camera ride. A route is recorded"
- `crates/vectraseco-hle/src/modules/gameinput/haptics.rs`: "played on the controller's actuators. Ported from lobomfz/VIctory-xmem#273" / "(`crates/victory-loader/src/haptics.rs`, f9b5585), Windows only."
- `crates/vectraseco-hle/src/modules/gameinput/mouse.rs`: "and Darner bindings.ini names (A, X, Y, B, LB, RB, LS, RS, Menu, View, DpadUp, MoveUp, ...)," / "Raw Input deltas; centre-lock matches Darner/FPS relative-mouse behaviour (#1063)." / "Converts raw mouse counts into a responsive right-stick vector using Darner's" / "Exponential smoothing (~20 ms tau, matching Darner's mnk.rs)" / "Darner radial deadzone clear (0.24 floor, linear to 1.0) preserving exact angle."
- `crates/vectraseco-hle/src/modules/gameinput/playstation.rs`: "like). From lobomfz/VIctory-xmem#273 (`pad_effects.rs`). `None`: the pad's" / "already), 2 L2, 3 R2, 4 the light bar (lobomfz/VIctory-xmem#273)."
- `crates/vectraseco-hle/src/modules/gameinput/ps5_trigger.rs`: "Ported from lobomfz/VIctory-xmem#273 (`pad_effects.rs`, `dualsense.rs`)."
- `crates/vectraseco-hle/src/modules/lifecycle.rs`: "Port of VIctory's constrained-before-quiesced delivery. A desktop host"
- `crates/vectraseco-hle/src/modules/theme.rs`: "dark, `0` leaves the window alone. Ported from Darner (`theme.rs`, GPL-3.0-or-later)."
- `crates/vectraseco-hle/src/modules/xgamesave.rs`: "VIctory's recovery rule: establish a readable version before pruning" / "(Ported from VIctory, GPL-3.0-or-later.)"
- `crates/vectraseco-hle/src/mousehook.rs`: "Ported from Darner (`crates/darner-hle/src/mousehook.rs`, GPL-3.0," / "TrustNo1, git.gtahub.st/trustno1/Darner): the look hook and the radial" / "Radians per mouse count at `sensitivity = 1.0` (Darner's default)."
- `crates/vectraseco-hle/src/settings/look.rs`: "The settings menu's new look, as Darner's F1 menu draws it: the whole" / "The sizes of the new look's text: kept value, message key, scale (as Darner's)." / "As Darner's: the value, its place in the list ("1 / 4"), then both arrows at the right." / "As Darner's tab bar: a narrow strip over the list's width, each tab a light see-through" / "A picture of the look in `LARP_MENU_SHOT` (a .ppm file), to compare with Darner's."
- `crates/vectraseco-hle/src/settings/menu.rs`: "Darner's: a fifth of the game shows through."
- `crates/vectraseco-hle/src/vehicle.rs`: "Ported (reduced) from Darner (`crates/darner-hle/src/mousehook.rs`," / "GPL-3.0, TrustNo1; the same upstream as `crate::mousehook`): the seat read from the"
- `crates/vectraseco-loader/src/callhook.rs`: "Ported from Darner (crates/darner-loader/src/callhook.rs, GPL-3.0, TrustNo1," / "git.gtahub.st/trustno1/Darner, release v2026.12.04.01) for the native mouse camera"
- `crates/vectraseco-loader/src/hooks.rs`: "its thread leaves before it counts (found in VIctory-NVIDIA #1428)."
- `crates/vectraseco-shader/src/emit/bitcode.rs`: "Ported from cool_fox 1e316adbe."
- `crates/vectraseco-shader/src/emit/bitcode/opt/cfg.rs`: "sunlight (iceboerg00/larp-amd 5414ec2, vodka #1158)."
- `crates/vectraseco-shader/src/emit/bitcode/opt/tests.rs`: "Regression from mihalij's review: outer `select(cond, mid, fallback)` makes"
- `crates/vectraseco-shader/src/emit/buffer_tests.rs`: "cool_fox 9a6c829d6 (whose `valu_tests` these follow):" / "(`lower.rs` `norm_quotient`, `exact_norm`; VIctory da82e444). The" / "`shader.rs` `VIEW_INTEGER`; VIctory 4243a96a)." / "crashed the test process in cool_fox's runs)."
- `crates/vectraseco-shader/src/emit/lower.rs`: "AMD BVH structure builder atomic ordering (VIctory-Belobug-AMD 72e748ea /" / "Darner builder_fences): ensures leaf/node writes before an atomic are visible" / "AMD BVH structure builder atomic ordering (VIctory-Belobug-AMD 72e748ea /" / "Darner builder_fences): ensures leaf/node writes before an atomic are visible"
- `crates/vectraseco-shader/src/emit/lower/alu_helpers.rs`: "NVIDIA native FMax/FMin (ported from longroad 630bdb4 / VIctory-RTX 7ef45ba4)." / "Native clamp for med3(x, lo_const, hi_const) (ported from longroad 630bdb4 / Darner)." / "NVIDIA host float fast-path (ported from longroad 630bdb4 / VIctory-RTX 7ef45ba4):"
- `crates/vectraseco-shader/src/emit/lower/export_loop.rs`: "(CS_Gather_Classified_19 256 VGPRs and spills -> 144). Ported from cool_fox 6becc5fc2."
- `crates/vectraseco-shader/src/emit/lower/host_caps.rs`: "VIctory-Belobug-AMD `72e748ea` / Darner `builder_fences`), off by default" / "(`0x887A0006`). Limited to pixel shaders (ported from iceboerg00/larp-amd"
- `crates/vectraseco-shader/src/emit/lower/image_buffer.rs`: "integer, zero- or sign-extended (VIctory 4243a96a, by" / "cool_fox 9a6c829d6: the face network keeps its tensors in"
- `crates/vectraseco-shader/src/emit/lower/mem_views.rs`: "colour's alpha). (VIctory da82e444, by cool_fox 9a6c829d6.)" / "AMD `amdxc64` (RX 9060 XT / 9070 / 9070 XT) crash fix (port of DexNom/VIctory PR 62 / Darner amd.rs):"
- `crates/vectraseco-shader/src/emit/lower/wave_ds.rs`: "Port of Darner `first_thread_init` (`water_shading:CS_TransmissionVolumetrics_Tiled`,"
- `crates/vectraseco-shader/src/emit/mod.rs`: "([`crate::SWITCHES`], and its value as this host takes it). Ported from cool_fox 6becc5fc2." / "takes it). Ported from cool_fox 1e316adbe."
- `crates/vectraseco-shader/src/emit/shader.rs`: "views). After VIctory 4243a96a (by cool_fox 9a6c829d6)." / "(iceboerg00/larp-amd `5d7f95f`)."
- `crates/vectraseco-shader/src/ir.rs`: "to the lanes on the way ([`site_pairs`]; ported from our VIctory commit 077f9da, Bruno" / "left out and the code goes on there. The far jump form is ported from our VIctory commit" / "077f9da (Bruno Magalhães)." / "Port of Darner water mosaic fix (`water_shading:CS_TransmissionVolumetrics_Tiled`):" / "added, for a phi may pass through the ones before it. Ported from our VIctory commit 077f9da" / "(Bruno Magalhães)." / "In [`Reg`] order, which is also index order. Ported from slatefield's" / "sparse register-set walk in VIctory/Darner: most blocks use only a"
- `crates/vectraseco-shader/src/ir/tests.rs`: "The tiled cascade shadow programs' three cases (our VIctory commit 077f9da, Bruno Magalhães),"
- `crates/vectraseco-shader/src/lib.rs`: "rebuild that changed no file here keeps them (the fork larp-amd,"
- `tools/descriptor_locks.rs`: "Compare the actual Larp 64-stripe map with Darner-derived 1024/16384 caps." / "Adapted from Darner scripts/rtx3070/descriptor_locks.rs."
- `docs/architecture/amd-rdna.md`: a finding on `VSECO_HEAP_DIRECT` (vodka: `written_sharded` faster on CPU-bound).
- `docs/guides/environment-variables.md`: `VSECO_SEND_AS_PREPARED_MIN_WEIGHT` note on vodka 16T (`512` regressed avg / 1% low).
- `apps/vectraseco/src/rt_shadows.rs`, `crates/vectraseco-gpu/src/rt_unpack.rs`: the RT local shadow atlas unpacked for the lighting, ported from PengVIn (`rt_local_shadows.rs`, `rt_shadow_unpack.rs`, GPL-3.0-or-later), after Hufflez's Linux build.
