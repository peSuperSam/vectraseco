//! Operand reads, float and integer ALU helpers and lane-mask atoms: `operand`, `fsrc`, the f16 conversions, `med3`, `legacy_mul`, `boolean` and `atom`.
//!
//! Code motion out of `lower.rs`: bodies unchanged; the methods are `pub(super)`
//! so the parent and its siblings keep calling them.

use super::*;

impl<'a> Lower<'a> {
    pub(super) fn operand(&mut self, inst: &Inst, op: &Operand) -> Result<V, Why> {
        match *op {
            Operand::Scalar { code: NULL, .. } => Ok(self.s.m.i32(0)),
            Operand::Scalar { code, .. } => {
                let v = inst.read(Reg::S(code)).ok_or("an unread operand")?;
                self.i32_of(v)
            }
            Operand::Vector { reg, .. } => {
                let v = inst.read(Reg::V(reg)).ok_or("an unread operand")?;
                self.i32_of(v)
            }
            Operand::Const(c) => crate::resource::inline(c)
                .map(|x| self.s.m.i32(x))
                .ok_or("a special operand (vccz, execz, scc, lds_direct)"),
            Operand::Literal(x) => Ok(self.s.m.i32(x)),
            Operand::Attr { .. } => Err("an attribute operand"),
        }
    }

    /// An operand read as f16 data: GFX10 puts an inline f16 constant in
    /// the low half of the operand (upstream PR #637, checked there against
    /// the instruction encodings; the half-and-half reading taken from PR
    /// #458 gave the high half the constant too).
    pub(super) fn f16_operand(&mut self, inst: &Inst, op: &Operand) -> Result<V, Why> {
        match *op {
            Operand::Const(c @ 240..=248) => Ok(self.s.m.i32(inline_f16(c))),
            _ => self.operand(inst, op),
        }
    }

    pub(super) fn as_float(&mut self, x: V) -> V {
        self.s.m.cast(self.cur, Cast::Bitcast, x, self.s.t.f32)
    }

    pub(super) fn as_int(&mut self, f: V) -> V {
        self.s.m.cast(self.cur, Cast::Bitcast, f, self.s.t.i32)
    }

    /// The SDWA operand selection of source `k`: a byte or word of the
    /// dword, zero- or sign-extended (none: the whole dword).
    pub(super) fn sdwa_src(inst: &Inst, k: usize) -> Option<(u8, bool)> {
        let Fields::Valu(v) = &inst.fields else {
            return None;
        };
        let s = v.sdwa?;
        let sel = *s.src_sel.get(k)?;
        let sext = s.sext >> k & 1 != 0;
        (sel < 6).then_some((sel, sext))
    }

    /// Bits `sel` (0-3 a byte, 4-5 a word) of `x`, extended.
    pub(super) fn select_bits(&mut self, x: V, sel: u8, sext: bool) -> V {
        let c = self.cur;
        let (width, at) = if sel < 4 {
            (8, 8 * sel)
        } else {
            (16, 16 * (sel - 4))
        };
        let left = self.s.m.i32(u32::from(32 - width - at));
        let t = self.s.m.bin(c, Bin::Shl, x, left);
        let right = self.s.m.i32(32 - u32::from(width));
        let op = if sext { Bin::AShr } else { Bin::LShr };
        self.s.m.bin(c, op, t, right)
    }

    /// A float source with its abs/neg modifiers.
    pub(super) fn fsrc(&mut self, inst: &Inst, k: usize) -> Result<V, Why> {
        let Fields::Valu(v) = &inst.fields else {
            unreachable!()
        };
        let op = *v.src.get(k).ok_or("a missing operand")?;
        let selected = Self::sdwa_src(inst, k);
        let mut f = match op {
            _ if selected.is_some() => {
                let (sel, sext) = selected.expect("checked");
                let x = self.operand(inst, &op)?;
                let x = self.select_bits(x, sel, sext);
                self.as_float(x)
            }
            _ if k == 0 && self.src0.is_some() => {
                let x = self.src0.expect("checked");
                self.as_float(x)
            }
            Operand::Vector { reg, .. } | Operand::Scalar { code: reg, .. }
                if !matches!(op, Operand::Scalar { code: NULL, .. }) =>
            {
                let r = if matches!(op, Operand::Vector { .. }) {
                    Reg::V(reg)
                } else {
                    Reg::S(reg)
                };
                let val = inst.read(r).ok_or("an unread operand")?;
                match self.floats.get(&val) {
                    Some(&f) => f,
                    None => {
                        let x = self.i32_of(val)?;
                        self.as_float(x)
                    }
                }
            }
            _ => {
                let x = self.operand(inst, &op)?;
                self.as_float(x)
            }
        };
        if v.abs >> k & 1 != 0 {
            f = self.unary(6, f);
        }
        if v.neg >> k & 1 != 0 {
            let z = self.s.m.f32(0x8000_0000);
            f = self.s.m.bin(self.cur, Bin::Sub, z, f);
        }
        Ok(f)
    }

