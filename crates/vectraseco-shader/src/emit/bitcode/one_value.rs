//! First-lane reads of a value every lane holds
//! (`Module::reduce_equal_first_lanes`).
//!
//! On AMD's Windows driver a pixel shader's descriptor indices go through
//! `WaveReadLaneFirst`, as the driver must get one value for the wave
//! (`heap_first_lane_enabled`). DXIL's wave operations leave a quad's helper
//! lanes out, so the driver looks for the first lane that is not one, with
//! some eight vector operations, also where the value is in a scalar register
//! already. The greatest of equal values is that value too, and to the driver
//! `WaveActiveMax` of a scalar register is that register: no operation at all.
//! Of a vector register it is a reduction over the wave, dearer than the
//! first lane's read, but one value for the wave all the same. Where only
//! helper lanes are left it is 0, a slot every heap has, as the first lane's
//! read is there (the minimum would be the highest number, past any heap).
//!
//! So a read becomes the maximum where its value is made of constants and
//! memory alone, by operations that follow their operands: the lanes that make
//! it together hold the same bits. A phi, a program input, this lane's number
//! and anything read from other lanes are not that, and their reads stay.

use super::{Attr, Module, Op, V, for_each_operand};

/// Calls that give equal results for equal operands, whichever lane makes them.
fn follows_operands(name: &str) -> bool {
    let op = name
        .strip_prefix("dx.op.")
        .and_then(|n| n.split('.').next());
    matches!(
        op,
        Some(
            "unary"
                | "unaryBits"
                | "binary"
                | "tertiary"
                | "legacyF16ToF32"
                | "legacyF32ToF16"
                | "createHandleFromBinding"
                | "createHandleFromHeap"
                | "annotateHandle"
                | "cbufferLoadLegacy"
                | "rawBufferLoad"
                | "bufferLoad"
        )
    )
}

