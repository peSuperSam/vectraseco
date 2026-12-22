//! [`FOLD`](super::FOLD): the guards of `v_mul_legacy_f32` that only choose the
//! sign of a zero no effect of the module can tell
//! (`Module::drop_legacy_guards`).
//!
//! The lowering writes the console's `0 * anything = +0` as
//! `select(a == 0 || b == 0, +0, a * b)`. The test of `a` matters for two
//! reasons alone: `b` may be infinite or NaN (the product is then NaN), or
//! the product is a -0 where the select gives +0. `simplify` drops a test when
//! neither can happen. Here the second reason goes when the select's value
//! reaches every effect through operations that give the same bits for
//! either zero: the sum with a value that is not -0, a comparison, a
//! conversion to an integer, an absolute value, a texture coordinate.
//!
//! Both halves are walks over the whole module, without a depth limit:
//! - what each value can be ([`FloatNonNeg`]), operands before the values made
//!   of them (a value that comes round a loop is unknown);
//! - whether the sign of a value's zero is seen, from the effects back. An
//!   operation this file does not name sees it.
//!
//! The facts hold for the module with the guards gone too: a guarded product's
//! facts are those of its product, both being joined with those of +0. So all
//! guards can go at once.

use super::super::{Bin, Cast, Module, Op, TypeDef, V, for_each_operand, pred};
use super::simplify::FloatNonNeg;

/// What an operation does with the sign of an operand that is a zero.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    /// The same bits for either sign.
    Same,
    /// The result may be a zero of the other sign, and differs in nothing else.
    Passed,
    /// Anything else.
    Seen,
}