    /// Whether [`Self::fsrc`] reads sources `j` and `k` of `inst` as one value: the
    /// same operand with the same selection and modifiers, neither replaced by
    /// another lane's value ([`Self::src0`]).
    pub(super) fn same_fsrc(&self, inst: &Inst, j: usize, k: usize) -> bool {
        let Fields::Valu(v) = &inst.fields else {
            return false;
        };
        let replaced = |i: usize| i == 0 && self.src0.is_some();
        let modifiers = |i: usize| (v.abs >> i & 1, v.neg >> i & 1);
        v.src.get(j).is_some()
            && v.src.get(j) == v.src.get(k)
            && !replaced(j)
            && !replaced(k)
            && Self::sdwa_src(inst, j) == Self::sdwa_src(inst, k)
            && modifiers(j) == modifiers(k)
    }

    pub(super) fn src(&mut self, inst: &Inst, k: usize) -> Result<V, Why> {
        let Fields::Valu(v) = &inst.fields else {
            unreachable!()
        };
        let op = *v.src.get(k).ok_or("a missing operand")?;
        if v.abs >> k & 1 != 0 || v.neg >> k & 1 != 0 {
            return Err("integer operand modifiers");
        }
        match self.src0 {
            Some(x) if k == 0 => Ok(x),
            _ => {
                let x = self.operand(inst, &op)?;
                Ok(match Self::sdwa_src(inst, k) {
                    Some((sel, sext)) => self.select_bits(x, sel, sext),
                    None => x,
                })
            }
        }
    }

    pub(super) fn unary(&mut self, op: u32, f: V) -> V {
        self.s.op(
            self.cur,
            "unary.f32",
            Attr::ReadNone,
            self.s.t.f32,
            op,
            &[f],
        )
    }

    pub(super) fn binary(&mut self, op: u32, a: V, b: V) -> V {
        self.s.op(
            self.cur,
            "binary.f32",
            Attr::ReadNone,
            self.s.t.f32,
            op,
            &[a, b],
        )
    }

    /// The hardware's maximum (`max`) or minimum of two floats: as DXIL's
    /// FMax/FMin, but -0 orders below +0 (RDNA2 ISA, `v_max_f32`), where
    /// the compare and select DXIL specifies gives either zero.
    pub(super) fn max_min(&mut self, max: bool, a: V, b: V) -> V {
        let c = self.cur;
        let r = self.binary(if max { 35 } else { 36 }, a, b);
        // NVIDIA native FMax/FMin.
        if host_float_bits() & 1 != 0 {
            return r;
        }
        let (ia, ib) = (self.as_int(a), self.as_int(b));
        let either = self.s.m.bin(c, Bin::Or, ia, ib);
        let magnitude = self.s.m.i32(0x7FFF_FFFF);
        let either = self.s.m.bin(c, Bin::And, either, magnitude);
        let zero = self.s.m.i32(0);
        let zeros = self.s.m.cmp(c, pred::EQ, either, zero);
        // Of two zeros, +0 unless both are -0 (max), -0 unless neither (min).
        let op = if max { Bin::And } else { Bin::Or };
        let sign = self.s.m.bin(c, op, ia, ib);
        let signed = self.as_float(sign);
        self.s.m.select(c, zeros, signed, r)
    }

    pub(super) fn fmad(&mut self, a: V, b: V, c: V) -> V {
        self.s.op(
            self.cur,
            "tertiary.f32",
            Attr::ReadNone,
            self.s.t.f32,
            46,
            &[a, b, c],
        )
    }

    /// Whether a rounding to a whole number ([`RCP_QUANTIZERS`]) reads the reciprocal `inst`
    /// writes after at most [`RCP_QUANT_DEPTH`] float multiplies or adds ([`RCP_CARRIERS`]);
    /// moves, selects and phis count none. Only there is a quotient one ULP off a whole step
    /// off (the title's `ceil(w * rcp(w / 2))`); elsewhere it stays one ULP, which is not worth
    /// [`Self::rcp_rounded`]'s cost in every shader.
    // shortcut: not followed, so left one ULP off where the host is: float compares
    // (`x * rcp(y) >= k` steps as `ceil` does), two carriers or more before the rounding, a
    // clamp (`v_med3_f32`) before it, the reciprocal as `v_mac`/`v_fmac`'s accumulator, and a
    // select with a modifier on either input.
    pub(super) fn rcp_quantized(&self, inst: &Inst) -> bool {
        let p = self.x.p;
        let r = &self.readers;
        let mut best: HashMap<Value, u32> = HashMap::new();
        let mut work: Vec<(Value, u32)> =
            inst.writes.iter().filter(|w| matches!(w.0, Reg::V(_))).map(|w| (w.1, 0)).collect();
        while let Some((val, depth)) = work.pop() {
            if best.get(&val).is_some_and(|&d| d <= depth) {
                continue;
            }
            best.insert(val, depth);
            for &phi in r.phis.get(&val).into_iter().flatten() {
                work.push((phi, depth));
            }
            for &(b, i) in r.insts.get(&val).into_iter().flatten() {
                let u = &p.blocks[b].insts[i];
                let operands = crate::ir::operand_reads(p, u);
                let regs: Vec<Reg> = u
                    .reads
                    .iter()
                    .filter(|rd| rd.1 == val && operands.contains(&rd.0))
                    .map(|rd| rd.0)
                    .collect();
                if regs.is_empty() {
                    continue;
                }
                if RCP_QUANTIZERS.contains(&u.name()) {
                    return true;
                }
                let next = if is_type_neutral_passthrough(u, &regs) {
                    depth
                } else if RCP_CARRIERS.contains(&u.name()) && depth < RCP_QUANT_DEPTH {
                    depth + 1
                } else {
                    continue;
                };
                for &(wr, w) in &u.writes {
                    if matches!(wr, Reg::V(_) | Reg::S(_)) {
                        work.push((w, next));
                    }
                }
            }
        }
        false
    }

