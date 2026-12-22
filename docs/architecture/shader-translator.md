# Shader Translator & IR Architecture (`vectraseco-shader`)

VectraSeco does **not** translate console LLVM bitcode directly (it uses console-specific intrinsics). Instead, it extracts the precompiled **GFX10 (RDNA) machine ISA** and lowers it through two custom SSA IR stages to host **SM 6.6 DXIL**.

---

## 1. Translation Pipeline

```text
Console DXBC Container (dxbc.rs / dxil.rs)
  └─ XDAT -> XBCH (zlib-compressed FSSM payload, native.rs)
       └─ NativeProgram (GFX10 machine ISA + root layout + used resources + ISG1/OSG1/PSG1/PSV0)
            └─ spill::build + ir::build -> ir::Program (1:1 machine SSA, ir.rs)
                 └─ structure::structure -> Structured (BDD lane masks via Bools, structure.rs)
                      └─ io::raise + resource::track
                           └─ emit::lower::lower -> Lower / Shader (lower.rs, shader.rs)
                                └─ bitcode::Module (flat indexed SSA IR, bitcode.rs)
                                     └─ Module::optimise (opt.rs)
                                          └─ HostShader (SM 6.6 DXIL container + binding metadata)
```

### Stage Details

1. **Machine SSA IR (`ir.rs`):**
   - `ir::Program` stores `Vec<Block>`, each holding `Vec<Phi>`, `Vec<Inst>`, and `Exit`.
   - Every `Inst` retains decoded GFX10 `Instruction` + `Fields` alongside explicit `reads: Vec<(Reg, Value)>` and `writes: Vec<(Reg, Value)>`, making `EXEC`, `SCC`, and `M0` explicit SSA values (`Value(u32)`).
   - `spill::build` recovers scalars parked by the console compiler in VGPR lanes (`v_writelane_b32` / `v_readlane_b32`).
2. **Control-Flow Structurization (`structure.rs`):**
   - Reduces `EXEC` and SGPR wave masks (`s_cbranch_execz`, `s_wqm`, compare masks) into per-lane boolean BDD nodes (`Bools` over `Atom`) and per-instruction lane guards, while keeping the CFG reducible for DXIL.
   - Compute shaders whose wave64 cross-lane ops run on wave32 hosts have specialized lowering strategies (`LocalWaves`, `LanePairs`, `WaveWide`, `without_early_outs`, `without_skips`).
3. **Scalar DXIL IR (`emit/bitcode.rs` & `emit/lower.rs`):**
   - `TypeDef` only models scalar/aggregate types (`Void`, `Int`, `Float`, `Double`, `Ptr`, `Struct`, `Array`, `Func` — no SIMD vector types, because GFX10 ISA is already scalar/per-lane per dword).
   - `bitcode::Module` stores instructions, blocks, types, and constants in flat `Vec`s indexed by `V::Inst(u32)`, `V::Const(u32)`, `Ty(u32)`.

---

## 2. Optimization Passes (`emit/bitcode/opt.rs`)

`Module::optimise(passes)` runs up to 8 fixed-point iterations controlled by `VSECO_SHADER_OPT` / `VSECO_SHADER_OPT` (`DEFAULT = 127`; active `639` adds `GUARDED`):

| Bit | Pass | Role | Default |
| --- | --- | --- | --- |
| `1` | `DEAD` | Dead code, unused function, and unused table elimination (`drop_dead_insts`) | On |
| `2` | `FOLD` | Integer constant folding, algebraic identities, `FloatNonNeg`/`ProofMemo` select folding, legacy-multiply guards that only pick an unseen zero sign (`zero_sign.rs`), `prune`, `branch_on_plain_conditions`, `simplify_cfg` | On |
| `4` | `REUSE` | Dominator-based CSE/GVN (`merge`) | On |
| `8` | `FACTS` | Path-sensitive fact propagation from dominating branches | On |
| `16` | `LOADS` | Intra-block load deduplication + `coalesce_raw_loads` | On |
| `64` | `FIXED` | Cross-block load reuse on read-only buffers and host metadata tables | On |
| `32` | `FIRST` | Wave64-as-two-wave32 `v_readfirstlane` exchange skip where `EXEC` is full | On |
| `128` | `HOIST` | Dominator hoisting for uniform `createHandleFromHeap` + `annotateHandle` | Opt-in |
| `256` | `LICM` | Loop-Invariant Code Motion for pure/bounded operations | Opt-in |
| `512` | `GUARDED` | Backward demand propagation of dominating guard facts (`guarded_facts.rs`) | Opt-in (`639`) |

---

## 3. Known Architectural Bottlenecks in the Translator

1. **No VGPR Live-Range / Rematerialization Pass:** Structurizing `EXEC` into scalar `if`/phi diamonds lengthens value lifetimes across loops and blocks; heavy CS/PS shaders reach 144–256 VGPRs and low wave occupancy in RGP (`opt.rs` has no register-pressure pass yet, and `HOIST`/`LICM` are off in `DEFAULT`).
2. **Per-Instruction Heap Allocations:** `ir::Inst` (`reads`/`writes` `Vec`), `bitcode::Op` (`Call(u32, Vec<V>)`, `Phi(Vec)`, `Gep(..., Vec)`), and `Lower` (dozens of `HashMap`/`HashSet`/`BTreeMap` fields) allocate heavily on the heap during cold translation of the ~25,751-shader corpus.

Generic AMD translator PRs with measured frame-time wins are exhausted after `#3458`. Further GPU-time work is per-shader ISA (VGPR cap + scratch, wave64 PS, root-SGPR pressure) — see [AMD RDNA as-built](amd-rdna.md). Do not turn on `HOIST`/`LICM` by default without an RGP A/B.

Untested hypotheses, to try only against a named hot shader: rematerialize cheap pure values where VGPR pressure peaks, and force wave32 on selected compute shaders.

**Rounding invariant:** never add fast-math flags to, or reassociate, the binade `fadd` in `Lower::f16_bits_rne` (`emit/lower/alu_helpers.rs`): its ties-to-even rounding depends on an exact IEEE-754 add. The same holds for `Lower::f16_rounded`, which rounds ahead of the driver's own conversion on AMD hosts (NVIDIA and WARP keep the bit form). After a change to either, run `cargo test -p vectraseco-shader --lib f16_narrowing -- --include-ignored` on an AMD card: it compares all 2^32 inputs in about two seconds.

**First-lane reads of heap indices:** on AMD's Windows driver a pixel shader's descriptor indices go through `WaveReadLaneFirst` (`VSECO_HEAP_FIRST_LANE`), which that driver turns into about eight vector operations because wave operations leave helper lanes out. After the passes, `Module::reduce_equal_first_lanes` (`emit/bitcode/one_value.rs`) makes the read `WaveActiveMax` where the index is made of constants and memory alone, so every lane holds the same bits: free where the driver has the index in a scalar register, still one value for the wave where it has not. Keep the maximum: the minimum of no lanes (helper lanes alone) is `0xFFFFFFFF`, past any heap. Indices made of a phi, a program input or another lane's value keep the first-lane read; these are the ones the driver holds in vector registers.

**Raw offsets:** a sum tested for its carry becomes vector code on gfx1200, even when both terms are scalar. Offsets into views that begin early are clamped before the shift is added (`Shader::shifted_offset`), which gives the same address on the scalar unit.