impl Module {
    /// Whether the lanes that make `v` together make the same bits. `known`:
    /// the answers so far, by instruction.
    fn one_value(&self, v: V, known: &mut [Option<bool>]) -> bool {
        let first = match v {
            V::Inst(i) => i,
            _ => return matches!(v, V::Const(_)),
        };
        // Operands before what is made of them, off the call stack: a chain can be long.
        let mut open = vec![first];
        while let Some(&i) = open.last() {
            if known[i as usize].is_some() {
                open.pop();
                continue;
            }
            let op = &self.insts[i as usize].op;
            let mut same = match op {
                Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) => true,
                Op::Call(f, _) => follows_operands(&self.funcs[*f as usize].name),
                _ => false,
            };
            let before = open.len();
            if same {
                for_each_operand(op, |x| match x {
                    V::Inst(j) => match known[j as usize] {
                        Some(s) => same &= s,
                        None => open.push(j),
                    },
                    V::Const(_) => {}
                    _ => same = false,
                });
            }
            if !same || open.len() == before {
                known[i as usize] = Some(same);
            }
        }
        known[first as usize] == Some(true)
    }

    /// Makes each `WaveReadLaneFirst` of a 32-bit integer all its lanes hold
    /// the wave's maximum. Returns how many.
    pub(crate) fn reduce_equal_first_lanes(&mut self) -> usize {
        let mut known = vec![None; self.insts.len()];
        let mut equal = Vec::new();
        for &i in self.blocks.iter().flat_map(|b| &b.body) {
            if let Op::Call(f, args) = &self.insts[i as usize].op
                && self.funcs[*f as usize].name == "dx.op.waveReadLaneFirst.i32"
                && let [_, x] = args[..]
                && self.one_value(x, &mut known)
            {
                equal.push((i, x));
            }
        }
        if equal.is_empty() {
            return 0;
        }
        let (i8t, i32t) = (self.int(8), self.int(32));
        let ty = self.func_ty(i32t, vec![i32t, i32t, i8t, i8t]);
        self.ptr(ty);
        let V::Func(reduce) =
            self.function("dx.op.waveActiveOp.i32", ty, Some(Attr::NoUnwind), false)
        else {
            unreachable!("a declared function")
        };
        // WaveActiveOp (119) with operation 3, the maximum, of unsigned numbers (1)
        let (code, most, unsigned) = (self.i32(119), self.i8(3), self.i8(1));
        for &(i, x) in &equal {
            self.insts[i as usize].op = Op::Call(reduce, vec![code, x, most, unsigned]);
        }
        // (the first lane's read may have no caller left)
        self.drop_unused_functions();
        equal.len()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Bin, Term, Ty, pred};
    use super::*;

    /// A module, and a caller of its `dx.op` functions.
    struct Code {
        m: Module,
        at: usize,
        i32t: Ty,
    }

    impl Code {
        fn new() -> Self {
            let mut m = Module::default();
            let void = m.void();
            let main = m.func_ty(void, vec![]);
            m.ptr(main);
            m.function("main", main, None, true);
            let (at, i32t) = (m.new_block(), m.int(32));
            Code { m, at, i32t }
        }

        fn call(&mut self, name: &str, attr: Attr, args: &[V]) -> V {
            let params = args.iter().map(|&a| self.m.type_of(a)).collect();
            let ty = self.m.func_ty(self.i32t, params);
            self.m.ptr(ty);
            let f = self
                .m
                .function(&format!("dx.op.{name}"), ty, Some(attr), false);
            self.m.call(self.at, f, args.to_vec())
        }

        fn loads(&mut self, at: V) -> V {
            let k = self.m.i32(139);
            self.call("rawBufferLoad.i32", Attr::ReadOnly, &[k, at])
        }

        fn first(&mut self, x: V) -> V {
            let k = self.m.i32(118);
            self.call("waveReadLaneFirst.i32", Attr::NoUnwind, &[k, x])
        }

        fn name(&self, v: V) -> &str {
            let V::Inst(i) = v else {
                panic!("no instruction")
            };
            let Op::Call(f, _) = &self.m.insts[i as usize].op else {
                panic!("no call")
            };
            &self.m.funcs[*f as usize].name
        }
    }

    const FIRST: &str = "dx.op.waveReadLaneFirst.i32";
    const REDUCE: &str = "dx.op.waveActiveOp.i32";

    #[test]
    fn a_read_of_a_value_made_of_memory_becomes_the_maximum() {
        let mut c = Code::new();
        let (k16, mask) = (c.m.i32(16), c.m.i32(0x0FFF_FFFF));
        let table = c.loads(k16);
        let entry = c.m.bin(c.at, Bin::Add, table, k16);
        let word = c.loads(entry);
        let slot = c.m.bin(c.at, Bin::And, word, mask);
        let neg = c.m.cmp(c.at, pred::EQ, word, mask);
        let index = c.m.select(c.at, neg, k16, slot);
        let read = c.first(index);
        c.m.terminate(c.at, Term::Ret);
        assert_eq!(c.m.reduce_equal_first_lanes(), 1);
        assert_eq!(c.name(read), REDUCE);
        let V::Inst(i) = read else { unreachable!() };
        let Op::Call(_, args) = &c.m.insts[i as usize].op else {
            unreachable!()
        };
        let args = args.clone();
        assert_eq!(args[1], index);
        assert_eq!(
            [args[0], args[2], args[3]],
            [c.m.i32(119), c.m.i8(3), c.m.i8(1)]
        );
        // the validator refuses a declared function nothing calls
        assert!(c.m.funcs.iter().all(|f| f.name != FIRST));
        // nothing is left to do
        assert_eq!(c.m.reduce_equal_first_lanes(), 0);
    }

    #[test]
    fn a_read_of_what_a_lane_may_hold_alone_stays() {
        for source in [
            "loadInput.i32",
            "waveGetLaneIndex",
            "isHelperLane.i32",
            "quadReadLaneAt.i32",
            "waveReadLaneAt.i32",
            "textureLoad.i32",
        ] {
            let mut c = Code::new();
            let k = c.m.i32(7);
            let own = c.call(source, Attr::ReadOnly, &[k]);
            // straight, through arithmetic and as the address of a load
            let sum = c.m.bin(c.at, Bin::Add, own, k);
            let loaded = c.loads(sum);
            let reads = [own, sum, loaded].map(|x| c.first(x));
            let even = c.first(k);
            c.m.terminate(c.at, Term::Ret);
            assert_eq!(c.m.reduce_equal_first_lanes(), 1, "{source}");
            assert!(reads.iter().all(|&r| c.name(r) == FIRST), "{source}");
            assert_eq!(c.name(even), REDUCE);
        }
    }

    #[test]
    fn a_read_of_a_phi_or_of_another_first_lane_stays() {
        let mut c = Code::new();
        let (entry, body) = (c.at, c.m.new_block());
        let k = c.m.i32(4);
        let start = c.loads(k);
        c.m.terminate(entry, Term::Br(body));
        c.at = body;
        let phi = c.m.phi(body, c.i32t);
        let next = c.m.bin(body, Bin::Add, phi, k);
        c.m.set_phi(phi, vec![(start, entry), (next, body)]);
        let (of_phi, of_next) = (c.first(phi), c.first(next));
        let of_first = c.first(of_phi);
        let done = c.m.cmp(body, pred::EQ, next, start);
        let out = c.m.new_block();
        c.m.terminate(body, Term::CondBr(done, out, body));
        c.m.terminate(out, Term::Ret);
        assert_eq!(c.m.reduce_equal_first_lanes(), 0);
        assert!(
            [of_phi, of_next, of_first]
                .iter()
                .all(|&r| c.name(r) == FIRST)
        );
    }

    /// A call that left its block keeps the number of a function dropped with it, which lies
    /// past the functions left when they are looked through again.
    #[test]
    fn functions_are_dropped_twice_past_a_call_that_left() {
        let mut c = Code::new();
        let k = c.m.i32(3);
        let x = c.loads(k);
        let read = c.first(x);
        for name in ["gone.i32", "last.i32"] {
            c.call(name, Attr::ReadNone, &[k]);
            c.m.blocks[c.at].body.pop();
        }
        c.m.terminate(c.at, Term::Ret);
        c.m.drop_unused_functions();
        assert_eq!(c.m.reduce_equal_first_lanes(), 1);
        assert_eq!(c.name(read), REDUCE);
    }

    #[test]
    fn a_long_chain_is_walked_off_the_stack() {
        let mut c = Code::new();
        let k = c.m.i32(3);
        let mut x = c.loads(k);
        for n in 0..200_000 {
            x =
                c.m.bin(c.at, if n % 2 == 0 { Bin::Xor } else { Bin::Mul }, x, x);
        }
        let read = c.first(x);
        c.m.terminate(c.at, Term::Ret);
        c.m.reduce_equal_first_lanes();
        assert!(matches!(c.name(read), REDUCE));
    }
}