    /// `r`, the host's quotient `1 / a` (within a few ULP), moved to the reciprocal rounded
    /// to nearest. With `a = ma * 2^i` and `r = mr * 2^j` (24-bit mantissas, the hidden bit
    /// set), `ma * mr` is near 2^46 or 2^47, both multiples of 2^32, so its low 32 bits
    /// taken as signed are `d`, the product's distance from that power of two, exactly. One
    /// ULP of `r` moves `d` by `ma`, so `d / ma` (taken as `d` times `r` scaled to `1 / ma`,
    /// powers of two only) estimates how many ULPs `r` is off; `r` steps back by that, rounded,
    /// and one check then takes the last step: `r` is the rounded reciprocal where
    /// `|2d| < ma` (never equal: `1 / a` is not a midpoint). The estimate is within a ULP even
    /// when `r` sits across a power of two from the answer. `a` outside exponents 1..=251
    /// (zero, denormals, infinities, NaN, and those whose reciprocal is near or below the
    /// smallest normal, where the host may flush it) keeps the quotient as it is
    /// ([`rcp_rounded_bits`] is the same on the CPU).
    pub(super) fn rcp_rounded(&mut self, a: V, r: V) -> V {
        let c = self.cur;
        let k = |l: &mut Self, v: u32| l.s.m.i32(v);
        let ab = self.as_int(a);
        let r0 = self.as_int(r);
        let (frac, hidden) = (k(self, 0x7F_FFFF), k(self, 0x80_0000));
        let (zero, one, k23, k255) = (k(self, 0), k(self, 1), k(self, 23), k(self, 255));
        let ma = self.s.m.bin(c, Bin::And, ab, frac);
        let ma = self.s.m.bin(c, Bin::Or, ma, hidden);
        let e = self.s.m.bin(c, Bin::LShr, ab, k23);
        let e = self.s.m.bin(c, Bin::And, e, k255);
        let e1 = self.s.m.bin(c, Bin::Sub, e, one);
        let top = k(self, RCP_EXP_MAX - 1);
        let normal = self.s.m.cmp(c, pred::IULE, e1, top);
        let mr = self.s.m.bin(c, Bin::And, r0, frac);
        let mr = self.s.m.bin(c, Bin::Or, mr, hidden);
        let d = self.s.m.bin(c, Bin::Mul, ma, mr);
        // `1 / ma` = |r| * 2^(e - 127) * 2^-23; `a`'s exponent bits as a float are 2^(e - 127)
        let (abs, exp) = (k(self, 0x7FFF_FFFF), k(self, 0x7F80_0000));
        let inv = self.s.m.bin(c, Bin::And, r0, abs);
        let inv = self.as_float(inv);
        let scale = self.s.m.bin(c, Bin::And, ab, exp);
        let scale = self.as_float(scale);
        let inv = self.s.m.bin(c, Bin::Mul, inv, scale);
        let ulp = self.s.m.f32(0x3400_0000);
        let inv = self.s.m.bin(c, Bin::Mul, inv, ulp);
        let df = self.s.m.cast(c, Cast::SiToFp, d, self.s.t.f32);
        let off = self.s.m.bin(c, Bin::Mul, df, inv);
        let off = self.unary(26, off);
        let off = self.s.m.cast(c, Cast::FpToSi, off, self.s.t.i32);
        let rb = self.s.m.bin(c, Bin::Sub, r0, off);
        let mr = self.s.m.bin(c, Bin::And, rb, frac);
        let mr = self.s.m.bin(c, Bin::Or, mr, hidden);
        let d = self.s.m.bin(c, Bin::Mul, ma, mr);
        let d2 = self.s.m.bin(c, Bin::Shl, d, one);
        let nma = self.s.m.bin(c, Bin::Sub, zero, ma);
        let high = self.s.m.cmp(c, pred::SGT, d2, ma);
        let down = self.s.m.select(c, high, one, zero);
        let rb = self.s.m.bin(c, Bin::Sub, rb, down);
        let low = self.s.m.cmp(c, pred::SLT, d2, nma);
        let up = self.s.m.select(c, low, one, zero);
        let rb = self.s.m.bin(c, Bin::Add, rb, up);
        let rb = self.s.m.select(c, normal, rb, r0);
        self.as_float(rb)
    }

    /// `f` narrowed to an f16 in the low bits as the console's 16-bit float results are:
    /// rounded as MODE's field for them says at this point ([`round16`]), toward zero
    /// where the program set that (the title does around its 16-bit interpolation), else
    /// to nearest even ([`Self::f16_bits`]). (`f` is an f32 result of halves here;
    /// rounding it again to 16 bits gives the rounding of the exact result, 24 bits being
    /// more than twice 11 and two.)
    // shortcut: rounding toward +-infinity, or a mode not known at this point (paths that
    // set it differently join, or a write of a register), rounds to nearest even; the
    // title has neither.
    pub(super) fn f16_narrow(&mut self, f: V) -> V {
        let rtz = self.mode16 == Some(3);
        self.f16_bits(f, rtz)
    }