impl Module {
    /// The facts of every value of the reached blocks (see [`FloatNonNeg`]).
    /// A 32-bit integer that only carries a float has that float's facts.
    fn all_float_facts(&self, order: &[usize]) -> Vec<FloatNonNeg> {
        let mut known = vec![FloatNonNeg::default(); self.insts.len()];
        for &b in order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                let inst = &self.insts[i as usize];
                let of = |v: V| match v {
                    V::Inst(j) => known[j as usize],
                    _ => self.float_nonneg_info(v),
                };
                let mut fact = match (&self.types[inst.ty.0 as usize], &inst.op) {
                    (TypeDef::Float | TypeDef::Int(32), Op::Cast(Cast::Bitcast, x)) => of(*x),
                    (TypeDef::Float, _) | (TypeDef::Int(32), Op::Select(..) | Op::Phi(_)) => {
                        self.float_nonneg_inst(i, of)
                    }
                    _ => continue,
                };
                if fact.bound.is_none() {
                    fact.bound = self.quotient_bound(i, of);
                }
                known[i as usize] = fact;
            }
        }
        known
    }

    /// A power of two no less than `|i|`, for what is finite because its
    /// divisor or argument stays clear of zero (which [`FloatNonNeg`] does not
    /// follow), and for a compared sample.
    fn quotient_bound(&self, i: u32, of: impl Fn(V) -> FloatNonNeg) -> Option<f32> {
        const DEPTH: u32 = 6;
        match &self.insts[i as usize].op {
            Op::Bin(Bin::SDiv, x, y)
                if self.types[self.insts[i as usize].ty.0 as usize] == TypeDef::Float =>
            {
                let least = self
                    .min_val_f32(*y, DEPTH, &mut Vec::new())
                    .filter(|&least| least >= 1e-30)?;
                // One more for the quotient's rounding.
                let bound = of(*x).bound? - least.log2().floor() as f32 + 1.0;
                (bound < 126.0).then_some(bound)
            }
            Op::Call(..) | Op::Extract(..) => {
                let most = self.max_abs_f32(V::Inst(i), DEPTH, &mut Vec::new())?;
                Some((most.max(1e-30).log2().ceil() as f32) + 1.0)
            }
            _ => None,
        }
    }

    /// Calls `f` with each operand of `i` and what `i` does with its zero's sign.
    fn zero_sign_uses(&self, i: u32, known: &[FloatNonNeg], mut f: impl FnMut(V, Use)) {
        let inst = &self.insts[i as usize];
        let is_f32 = |v: V| matches!(self.types[self.type_of(v).0 as usize], TypeDef::Float);
        // Its sum with a zero of either sign has the same bits: never -0, and
        // never what flushes to it.
        let hides = |v: V| {
            self.float_k(v).is_some_and(|k| k.is_normal())
                || match v {
                    V::Inst(j) => known[j as usize].nonneg_zero,
                    _ => self.float_nonneg_info(v).nonneg_zero,
                }
        };
        // Provably above zero, so never the zero whose sign is asked about.
        let positive = |v: V| {
            if self
                .min_val_f32(v, 6, &mut Vec::new())
                .is_some_and(|least| least >= 1e-30)
            {
                Use::Same
            } else {
                Use::Seen
            }
        };
        let sum = |other: V| if hides(other) { Use::Same } else { Use::Passed };
        match &inst.op {
            Op::Cmp(_, a, b) if is_f32(*a) => {
                f(*a, Use::Same);
                f(*b, Use::Same);
            }
            Op::Select(_, a, b) => {
                f(*a, Use::Passed);
                f(*b, Use::Passed);
            }
            Op::Phi(incoming) => incoming.iter().for_each(|&(v, _)| f(v, Use::Passed)),
            Op::Cast(Cast::FpToSi | Cast::FpToUi, x) if is_f32(*x) => f(*x, Use::Same),
            Op::Cast(Cast::Bitcast, x) => f(*x, Use::Passed),
            // The magnitude's bits.
            Op::Bin(Bin::And, a, b) if self.int_k(*b).is_some_and(|(_, k)| k >> 31 == 0) => {
                f(*a, Use::Same)
            }
            Op::Bin(Bin::Add, a, b) if is_f32(*a) => {
                f(*a, sum(*b));
                f(*b, sum(*a));
            }
            Op::Bin(Bin::Sub, a, b) if is_f32(*a) => {
                // `±0 - b` is zero for a zero `b` alone.
                let normal = self.float_k(*b).is_some_and(|k| k.is_normal());
                f(*a, if normal { Use::Same } else { Use::Passed });
                f(*b, sum(*a));
            }
            Op::Bin(Bin::Mul, a, b) if is_f32(*a) => {
                let used = if self.is_legacy_square(*a, *b) {
                    Use::Same
                } else {
                    Use::Passed
                };
                f(*a, used);
                f(*b, used);
            }
            // As in `float_nonneg_inst`, FDiv for a float result.
            Op::Bin(Bin::SDiv, a, b) if is_f32(*a) => {
                f(*a, Use::Passed);
                f(*b, positive(*b));
            }
            Op::Call(callee, args) => {
                let name = self.funcs[*callee as usize].name.as_str();
                let code = args
                    .first()
                    .and_then(|&a| self.int_k(a))
                    .map_or(u64::MAX, |k| k.1);
                match (name, code, args.get(1..).unwrap_or_default()) {
                    // FAbs, Cos, Exp, Log.
                    ("dx.op.unary.f32", 6 | 12 | 21 | 23, [x]) => f(*x, Use::Same),
                    // Saturate, Sin, Frc, Sqrt, the four rounds, the derivatives.
                    ("dx.op.unary.f32", 7 | 13 | 22 | 24 | 26..=29 | 83..=86, [x]) => {
                        f(*x, Use::Passed)
                    }
                    // Rsqrt.
                    ("dx.op.unary.f32", 25, [x]) => f(*x, positive(*x)),
                    // FMax, FMin: a constant on the winning side of zero is the
                    // result for a zero of either sign.
                    ("dx.op.binary.f32", 35 | 36, [a, b]) => {
                        let against = |other: V| {
                            let wins = |k: f32| k.is_normal() && (k > 0.0) == (code == 35);
                            if self.float_k(other).is_some_and(wins) {
                                Use::Same
                            } else {
                                Use::Passed
                            }
                        };
                        f(*a, against(*b));
                        f(*b, against(*a));
                    }
                    // FMad(a, b, c) = a * b + c.
                    ("dx.op.tertiary.f32", 46, [a, b, c]) => {
                        let square = self.is_legacy_square(*a, *b);
                        let used = if square { Use::Same } else { sum(*c) };
                        f(*a, used);
                        f(*b, used);
                        let product = square
                            || [a, b]
                                .into_iter()
                                .all(|&v| hides(v) && !self.float_k(v).is_some_and(|k| k < 0.0));
                        f(*c, if product { Use::Same } else { Use::Passed });
                    }
                    ("dx.op.dot2.f32" | "dx.op.dot3.f32" | "dx.op.dot4.f32", ..) => {
                        args.iter().for_each(|&v| f(v, Use::Passed));
                    }
                    // Another lane's value, the lane's own or the first's.
                    ("dx.op.waveReadLaneFirst.f32" | "dx.op.waveReadLaneFirst.i32", _, [x]) => {
                        f(*x, Use::Passed)
                    }
                    ("dx.op.waveReadLaneAt.f32" | "dx.op.waveReadLaneAt.i32", _, [x, lane]) => {
                        f(*x, Use::Passed);
                        f(*lane, Use::Seen);
                    }
                    // Coordinates, array elements, levels, biases, gradients and
                    // compared depths: numbers to the sampler, not bits.
                    (
                        "dx.op.sample.f32"
                        | "dx.op.sampleBias.f32"
                        | "dx.op.sampleLevel.f32"
                        | "dx.op.sampleGrad.f32"
                        | "dx.op.sampleCmp.f32"
                        | "dx.op.sampleCmpLevelZero.f32"
                        | "dx.op.textureGather.f32"
                        | "dx.op.calculateLOD.f32",
                        ..,
                    ) => args.iter().for_each(|&v| f(v, Use::Same)),
                    _ => args.iter().for_each(|&v| f(v, Use::Seen)),
                }
            }
            op => for_each_operand(op, |v| f(v, Use::Seen)),
        }
    }

    /// Per value of the reached blocks: whether the sign of its zero is seen.
    fn zero_signs_seen(&self, order: &[usize], known: &[FloatNonNeg]) -> Vec<bool> {
        let mut seen = vec![false; self.insts.len()];
        let mut work = Vec::new();
        let mark = |seen: &mut Vec<bool>, work: &mut Vec<u32>, v: V| {
            if let V::Inst(j) = v
                && !std::mem::replace(&mut seen[j as usize], true)
            {
                work.push(j);
            }
        };
        for &b in order {
            for &i in &self.blocks[b].body {
                self.zero_sign_uses(i, known, |v, used| {
                    if used == Use::Seen {
                        mark(&mut seen, &mut work, v);
                    }
                });
            }
        }
        while let Some(i) = work.pop() {
            self.zero_sign_uses(i, known, |v, used| {
                if used == Use::Passed {
                    mark(&mut seen, &mut work, v);
                }
            });
        }
        seen
    }

    /// Drops the zero tests of legacy multiplies that nothing can tell from
    /// the plain product (see the file's head). Says whether any went.
    pub(super) fn drop_legacy_guards(&mut self) -> bool {
        let is_guard = |m: &Self, i: u32| {
            let inst = &m.insts[i as usize];
            matches!(inst.op, Op::Select(_, z, V::Inst(p))
                if m.types[inst.ty.0 as usize] == TypeDef::Float
                    && m.float_k(z).is_some_and(|k| k.to_bits() == 0)
                    && matches!(m.insts[p as usize].op, Op::Bin(Bin::Mul, ..)))
        };
        let order = self.dominator_tree().order;
        let guards: Vec<u32> = order
            .iter()
            .flat_map(|&b| self.blocks[b].body.iter().copied())
            .filter(|&i| is_guard(self, i))
            .collect();
        if guards.is_empty() {
            return false;
        }
        let known = self.all_float_facts(&order);
        let seen = self.zero_signs_seen(&order, &known);
        let mut changed = false;
        for i in guards {
            let Op::Select(c, zero, V::Inst(p)) = self.insts[i as usize].op else {
                continue;
            };
            let Op::Bin(Bin::Mul, a, b) = self.insts[p as usize].op else {
                continue;
            };
            let tested = |v: V| {
                let V::Inst(j) = v else { return None };
                let Op::Cmp(pred::OEQ, x, y) = self.insts[j as usize].op else {
                    return None;
                };
                let is_zero = |v: V| self.float_k(v).is_some_and(|k| k == 0.0);
                if is_zero(y) {
                    Some(x)
                } else if is_zero(x) {
                    Some(y)
                } else {
                    None
                }
            };
            let fact = |v: V| match v {
                V::Inst(j) => known[j as usize],
                _ => self.float_nonneg_info(v),
            };
            let (fa, fb) = (fact(a), fact(b));
            if seen[i as usize] && !(fa.nonneg_zero && fb.nonneg_zero) {
                continue;
            }
            // The test of one factor goes when the other is finite.
            let test_of = |x: V| x == a && fb.bound.is_none() || x == b && fa.bound.is_none();
            let kept = if let Some(x) = tested(c) {
                if x != a && x != b || test_of(x) {
                    continue;
                }
                None
            } else if let V::Inst(j) = c
                && let Op::Bin(Bin::Or, c1, c2) = self.insts[j as usize].op
                && let (Some(x1), Some(x2)) = (tested(c1), tested(c2))
                && (x1 == a && x2 == b || x1 == b && x2 == a)
            {
                match (test_of(x1), test_of(x2)) {
                    (false, false) => None,
                    (true, false) => Some(c1),
                    (false, true) => Some(c2),
                    (true, true) => continue,
                }
            } else {
                continue;
            };
            // Without a test, both arms are the product: the next clean-up
            // of the select gives it to the readers.
            self.insts[i as usize].op = match kept {
                Some(test) => Op::Select(test, zero, V::Inst(p)),
                None => Op::Select(c, V::Inst(p), V::Inst(p)),
            };
            changed = true;
        }
        changed
    }
}