    /// `f` as an f16 in the low bits, rounded toward zero (`rtz`) or to nearest even, on
    /// the bits: the host's own conversion rounds as it likes (D3D lets `f32tof16` round
    /// toward zero; NVIDIA's, AMD's and WARP's do). f32 denormals read as zero (they round
    /// to a zero either way); an overflow is infinity to nearest, the largest half toward
    /// zero; a NaN keeps the top of its payload, quieted (as RDNA2 converts). AMD's
    /// conversion does just that toward zero, so an AMD host takes it, to nearest even
    /// after [`Self::f16_rounded`]; other hosts may give one NaN for all.
    pub(super) fn f16_bits(&mut self, f: V, rtz: bool) -> V {
        if host_is_amd() {
            let f = if rtz { f } else { self.f16_rounded(f) };
            return self
                .s
                .op(self.cur, "legacyF32ToF16", Attr::ReadNone, self.s.t.i32, 130, &[f]);
        }
        if !rtz {
            // The nearest-even branches below are kept as the reference this
            // conversion-free form must match; `rne_tests` compares them.
            return self.f16_bits_rne(f);
        }
        let c = self.cur;
        let x = self.as_int(f);
        let k = |l: &mut Self, v: u32| l.s.m.i32(v);
        let (k13, k16, k31) = (k(self, 13), k(self, 16), k(self, 31));
        let t = self.s.m.bin(c, Bin::LShr, x, k16);
        let m = k(self, 0x8000);
        let sign = self.s.m.bin(c, Bin::And, t, m);
        let m = k(self, 0x7FFF_FFFF);
        let a = self.s.m.bin(c, Bin::And, x, m);
        // Normal halves: the exponent rebased, the mantissa rounded.
        let bias = k(self, 0x3800_0000);
        let rebased = self.s.m.bin(c, Bin::Sub, a, bias);
        let normal = if rtz {
            self.s.m.bin(c, Bin::LShr, rebased, k13)
        } else {
            let one = k(self, 1);
            let lsb = self.s.m.bin(c, Bin::LShr, rebased, k13);
            let lsb = self.s.m.bin(c, Bin::And, lsb, one);
            let half = k(self, 0xFFF);
            let up = self.s.m.bin(c, Bin::Add, rebased, half);
            let up = self.s.m.bin(c, Bin::Add, up, lsb);
            self.s.m.bin(c, Bin::LShr, up, k13)
        };
        let (inf, big) = (k(self, 0x7C00), k(self, if rtz { 0x7BFF } else { 0x7C00 }));
        let over = self.s.m.cmp(c, pred::IUGE, normal, inf);
        let normal = self.s.m.select(c, over, big, normal);
        let infinity = k(self, 0x7F80_0000);
        let is_inf = self.s.m.cmp(c, pred::EQ, a, infinity);
        let normal = self.s.m.select(c, is_inf, inf, normal);
        // Denormal halves: the mantissa shifted into units of 2^-24.
        let k23 = k(self, 23);
        let e = self.s.m.bin(c, Bin::LShr, a, k23);
        let k126 = k(self, 126);
        let s = self.s.m.bin(c, Bin::Sub, k126, e);
        let far = self.s.m.cmp(c, pred::IUGT, s, k31);
        let s = self.s.m.select(c, far, k31, s);
        let (frac, hidden, zero) = (k(self, 0x7F_FFFF), k(self, 0x80_0000), k(self, 0));
        let mant = self.s.m.bin(c, Bin::And, a, frac);
        let mant = self.s.m.bin(c, Bin::Or, mant, hidden);
        let f32_denormal = self.s.m.cmp(c, pred::EQ, e, zero);
        let mant = self.s.m.select(c, f32_denormal, zero, mant);
        let q = self.s.m.bin(c, Bin::LShr, mant, s);
        let den = if rtz {
            q
        } else {
            let one = k(self, 1);
            let s1 = self.s.m.bin(c, Bin::Sub, s, one);
            let half = self.s.m.bin(c, Bin::LShr, mant, s1);
            let half = self.s.m.bin(c, Bin::And, half, one);
            let below = self.s.m.bin(c, Bin::Shl, one, s1);
            let below = self.s.m.bin(c, Bin::Sub, below, one);
            let rest = self.s.m.bin(c, Bin::And, mant, below);
            let rest = self.s.m.cmp(c, pred::NE, rest, zero);
            let rest = self.s.m.cast(c, Cast::ZExt, rest, self.s.t.i32);
            let lsb = self.s.m.bin(c, Bin::And, q, one);
            let tie = self.s.m.bin(c, Bin::Or, rest, lsb);
            let up = self.s.m.bin(c, Bin::And, half, tie);
            self.s.m.bin(c, Bin::Add, q, up)
        };
        let min_normal = k(self, 0x3880_0000);
        let small = self.s.m.cmp(c, pred::IULT, a, min_normal);
        let r = self.s.m.select(c, small, den, normal);
        let is_nan = self.s.m.cmp(c, pred::IUGT, a, infinity);
        let payload = self.s.m.bin(c, Bin::LShr, a, k13);
        let (low10, quiet) = (k(self, 0x3FF), k(self, 0x7E00));
        let payload = self.s.m.bin(c, Bin::And, payload, low10);
        let nan = self.s.m.bin(c, Bin::Or, payload, quiet);
        let r = self.s.m.select(c, is_nan, nan, r);
        self.s.m.bin(c, Bin::Or, r, sign)
    }

    /// [`Self::f16_bits`] to nearest even, on every host, with no conversion instruction
    /// (17 DXIL operations against the bit path's 42; issue 3299). `s = |f| + C` with
    /// `C = 2^(max(e, -14) + 13)` stays in C's binade, where one f32 ULP is one f16 ULP at
    /// f's exponent (2^-24 in the f16 denormal range) and C is an even multiple of it, so
    /// the `fadd` rounds |f| to the f16 grid, ties to even. Inside one binade the bits are
    /// affine in the value, and so are the f16 bits: with `n` the biased exponent, at least
    /// 113, `half = bits(s) - bits(C) + (n - 113) * 2^10`. f16 denormals (`n = 113`) are
    /// `bits(s) - bits(C)`; the carry out of the binade is the next exponent, and |f|
    /// clamped to 65520 carries to infinity (the clamp also takes infinity and NaN there).
    /// An f32 denormal that the `fadd` flushes reads as zero, which is its f16 result too.
    /// It needs only a correctly rounded `fadd`, as the pre-round of #2575 does. The same
    /// bits as the bit path for all 2^32 inputs on the CPU (with and without FTZ) and on an
    /// RTX 5070 Ti (driver 610.88); `rne_tests` checks the model below.
    pub(super) fn f16_bits_rne(&mut self, f: V) -> V {
        let c = self.cur;
        let k = |l: &mut Self, v: u32| l.s.m.i32(v);
        let i32t = self.s.t.i32;
        let x = self.as_int(f);
        let m = k(self, 0x7FFF_FFFF);
        let a = self.s.m.bin(c, Bin::And, x, m);
        let top = k(self, 0x477F_F000);
        let ac = self.s.op(c, "binary.i32", Attr::ReadNone, i32t, 40, &[a, top]); // UMin
        let k23 = k(self, 23);
        let n = self.s.m.bin(c, Bin::LShr, ac, k23);
        let lo = k(self, 113);
        let n = self.s.op(c, "binary.i32", Attr::ReadNone, i32t, 39, &[n, lo]); // UMax
        let cb = self.s.m.bin(c, Bin::Shl, n, k23);
        let k13 = k(self, 13 << 23);
        let cb = self.s.m.bin(c, Bin::Add, cb, k13);
        let (af, cf) = (self.as_float(ac), self.as_float(cb));
        // This add must stay a plain, flagless fadd: fast-math flags or a
        // (a + C) - C fold would break the exact rounding below.
        let s = self.s.m.bin(c, Bin::Add, af, cf);
        let s = self.as_int(s);
        let step = k(self, F16_RNE_STEP);
        let h = self.s.m.bin(c, Bin::Mul, n, step);
        let h = self.s.m.bin(c, Bin::Add, h, s);
        // A NaN keeps the top of its payload, quieted: ((a >> 13) | 0x200) - 0x38000 is
        // 0x7E00 | a[22:13]. Both arms carry +K, taken off with the sign below.
        let infinity = k(self, 0x7F80_0000);
        let is_nan = self.s.m.cmp(c, pred::IUGT, a, infinity);
        let k13 = k(self, 13);
        let p = self.s.m.bin(c, Bin::LShr, a, k13);
        let quiet = k(self, 0x200);
        let p = self.s.m.bin(c, Bin::Or, p, quiet);
        let nk = k(self, F16_RNE_K.wrapping_sub(0x38000));
        let nan = self.s.m.bin(c, Bin::Add, p, nk);
        let h = self.s.m.select(c, is_nan, nan, h);
        // The half is below 0x8000, so its sign is added.
        let k16 = k(self, 16);
        let t = self.s.m.bin(c, Bin::LShr, x, k16);
        let sm = k(self, 0x8000);
        let sign = self.s.m.bin(c, Bin::And, t, sm);
        let mk = k(self, F16_RNE_K.wrapping_neg());
        let sign = self.s.m.bin(c, Bin::Add, sign, mk);
        self.s.m.bin(c, Bin::Add, h, sign)
    }

    /// `f` rounded to nearest even at an f16's precision, as an f32 the AMD
    /// driver's own conversion (`v_cvt_pk_rtz_f16_f32`, toward zero) takes
    /// over exactly: with it 10 or 11 full-rate operations in place of 16
    /// with a quarter-rate multiply, and one conversion for two halves
    /// packed into a dword (gfx1200).
    ///
    /// As in [`Self::f16_bits_rne`], a sum with `C` rounds on the f16 grid.
    /// Here `C = 1.5 * 2^(max(e, -14) + 13)`, so the sum stays in C's binade
    /// for either sign of `f`, and `(f + C) - C` is the rounded value (the
    /// difference is exact). Its zero is always +0: the sign is put back. A
    /// finite value from 65520 on is 2^16 or more by then: 2^112 times that
    /// overflows to infinity, and what does not comes back exactly. `C` is
    /// finite for an infinity or a NaN, which pass through with their payload.
    fn f16_rounded(&mut self, f: V) -> V {
        let c = self.cur;
        let k = |l: &mut Self, v: u32| l.s.m.i32(v);
        let f32t = self.s.t.f32;
        let x = self.as_int(f);
        let exponent = k(self, 0x7F80_0000);
        let e = self.s.m.bin(c, Bin::And, x, exponent);
        let e = self.as_float(e);
        let (least, most) = (self.s.m.f32(0x3880_0000), self.s.m.f32(0x4780_0000)); // 2^-14, 2^16
        let e = self.s.op(c, "binary.f32", Attr::ReadNone, f32t, 35, &[e, least]); // FMax
        let e = self.s.op(c, "binary.f32", Attr::ReadNone, f32t, 36, &[e, most]); // FMin
        let k13 = self.s.m.f32(0x4640_0000); // 1.5 * 2^13
        let cf = self.s.m.bin(c, Bin::Mul, e, k13);
        // Plain, flagless operations: folding `(f + C) - C` or the two
        // scales would undo the rounding.
        let s = self.s.m.bin(c, Bin::Add, f, cf);
        let y = self.s.m.bin(c, Bin::Sub, s, cf);
        let y = self.as_int(y);
        let (magnitude, sign) = (k(self, 0x7FFF_FFFF), k(self, 0x8000_0000));
        let y = self.s.m.bin(c, Bin::And, y, magnitude);
        let sign = self.s.m.bin(c, Bin::And, x, sign);
        let y = self.s.m.bin(c, Bin::Or, y, sign);
        let y = self.as_float(y);
        let (up, down) = (self.s.m.f32(0x7780_0000), self.s.m.f32(0x0780_0000)); // 2^112, 2^-112
        let y = self.s.m.bin(c, Bin::Mul, y, up);
        self.s.m.bin(c, Bin::Mul, y, down)
    }

    /// Native 1-op DXIL `Ibfe` (51) / `Ubfe` (52): extracts `width[4:0]` bits
    /// starting at `off[4:0]` from `a`, sign-extended when `signed` (0 when
    /// `width[4:0] == 0`; arithmetic/logical shift by `off[4:0]` when
    /// `width[4:0] + off[4:0] >= 32`). Bit-exact with RDNA2 `v_bfe_u32/i32`.
    pub(super) fn bfe_op(&mut self, a: V, off: V, width: V, signed: bool) -> V {
        let op = if signed { 51 } else { 52 };
        self.s
            .op(self.cur, "tertiary.i32", Attr::ReadNone, self.s.t.i32, op, &[width, off, a])
    }

    /// `s_bfe_u32`/`s_bfe_i32`: `b` holds the offset in bits 0-4 and the width in bits
    /// 16-22 (0..127). Widths from 32 on take all remaining bits, which
    /// [`Self::bfe_op`] alone does not (it reads `width[4:0]`).
    pub(super) fn s_bfe(&mut self, a: V, b: V, signed: bool) -> V {
        let c = self.cur;
        if let Some(bk) = self.s.m.int_value(b) {
            let bk = bk as u32;
            let off_k = bk & 31;
            let w_k = (bk >> 16) & 0x7F;
            if w_k == 0 {
                self.s.m.i32(0)
            } else if w_k >= 32 {
                let sh = self.s.m.i32(off_k);
                self.s
                    .m
                    .bin(c, if signed { Bin::AShr } else { Bin::LShr }, a, sh)
            } else {
                let (wk, ok) = (self.s.m.i32(w_k), self.s.m.i32(off_k));
                self.bfe_op(a, ok, wk, signed)
            }
        } else {
            let (k16, k127, k31, k32) = (
                self.s.m.i32(16),
                self.s.m.i32(0x7F),
                self.s.m.i32(31),
                self.s.m.i32(32),
            );
            let w = self.s.m.bin(c, Bin::LShr, b, k16);
            let w = self.s.m.bin(c, Bin::And, w, k127);
            let full = self.s.m.cmp(c, pred::IUGE, w, k32);
            let off = self.s.m.bin(c, Bin::And, b, k31);
            let all = self
                .s
                .m
                .bin(c, if signed { Bin::AShr } else { Bin::LShr }, a, off);
            let part = self.bfe_op(a, off, w, signed);
            self.s.m.select(c, full, all, part)
        }
    }

    /// Whether an f32 value is NaN, tested in integer arithmetic so host
    /// drivers (such as NVIDIA) do not fold `fcmp uno` away under fast-math.
    pub(super) fn is_nan_f32(&mut self, f: V) -> V {
        let c = self.cur;
        let bits = self.as_int(f);
        let mask = self.s.m.i32(0x7FFF_FFFF);
        let abs = self.s.m.bin(c, Bin::And, bits, mask);
        let inf = self.s.m.i32(0x7F80_0000);
        self.s.m.cmp(c, pred::IUGT, abs, inf)
    }

    /// The median of three. With a NaN among them the hardware gives the
    /// minimum of the three instead (the host's minimum skips NaNs, so that
    /// is the smallest number among them).
    pub(super) fn med3(&mut self, a: V, b: V, third: V) -> V {
        let c = self.cur;
        // Native clamp for med3(x, lo_const, hi_const).
        if host_float_bits() & 4 != 0 {
            let k = [a, b, third].map(|x| self.s.m.float_k(x));
            let ordered = match k {
                [None, Some(x), Some(y)] => Some((a, b, third, x, y)),
                [Some(x), None, Some(y)] => Some((b, a, third, x, y)),
                [Some(x), Some(y), None] => Some((third, a, b, x, y)),
                _ => None,
            };
            if let Some((v, k1, k2, x, y)) = ordered
                && !x.is_nan()
                && !y.is_nan()
                && !(x == 0.0 && y == 0.0 && x.to_bits() != y.to_bits())
            {
                let (lo, hi) = if x.total_cmp(&y).is_le() { (k1, k2) } else { (k2, k1) };
                let raised = self.binary(35, v, lo);
                return self.binary(36, raised, hi);
            }
        }
        let lo = self.binary(36, a, b);
        let hi = self.binary(35, a, b);
        let t = self.binary(36, hi, third);
        let median = self.binary(35, lo, t);
        let least = self.binary(36, lo, third);
        let nan_a = self.is_nan_f32(a);
        let nan_b = self.is_nan_f32(b);
        let nan_3 = self.is_nan_f32(third);
        let nan_ab = self.s.m.bin(c, Bin::Or, nan_a, nan_b);
        let nan = self.s.m.bin(c, Bin::Or, nan_ab, nan_3);
        self.s.m.select(c, nan, least, median)
    }

    /// `a - floor(a)`, which on the hardware never reaches 1.0: where it
    /// would round to it (a tiny negative `a`), the result is `below_one`,
    /// the largest value under 1.0 in the operation's width. Hosts differ
    /// here (some give 1.0). Comparing against a `threshold` distinct from
    /// `below_one` prevents drivers (observed on NVIDIA) from folding
    /// `r > k ? k : r` into `minNum` (`FMNMX`) and swallowing NaN.
    pub(super) fn fract(&mut self, a: V, threshold: f32, below_one: f32) -> V {
        let c = self.cur;
        let r = self.unary(22, a);
        let limit = self.s.m.f32(threshold.to_bits());
        let k = self.s.m.f32(below_one.to_bits());
        let over = self.s.m.cmp(c, pred::OGE, r, limit);
        self.s.m.select(c, over, k, r)
    }

    /// Sine, or cosine, of an angle in turns, as the hardware takes it. The
    /// whole turns are taken off first (`x - round_even(x)`, exact, within
    /// half a turn), so a large angle keeps its fraction; scaling to radians
    /// first rounds it away. A zero passes unreduced (the sine of -0 is -0).
    /// The sine of a half turn and the cosine of a quarter turn are exactly
    /// +0 on the hardware, where the host's function of the rounded angle
    /// gives about 1e-7. Infinities and NaN give NaN.
    /// shortcut: below 2^-12 turns the hardware scales by a slightly
    /// different constant than 2π (a last-place difference).
    pub(super) fn trig_turns(&mut self, x: V, cosine: bool) -> V {
        let c = self.cur;
        let zero = self.s.m.f32(0);
        let whole = self.unary(26, x);
        let part = self.s.m.bin(c, Bin::Sub, x, whole);
        let is_zero = self.s.m.cmp(c, pred::OEQ, x, zero);
        let part = self.s.m.select(c, is_zero, x, part);
        let k = self.s.m.f32(TWO_PI.to_bits());
        let angle = self.s.m.bin(c, Bin::Mul, part, k);
        let r = self.unary(if cosine { 12 } else { 13 }, angle);
        let at = if cosine { 0.25f32 } else { 0.5 };
        let at = self.s.m.f32(at.to_bits());
        let size = self.unary(6, part);
        let exact = self.s.m.cmp(c, pred::OEQ, size, at);
        self.s.m.select(c, exact, zero, r)
    }

    /// The high dword of a 32 × 32-bit product.
    pub(super) fn mul_hi(&mut self, a: V, b: V, signed: bool) -> V {
        let c = self.cur;
        let i64t = self.s.m.int(64);
        let ext = if signed { Cast::SExt } else { Cast::ZExt };
        let a = self.s.m.cast(c, ext, a, i64t);
        let b = self.s.m.cast(c, ext, b, i64t);
        let m = self.s.m.bin(c, Bin::Mul, a, b);
        let k32 = self.s.m.int_const(i64t, 32);
        let hi = self.s.m.bin(c, Bin::LShr, m, k32);
        self.s.flags |= flags::INT64;
        self.s.m.cast(c, Cast::Trunc, hi, self.s.t.i32)
    }

    /// `0 × anything = 0`, as in D3D9: the product of sources 0 and 1 of `inst`, `a`
    /// and `b` as [`Self::fsrc`] reads them.
    ///
    /// A source multiplied by itself is the plain product, which gives the same bits for
    /// every value: the legacy rule gives +0 where `x == 0` holds (±0, and a denormal
    /// where the host's compare flushes it), and there `x × x` is +0 too (a denormal's
    /// square is below half the least denormal, so +0 to nearest whether the host
    /// flushes or not); everywhere else the legacy product is the plain one.
    pub(super) fn legacy_mul(&mut self, inst: &Inst, a: V, b: V) -> V {
        let c = self.cur;
        if self.same_fsrc(inst, 0, 1) {
            return self.s.m.bin(c, Bin::Mul, a, a);
        }
        let m = self.s.m.bin(c, Bin::Mul, a, b);
        let zero = self.s.m.f32(0);
        // NVIDIA host float fast-path:
        // check only the non-constant factor when one factor is a finite non-zero constant;
        // for two dynamic operands fall through to the 2-compare baseline instead of emitting
        // FAbs + FAbs + FMin + OEQ (which bloats DXIL without helping).
        if host_float_bits() & 2 != 0 {
            let nonzero_normal = |x: V| self.s.m.float_k(x).is_some_and(|k| k.is_normal());
            let asked = if nonzero_normal(a) {
                Some(b)
            } else if nonzero_normal(b) {
                Some(a)
            } else {
                None
            };
            if let Some(asked) = asked {
                let z = self.s.m.cmp(c, pred::OEQ, asked, zero);
                return self.s.m.select(c, z, zero, m);
            }
        }
        let az = self.s.m.cmp(c, pred::OEQ, a, zero);
        let bz = self.s.m.cmp(c, pred::OEQ, b, zero);
        let z = self.s.m.bin(c, Bin::Or, az, bz);
        self.s.m.select(c, z, zero, m)
    }

    // ---- lane booleans ----

    /// The code of lane boolean `b` in DXIL block `at`, made from its form in
    /// [`Reordered`] (where a nested guard is its parent's and one atom more), or as
    /// the structurisation has it once that table is full.
    pub(super) fn boolean(&mut self, b: Bool, at: usize) -> Result<V, Why> {
        let st = self.x.st;
        match self.reordered.import(&st.bools, b) {
            Some(r) => self.lowered(r, true, at),
            None => self.lowered(b, false, at),
        }
    }

    /// The code of `b`, a node of [`Self::reordered`] (`reordered`) or of the
    /// structurisation's table, node by node: a node's code is made once per block.
    pub(super) fn lowered(&mut self, b: Bool, reordered: bool, at: usize) -> Result<V, Why> {
        if b == Bool::TRUE || b == Bool::FALSE {
            return Ok(self.s.m.bool(b == Bool::TRUE));
        }
        if let Some(&v) = self.bools.get(&(at, reordered, b)) {
            return Ok(v);
        }
        let node = if reordered {
            self.reordered.node(b)
        } else {
            self.x.st.bools.node(b)
        };
        let (atom, lo, hi) = node.expect("not a constant");
        let a = self.atom(atom, at)?;
        let m = &mut self.s.m;
        let v = match (lo, hi) {
            (Bool::FALSE, Bool::TRUE) => a,
            (Bool::TRUE, Bool::FALSE) => {
                let t = m.bool(true);
                m.bin(at, Bin::Xor, a, t)
            }
            (Bool::FALSE, h) => {
                let h = self.lowered(h, reordered, at)?;
                self.s.m.bin(at, Bin::And, a, h)
            }
            (l, Bool::TRUE) => {
                let l = self.lowered(l, reordered, at)?;
                self.s.m.bin(at, Bin::Or, a, l)
            }
            (l, h) => {
                let l = self.lowered(l, reordered, at)?;
                let h = self.lowered(h, reordered, at)?;
                self.s.m.select(at, a, h, l)
            }
        };
        self.bools.insert((at, reordered, b), v);
        Ok(v)
    }

    pub(super) fn atom(&mut self, atom: Atom, at: usize) -> Result<V, Why> {
        match atom {
            Atom::Lane(v) => self.lane_bits.get(&v).copied().ok_or_else(|| {
                self.lane_fail
                    .get(&v)
                    .copied()
                    .unwrap_or("a lane mask from a carry")
            }),
            Atom::Uniform(v) => match self.get(v)? {
                Val::Bit(x) => Ok(x),
                Val::I32(x) => {
                    let z = self.s.m.i32(0);
                    Ok(self.s.m.cmp(at, pred::NE, x, z))
                }
                Val::Missing(w) => Err(w),
            },
            Atom::Phi(id) => {
                if let Some(&v) = self.mask_phis.get(&id) {
                    return Ok(v);
                }
                let &(b, i) = self
                    .phi_at
                    .get(&id)
                    .ok_or("a lane-mask join without a phi")?;
                let blk = self.block[b].ok_or("an unreachable join")?;
                let v = self.s.m.phi(blk, self.s.t.i1);
                self.mask_phis.insert(id, v);
                self.pending_masks.push((v, b, i));
                Ok(v)
            }
            // shortcut: "some lane of the quad is set" is taken as true: the
            // lanes it adds only feed derivatives, and exports keep their own
            // masks. Wrong if such a section had a side effect.
            Atom::Quad(_) => Ok(self.s.m.bool(true)),
            Atom::QuadLive(v) => self.quad_live(v),
            // With console lanes, a mask held as a number is the console's:
            // the lane tests its own bit, lanes 32-63 in the high dword the
            // use reads. A dword with no number refuses the program.
            Atom::Opaque(lo, hi) if self.console_lanes => {
                let word = |l: &mut Self, v: Value| match l.get(v)? {
                    Val::I32(x) => Ok(x),
                    _ => Err("an opaque lane mask"),
                };
                let lo = word(self, lo)?;
                let hi = if self.x.native.wave64 { Some(word(self, hi)?) } else { None };
                Ok(self.lane_bit(at, lo, hi))
            }
            Atom::Constant(k) if self.console_lanes => {
                let lo = self.s.m.i32(k as u32);
                let hi = self.s.m.i32((k >> 32) as u32);
                Ok(self.lane_bit(at, lo, Some(hi)))
            }
            Atom::Opaque(..) => Err("an opaque lane mask"),
            Atom::Constant(_) => Err("a constant lane mask"),
        }
    }
}
