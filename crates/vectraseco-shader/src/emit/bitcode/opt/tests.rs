//! Unit tests for the bitcode optimiser (`opt`).

use std::collections::HashMap;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum RefKey {
    Bin(u8, V, V),
    Cast(u8, Ty, V),
    Cmp(u8, V, V),
    Select(V, V, V),
    Extract(V, u32),
    Call(u32, Vec<V>),
    Gep(Ty, V, Vec<V>),
    Load(V),
}

fn ref_key(insts: &[Inst], types: &[TypeDef], i: u32) -> Option<RefKey> {
    let inst = &insts[i as usize];
    Some(match &inst.op {
        Op::Bin(op, a, b) => {
            let commutes = matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                && matches!(types[inst.ty.0 as usize], TypeDef::Int(_));
            let (a, b) = if commutes && b < a { (*b, *a) } else { (*a, *b) };
            RefKey::Bin(*op as u8, a, b)
        }
        Op::Cast(op, v) => RefKey::Cast(*op as u8, inst.ty, *v),
        Op::Cmp(p, a, b) => {
            let (p, a, b) = canonical_cmp(*p, *a, *b);
            RefKey::Cmp(p, a, b)
        }
        Op::Select(c, t, f) => RefKey::Select(*c, *t, *f),
        Op::Extract(a, n) => RefKey::Extract(*a, *n),
        Op::Call(f, args) => RefKey::Call(*f, args.clone()),
        Op::Gep(ty, p, idx) => RefKey::Gep(*ty, *p, idx.clone()),
        Op::Load(p) => RefKey::Load(*p),
        _ => return None,
    })
}

#[test]
fn inst_set_backward_shift_matches_hashmap_across_stress_ops() {
    let types = vec![TypeDef::Int(32), TypeDef::Float, TypeDef::Int(1)];
    let (i32t, f32t, i1t) = (Ty(0), Ty(1), Ty(2));

    // Build a diverse pool of instructions covering all 8 keyable Op variants
    // (including commutative int vs non-commutative float Bin, duplicate Calls/Geps)
    // plus unkeyable Phi/Store.
    let mut insts = Vec::new();
    let vals = [V::Const(0), V::Const(1), V::Const(2), V::Const(3), V::Const(4), V::Const(5)];
    for round in 0..3 {
        for &a in &vals {
            for &b in &vals {
                // Commutative int Add (reversed on round 1 -> must collide!)
                let (x, y) = if round == 1 { (b, a) } else { (a, b) };
                insts.push(Inst { ty: i32t, op: Op::Bin(Bin::Add, x, y) });
                // Non-commutative float Add (reversed -> must NOT collide when a != b!)
                insts.push(Inst { ty: f32t, op: Op::Bin(Bin::Add, x, y) });
                // Non-commutative int Sub
                insts.push(Inst { ty: i32t, op: Op::Bin(Bin::Sub, x, y) });
            }
        }
        for k in 0..16u32 {
            insts.push(Inst { ty: f32t, op: Op::Cast(Cast::Bitcast, vals[(k % 6) as usize]) });
            let a = vals[(k % 6) as usize];
            let b = vals[((k + 1) % 6) as usize];
            let (pred, x, y) = match k % 4 {
                0 => (pred::EQ, b, a),
                1 => (pred::IUGT, b, a),
                2 => (pred::OGT, b, a),
                _ => (pred::IULT, a, b),
            };
            insts.push(Inst { ty: i1t, op: Op::Cmp(pred, x, y) });
            insts.push(Inst { ty: i32t, op: Op::Select(vals[0], vals[(k % 6) as usize], vals[((k + 2) % 6) as usize]) });
            insts.push(Inst { ty: i32t, op: Op::Extract(vals[(k % 6) as usize], k % 4) });
            insts.push(Inst { ty: i32t, op: Op::Call(k % 3, vec![vals[0], vals[(k % 6) as usize], vals[((k + 3) % 6) as usize]]) });
            insts.push(Inst { ty: i32t, op: Op::Gep(i32t, V::Global(0), vec![vals[0], vals[(k % 6) as usize]]) });
            insts.push(Inst { ty: i32t, op: Op::Load(vals[(k % 6) as usize]) });
        }
        insts.push(Inst { ty: i32t, op: Op::Phi(vec![(vals[0], 0)]) });
        insts.push(Inst { ty: i32t, op: Op::Store(vals[0], vals[1]) });
    }

    let mut set = InstSet::default();
    let mut ref_map: HashMap<RefKey, V> = HashMap::new();
    let mut active: Vec<(u64, u32, RefKey)> = Vec::new();
    let mut rng = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    for step in 0..2_000 {
        let action = next() % 10;
        if action == 0 && !active.is_empty() && step % 37 == 0 {
            set.clear();
            ref_map.clear();
            active.clear();
            assert_eq!(set.len, 0);
        } else if action < 4 && !active.is_empty() {
            // Remove from arbitrary position to exercise backward-shift across wrap boundaries.
            let pos = (next() as usize) % active.len();
            let (hash, idx, key) = active.swap_remove(pos);
            set.remove(hash, idx);
            let removed = ref_map.remove(&key);
            assert_eq!(removed, Some(V::Inst(idx)));
            assert_eq!(set.len, ref_map.len());
        } else {
            let idx = (next() as usize % insts.len()) as u32;
            let rk = ref_key(&insts, &types, idx);
            match (set.get_or_insert(&insts, &types, idx), rk) {
                (Lookup::Unkeyable, None) => {}
                (Lookup::Hit(got), Some(key)) => {
                    assert_eq!(ref_map.get(&key).copied(), Some(got));
                }
                (Lookup::Inserted(hash), Some(key)) => {
                    assert!(ref_map.insert(key.clone(), V::Inst(idx)).is_none());
                    active.push((hash, idx, key));
                }
                other => panic!("InstSet/HashMap divergence at step {step}: {other:?}"),
            }
            assert_eq!(set.len, ref_map.len());
        }
    }
    // Drain everything in reverse (LIFO dominator-tree pattern).
    while let Some((hash, idx, key)) = active.pop() {
        set.remove(hash, idx);
        assert_eq!(ref_map.remove(&key), Some(V::Inst(idx)));
    }
    assert_eq!(set.len, 0);
    assert!(ref_map.is_empty());
}

fn build_random_module(seed: u64) -> Module {
    let mut rng = seed ^ 0x517c_c1b7_2722_0a95;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    let mut m = Module::default();
    let void = m.void();
    let i1t = m.int(1);
    let i8t = m.int(8);
    let i32t = m.int(32);
    let f32t = m.float();
    let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
    let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
    let ptr_i8 = m.ptr(i8t);
    let handle_ty = m.named_struct("dx.types.Handle", vec![ptr_i8]);
    let res_ret = m.named_struct("dx.types.ResRet.i32", vec![i32t, i32t, i32t, i32t, i32t]);

    let main_ty = m.func_ty(void, vec![]);
    m.ptr(main_ty);
    let _main = m.function("main", main_ty, None, true);

    let f_bind_ty = m.func_ty(handle_ty, vec![i32t, bind_ty, i32t, i1t]);
    m.ptr(f_bind_ty);
    let f_bind = m.function("dx.op.createHandleFromBinding", f_bind_ty, Some(Attr::ReadNone), false);

    let f_ann_ty = m.func_ty(handle_ty, vec![i32t, handle_ty, props_ty]);
    m.ptr(f_ann_ty);
    let f_ann = m.function("dx.op.annotateHandle", f_ann_ty, Some(Attr::ReadNone), false);

    let f_load_ty = m.func_ty(res_ret, vec![i32t, handle_ty, i32t, i32t, i8t, i32t]);
    m.ptr(f_load_ty);
    let f_load = m.function("dx.op.rawBufferLoad.i32", f_load_ty, Some(Attr::ReadOnly), false);

    let f_store_ty = m.func_ty(void, vec![i32t, handle_ty, i32t, i32t, i32t, i32t, i32t, i32t, i8t, i32t]);
    m.ptr(f_store_ty);
    let f_store = m.function("dx.op.rawBufferStore.i32", f_store_ty, Some(Attr::NoUnwind), false);

    let f_bin_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
    m.ptr(f_bin_ty);
    let f_bin = m.function("dx.op.binary.i32", f_bin_ty, Some(Attr::ReadNone), false);

    let f_wave_ty = m.func_ty(i32t, vec![i32t, i32t]);
    m.ptr(f_wave_ty);
    let f_wave = m.function("dx.op.waveReadLaneFirst.i32", f_wave_ty, Some(Attr::ReadOnly), false);

    // Unused function + unused constant table to exercise DEAD cleanup.
    let f_dead_ty = m.func_ty(i32t, vec![i32t]);
    m.ptr(f_dead_ty);
    let _f_dead = m.function("dx.op.unusedHelper", f_dead_ty, Some(Attr::ReadNone), false);
    let arr_ty = m.array(4, i32t);
    let c0 = m.i32(0);
    let c1 = m.i32(1);
    let c2 = m.i32(2);
    let c3 = m.i32(3);
    let tbl_init = m.aggregate(arr_ty, &[c0, c1, c2, c3]);
    let live_tbl = m.constant_global("live_tbl", tbl_init);
    let _dead_tbl = m.constant_global("dead_tbl", tbl_init);
    let lds = m.global("lds", arr_ty, 3);

    let b_entry = m.new_block();
    let b_then = m.new_block();
    let b_else = m.new_block();
    let b_join = m.new_block();
    let b_loop = m.new_block();
    let b_exit = m.new_block();

    let slot = m.i32(u32::from(SLOT_TABLES));
    let space = m.i32(ROOT_CBV_SPACE);
    let srv_cls = m.i8(0);
    let uav_cls = m.i8(1);
    let bind_srv = m.aggregate(bind_ty, &[slot, slot, space, srv_cls]);
    let bind_uav = m.aggregate(bind_ty, &[c1, c1, space, uav_cls]);
    let c11 = m.i32(11);
    let c16 = m.i32(16);
    let op_bind = m.i32(217);
    let op_ann = m.i32(216);
    let op_load = m.i32(139);
    let op_store = m.i32(140);
    let op_bin = m.i32(40);
    let op_wave = m.i32(118);
    let b_false = m.bool(false);
    let props = m.aggregate(props_ty, &[c11, c0]);
    let h_raw = m.call(b_entry, f_bind, vec![op_bind, bind_srv, slot, b_false]);
    let h_srv = m.call(b_entry, f_ann, vec![op_ann, h_raw, props]);
    let h_uav_raw = m.call(b_entry, f_bind, vec![op_bind, bind_uav, c1, b_false]);
    let h_uav = m.call(b_entry, f_ann, vec![op_ann, h_uav_raw, props]);

    let undef = m.undef(i32t);
    let mask15 = m.i8(15);
    let four = m.i32(4);
    let mut pool: Vec<V> = vec![c0, c1, c2, c3];

    // Entry: fixed loads, ALU, branch facts (And / Cmp).
    for k in 0..8 {
        let off = m.i32(((next() % 4) as u32) * 4);
        let r = m.call(b_entry, f_load, vec![op_load, h_srv, off, undef, mask15, four]);
        let v = m.extract(b_entry, r, (k % 4) as u32);
        pool.push(v);
    }
    let cmp_a = m.cmp(b_entry, pred::IULT, pool[4], pool[5]);
    let cmp_b = m.cmp(b_entry, pred::NE, pool[6], c0);
    let cond = m.bin(b_entry, Bin::And, cmp_a, cmp_b);
    m.terminate(b_entry, Term::CondBr(cond, b_then, b_else));

    // Both branches emit redundant ALU, opposite compares, selects, casts, GEPs, loads, waves.
    let mut branch_out = [c0; 2];
    for (bi, &blk) in [b_then, b_else].iter().enumerate() {
        let mut local = pool.clone();
        for _ in 0..24 {
            let a = local[next() as usize % local.len()];
            let b = local[next() as usize % local.len()];
            let v = match next() % 8 {
                0 => m.bin(blk, Bin::Add, a, b),
                1 => m.bin(blk, Bin::Xor, a, b),
                2 => m.bin(blk, Bin::And, a, b),
                3 => {
                    let f = m.cast(blk, Cast::Bitcast, a, f32t);
                    m.cast(blk, Cast::Bitcast, f, i32t)
                }
                4 => {
                    let c = m.cmp(blk, pred::IUGE, pool[4], pool[5]);
                    m.select(blk, c, a, b)
                }
                5 => {
                    let off = m.i32(((next() % 4) as u32) * 4);
                    let r = m.call(blk, f_load, vec![op_load, h_srv, off, undef, mask15, four]);
                    m.extract(blk, r, 0)
                }
                6 => m.call(blk, f_bin, vec![op_bin, a, b]),
                _ => {
                    let p = m.element(blk, live_tbl, c1);
                    m.load(blk, p)
                }
            };
            local.push(v);
        }
        let last_v = *local.last().unwrap();
        let w1 = m.call(blk, f_wave, vec![op_wave, last_v]);
        let w2 = m.call(blk, f_wave, vec![op_wave, last_v]);
        let sum = m.bin(blk, Bin::Add, w1, w2);
        if bi == 0 && seed.is_multiple_of(2) {
            let p = m.element(blk, lds, c0);
            m.store(blk, p, sum);
        }
        branch_out[bi] = sum;
        m.terminate(blk, Term::Br(b_join));
    }

    // Duplicate phis in join block -> REUSE deduplicates them.
    let p1 = m.phi(b_join, i32t);
    let p2 = m.phi(b_join, i32t);
    m.set_phi(p1, vec![(branch_out[0], b_then), (branch_out[1], b_else)]);
    m.set_phi(p2, vec![(branch_out[1], b_else), (branch_out[0], b_then)]);
    let joined = m.bin(b_join, Bin::Add, p1, p2);
    // Constant branch on some seeds to exercise prune().
    if seed.is_multiple_of(3) {
        let always = m.bool(true);
        m.terminate(b_join, Term::CondBr(always, b_loop, b_exit));
    } else {
        m.terminate(b_join, Term::Br(b_loop));
    }

    // Loop with induction phi + invariant table read.
    let l_phi = m.phi(b_loop, i32t);
    let inv_r = m.call(b_loop, f_load, vec![op_load, h_srv, c0, undef, mask15, four]);
    let inv_v = m.extract(b_loop, inv_r, 0);
    let l_next = m.bin(b_loop, Bin::Add, l_phi, inv_v);
    let l_cmp = m.cmp(b_loop, pred::IULT, l_next, c16);
    m.set_phi(l_phi, vec![(joined, b_join), (l_next, b_loop)]);
    m.terminate(b_loop, Term::CondBr(l_cmp, b_loop, b_exit));

    let exit_phi = m.phi(b_exit, i32t);
    if seed.is_multiple_of(3) {
        m.set_phi(exit_phi, vec![(joined, b_join), (l_next, b_loop)]);
    } else {
        m.set_phi(exit_phi, vec![(l_next, b_loop)]);
    }
    m.call(
        b_exit,
        f_store,
        vec![op_store, h_uav, c0, undef, exit_phi, exit_phi, exit_phi, exit_phi, mask15, four],
    );
    m.terminate(b_exit, Term::Ret);
    m
}

#[test]
fn optimise_usage_and_write_are_deterministic_across_random_modules() {
    for seed in 0..50u64 {
        let mut m1 = build_random_module(seed);
        let mut m2 = build_random_module(seed);
        m1.optimise(ALL);
        m2.optimise(ALL);
        assert_eq!(m1.usage(), m2.usage());
        m1.single_latches();
        m2.single_latches();
        let b1 = m1.write();
        let b2 = m2.write();
        assert_eq!(b1, b2, "non-deterministic output on seed {seed}");
        assert!(b1.starts_with(b"BC\xC0\xDE"));
        // Unused helper function & unused constant table must be dropped.
        assert!(!m1.funcs.iter().any(|f| f.name == "dx.op.unusedHelper"));
        assert!(!m1.globals.iter().any(|g| g.name == "dead_tbl"));
    }
}

/// The dominator tree `optimise` keeps across `merge` rounds (until `prune` makes a branch
/// go one way) writes the module a tree made anew for every round writes.
#[test]
fn a_tree_kept_across_rounds_writes_what_a_fresh_tree_writes() {
    for seed in 0..60u64 {
        let mut kept = build_random_module(seed);
        kept.optimise(ALL);
        let mut fresh = build_random_module(seed);
        let effects = fresh.effects();
        let mut cheap = FxHashMap::default();
        let mut dead_clean = false;
        for _ in 0..8 {
            let mut changed = fresh.hoist_handles();
            changed |= fresh.factor_select_i1();
            changed |= fresh.merge(ALL, &effects, &mut None);
            changed |= fresh.coalesce_raw_loads(&effects);
            changed |= fresh.retype_float_phis();
            changed |= fresh.simplify_guarded_uses();
            let pruned = fresh.prune();
            changed |= pruned;
            if changed {
                dead_clean = false;
            }
            let reached = if !dead_clean {
                dead_clean = true;
                Some(fresh.drop_dead_insts(&effects))
            } else {
                None
            };
            let simplified = fresh.simplify_cfg(reached);
            if simplified {
                dead_clean = false;
            }
            changed |= simplified;
            changed |= fresh.licm(&effects, &mut cheap).unwrap_or(false);
            if !changed {
                break;
            }
        }
        if !dead_clean {
            fresh.drop_dead_insts(&effects);
        }
        fresh.drop_unused_functions();
        fresh.drop_unused_tables();
        kept.single_latches();
        fresh.single_latches();
        assert_eq!(kept.write(), fresh.write(), "seed {seed}");
    }
}

/// [`REUSE`] of joins: in each of two sibling blocks, `b` is `a` and `d` is `c`. The first
/// block walked takes its keys from nothing and finds `b` before making `c`'s; the second
/// takes back the first's keys. Both leave a key holding values, so each must start empty.
#[test]
fn joins_of_sibling_blocks_reuse_keys_and_start_each_one_empty() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let ks: Vec<V> = (0..7).map(|n| k.m.i32(n)).collect();
    let reads: Vec<V> = (0..4).map(|n| k.m.call(k.b, k.reads, vec![ks[n], ks[n]])).collect();
    let c0 = k.m.cmp(k.b, pred::IULT, reads[0], reads[1]);
    let (p, q, j1, j2) = (k.m.new_block(), k.m.new_block(), k.m.new_block(), k.m.new_block());
    k.m.terminate(k.b, Term::CondBr(c0, p, q));
    let cp = k.m.cmp(p, pred::IULT, reads[1], reads[2]);
    k.m.terminate(p, Term::CondBr(cp, j1, j2));
    let cq = k.m.cmp(q, pred::IULT, reads[2], reads[3]);
    k.m.terminate(q, Term::CondBr(cq, j1, j2));
    let mut joins = Vec::new();
    for (j, (x, y, z, w)) in [
        (j1, (reads[0], reads[1], reads[2], reads[3])),
        (j2, (reads[3], reads[2], reads[1], reads[0])),
    ] {
        let ab = [k.m.phi(j, i32t), k.m.phi(j, i32t)];
        let cd = [k.m.phi(j, i32t), k.m.phi(j, i32t)];
        for &phi in &ab {
            k.m.set_phi(phi, vec![(x, p), (y, q)]);
        }
        for &phi in &cd {
            k.m.set_phi(phi, vec![(z, p), (w, q)]);
        }
        k.m.call(j, k.writes, ab.to_vec());
        k.m.call(j, k.writes, cd.to_vec());
        k.m.terminate(j, Term::Ret);
        joins.push((j, ab, cd));
    }
    let effects = k.m.effects();
    let tree = k.m.dominator_tree();
    assert_eq!(tree.children[k.b].iter().filter(|c| [j1, j2].contains(c)).count(), 2);
    // In the order the walk takes them.
    joins.sort_by_key(|&(j, ..)| tree.order.iter().position(|&o| o == j));

    assert!(k.m.merge(REUSE, &effects, &mut Some(tree)));
    let id = |v: V| match v {
        V::Inst(i) => i,
        _ => panic!("expected a phi"),
    };
    let left: Vec<_> = joins.iter().map(|&(j, ..)| k.m.blocks[j].phis.clone()).collect();
    let want: Vec<_> = joins.iter().map(|&(_, [a, _], [c, _])| vec![id(a), id(c)]).collect();
    assert_eq!(left, want, "phis left in the blocks walked first and second");
    for &(j, [a, _], [c, _]) in &joins {
        assert_eq!(stores(&k.m, j), [[a, a], [c, c]], "block {j}");
    }
    k.m.write();
}

/// A branch [`FOLD`] makes go one way leaves the block it went to with one way in, from a
/// branch on `c`; the next round's walk must know `c` there ([`FACTS`]), which a dominator
/// tree kept from before the branch went one way (two ways in) does not.
#[test]
fn a_branch_gone_one_way_leaves_facts_to_the_next_rounds_tree() {
    let mut k = kit();
    let (k0, k1, k2) = (k.m.i32(0), k.m.i32(1), k.m.i32(2));
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let y = k.m.call(k.b, k.reads, vec![k1, k1]);
    let yes = k.m.bool(true);
    let (a, dead, b, e, b_then, b_else) = (
        k.m.new_block(),
        k.m.new_block(),
        k.m.new_block(),
        k.m.new_block(),
        k.m.new_block(),
        k.m.new_block(),
    );
    // `entry -> a | dead`, on a constant: `prune` drops `dead -> b`, leaving `a -> b` alone.
    k.m.terminate(k.b, Term::CondBr(yes, a, dead));
    k.m.terminate(dead, Term::Br(b));
    let c = k.m.cmp(a, pred::IULT, x, y);
    k.m.terminate(a, Term::CondBr(c, b, e));
    k.m.call(e, k.writes, vec![x, k0]);
    k.m.terminate(e, Term::Ret);
    // In `b`, `c` holds: its own branch on `c` goes to `b_then`.
    k.m.terminate(b, Term::CondBr(c, b_then, b_else));
    k.m.call(b_then, k.writes, vec![x, k1]);
    k.m.terminate(b_then, Term::Ret);
    k.m.call(b_else, k.writes, vec![y, k2]);
    k.m.terminate(b_else, Term::Ret);
    assert_eq!(k.m.dominator_tree().preds[b].len(), 2);

    k.m.optimise(FOLD | FACTS);
    let reached = k.m.reached();
    assert!(!reached[dead]);
    assert!(!reached[b_else], "c holds in b once b has one way in");
    assert!(reached[e]);
    k.m.write();
}

#[test]
#[ignore = "release microbenchmark"]
fn benchmark_bitcode_opt_and_write() {
    use std::hint::black_box;
    use std::time::Instant;

    // 1) Print combined digest of 50 seeded modules (for cross-branch bit-exact checks).
    let mut digest = blake3::Hasher::new();
    for seed in 0..50u64 {
        let mut m = build_random_module(seed);
        m.optimise(ALL);
        let u = m.usage();
        m.single_latches();
        let bytes = m.write();
        digest.update(&[
            u8::from(u.wave_ops),
            u8::from(u.int64),
            u8::from(u.typed_uav_loads),
            u8::from(u.heap_views),
            u8::from(u.heap_samplers),
            u8::from(u.atomic64),
        ]);
        digest.update(&(bytes.len() as u64).to_le_bytes());
        digest.update(&bytes);
    }
    println!("50-module blake3={}", digest.finalize().to_hex());

    // 2) Benchmark building + optimising + writing 2,000 complex modules.
    let t0 = Instant::now();
    let mut total_bytes = 0usize;
    for seed in 0..2_000u64 {
        let mut m = build_random_module(seed);
        m.optimise(ALL);
        let _ = black_box(m.usage());
        m.single_latches();
        total_bytes += black_box(m.write()).len();
    }
    let elapsed_mod = t0.elapsed();

    // 3) Benchmark large single-shader lowering + opt + write (200 shaders × 400 loop steps).
    let mut big_digest = blake3::Hasher::new();
    let t1 = Instant::now();
    let mut big_bytes = 0usize;
    for k in 0..200u32 {
        let mut s = crate::emit::shader::Shader::new(false);
        s.threads = Some([64, 1, 1]);
        let b = s.entry;
        let h_srv = s.root_srv_handle(0);
        let h_uav = s.root_uav_handle(1);
        let undef = s.m.undef(s.t.i32);
        let mask = s.m.i8(15);
        let four = s.m.i32(4);
        let mut acc = s.m.i32(k);
        for step in 0..400u32 {
            let off = s.m.i32((step % 32) * 4);
            let r = s.op(b, "rawBufferLoad.i32", Attr::ReadOnly, s.t.res_ret, 139, &[h_srv, off, undef, mask, four]);
            let v0 = s.m.extract(b, r, 0);
            let v1 = s.m.extract(b, r, 1);
            let m0 = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[v0, v1]);
            let m1 = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[v0, v1]);
            let sum = s.m.bin(b, Bin::Add, m0, m1);
            acc = s.m.bin(b, Bin::Xor, acc, sum);
        }
        let out_off = s.m.i32(0);
        s.op(b, "rawBufferStore.i32", Attr::NoUnwind, s.t.void, 140, &[h_uav, out_off, undef, acc, acc, acc, acc, mask, four]);
        s.m.terminate(b, Term::Ret);
        let dxil = black_box(s.finish());
        if k < 4 {
            big_digest.update(&dxil);
        }
        big_bytes += dxil.len();
    }
    let elapsed_big = t1.elapsed();
    println!("large-shader blake3={}", big_digest.finalize().to_hex());

    println!(
        "2000 complex modules (build+opt+usage+write): {:.2}ms ({total_bytes} bytes)",
        elapsed_mod.as_secs_f64() * 1e3
    );
    println!(
        "200 large shaders (Shader::op+opt+write+md5): {:.2}ms ({big_bytes} bytes)",
        elapsed_big.as_secs_f64() * 1e3
    );
}

/// Two equal indices, one for a handle marked non-uniform and one for a handle that is
/// not (when `second_non_uniform` is false): the index arguments of the two handles after
/// [`REUSE`].
fn handle_indices(second_non_uniform: bool) -> (V, V) {
    let mut m = Module::default();
    let (i32t, void) = (m.int(32), m.void());
    let main_ty = m.func_ty(void, vec![]);
    m.ptr(main_ty);
    m.function("main", main_ty, None, true);
    let tid_ty = m.func_ty(i32t, vec![i32t, i32t]);
    m.ptr(tid_ty);
    let tid = m.function("dx.op.threadIdInGroup.i32", tid_ty, Some(Attr::ReadNone), false);
    let bool_t = m.int(1);
    let heap_ty = m.func_ty(i32t, vec![i32t, i32t, bool_t, bool_t]);
    m.ptr(heap_ty);
    let heap = m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
    let sink_ty = m.func_ty(void, vec![i32t, i32t, i32t]);
    m.ptr(sink_ty);
    let sink = m.function("dx.op.sink", sink_ty, Some(Attr::NoUnwind), false);
    let b = m.new_block();
    let (k95, k0, k1, k218) = (m.i32(95), m.i32(0), m.i32(1), m.i32(218));
    let (no, yes) = (m.bool(false), m.bool(true));
    let lane = m.call(b, tid, vec![k95, k0]);
    let a = m.bin(b, Bin::Add, lane, k1);
    let first = m.call(b, heap, vec![k218, a, no, yes]);
    let again = m.bin(b, Bin::Add, lane, k1);
    let flag = m.bool(second_non_uniform);
    let second = m.call(b, heap, vec![k218, again, no, flag]);
    m.call(b, sink, vec![k0, first, second]);
    m.terminate(b, Term::Ret);
    m.optimise(REUSE);
    let index = |m: &Module, h: V| {
        let V::Inst(i) = h else { panic!() };
        let Op::Call(_, args) = &m.insts[i as usize].op else { panic!() };
        args[1]
    };
    (index(&m, first), index(&m, second))
}

/// The index of each of three heap handles made from one value computed three times, the
/// handles' non-uniform marks `flags`, after [`REUSE`].
fn three_handle_indices(flags: [bool; 3]) -> [V; 3] {
    let mut m = Module::default();
    let (i32t, void) = (m.int(32), m.void());
    let main_ty = m.func_ty(void, vec![]);
    m.ptr(main_ty);
    m.function("main", main_ty, None, true);
    let tid_ty = m.func_ty(i32t, vec![i32t, i32t]);
    m.ptr(tid_ty);
    let tid = m.function("dx.op.threadIdInGroup.i32", tid_ty, Some(Attr::ReadNone), false);
    let bool_t = m.int(1);
    let heap_ty = m.func_ty(i32t, vec![i32t, i32t, bool_t, bool_t]);
    m.ptr(heap_ty);
    let heap = m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
    let sink_ty = m.func_ty(void, vec![i32t, i32t, i32t, i32t]);
    m.ptr(sink_ty);
    let sink = m.function("dx.op.sink", sink_ty, Some(Attr::NoUnwind), false);
    let b = m.new_block();
    let (k95, k0, k1, k218) = (m.i32(95), m.i32(0), m.i32(1), m.i32(218));
    let no = m.bool(false);
    let lane = m.call(b, tid, vec![k95, k0]);
    let mut handles = Vec::new();
    for flag in flags {
        let index = m.bin(b, Bin::Add, lane, k1);
        let flag = m.bool(flag);
        handles.push(m.call(b, heap, vec![k218, index, no, flag]));
    }
    m.call(b, sink, vec![k0, handles[0], handles[1], handles[2]]);
    m.terminate(b, Term::Ret);
    m.optimise(REUSE);
    let index = |m: &Module, h: V| {
        let V::Inst(i) = h else { panic!() };
        let Op::Call(_, args) = &m.insts[i as usize].op else { panic!() };
        args[1]
    };
    [index(&m, handles[0]), index(&m, handles[1]), index(&m, handles[2])]
}

/// The index of the first heap handle of each group, after [`REUSE`]: each group is one
/// computation of the same value, indexing a heap handle per entry of the group, each
/// non-uniform as the entry says.
fn grouped_handle_indices(groups: &[&[bool]]) -> Vec<V> {
    let mut m = Module::default();
    let (i32t, void) = (m.int(32), m.void());
    let main_ty = m.func_ty(void, vec![]);
    m.ptr(main_ty);
    m.function("main", main_ty, None, true);
    let tid_ty = m.func_ty(i32t, vec![i32t, i32t]);
    m.ptr(tid_ty);
    let tid = m.function(
        "dx.op.threadIdInGroup.i32",
        tid_ty,
        Some(Attr::ReadNone),
        false,
    );
    let bool_t = m.int(1);
    let heap_ty = m.func_ty(i32t, vec![i32t, i32t, bool_t, bool_t]);
    m.ptr(heap_ty);
    let heap = m.function(
        "dx.op.createHandleFromHeap",
        heap_ty,
        Some(Attr::ReadNone),
        false,
    );
    let sink_ty = m.func_ty(void, vec![i32t, i32t]);
    m.ptr(sink_ty);
    let sink = m.function("dx.op.sink", sink_ty, Some(Attr::NoUnwind), false);
    let b = m.new_block();
    let (k95, k0, k1, k218) = (m.i32(95), m.i32(0), m.i32(1), m.i32(218));
    let no = m.bool(false);
    let lane = m.call(b, tid, vec![k95, k0]);
    let mut firsts = Vec::new();
    for group in groups {
        let index = m.bin(b, Bin::Add, lane, k1);
        for (n, &flag) in group.iter().enumerate() {
            let flag = m.bool(flag);
            let handle = m.call(b, heap, vec![k218, index, no, flag]);
            m.call(b, sink, vec![k0, handle]);
            if n == 0 {
                firsts.push(handle);
            }
        }
    }
    m.terminate(b, Term::Ret);
    m.optimise(REUSE);
    firsts
        .into_iter()
        .map(|h| {
            let V::Inst(i) = h else { panic!() };
            let Op::Call(_, args) = &m.insts[i as usize].op else {
                panic!()
            };
            args[1]
        })
        .collect()
}

/// A value that indexes both kinds already merges with an equal value of one kind, in
/// either order: no value comes to index both kinds that did not before. Two values of one
/// kind each, the kinds different, stay apart.
#[test]
fn an_index_of_both_kinds_takes_an_equal_one_of_either_kind() {
    let (u, n) = (false, true);
    for later in [u, n] {
        let i = grouped_handle_indices(&[&[u, n], &[later]]);
        assert_eq!(i[0], i[1], "both kinds first, then non-uniform {later}");
        let i = grouped_handle_indices(&[&[later], &[u, n]]);
        assert_eq!(i[0], i[1], "non-uniform {later} first, then both kinds");
    }
    let i = grouped_handle_indices(&[&[u], &[n]]);
    assert_ne!(i[0], i[1], "one kind each stay apart");
}

/// Two heap handles indexed by lane 0 of two equal raw buffer loads, the second handle
/// non-uniform when `second_non_uniform`: the index arguments after `passes`. The raw
/// load reuse may make the loads one; the indices are what [`Module::merge`] keeps apart.
fn raw_load_indices(second_non_uniform: bool, passes: u32) -> (V, V) {
    let mut m = Module::default();
    let (i32t, i8t, void) = (m.int(32), m.int(8), m.void());
    let res_ret = m.named_struct("dx.types.ResRet.i32", vec![i32t, i32t, i32t, i32t, i32t]);
    let main_ty = m.func_ty(void, vec![]);
    m.ptr(main_ty);
    m.function("main", main_ty, None, true);
    let bool_t = m.int(1);
    let heap_ty = m.func_ty(i32t, vec![i32t, i32t, bool_t, bool_t]);
    m.ptr(heap_ty);
    let heap = m.function(
        "dx.op.createHandleFromHeap",
        heap_ty,
        Some(Attr::ReadNone),
        false,
    );
    let load_ty = m.func_ty(res_ret, vec![i32t, i32t, i32t, i32t, i8t, i32t]);
    m.ptr(load_ty);
    let load = m.function(
        "dx.op.rawBufferLoad.i32",
        load_ty,
        Some(Attr::ReadOnly),
        false,
    );
    let sink_ty = m.func_ty(void, vec![i32t, i32t, i32t]);
    m.ptr(sink_ty);
    let sink = m.function("dx.op.sink", sink_ty, Some(Attr::NoUnwind), false);
    let b = m.new_block();
    let (k139, k0, k218, k4) = (m.i32(139), m.i32(0), m.i32(218), m.i32(4));
    let (mask, no) = (m.i8(1), m.bool(false));
    let table = m.call(b, heap, vec![k218, k0, no, no]);
    let first_load = m.call(b, load, vec![k139, table, k0, k0, mask, k4]);
    let first_index = m.extract(b, first_load, 0);
    let first = m.call(b, heap, vec![k218, first_index, no, no]);
    let second_load = m.call(b, load, vec![k139, table, k0, k0, mask, k4]);
    let second_index = m.extract(b, second_load, 0);
    let flag = m.bool(second_non_uniform);
    let second = m.call(b, heap, vec![k218, second_index, no, flag]);
    m.call(b, sink, vec![k0, first, second]);
    m.terminate(b, Term::Ret);
    m.optimise(passes);
    let index = |m: &Module, h: V| {
        let V::Inst(i) = h else { panic!() };
        let Op::Call(_, args) = &m.insts[i as usize].op else {
            panic!()
        };
        args[1]
    };
    (index(&m, first), index(&m, second))
}

#[test]
fn indices_read_from_one_raw_load_stay_apart_by_kind() {
    // The loads may be joined (raw load reuse, block reads); the uniform and the
    // non-uniform index made from them stay two values.
    for passes in [REUSE | LOADS, MODULE] {
        let (a, b) = raw_load_indices(true, passes);
        assert_ne!(a, b, "passes {passes:#x}");
        // Of one kind: one value.
        let (a, b) = raw_load_indices(false, passes);
        assert_eq!(a, b, "passes {passes:#x}");
    }
}

#[test]
fn indices_of_one_kind_still_merge_after_one_of_the_other_kind() {
    // Uniform, then two non-uniform: the two non-uniform indices are one value, apart from
    // the uniform one (not one value each).
    let [u, n1, n2] = three_handle_indices([false, true, true]);
    assert_ne!(u, n1);
    assert_eq!(n1, n2);
    // The other way round.
    let [n, u1, u2] = three_handle_indices([true, false, false]);
    assert_ne!(n, u1);
    assert_eq!(u1, u2);
    // All of one kind: one value.
    let [a, b, c] = three_handle_indices([true, true, true]);
    assert!(a == b && b == c);
}

#[test]
fn the_index_of_a_non_uniform_heap_handle_is_kept_apart_from_an_equal_uniform_one() {
    // A size query's handle and the loads' handle of one buffer (amdxc64 crash).
    let (a, b) = handle_indices(false);
    assert_ne!(a, b);
    // Of one kind: merged as before.
    let (a, b) = handle_indices(true);
    assert_eq!(a, b);
}

/// The FOLD pass must not collapse equal phis into one value when their heap handles
/// use different index kinds. The first collapse also has to carry its kind to the
/// replacement instruction so the second phi can see the conflict.
fn folded_handle_indices(flags: [bool; 2]) -> (V, V, V) {
    let mut k = kit();
    let heap = heap_fns(&mut k.m);
    let (one, two) = (k.m.i32(1), k.m.i32(2));
    let x = k.m.call(k.b, k.reads, vec![one, one]);
    let y = k.m.call(k.b, k.reads, vec![two, two]);
    let cond = k.m.cmp(k.b, pred::IULT, x, y);
    let (then, other, join) = (k.m.new_block(), k.m.new_block(), k.m.new_block());
    k.m.terminate(k.b, Term::CondBr(cond, then, other));
    k.m.terminate(then, Term::Br(join));
    k.m.terminate(other, Term::Br(join));

    let i32t = k.m.int(32);
    let first = k.m.phi(join, i32t);
    k.m.set_phi(first, vec![(x, then), (x, other)]);
    let second = k.m.phi(join, i32t);
    k.m.set_phi(second, vec![(x, then), (x, other)]);

    let flag = |non_uniform| if non_uniform { heap.yes } else { heap.no };
    let first_handle = k.m.call(
        join,
        heap.heap,
        vec![heap.op_heap, first, heap.no, flag(flags[0])],
    );
    let second_handle = k.m.call(
        join,
        heap.heap,
        vec![heap.op_heap, second, heap.no, flag(flags[1])],
    );
    k.m.call(join, k.writes, vec![first_handle, one]);
    k.m.call(join, k.writes, vec![second_handle, two]);
    k.m.terminate(join, Term::Ret);
    k.m.optimise(FOLD);

    let index = |m: &Module, handle: V| {
        let V::Inst(i) = handle else { panic!() };
        let Op::Call(_, args) = &m.insts[i as usize].op else {
            panic!()
        };
        args[1]
    };
    (index(&k.m, first_handle), index(&k.m, second_handle), x)
}

#[test]
fn fold_keeps_equal_heap_index_phis_apart_by_kind() {
    for flags in [[false, true], [true, false]] {
        let (a, b, x) = folded_handle_indices(flags);
        assert_ne!(a, b, "flags {flags:?}");
        assert_ne!(
            a == x,
            b == x,
            "exactly one mixed-kind phi should fold: {flags:?}"
        );
    }
    for flags in [[false, false], [true, true]] {
        let (a, b, x) = folded_handle_indices(flags);
        assert_eq!(a, b, "flags {flags:?}");
        assert_eq!(
            a, x,
            "same-kind phis should fold to their common input: {flags:?}"
        );
    }
}

struct Kit {
    m: Module,
    b: usize,
    reads: V,
    writes: V,
}

fn kit() -> Kit {
    let mut m = Module::default();
    let i32t = m.int(32);
    let void = m.void();
    let fty = m.func_ty(i32t, vec![i32t, i32t]);
    m.ptr(fty);
    let reads = m.function("dx.op.bufferLoad.i32", fty, Some(Attr::ReadOnly), false);
    let writes = m.function("dx.op.bufferStore.i32", fty, Some(Attr::NoUnwind), false);
    let main_ty = m.func_ty(void, vec![]);
    m.ptr(main_ty);
    m.function("main", main_ty, None, true);
    let b = m.new_block();
    Kit {
        m,
        b,
        reads,
        writes,
    }
}

struct Diamond {
    k: Kit,
    x: V,
    y: V,
    then: usize,
    other: usize,
}

fn diamond() -> Diamond {
    let mut k = kit();
    let (one, two) = (k.m.i32(1), k.m.i32(2));
    let x = k.m.call(k.b, k.reads, vec![one, one]);
    let y = k.m.call(k.b, k.reads, vec![two, two]);
    let c = k.m.cmp(k.b, pred::IULT, x, y);
    let (then, other, join) = (k.m.new_block(), k.m.new_block(), k.m.new_block());
    k.m.terminate(k.b, Term::CondBr(c, then, other));
    k.m.terminate(then, Term::Br(join));
    k.m.terminate(other, Term::Br(join));
    k.m.terminate(join, Term::Ret);
    Diamond {
        k,
        x,
        y,
        then,
        other,
    }
}

fn stores(m: &Module, b: usize) -> Vec<Vec<V>> {
    m.blocks[b]
        .body
        .iter()
        .filter_map(|&i| match &m.insts[i as usize].op {
            Op::Call(g, args) if m.funcs[*g as usize].name.contains("Store") => {
                Some(args.clone())
            }
            _ => None,
        })
        .collect()
}

fn home(m: &Module, v: V) -> Option<usize> {
    let V::Inst(i) = v else { return None };
    (0..m.blocks.len()).find(|&b| m.blocks[b].body.contains(&i))
}

fn written(m: &Module) -> usize {
    m.blocks.iter().map(|b| b.body.len() + b.phis.len()).sum()
}

/// `b -> head (counted to 8, its own latch) -> exit`; the loop's header
/// and its counter.
fn counted(m: &mut Module, b: usize) -> (usize, V) {
    let i32t = m.int(32);
    let (zero, one, eight) = (m.i32(0), m.i32(1), m.i32(8));
    let (head, exit) = (m.new_block(), m.new_block());
    m.terminate(b, Term::Br(head));
    let count = m.phi(head, i32t);
    let next = m.bin(head, Bin::Add, count, one);
    let more = m.cmp(head, pred::IULT, next, eight);
    m.terminate(head, Term::CondBr(more, head, exit));
    m.set_phi(count, vec![(zero, b), (next, head)]);
    m.terminate(exit, Term::Ret);
    (head, count)
}

/// [`HOIST`]: the `dx.op` functions and constants a heap handle is
/// made with.
struct Heap {
    cb: V,
    clamp: V,
    heap: V,
    ann: V,
    op_cb: V,
    op_umin: V,
    op_heap: V,
    op_ann: V,
    props: V,
    no: V,
    yes: V,
}

fn heap_fns(m: &mut Module) -> Heap {
    let (i32t, i1t) = (m.int(32), m.int(1));
    let f3 = m.func_ty(i32t, vec![i32t, i32t, i32t]);
    m.ptr(f3);
    let fh = m.func_ty(i32t, vec![i32t, i32t, i1t, i1t]);
    m.ptr(fh);
    Heap {
        cb: m.function("dx.op.cbufferLoadLegacy.i32", f3, Some(Attr::ReadOnly), false),
        clamp: m.function("dx.op.binary.i32", f3, Some(Attr::ReadNone), false),
        heap: m.function("dx.op.createHandleFromHeap", fh, Some(Attr::ReadNone), false),
        ann: m.function("dx.op.annotateHandle", f3, Some(Attr::ReadNone), false),
        op_cb: m.i32(59),
        op_umin: m.i32(40),
        op_heap: m.i32(218),
        op_ann: m.i32(216),
        props: m.i32(1),
        no: m.bool(false),
        yes: m.bool(true),
    }
}

/// A uniform heap handle in `b` indexed by an entry-block `cbuffer[row]`
/// plus 4, clamped to 63, annotated and stored. The CBV load is already
/// available above the branch; only its pure index computations move.
fn heap_handle(m: &mut Module, h: &Heap, b: usize, row: V, writes: V) -> [V; 5] {
    let (slot, off, limit) = (m.i32(0), m.i32(4), m.i32(63));
    let r = m.call(0, h.cb, vec![h.op_cb, slot, row]);
    let sum = m.bin(b, Bin::Add, r, off);
    let idx = m.call(b, h.clamp, vec![h.op_umin, sum, limit]);
    let handle = m.call(b, h.heap, vec![h.op_heap, idx, h.no, h.no]);
    let ann = m.call(b, h.ann, vec![h.op_ann, handle, h.props]);
    m.call(b, writes, vec![ann, off]);
    [r, sum, idx, handle, ann]
}

#[test]
fn simplify_cfg_coalesces_chains_dead_diamonds_and_unlocks_cross_block_loads() {
    // 1. Chain `entry -> b1 -> b2` with chained single-pred phis and duplicate
    //    shared loads after an LDS store: coalescing into `entry` unlocks
    //    within-block `LOADS` reuse across the former block boundary.
    let mut k = kit();
    let i32t = k.m.int(32);
    let arr = k.m.array(4, i32t);
    let lds = k.m.global("lds", arr, 3);
    let (k0, k1) = (k.m.i32(0), k.m.i32(1));
    let (b1, b2) = (k.m.new_block(), k.m.new_block());

    let ptr0 = k.m.element(k.b, lds, k0);
    let ld0 = k.m.load(k.b, ptr0);
    k.m.store(k.b, ptr0, ld0);
    k.m.terminate(k.b, Term::Br(b1));

    let p1 = k.m.phi(b1, i32t);
    k.m.set_phi(p1, vec![(ld0, k.b)]);
    let ld1 = k.m.load(b1, ptr0);
    k.m.terminate(b1, Term::Br(b2));

    let p2 = k.m.phi(b2, i32t);
    k.m.set_phi(p2, vec![(p1, b1)]);
    let ld2 = k.m.load(b2, ptr0);
    let sum = k.m.bin(b2, Bin::Add, p2, ld1);
    let sum2 = k.m.bin(b2, Bin::Add, sum, ld2);
    k.m.call(b2, k.writes, vec![sum2, k1]);
    k.m.terminate(b2, Term::Ret);

    k.m.optimise(FOLD | REUSE | LOADS | DEAD);
    let reached = k.m.reached();
    assert_eq!(reached.iter().filter(|&&r| r).count(), 1);
    assert!(matches!(k.m.blocks[k.b].term, Some(Term::Ret)));
    let load_count = k.m.blocks[k.b]
        .body
        .iter()
        .filter(|&&id| matches!(k.m.insts[id as usize].op, Op::Load(_)))
        .count();
    assert_eq!(load_count, 2, "cross-block duplicate LDS load after store must reuse");
    k.m.write();

    // 2. Empty dead diamond collapses completely into a single straight-line block.
    let mut m = Module::default();
    let i32t = m.int(32);
    let void = m.void();
    let fty = m.func_ty(i32t, vec![i32t, i32t]);
    m.ptr(fty);
    let reads = m.function("dx.op.bufferLoad.i32", fty, Some(Attr::ReadOnly), false);
    let writes = m.function("dx.op.bufferStore.i32", fty, Some(Attr::NoUnwind), false);
    let main_ty = m.func_ty(void, vec![]);
    m.ptr(main_ty);
    m.function("main", main_ty, None, true);
    let b = m.new_block();
    let (one, two) = (m.i32(1), m.i32(2));
    let x = m.call(b, reads, vec![one, one]);
    let y = m.call(b, reads, vec![two, two]);
    let c = m.cmp(b, pred::IULT, x, y);
    let (then, other, join) = (m.new_block(), m.new_block(), m.new_block());
    m.terminate(b, Term::CondBr(c, then, other));
    let _dead_then = m.bin(then, Bin::Add, x, y);
    let _dead_other = m.bin(other, Bin::Xor, x, y);
    m.terminate(then, Term::Br(join));
    m.terminate(other, Term::Br(join));
    let p = m.phi(join, i32t);
    m.set_phi(p, vec![(x, then), (x, other)]);
    m.call(join, writes, vec![p, y]);
    m.terminate(join, Term::Ret);
    m.optimise(ALL);
    assert_eq!(m.reached().iter().filter(|&&r| r).count(), 1);
    assert!(matches!(m.blocks[b].term, Some(Term::Ret)));
    assert_eq!(stores(&m, b), [[x, y]]);
    m.write();

    // 3. Negative controls: live loop header and degenerate dead phi cycle.
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(4));
    let (head, pre, dead_cyc, exit) =
        (k.m.new_block(), k.m.new_block(), k.m.new_block(), k.m.new_block());
    k.m.terminate(k.b, Term::Br(head));
    let iv = k.m.phi(head, i32t);
    let next = k.m.bin(head, Bin::Add, iv, k1);
    let more = k.m.cmp(head, pred::IULT, next, k4);
    k.m.terminate(head, Term::CondBr(more, head, pre));
    k.m.set_phi(iv, vec![(k0, k.b), (next, head)]);
    k.m.call(pre, k.writes, vec![next, k0]);
    k.m.terminate(pre, Term::Br(dead_cyc));
    let ca = k.m.phi(dead_cyc, i32t);
    let cb = k.m.phi(dead_cyc, i32t);
    k.m.set_phi(ca, vec![(cb, pre)]);
    k.m.set_phi(cb, vec![(ca, pre)]);
    k.m.call(dead_cyc, k.writes, vec![next, k1]);
    k.m.terminate(dead_cyc, Term::Br(exit));
    k.m.terminate(exit, Term::Ret);
    // Without DEAD first, dead phi cycle prevents merging `dead_cyc` into `pre`.
    k.m.optimise(FOLD);
    assert!(matches!(k.m.blocks[pre].term, Some(Term::Br(t)) if t == dead_cyc));
    assert!(!k.m.blocks[dead_cyc].phis.is_empty());
    k.m.write();
    // With FULL passes, `drop_dead_insts` clears the dead cycle and coalesces cleanly.
    k.m.optimise(ALL);
    assert!(matches!(k.m.blocks[pre].term, Some(Term::Ret)));
    assert_eq!(stores(&k.m, pre), [[next, k0], [next, k1]]);
    k.m.write();
}

#[test]
fn simplify_cfg_resolves_descending_block_phi_chain() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let (one, two) = (k.m.i32(1), k.m.i32(2));
    let x_val = k.m.call(k.b, k.reads, vec![one, one]);
    let y_val = k.m.call(k.b, k.reads, vec![two, two]);
    let cond = k.m.cmp(k.b, pred::IULT, x_val, y_val);
    // Blocks in non-topological index order: chain `x(3) -> a(1) -> b(2)`.
    let a = k.m.new_block(); // 1
    let b = k.m.new_block(); // 2
    let x = k.m.new_block(); // 3
    let alt = k.m.new_block(); // 4
    k.m.terminate(k.b, Term::CondBr(cond, x, alt));
    k.m.call(alt, k.writes, vec![y_val, one]);
    k.m.terminate(alt, Term::Ret);

    // Allocate `p_b` before `p_a` so `p_b < p_a` in `insts`.
    let p_b = k.m.phi(b, i32t);
    let p_a = k.m.phi(a, i32t);
    k.m.set_phi(p_a, vec![(x_val, x)]);
    k.m.set_phi(p_b, vec![(p_a, a)]);

    k.m.terminate(x, Term::Br(a));
    k.m.terminate(a, Term::Br(b));
    k.m.call(b, k.writes, vec![p_b, two]);
    k.m.terminate(b, Term::Ret);

    k.m.optimise(FOLD | DEAD);
    let reached = k.m.reached();
    assert!(!reached[a] && !reached[b], "a and b must coalesce into x");
    assert!(reached[x]);
    assert!(matches!(k.m.blocks[x].term, Some(Term::Ret)));
    assert_eq!(stores(&k.m, x), [[x_val, two]]);
    k.m.write();
}

#[test]
fn simplify_cfg_prune_then_coalesce_resolves_phi_via_repl() {
    // Exercises `prune()` -> `simplify_cfg` coalesce `repl` rewriting in one round.
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1, k2) = (k.m.i32(0), k.m.i32(1), k.m.i32(2));
    let v1 = k.m.call(k.b, k.reads, vec![k0, k0]);
    let v2 = k.m.call(k.b, k.reads, vec![k1, k1]);
    let true_k = k.m.bool(true);
    // Descending block indices: exit(3) -> alt(2) -> join `j`(1), dead `o`(4).
    let j = k.m.new_block(); // 1
    let alt = k.m.new_block(); // 2
    let exit = k.m.new_block(); // 3
    let o = k.m.new_block(); // 4
    k.m.terminate(k.b, Term::CondBr(true_k, j, o));
    k.m.terminate(o, Term::Br(j));

    let phi = k.m.phi(j, i32t);
    k.m.set_phi(phi, vec![(v1, k.b), (v2, o)]);
    let cond_in = k.m.call(k.b, k.reads, vec![k2, k2]);
    let c = k.m.cmp(j, pred::IULT, phi, cond_in);
    k.m.terminate(j, Term::CondBr(c, exit, alt));

    k.m.call(alt, k.writes, vec![phi, k2]);
    k.m.terminate(alt, Term::Br(exit));
    let succ_phi = k.m.phi(exit, i32t);
    k.m.set_phi(succ_phi, vec![(phi, j), (k0, alt)]);
    k.m.call(exit, k.writes, vec![succ_phi, k1]);
    k.m.terminate(exit, Term::Ret);

    // Run `prune` + `simplify_cfg` directly (no `merge` beforehand) so `repl` fires.
    assert!(k.m.prune());
    assert!(k.m.simplify_cfg(None));
    let reached = k.m.reached();
    assert!(!reached[j] && !reached[o], "j must coalesce into entry after prune");
    let Some(Term::CondBr(term_c, _, _)) = k.m.blocks[k.b].term else {
        panic!("expected CondBr in entry");
    };
    let &Op::Cmp(_, ca, _) = &k.m.insts[match term_c {
        V::Inst(id) => id as usize,
        _ => panic!("expected cmp inst as condition"),
    }]
    .op
    else {
        panic!("expected cmp op");
    };
    assert_eq!(ca, v1, "cmp operand must resolve through repl to v1");
    assert_eq!(stores(&k.m, alt), [[v1, k2]], "store operand must resolve to v1");
    let Op::Phi(inc) = &k.m.insts[match succ_phi {
        V::Inst(id) => id as usize,
        _ => panic!("expected phi inst"),
    }]
    .op
    else {
        panic!("expected phi");
    };
    assert_eq!(inc, &[(v1, k.b), (k0, alt)], "successor phi must rewrite operand and block");
    k.m.write();
}

#[test]
fn simplify_cfg_condbr_same_target_agreeing_phis_folds() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1, k2) = (k.m.i32(0), k.m.i32(1), k.m.i32(2));
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let y = k.m.call(k.b, k.reads, vec![k1, k1]);
    let cond = k.m.cmp(k.b, pred::IULT, x, y);
    let b = k.m.new_block();
    let z = k.m.new_block();
    let t = k.m.new_block();
    let br_c = k.m.cmp(b, pred::IULT, y, k2);
    k.m.terminate(k.b, Term::CondBr(cond, b, z));
    k.m.terminate(b, Term::CondBr(br_c, t, t));
    k.m.terminate(z, Term::Br(t));
    let p = k.m.phi(t, i32t);
    k.m.set_phi(p, vec![(x, b), (x, b), (y, z)]);
    k.m.call(t, k.writes, vec![p, k0]);
    k.m.terminate(t, Term::Ret);

    assert!(k.m.simplify_cfg(None));
    assert!(matches!(k.m.blocks[b].term, Some(Term::Br(dst)) if dst == t));
    let Op::Phi(inc) = &k.m.insts[match p {
        V::Inst(id) => id as usize,
        _ => panic!("expected phi"),
    }]
    .op
    else {
        panic!("expected phi op");
    };
    // `z` is a single-predecessor empty trampoline to `t` and threads to `k.b -> t`.
    assert_eq!(inc, &[(x, b), (y, k.b)]);
    k.m.write();
}

#[test]
fn simplify_cfg_condbr_same_target_disagreeing_phis_kept() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1) = (k.m.i32(0), k.m.i32(1));
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let y = k.m.call(k.b, k.reads, vec![k1, k1]);
    let cond = k.m.cmp(k.b, pred::IULT, x, y);
    let b = k.m.new_block();
    let t = k.m.new_block();
    k.m.terminate(k.b, Term::Br(b));
    k.m.terminate(b, Term::CondBr(cond, t, t));
    let p = k.m.phi(t, i32t);
    k.m.set_phi(p, vec![(x, b), (y, b)]);
    k.m.call(t, k.writes, vec![p, k0]);
    k.m.terminate(t, Term::Ret);

    k.m.optimise(ALL);
    assert!(matches!(k.m.blocks[k.b].term, Some(Term::CondBr(_, a, c)) if a == t && c == t));
    let Op::Phi(inc) = &k.m.insts[match p {
        V::Inst(id) => id as usize,
        _ => panic!("expected phi"),
    }]
    .op
    else {
        panic!("expected phi op");
    };
    assert_eq!(inc.len(), 2);
    k.m.write();
}

#[test]
fn simplify_cfg_condbr_self_loop_same_target() {
    let mut k = kit();
    let (k0, k1) = (k.m.i32(0), k.m.i32(1));
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let cond = k.m.cmp(k.b, pred::IULT, x, k1);
    let b = k.m.new_block();
    k.m.terminate(k.b, Term::Br(b));
    k.m.call(b, k.writes, vec![x, k0]);
    k.m.terminate(b, Term::CondBr(cond, b, b));

    k.m.optimise(ALL);
    let reached = k.m.reached();
    assert!(reached[k.b] && reached[b], "loop entry k.b and self-loop b remain distinct");
    assert!(matches!(k.m.blocks[b].term, Some(Term::Br(dst)) if dst == b));
    k.m.write();
}

#[test]
fn simplify_cfg_thread_into_existing_pred_target_phi_free() {
    let mut k = kit();
    let (k0, k1) = (k.m.i32(0), k.m.i32(1));
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let y = k.m.call(k.b, k.reads, vec![k1, k1]);
    let cond = k.m.cmp(k.b, pred::IULT, x, y);
    let e = k.m.new_block();
    let t = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(cond, e, t));
    k.m.terminate(e, Term::Br(t));
    k.m.call(t, k.writes, vec![x, k1]);
    k.m.terminate(t, Term::Ret);

    k.m.optimise(ALL);
    let reached = k.m.reached();
    assert!(!reached[e] && !reached[t]);
    assert!(matches!(k.m.blocks[k.b].term, Some(Term::Ret)));
    assert_eq!(stores(&k.m, k.b), [[x, k1]]);
    k.m.write();
}

#[test]
fn simplify_cfg_no_thread_into_phi_target() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1) = (k.m.i32(0), k.m.i32(1));
    let v1 = k.m.call(k.b, k.reads, vec![k0, k0]);
    let v2 = k.m.call(k.b, k.reads, vec![k1, k1]);
    let cond = k.m.cmp(k.b, pred::IULT, v1, v2);
    let e = k.m.new_block();
    let t = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(cond, e, t));
    k.m.terminate(e, Term::Br(t));
    let p = k.m.phi(t, i32t);
    k.m.set_phi(p, vec![(v1, e), (v2, k.b)]);
    k.m.call(t, k.writes, vec![p, k0]);
    k.m.terminate(t, Term::Ret);

    k.m.optimise(ALL);
    let reached = k.m.reached();
    assert!(reached[e] && reached[t], "empty edge block e must stay for t's phi");
    assert!(matches!(k.m.blocks[k.b].term, Some(Term::CondBr(_, a, b)) if a == e && b == t));
    let Op::Phi(inc) = &k.m.insts[match p {
        V::Inst(id) => id as usize,
        _ => panic!("expected phi"),
    }]
    .op
    else {
        panic!("expected phi op");
    };
    assert_eq!(inc, &[(v1, e), (v2, k.b)]);
    k.m.write();
}

#[test]
fn simplify_cfg_trampoline_cycle_terminates() {
    let mut k = kit();
    let (k0, k1) = (k.m.i32(0), k.m.i32(1));
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let cond = k.m.cmp(k.b, pred::IULT, x, k1);
    let e1 = k.m.new_block();
    let e2 = k.m.new_block();
    let exit = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(cond, e1, exit));
    k.m.terminate(e1, Term::Br(e2));
    k.m.terminate(e2, Term::Br(e1));
    k.m.call(exit, k.writes, vec![x, k0]);
    k.m.terminate(exit, Term::Ret);

    k.m.optimise(ALL);
    let reached = k.m.reached();
    let live_empty: Vec<usize> = [e1, e2].into_iter().filter(|&b| reached[b]).collect();
    assert_eq!(live_empty.len(), 1, "cycle collapses to a single self-loop block");
    let rep = live_empty[0];
    assert!(matches!(k.m.blocks[rep].term, Some(Term::Br(dst)) if dst == rep));
    k.m.write();
}

#[test]
fn simplify_cfg_trampoline_chain_descending_indices() {
    let mut k = kit();
    let (k0, k1, k2, k3, k4, k5) = (
        k.m.i32(0),
        k.m.i32(1),
        k.m.i32(2),
        k.m.i32(3),
        k.m.i32(4),
        k.m.i32(5),
    );
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let c0 = k.m.cmp(k.b, pred::IULT, x, k1);
    let c1 = k.m.cmp(k.b, pred::IULT, x, k2);
    let c2 = k.m.cmp(k.b, pred::IULT, x, k3);
    let c3 = k.m.cmp(k.b, pred::IULT, x, k4);
    let c4 = k.m.cmp(k.b, pred::IULT, x, k5);
    let e1 = k.m.new_block();
    let e2 = k.m.new_block();
    let e3 = k.m.new_block();
    let t = k.m.new_block();
    let p0 = k.m.new_block();
    let p1 = k.m.new_block();
    let p2 = k.m.new_block();
    let p3 = k.m.new_block();
    let p4 = k.m.new_block();
    // Every node in `e3 -> e2 -> e1 -> t` has `pred_count >= 2` (e3: 3, e2: 2, e1: 2, t: 2),
    // blocking Step 2 coalescing so Step 3 threads `p4`, folds `p0`/`p2`, and reaps `e3 -> e2 -> e1`.
    k.m.terminate(k.b, Term::CondBr(c0, p0, p1));
    k.m.call(p0, k.writes, vec![x, k0]);
    k.m.terminate(p0, Term::CondBr(c1, e3, e2));
    k.m.call(p1, k.writes, vec![x, k1]);
    k.m.terminate(p1, Term::CondBr(c2, p2, p3));
    k.m.call(p2, k.writes, vec![x, k2]);
    k.m.terminate(p2, Term::CondBr(c3, e3, e1));
    k.m.call(p3, k.writes, vec![x, k3]);
    k.m.terminate(p3, Term::CondBr(c4, p4, t));
    k.m.call(p4, k.writes, vec![x, k4]);
    k.m.terminate(p4, Term::Br(e3));
    k.m.terminate(e3, Term::Br(e2));
    k.m.terminate(e2, Term::Br(e1));
    k.m.terminate(e1, Term::Br(t));
    k.m.call(t, k.writes, vec![x, k0]);
    k.m.terminate(t, Term::Ret);

    assert!(k.m.simplify_cfg(None));
    let reached = k.m.reached();
    assert!(!reached[e3] && !reached[e2] && !reached[e1] && reached[t]);
    assert!(matches!(k.m.blocks[p0].term, Some(Term::Br(dst)) if dst == t));
    assert!(matches!(k.m.blocks[p2].term, Some(Term::Br(dst)) if dst == t));
    assert!(matches!(k.m.blocks[p4].term, Some(Term::Br(dst)) if dst == t));
    k.m.write();
}

#[test]
fn simplify_cfg_coalesces_latch_into_header_self_loop() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(4));
    let h = k.m.new_block();
    let l = k.m.new_block();
    let exit = k.m.new_block();
    k.m.terminate(k.b, Term::Br(h));
    let iv = k.m.phi(h, i32t);
    k.m.terminate(h, Term::Br(l));
    let next = k.m.bin(l, Bin::Add, iv, k1);
    let c = k.m.cmp(l, pred::IULT, next, k4);
    k.m.terminate(l, Term::CondBr(c, h, exit));
    k.m.set_phi(iv, vec![(k0, k.b), (next, l)]);
    k.m.call(exit, k.writes, vec![next, k0]);
    k.m.terminate(exit, Term::Ret);

    k.m.optimise(ALL);
    let reached = k.m.reached();
    assert!(reached[h] && !reached[l], "latch l must coalesce into h");
    let Op::Phi(inc) = &k.m.insts[match iv {
        V::Inst(id) => id as usize,
        _ => panic!("expected phi"),
    }]
    .op
    else {
        panic!("expected phi op");
    };
    assert_eq!(inc, &[(k0, k.b), (next, h)]);
    k.m.single_latches();
    k.m.write();
}

#[test]
fn simplify_cfg_ignores_unreachable_preds_fold_only_and_dead() {
    for passes in [FOLD, ALL] {
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let x = k.m.call(k.b, k.reads, vec![k0, k0]);
        let c = k.m.cmp(k.b, pred::IULT, x, k1);
        let b = k.m.new_block();
        let u1 = k.m.new_block();
        let u2 = k.m.new_block();
        k.m.terminate(k.b, Term::Br(b));
        let p = k.m.phi(b, i32t);
        k.m.set_phi(p, vec![(x, k.b)]);
        k.m.call(b, k.writes, vec![p, k0]);
        k.m.terminate(b, Term::Ret);
        // Unreachable cycle referencing `p` and branching into `b`.
        let bt = k.m.bool(true);
        let uc = k.m.bin(u1, Bin::Xor, c, bt);
        let _ = k.m.bin(u1, Bin::Add, p, k1);
        k.m.terminate(u1, Term::CondBr(uc, u2, b));
        k.m.terminate(u2, Term::Br(u1));

        k.m.optimise(passes);
        k.m.write();
    }
}

#[test]
fn simplify_cfg_preserves_dedicated_loop_exit() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(4));
    let init_v = k.m.call(k.b, k.reads, vec![k0, k0]);
    let init_c = k.m.cmp(k.b, pred::IULT, init_v, k4);
    let h = k.m.new_block();
    let exit_edge = k.m.new_block();
    let other_arm = k.m.new_block();
    let multi_exit = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(init_c, h, other_arm));
    let iv = k.m.phi(h, i32t);
    let next = k.m.bin(h, Bin::Add, iv, k1);
    let cont = k.m.cmp(h, pred::IULT, next, k4);
    k.m.terminate(h, Term::CondBr(cont, h, exit_edge));
    k.m.set_phi(iv, vec![(k0, k.b), (next, h)]);
    k.m.terminate(exit_edge, Term::Br(multi_exit));
    k.m.call(other_arm, k.writes, vec![init_v, k1]);
    k.m.terminate(other_arm, Term::Br(multi_exit));
    k.m.call(multi_exit, k.writes, vec![init_v, k0]);
    k.m.terminate(multi_exit, Term::Ret);

    k.m.optimise(ALL);
    let reached = k.m.reached();
    assert!(reached[exit_edge], "dedicated loop exit edge must be preserved");
    assert!(matches!(k.m.blocks[h].term, Some(Term::CondBr(_, back, ex)) if back == h && ex == exit_edge));
    k.m.write();
}

#[test]
fn simplify_cfg_no_shared_latch_created() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(4));
    let h_out = k.m.new_block();
    let h_in = k.m.new_block();
    let l_out = k.m.new_block();
    let exit = k.m.new_block();
    k.m.terminate(k.b, Term::Br(h_out));

    let iv_out = k.m.phi(h_out, i32t);
    let next_out = k.m.bin(h_out, Bin::Add, iv_out, k1);
    let cond_out = k.m.cmp(h_out, pred::IULT, next_out, k4);
    k.m.terminate(h_out, Term::CondBr(cond_out, h_in, exit));
    k.m.set_phi(iv_out, vec![(k0, k.b), (next_out, l_out)]);

    let iv_in = k.m.phi(h_in, i32t);
    let next_in = k.m.bin(h_in, Bin::Add, iv_in, k1);
    let cond_in = k.m.cmp(h_in, pred::IULT, next_in, k4);
    k.m.call(h_in, k.writes, vec![iv_in, iv_out]);
    k.m.terminate(h_in, Term::CondBr(cond_in, h_in, l_out));
    k.m.set_phi(iv_in, vec![(k0, h_out), (next_in, h_in)]);

    k.m.terminate(l_out, Term::Br(h_out));
    k.m.call(exit, k.writes, vec![next_out, k0]);
    k.m.terminate(exit, Term::Ret);

    k.m.optimise(ALL);
    k.m.single_latches();
    let reached = k.m.reached();
    // Ensure no single block branches back to both h_out and h_in.
    for (b, blk) in k.m.blocks.iter().enumerate() {
        if !reached[b] {
            continue;
        }
        if let Some(Term::CondBr(_, t, f)) = blk.term {
            assert!(
                !((t == h_in && f == h_out) || (t == h_out && f == h_in)),
                "block {b} must not share a latch for both loops"
            );
        }
    }
    k.m.write();
}

#[test]
fn optimise_final_dce_runs_after_last_cfg_change() {
    let mut k = kit();
    let (k0, k1) = (k.m.i32(0), k.m.i32(1));
    let dead_arg = k.m.call(k.b, k.reads, vec![k0, k0]);
    let cmp = k.m.cmp(k.b, pred::IULT, dead_arg, k1);
    let e1 = k.m.new_block();
    let e2 = k.m.new_block();
    let exit = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(cmp, e1, e2));
    k.m.terminate(e1, Term::Br(exit));
    k.m.terminate(e2, Term::Br(exit));
    k.m.call(exit, k.writes, vec![k0, k1]);
    k.m.terminate(exit, Term::Ret);

    k.m.optimise(ALL);
    assert!(matches!(k.m.blocks[k.b].term, Some(Term::Ret)));
    assert_eq!(stores(&k.m, k.b), [[k0, k1]]);
    assert!(
        !k.m.funcs.iter().any(|f| f.name == "dx.op.bufferLoad.i32"),
        "now-unused ReadOnly declaration must be dropped after final DCE"
    );
    k.m.write();
}

#[test]
fn optimise_single_pass_flags_do_not_panic() {
    for flag in [DEAD, FOLD, FIRST, HOIST, 0] {
        let mut m = build_random_module(7);
        m.optimise(flag);
        m.write();
    }
}

#[test]
fn optimise_is_idempotent_with_cfg_simplification() {
    for seed in 0..30u64 {
        let mut m = build_random_module(seed);
        m.optimise(ALL);
        let b1 = m.write();
        m.optimise(ALL);
        let b2 = m.write();
        assert_eq!(b1, b2, "optimise(ALL) not idempotent on seed {seed}");
    }
}

#[test]
fn loads_lanes_reuse_after_coalesce_but_not_across_join() {
    let build_wave_kit = || {
        let mut k = kit();
        let i1 = k.m.int(1);
        let i32t = k.m.int(32);
        let wty = k.m.func_ty(i1, vec![i32t, i1]);
        k.m.ptr(wty);
        let wave = k.m.function("waveAnyTrue.i1", wty, Some(Attr::ReadOnly), false);
        (k, wave)
    };
    let wave_calls = |m: &Module| -> usize {
        let reached = m.reached();
        m.blocks
            .iter()
            .enumerate()
            .filter(|&(b, _)| reached[b])
            .flat_map(|(_, blk)| blk.body.iter())
            .filter(|&&i| matches!(&m.insts[i as usize].op, Op::Call(f, _) if m.funcs[*f as usize].name == "waveAnyTrue.i1"))
            .count()
    };

    // 1. Coalesced `b -> b1` allows identical wave ops to merge within the combined block.
    let (mut k, wave) = build_wave_kit();
    let (k0, k1, op101) = (k.m.i32(0), k.m.i32(1), k.m.i32(101));
    let cond_src = k.m.call(k.b, k.reads, vec![k0, k0]);
    let bcond = k.m.cmp(k.b, pred::IULT, cond_src, k1);
    let w1 = k.m.call(k.b, wave, vec![op101, bcond]);
    let b1 = k.m.new_block();
    k.m.terminate(k.b, Term::Br(b1));
    let w2 = k.m.call(b1, wave, vec![op101, bcond]);
    let s1 = k.m.select(b1, w1, k1, k0);
    let s2 = k.m.select(b1, w2, k1, k0);
    let sum = k.m.bin(b1, Bin::Add, s1, s2);
    k.m.call(b1, k.writes, vec![sum, k0]);
    k.m.terminate(b1, Term::Ret);
    k.m.optimise(ALL);
    assert_eq!(wave_calls(&k.m), 1, "wave ops must reuse once b -> b1 coalesces");
    k.m.write();

    // 2. Across a non-empty diamond join, `join` cannot reuse `b`'s wave op.
    let (mut k, wave) = build_wave_kit();
    let (k0, k1, k2, op101) = (k.m.i32(0), k.m.i32(1), k.m.i32(2), k.m.i32(101));
    let cond_src = k.m.call(k.b, k.reads, vec![k0, k0]);
    let bcond = k.m.cmp(k.b, pred::IULT, cond_src, k1);
    let w_pre = k.m.call(k.b, wave, vec![op101, bcond]);
    let (bt, bf, join) = (k.m.new_block(), k.m.new_block(), k.m.new_block());
    k.m.terminate(k.b, Term::CondBr(bcond, bt, bf));
    k.m.call(bt, k.writes, vec![k1, k0]);
    k.m.terminate(bt, Term::Br(join));
    k.m.call(bf, k.writes, vec![k2, k0]);
    k.m.terminate(bf, Term::Br(join));
    let w_join = k.m.call(join, wave, vec![op101, bcond]);
    let s_pre = k.m.select(join, w_pre, k1, k0);
    let s_join = k.m.select(join, w_join, k1, k0);
    let sum = k.m.bin(join, Bin::Add, s_pre, s_join);
    k.m.call(join, k.writes, vec![sum, k1]);
    k.m.terminate(join, Term::Ret);
    k.m.optimise(ALL);
    assert_eq!(wave_calls(&k.m), 2, "wave op in join must not reuse pre-branch wave op");
    k.m.write();
}

#[test]
fn retype_float_phis_eliminates_loop_bitcasts_preserves_bits_and_validates() {
    // 1. Unit IR: i32 PHI carrying Bitcast(f32 -> i32), -0.0, denormal, and qNaN retypes to f32.
    let mut k = kit();
    let (i32t, f32t) = (k.m.int(32), k.m.float());
    let (k0, k1, k_nzero, k_denorm, k_nan) = (
        k.m.i32(0),
        k.m.i32(1),
        k.m.i32(0x8000_0000),
        k.m.i32(0x0000_0001),
        k.m.i32(0x7fc0_0001),
    );
    let init_bits = k.m.call(k.b, k.reads, vec![k0, k0]);
    let pick_nan = k.m.cmp(k.b, pred::EQ, init_bits, k0);
    let pick_denorm = k.m.cmp(k.b, pred::EQ, init_bits, k1);
    let br_nan = k.m.new_block();
    let br_other = k.m.new_block();
    let br_denorm = k.m.new_block();
    let br_nzero = k.m.new_block();
    let head = k.m.new_block();
    let exit = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(pick_nan, br_nan, br_other));
    k.m.terminate(br_other, Term::CondBr(pick_denorm, br_denorm, br_nzero));
    k.m.terminate(br_nan, Term::Br(head));
    k.m.terminate(br_denorm, Term::Br(head));
    k.m.terminate(br_nzero, Term::Br(head));

    let idx = k.m.phi(head, i32t);
    let f_phi = k.m.phi(head, i32t);
    let f_val = k.m.cast(head, Cast::Bitcast, f_phi, f32t);
    let one_f = k.m.f32(1.0f32.to_bits());
    let f_next = k.m.bin(head, Bin::Add, f_val, one_f);
    let f_next_i = k.m.cast(head, Cast::Bitcast, f_next, i32t);
    let next_idx = k.m.bin(head, Bin::Add, idx, k1);
    let more = k.m.cmp(head, pred::IULT, next_idx, k1);
    k.m.terminate(head, Term::CondBr(more, head, exit));
    k.m.set_phi(
        idx,
        vec![(k0, br_nan), (k0, br_denorm), (k0, br_nzero), (next_idx, head)],
    );
    k.m.set_phi(
        f_phi,
        vec![
            (k_nan, br_nan),
            (k_denorm, br_denorm),
            (k_nzero, br_nzero),
            (f_next_i, head),
        ],
    );

    let f_exit = k.m.cast(exit, Cast::Bitcast, f_phi, f32t);
    let f_exit_scaled = k.m.bin(exit, Bin::Add, f_exit, one_f);
    let f_exit_int = k.m.cast(exit, Cast::FpToSi, f_exit_scaled, i32t);
    let out_mix = k.m.bin(exit, Bin::Add, f_exit_int, idx);
    k.m.call(exit, k.writes, vec![k0, out_mix]);
    k.m.terminate(exit, Term::Ret);

    k.m.optimise(FOLD | DEAD);
    let V::Inst(idx_id) = idx else { unreachable!() };
    let V::Inst(f_phi_id) = f_phi else { unreachable!() };
    assert_eq!(k.m.insts[idx_id as usize].ty, i32t, "integer induction phi stays i32");
    assert_eq!(k.m.insts[f_phi_id as usize].ty, f32t, "float loop phi must retype to f32");
    let Op::Phi(inc) = &k.m.insts[f_phi_id as usize].op else {
        panic!()
    };
    let has_bits = |bits: u32| {
        inc.iter().any(|&(v, _)| match v {
            V::Const(c) => matches!(k.m.consts[c as usize].1, Const::Float(b) if b == bits),
            _ => false,
        })
    };
    assert!(has_bits(0x7fc0_0001), "qNaN payload bit pattern must be preserved");
    assert!(has_bits(0x0000_0001), "denormal bit pattern must be preserved");
    assert!(has_bits(0x8000_0000), "-0.0 bit pattern must be preserved");
    assert!(inc.iter().any(|&(v, _)| v == f_next), "backedge must take f_next directly");

    // 2. Real Shader container validated by dxil.dll.
    let mut s = crate::emit::shader::Shader::new(false);
    s.threads = Some([1, 1, 1]);
    s.user_data = 1;
    let ud = s.user_data_handle();
    let (e, si32, sf32) = (s.entry, s.t.i32, s.t.f32);
    let cbuf_ret = s.m.named_struct("dx.types.CBufRet.f32", vec![sf32; 4]);
    let (sk0, sk1, sk4) = (s.m.i32(0), s.m.i32(1), s.m.i32(4));
    let seed_cb = s.op(e, "cbufferLoadLegacy.f32", Attr::ReadOnly, cbuf_ret, 59, &[ud, sk0]);
    let seed_f = s.m.extract(e, seed_cb, 0);
    let seed_f_i = s.m.cast(e, Cast::Bitcast, seed_f, si32);
    let head_b = s.m.new_block();
    let exit_b = s.m.new_block();
    s.m.terminate(e, Term::Br(head_b));
    let i_phi = s.m.phi(head_b, si32);
    let acc_i_phi = s.m.phi(head_b, si32);
    let acc_f = s.m.cast(head_b, Cast::Bitcast, acc_i_phi, sf32);
    let half_f = s.m.f32(0.5f32.to_bits());
    let acc_next_f = s.m.bin(head_b, Bin::Add, acc_f, half_f);
    let acc_next_i = s.m.cast(head_b, Cast::Bitcast, acc_next_f, si32);
    let i_next = s.m.bin(head_b, Bin::Add, i_phi, sk1);
    let cont = s.m.cmp(head_b, pred::IULT, i_next, sk4);
    s.m.terminate(head_b, Term::CondBr(cont, head_b, exit_b));
    s.m.set_phi(i_phi, vec![(sk0, e), (i_next, head_b)]);
    s.m.set_phi(acc_i_phi, vec![(seed_f_i, e), (acc_next_i, head_b)]);
    let final_f = s.m.cast(exit_b, Cast::Bitcast, acc_i_phi, sf32);
    let uav = s.heap_handle(exit_b, sk0, false, false, (11 | 0x1000, 0));
    let undef_f = s.m.undef(sf32);
    let undef = s.m.undef(si32);
    let mask1 = k_mask(&mut s.m);
    s.op(
        exit_b,
        "rawBufferStore.f32",
        Attr::NoUnwind,
        s.t.void,
        140,
        &[uav, sk0, undef, final_f, undef_f, undef_f, undef_f, mask1, sk4],
    );
    s.m.terminate(exit_b, Term::Ret);

    let V::Inst(acc_phi_id) = acc_i_phi else { unreachable!() };
    s.m.optimise(ALL);
    assert_eq!(s.m.insts[acc_phi_id as usize].ty, sf32);
    let mut dxil = s.finish();
    #[cfg(windows)]
    if let Some(path) = crate::emit::validator::Validator::default_path() {
        let mut v = crate::emit::validator::Validator::load(Some(&path))
            .expect("Windows SDK dxil.dll validator should load");
        v.validate(&mut dxil).unwrap();
    }
}

fn k_mask(m: &mut Module) -> V {
    m.i8(1)
}

#[test]
fn retype_float_phis_rejects_signaling_nan_bits() {
    let mut k = kit();
    let (i32t, f32t) = (k.m.int(32), k.m.float());
    let (k0, k1, k_snan, k_inf) = (
        k.m.i32(0),
        k.m.i32(1),
        k.m.i32(0x7f80_0001),
        k.m.i32(0x7f80_0000),
    );
    let sel_in = k.m.call(k.b, k.reads, vec![k0, k0]);
    let cond = k.m.cmp(k.b, pred::EQ, sel_in, k0);
    let (br_a, br_b, head, exit) = (
        k.m.new_block(),
        k.m.new_block(),
        k.m.new_block(),
        k.m.new_block(),
    );
    k.m.terminate(k.b, Term::CondBr(cond, br_a, br_b));
    k.m.terminate(br_a, Term::Br(head));
    k.m.terminate(br_b, Term::Br(head));

    let idx = k.m.phi(head, i32t);
    let snan_phi = k.m.phi(head, i32t);
    let inf_phi = k.m.phi(head, i32t);
    let one_f = k.m.f32(1.0f32.to_bits());
    let snan_f = k.m.cast(head, Cast::Bitcast, snan_phi, f32t);
    let snan_next = k.m.bin(head, Bin::Add, snan_f, one_f);
    let snan_next_i = k.m.cast(head, Cast::Bitcast, snan_next, i32t);
    let inf_f = k.m.cast(head, Cast::Bitcast, inf_phi, f32t);
    let inf_next = k.m.bin(head, Bin::Add, inf_f, one_f);
    let inf_next_i = k.m.cast(head, Cast::Bitcast, inf_next, i32t);
    let next_idx = k.m.bin(head, Bin::Add, idx, k1);
    let more = k.m.cmp(head, pred::IULT, next_idx, k1);
    k.m.terminate(head, Term::CondBr(more, head, exit));
    k.m.set_phi(idx, vec![(k0, br_a), (k0, br_b), (next_idx, head)]);
    k.m.set_phi(
        snan_phi,
        vec![(k_snan, br_a), (k_inf, br_b), (snan_next_i, head)],
    );
    k.m.set_phi(
        inf_phi,
        vec![(k_inf, br_a), (k_inf, br_b), (inf_next_i, head)],
    );

    let snan_out = k.m.cast(exit, Cast::Bitcast, snan_phi, f32t);
    let inf_out = k.m.cast(exit, Cast::Bitcast, inf_phi, f32t);
    let sum_f = k.m.bin(exit, Bin::Add, snan_out, inf_out);
    let sum_i = k.m.cast(exit, Cast::FpToUi, sum_f, i32t);
    k.m.call(exit, k.writes, vec![k0, sum_i]);
    k.m.terminate(exit, Term::Ret);

    k.m.optimise(FOLD | DEAD);
    let V::Inst(snan_id) = snan_phi else { unreachable!() };
    let V::Inst(inf_id) = inf_phi else { unreachable!() };
    assert_eq!(k.m.insts[snan_id as usize].ty, i32t, "sNaN incoming phi must remain i32");
    assert_eq!(k.m.insts[inf_id as usize].ty, f32t, "Inf incoming phi may retype to f32");
    k.m.write();
}

#[test]
fn retype_float_phis_prunes_candidates_feeding_unretyped_cyclic_i32_phi() {
    let mut k = kit();
    let (i32t, f32t) = (k.m.int(32), k.m.float());
    let (k0, k1) = (k.m.i32(0), k.m.i32(1));
    let init_bits = k.m.call(k.b, k.reads, vec![k0, k0]);
    let init_f = k.m.cast(k.b, Cast::Bitcast, init_bits, f32t);
    let init_i = k.m.cast(k.b, Cast::Bitcast, init_f, i32t);

    let loop1 = k.m.new_block();
    let loop2 = k.m.new_block();
    let exit = k.m.new_block();
    k.m.terminate(k.b, Term::Br(loop1));

    let idx = k.m.phi(loop1, i32t);
    let p = k.m.phi(loop1, i32t);
    let s = k.m.phi(loop1, i32t);
    let p_f = k.m.cast(loop1, Cast::Bitcast, p, f32t);
    let one_f = k.m.f32(1.0f32.to_bits());
    let p_next_f = k.m.bin(loop1, Bin::Add, p_f, one_f);
    let p_next_i = k.m.cast(loop1, Cast::Bitcast, p_next_f, i32t);
    let next_idx = k.m.bin(loop1, Bin::Add, idx, k1);
    let more1 = k.m.cmp(loop1, pred::IULT, next_idx, k1);
    k.m.terminate(loop1, Term::CondBr(more1, loop1, loop2));
    k.m.set_phi(idx, vec![(k0, k.b), (next_idx, loop1)]);
    k.m.set_phi(p, vec![(init_i, k.b), (p_next_i, loop1)]);
    k.m.set_phi(s, vec![(init_i, k.b), (p, loop1)]);

    // Cyclic `i32` consumer PHI `q` never reaches a bitcast user, so it stays `i32`.
    // `p` feeds `q`, and `s` consumes `p`; both must be pruned so no dangling `f32`
    // edge enters `q` and no unresolved `s` input remains.
    let q = k.m.phi(loop2, i32t);
    let more2 = k.m.cmp(loop2, pred::IULT, init_bits, k1);
    k.m.set_phi(q, vec![(p, loop1), (q, loop2)]);
    k.m.terminate(loop2, Term::CondBr(more2, loop2, exit));

    let p_out = k.m.cast(exit, Cast::Bitcast, p, f32t);
    let s_out = k.m.cast(exit, Cast::Bitcast, s, f32t);
    let sum_f = k.m.bin(exit, Bin::Add, p_out, s_out);
    let sum_i = k.m.cast(exit, Cast::FpToSi, sum_f, i32t);
    k.m.call(exit, k.writes, vec![k0, sum_i]);
    k.m.terminate(exit, Term::Ret);

    assert!(!k.m.retype_float_phis());
    for phi_v in [p, s, q] {
        let V::Inst(id) = phi_v else { unreachable!() };
        let phi_ty = k.m.insts[id as usize].ty;
        assert_eq!(phi_ty, i32t, "PHI {id} must stay i32");
        let Op::Phi(inc) = &k.m.insts[id as usize].op else {
            panic!()
        };
        for &(v, _) in inc {
            assert_eq!(
                k.m.type_of(v),
                phi_ty,
                "PHI {id} incoming {v:?} must match PHI type"
            );
        }
    }
    k.m.write();
}

#[test]
fn retype_float_phis_rejects_negative_and_max_payload_snan() {
    let mut k = kit();
    let (i32t, f32t) = (k.m.int(32), k.m.float());
    let (k0, k1, one_f) = (k.m.i32(0), k.m.i32(1), k.m.f32(1.0f32.to_bits()));
    let (k_nsnan, k_msnan, k_qnan, k_ninf, k_ndenorm) = (
        k.m.i32(0xff80_0001),
        k.m.i32(0x7fbf_ffff),
        k.m.i32(0xffc0_0001),
        k.m.i32(0xff80_0000),
        k.m.i32(0x8000_0001),
    );
    let sel = k.m.call(k.b, k.reads, vec![k0, k0]);
    let c1 = k.m.cmp(k.b, pred::EQ, sel, k0);
    let b1 = k.m.new_block();
    let b2 = k.m.new_block();
    let head = k.m.new_block();
    let exit = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(c1, b1, b2));
    k.m.terminate(b1, Term::Br(head));
    k.m.terminate(b2, Term::Br(head));

    let idx = k.m.phi(head, i32t);
    let next_idx = k.m.bin(head, Bin::Add, idx, k1);
    let more = k.m.cmp(head, pred::IULT, next_idx, k1);
    k.m.set_phi(idx, vec![(k0, b1), (k0, b2), (next_idx, head)]);

    let make_loop_phi = |m: &mut Module, init_a: V, init_b: V| {
        let p = m.phi(head, i32t);
        let pf = m.cast(head, Cast::Bitcast, p, f32t);
        let next_f = m.bin(head, Bin::Add, pf, one_f);
        let next_i = m.cast(head, Cast::Bitcast, next_f, i32t);
        m.set_phi(p, vec![(init_a, b1), (init_b, b2), (next_i, head)]);
        (p, m.cast(exit, Cast::Bitcast, p, f32t))
    };

    let (p_nsnan, u_nsnan) = make_loop_phi(&mut k.m, k_nsnan, k_ninf);
    let (p_msnan, u_msnan) = make_loop_phi(&mut k.m, k_msnan, k_ninf);
    let (p_ok, u_ok) = make_loop_phi(&mut k.m, k_qnan, k_ninf);
    let (p_nd, u_nd) = make_loop_phi(&mut k.m, k_ndenorm, k_qnan);
    k.m.terminate(head, Term::CondBr(more, head, exit));

    let s1 = k.m.bin(exit, Bin::Add, u_nsnan, u_msnan);
    let s2 = k.m.bin(exit, Bin::Add, u_ok, u_nd);
    let sum = k.m.bin(exit, Bin::Add, s1, s2);
    let out_i = k.m.cast(exit, Cast::Bitcast, sum, i32t);
    k.m.call(exit, k.writes, vec![k0, out_i]);
    k.m.terminate(exit, Term::Ret);

    assert!(k.m.retype_float_phis());
    let ty_of = |v: V| -> Ty { k.m.type_of(v) };
    assert_eq!(ty_of(p_nsnan), i32t, "negative sNaN 0xff80_0001 must stay i32");
    assert_eq!(ty_of(p_msnan), i32t, "max-payload sNaN 0x7fbf_ffff must stay i32");
    assert_eq!(ty_of(p_ok), f32t, "0xffc0_0001 / 0xff80_0000 must retype to f32");
    assert_eq!(ty_of(p_nd), f32t, "0x8000_0001 / 0xffc0_0001 must retype to f32");

    let float_bits_in_phi = |phi: V| -> Vec<u32> {
        let V::Inst(id) = phi else { unreachable!() };
        let Op::Phi(inc) = &k.m.insts[id as usize].op else {
            panic!()
        };
        inc.iter()
            .filter_map(|&(v, _)| match v {
                V::Const(c) => match k.m.consts[c as usize].1 {
                    Const::Float(b) => Some(b),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    };
    assert_eq!(float_bits_in_phi(p_ok), vec![0xffc0_0001, 0xff80_0000]);
    assert_eq!(float_bits_in_phi(p_nd), vec![0x8000_0001, 0xffc0_0001]);
    k.m.write();
}

#[test]
fn retype_float_phis_swapped_header_phis() {
    let mut results: Vec<[bool; 2]> = Vec::new();
    for p_first in [true, false] {
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let (k0, k1) = (k.m.i32(0), k.m.i32(1));
        let ra = k.m.call(k.b, k.reads, vec![k0, k0]);
        let rb = k.m.call(k.b, k.reads, vec![k0, k1]);
        let fa = k.m.cast(k.b, Cast::SiToFp, ra, f32t);
        let fb = k.m.cast(k.b, Cast::SiToFp, rb, f32t);
        let ba = k.m.cast(k.b, Cast::Bitcast, fa, i32t);
        let bb = k.m.cast(k.b, Cast::Bitcast, fb, i32t);
        let l = k.m.new_block();
        let exit = k.m.new_block();
        k.m.terminate(k.b, Term::Br(l));

        let (p, q) = if p_first {
            (k.m.phi(l, i32t), k.m.phi(l, i32t))
        } else {
            let q = k.m.phi(l, i32t);
            let p = k.m.phi(l, i32t);
            (p, q)
        };
        k.m.set_phi(p, vec![(ba, k.b), (q, l)]);
        k.m.set_phi(q, vec![(bb, k.b), (p, l)]);
        let pf = k.m.cast(l, Cast::Bitcast, p, f32t);
        let qf = k.m.cast(l, Cast::Bitcast, q, f32t);
        let cnt = k.m.call(l, k.reads, vec![k1, k0]);
        let cont = k.m.cmp(l, pred::NE, cnt, k0);
        k.m.terminate(l, Term::CondBr(cont, l, exit));
        let sum = k.m.bin(exit, Bin::Add, pf, qf);
        let sum_i = k.m.cast(exit, Cast::Bitcast, sum, i32t);
        k.m.call(exit, k.writes, vec![k0, sum_i]);
        k.m.terminate(exit, Term::Ret);

        assert!(k.m.retype_float_phis());
        for phi in [p, q] {
            let V::Inst(id) = phi else { unreachable!() };
            assert_eq!(k.m.insts[id as usize].ty, f32t);
            let Op::Phi(inc) = &k.m.insts[id as usize].op else {
                panic!()
            };
            for &(v, _) in inc {
                assert_eq!(k.m.type_of(v), f32t);
            }
        }
        k.m.write();
        results.push([k.m.type_of(p) == f32t, k.m.type_of(q) == f32t]);
    }
    assert_eq!(results[0], [true, true]);
    assert_eq!(results[0], results[1]);
}

#[test]
fn retype_float_phis_duplicate_pred_entries_stay_identical() {
    let mut k = kit();
    let (i32t, f32t) = (k.m.int(32), k.m.float());
    let (k0, k_const, k_undef) = (k.m.i32(0), k.m.i32(0x3f80_0000), k.m.undef(i32t));
    let r = k.m.call(k.b, k.reads, vec![k0, k0]);
    let cond = k.m.cmp(k.b, pred::NE, r, k0);
    let h = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(cond, h, h));

    let p_const = k.m.phi(h, i32t);
    let p_undef = k.m.phi(h, i32t);
    k.m.set_phi(p_const, vec![(k_const, k.b), (k_const, k.b)]);
    k.m.set_phi(p_undef, vec![(k_undef, k.b), (k_undef, k.b)]);
    let f1 = k.m.cast(h, Cast::Bitcast, p_const, f32t);
    let f2 = k.m.cast(h, Cast::Bitcast, p_undef, f32t);
    let sum = k.m.bin(h, Bin::Add, f1, f2);
    let sum_i = k.m.cast(h, Cast::Bitcast, sum, i32t);
    k.m.call(h, k.writes, vec![k0, sum_i]);
    k.m.terminate(h, Term::Ret);

    assert!(k.m.retype_float_phis());
    for phi in [p_const, p_undef] {
        let V::Inst(id) = phi else { unreachable!() };
        assert_eq!(k.m.insts[id as usize].ty, f32t);
        let Op::Phi(inc) = &k.m.insts[id as usize].op else {
            panic!()
        };
        assert_eq!(inc.len(), 2);
        assert_eq!(inc[0], inc[1], "duplicate pred entries must stay identical V");
    }
    k.m.write();
}

#[test]
fn retype_float_phis_idempotent_and_no_f32_type() {
    // 1. i32-only module (no float type registered) returns false cleanly.
    let mut k = kit();
    let i32t = k.m.int(32);
    let k0 = k.m.i32(0);
    let r = k.m.call(k.b, k.reads, vec![k0, k0]);
    let h = k.m.new_block();
    k.m.terminate(k.b, Term::Br(h));
    let p = k.m.phi(h, i32t);
    k.m.set_phi(p, vec![(r, k.b)]);
    k.m.call(h, k.writes, vec![k0, p]);
    k.m.terminate(h, Term::Ret);
    assert!(!k.m.retype_float_phis());
    k.m.write();

    // 2. Second call after retype returns false.
    let mut k2 = kit();
    let (i32t, f32t) = (k2.m.int(32), k2.m.float());
    let (k0, kf) = (k2.m.i32(0), k2.m.f32(1.0f32.to_bits()));
    let r = k2.m.call(k2.b, k2.reads, vec![k0, k0]);
    let rf = k2.m.cast(k2.b, Cast::SiToFp, r, f32t);
    let rbi = k2.m.cast(k2.b, Cast::Bitcast, rf, i32t);
    let br_f = k2.m.cmp(k2.b, pred::NE, r, k0);
    let (b1, b2, j) = (k2.m.new_block(), k2.m.new_block(), k2.m.new_block());
    k2.m.terminate(k2.b, Term::CondBr(br_f, b1, b2));
    k2.m.terminate(b1, Term::Br(j));
    k2.m.terminate(b2, Term::Br(j));
    let phi = k2.m.phi(j, i32t);
    let one_bits = k2.m.i32(0x3f80_0000);
    k2.m.set_phi(phi, vec![(rbi, b1), (one_bits, b2)]);
    let used = k2.m.cast(j, Cast::Bitcast, phi, f32t);
    let sum = k2.m.bin(j, Bin::Add, used, kf);
    let sum_i = k2.m.cast(j, Cast::Bitcast, sum, i32t);
    k2.m.call(j, k2.writes, vec![k0, sum_i]);
    k2.m.terminate(j, Term::Ret);
    assert!(k2.m.retype_float_phis());
    assert!(!k2.m.retype_float_phis(), "second retype call must return false");
    k2.m.write();
}

#[test]
fn bitcast_select_fold() {
    // 1. Fold `bitcast(select(c, bc(fa), undef_i)) -> select(c, fa, undef_f)`.
    let mut k = kit();
    let (i32t, f32t) = (k.m.int(32), k.m.float());
    let k0 = k.m.i32(0);
    let r = k.m.call(k.b, k.reads, vec![k0, k0]);
    let cond = k.m.cmp(k.b, pred::NE, r, k0);
    let fa = k.m.cast(k.b, Cast::SiToFp, r, f32t);
    let bc_fa = k.m.cast(k.b, Cast::Bitcast, fa, i32t);
    let undef_i = k.m.undef(i32t);
    let sel = k.m.select(k.b, cond, bc_fa, undef_i);
    let bc_sel = k.m.cast(k.b, Cast::Bitcast, sel, f32t);
    let out_i = k.m.cast(k.b, Cast::FpToSi, bc_sel, i32t);
    k.m.call(k.b, k.writes, vec![k0, out_i]);
    k.m.terminate(k.b, Term::Ret);

    let V::Inst(sel_id) = bc_sel else { unreachable!() };
    k.m.optimise(FOLD | DEAD);
    assert!(matches!(
        k.m.insts[sel_id as usize].op,
        Op::Select(c, a, b) if c == cond && a == fa && matches!(b, V::Const(ci) if k.m.consts[ci as usize] == (f32t, Const::Undef))
    ));
    k.m.write();

    // 2. sNaN on second arm must refuse the fold WITHOUT leaking constants into `m.consts` from the first arm.
    let mut k2 = kit();
    let (i32t, f32t) = (k2.m.int(32), k2.m.float());
    let (k0, k_one_bits, k_snan) = (k2.m.i32(0), k2.m.i32(0x3f80_0000), k2.m.i32(0x7f80_0001));
    let r = k2.m.call(k2.b, k2.reads, vec![k0, k0]);
    let cond = k2.m.cmp(k2.b, pred::NE, r, k0);
    let sel = k2.m.select(k2.b, cond, k_one_bits, k_snan);
    let bc_sel = k2.m.cast(k2.b, Cast::Bitcast, sel, f32t);
    let out_i = k2.m.cast(k2.b, Cast::FpToSi, bc_sel, i32t);
    k2.m.call(k2.b, k2.writes, vec![k0, out_i]);
    k2.m.terminate(k2.b, Term::Ret);

    let consts_before = k2.m.consts.len();
    let mut changed = false;
    let V::Inst(bc_id) = bc_sel else { unreachable!() };
    assert_eq!(k2.m.simplify(bc_id, &mut changed), None);
    assert!(!changed, "sNaN second arm must not fold");
    assert_eq!(
        k2.m.consts.len(),
        consts_before,
        "failed select-bitcast fold must not leak first-arm f32 constant"
    );
}

#[test]
fn umin_folding_and_blackwell_hang_guard_safety() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let umin_ty = k.m.func_ty(i32t, vec![i32t, i32t, i32t]);
    k.m.ptr(umin_ty);
    let umin_fn = k.m.function("dx.op.binary.i32", umin_ty, Some(Attr::ReadNone), false);
    let op40 = k.m.i32(40);
    let k0 = k.m.i32(0);
    let k1 = k.m.i32(1);
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let y = k.m.call(k.b, k.reads, vec![k0, k1]);

    let umin = |m: &mut Module, a: V, b: V| m.call(k.b, umin_fn, vec![op40, a, b]);

    // 1. UMin(const_a, const_b) -> min(a, b)
    let k500 = k.m.i32(500);
    let k100 = k.m.i32(100);
    let c_fold = umin(&mut k.m, k500, k100);

    // 2. UMin(UMin(x, 606782), 999999) -> UMin(x, 606782)
    let k606 = k.m.i32(606_782);
    let k999 = k.m.i32(999_999);
    let u1 = umin(&mut k.m, x, k606);
    let u1_outer = umin(&mut k.m, u1, k999);

    // 3. UMin(UMin(y, 999999), 606782) -> UMin(y, 606782) (inner dropped)
    let u2 = umin(&mut k.m, y, k999);
    let u2_outer = umin(&mut k.m, u2, k606);

    // 4. Provably in-range t252 offset: UMin((x >> 5) << 2, 0x7fffffc0) -> (x >> 5) << 2
    let guard = k.m.i32(0x7fff_ffc0);
    let k5 = k.m.i32(5);
    let k2 = k.m.i32(2);
    let sh5 = k.m.bin(k.b, Bin::LShr, x, k5);
    let t252_byte = k.m.bin(k.b, Bin::Shl, sh5, k2);
    let t252_clamped = umin(&mut k.m, t252_byte, guard);

    // 5. Provably in-range t253 offset: UMin(UMin(x, 2097151) << 2, 0x7fffffc0) -> UMin(x, 2097151) << 2
    let k2m = k.m.i32(2_097_151);
    let slot = umin(&mut k.m, x, k2m);
    let t253_byte = k.m.bin(k.b, Bin::Shl, slot, k2);
    let t253_clamped = umin(&mut k.m, t253_byte, guard);

    // 6. ZExt(i1) and Select of masked values <= guard
    let cmp = k.m.cmp(k.b, pred::NE, x, k0);
    let zx = k.m.cast(k.b, Cast::ZExt, cmp, i32t);
    let k32 = k.m.i32(32);
    let zx_clamped = umin(&mut k.m, zx, k32);

    // 7. NEGATIVE / BLACKWELL HANG-GUARD TESTS: MUST NOT BE REMOVED!
    let k4 = k.m.i32(4);
    // 7a. Unproven dynamic x
    let keep_dyn = umin(&mut k.m, x, guard);
    // 7b. `in_heap` `entry << 4` (unbounded shift)
    let sh4 = k.m.bin(k.b, Bin::Shl, x, k4);
    let keep_sh4 = umin(&mut k.m, sh4, guard);
    // 7c. `(x & 0x07FF_FFFF) << 4`: max is 0x7FFF_FFF0 > 0x7FFF_FFC0!
    let m27 = k.m.i32(0x07ff_ffff);
    let masked27 = k.m.bin(k.b, Bin::And, x, m27);
    let sh4_27 = k.m.bin(k.b, Bin::Shl, masked27, k4);
    let keep_27 = umin(&mut k.m, sh4_27, guard);
    // 7d. `x + 4` (can wrap past 2^32!)
    let add4 = k.m.bin(k.b, Bin::Add, x, k4);
    let keep_add4 = umin(&mut k.m, add4, guard);

    // Keep all results live via writes.
    let mut sink = c_fold;
    for v in [
        u1_outer,
        u2_outer,
        t252_clamped,
        t253_clamped,
        zx_clamped,
        keep_dyn,
        keep_sh4,
        keep_27,
        keep_add4,
    ] {
        sink = k.m.bin(k.b, Bin::Add, sink, v);
    }
    k.m.call(k.b, k.writes, vec![k0, sink]);
    k.m.terminate(k.b, Term::Ret);

    k.m.optimise(FOLD | REUSE | DEAD);

    // Count remaining UMin calls:
    // Kept: u1 (x, 606782), u2_outer (y, 606782), slot (x, 2097151),
    //       keep_dyn, keep_sh4, keep_27, keep_add4 = 7 UMin calls total!
    // Folded away: c_fold, u1_outer, u2 (inner), t252_clamped, t253_clamped, zx_clamped = 6 removed!
    let umin_calls: Vec<(V, V)> = k.m.blocks[k.b]
        .body
        .iter()
        .filter_map(|&id| match &k.m.insts[id as usize].op {
            Op::Call(f, args) => k.m.umin_args(*f, args),
            _ => None,
        })
        .collect();
    assert_eq!(
        umin_calls.len(),
        7,
        "expected exactly 7 remaining UMin calls (3 inner clamps + 4 hang guards), got {umin_calls:?}"
    );
    // Confirm all 4 Blackwell 0x7fffffc0 hang guards on unproven offsets survived!
    let guard_calls = umin_calls
        .iter()
        .filter(|&&(_, b)| k.m.int_k(b) == Some((32, 0x7fff_ffc0)))
        .count();
    assert_eq!(
        guard_calls, 4,
        "all 4 unproven 0x7fffffc0 hang guards must be preserved, got {umin_calls:?}"
    );
    // Confirm no 999_999 clamp survived.
    assert!(
        !umin_calls
            .iter()
            .any(|&(_, b)| k.m.int_k(b) == Some((32, 999_999))),
        "outer redundant 999999 clamp must be folded away"
    );
    k.m.write();
}

#[test]
fn s1b_slot_memory_fixed_cse_across_store() {
    let mut m = Module::default();
    let void = m.void();
    let i1t = m.int(1);
    let i8t = m.int(8);
    let i32t = m.int(32);
    let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
    let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
    let ptr_i8 = m.ptr(i8t);
    let handle_ty = m.named_struct("dx.types.Handle", vec![ptr_i8]);
    let res_ret = m.named_struct("dx.types.ResRet.i32", vec![i32t, i32t, i32t, i32t, i32t]);

    let main_ty = m.func_ty(void, vec![]);
    m.ptr(main_ty);
    m.function("main", main_ty, None, true);

    let f_bind_ty = m.func_ty(handle_ty, vec![i32t, bind_ty, i32t, i1t]);
    m.ptr(f_bind_ty);
    let f_bind =
        m.function("dx.op.createHandleFromBinding", f_bind_ty, Some(Attr::ReadNone), false);
    let f_ann_ty = m.func_ty(handle_ty, vec![i32t, handle_ty, props_ty]);
    m.ptr(f_ann_ty);
    let f_ann = m.function("dx.op.annotateHandle", f_ann_ty, Some(Attr::ReadNone), false);
    let f_load_ty = m.func_ty(res_ret, vec![i32t, handle_ty, i32t, i32t, i8t, i32t]);
    m.ptr(f_load_ty);
    let f_load = m.function("dx.op.rawBufferLoad.i32", f_load_ty, Some(Attr::ReadOnly), false);
    let f_store_ty =
        m.func_ty(void, vec![i32t, handle_ty, i32t, i32t, i32t, i32t, i32t, i32t, i8t, i32t]);
    m.ptr(f_store_ty);
    let f_store =
        m.function("dx.op.rawBufferStore.i32", f_store_ty, Some(Attr::NoUnwind), false);

    let b = m.new_block();
    let slot_mem = m.i32(u32::from(SLOT_MEMORY));
    let space = m.i32(ROOT_CBV_SPACE);
    let srv_cls = m.i8(0);
    let uav_cls = m.i8(1);
    let c0 = m.i32(0);
    let c1 = m.i32(1);
    let c4 = m.i32(4);
    let c11 = m.i32(11);
    let bind_mem = m.aggregate(bind_ty, &[slot_mem, slot_mem, space, srv_cls]);
    let bind_uav = m.aggregate(bind_ty, &[c1, c1, space, uav_cls]);
    let props = m.aggregate(props_ty, &[c11, c0]);
    let b_false = m.bool(false);
    let op_bind = m.i32(217);
    let op_ann = m.i32(216);
    let op_load = m.i32(139);
    let op_store = m.i32(140);
    let undef = m.undef(i32t);
    let mask15 = m.i8(15);

    let h_mem_raw = m.call(b, f_bind, vec![op_bind, bind_mem, slot_mem, b_false]);
    let h_mem = m.call(b, f_ann, vec![op_ann, h_mem_raw, props]);
    let h_uav_raw = m.call(b, f_bind, vec![op_bind, bind_uav, c1, b_false]);
    let h_uav = m.call(b, f_ann, vec![op_ann, h_uav_raw, props]);

    let r1 = m.call(b, f_load, vec![op_load, h_mem, c0, undef, mask15, c4]);
    let v1 = m.extract(b, r1, 0);
    m.call(b, f_store, vec![op_store, h_uav, c0, undef, v1, v1, v1, v1, mask15, c4]);
    let r2 = m.call(b, f_load, vec![op_load, h_mem, c0, undef, mask15, c4]);
    let v2 = m.extract(b, r2, 0);
    let sum = m.bin(b, Bin::Add, v1, v2);
    m.call(b, f_store, vec![op_store, h_uav, c4, undef, sum, sum, sum, sum, mask15, c4]);
    m.terminate(b, Term::Ret);

    m.optimise(FIXED | REUSE | DEAD);
    let mem_loads = m.blocks[b]
        .body
        .iter()
        .filter(|&&id| matches!(m.insts[id as usize].op, Op::Call(f, _) if m.funcs[f as usize].name == "dx.op.rawBufferLoad.i32"))
        .count();
    assert_eq!(mem_loads, 1, "SLOT_MEMORY (t254) loads must CSE across buffer stores under FIXED");
    m.write();
}

#[test]
fn s2_select_i1_collapse_algebra_and_learn_select() {
    // 1. select i1 collapse, CondBr inversion, xor/and/or identities, pow2 udiv/urem.
    let mut k = kit();
    let i1t = k.m.int(1);
    let (k0, k1, k2, k8, k16) = (k.m.i32(0), k.m.i32(1), k.m.i32(2), k.m.i32(8), k.m.i32(16));
    let (bt, bf, bu) = (k.m.bool(true), k.m.bool(false), k.m.undef(i1t));
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let y = k.m.call(k.b, k.reads, vec![k0, k1]);
    let z = k.m.call(k.b, k.reads, vec![k1, k0]);
    let c = k.m.cmp(k.b, pred::NE, x, k0);
    let t = k.m.cmp(k.b, pred::NE, y, k0);
    let f = k.m.cmp(k.b, pred::NE, z, k0);

    let s_not = k.m.select(k.b, c, bf, bt);
    let s_and = k.m.select(k.b, c, t, bf);
    let s_or = k.m.select(k.b, c, bt, f);
    let s_undef = k.m.select(k.b, c, bu, bf);
    let s_inv = k.m.select(k.b, s_not, x, y);
    let x_dbl = k.m.bin(k.b, Bin::Xor, s_not, bt);
    let a_abs = k.m.bin(k.b, Bin::And, c, s_and);
    let a_comp = k.m.bin(k.b, Bin::And, c, s_not);
    let udiv8 = k.m.bin(k.b, Bin::UDiv, x, k8);
    let urem16 = k.m.bin(k.b, Bin::URem, x, k16);

    let pick_dbl = k.m.select(k.b, x_dbl, k1, k0);
    let pick_abs = k.m.select(k.b, a_abs, k1, k0);
    let pick_comp = k.m.select(k.b, a_comp, k1, k2);
    let pick_or = k.m.select(k.b, s_or, k1, k0);
    let pick_undef = k.m.select(k.b, s_undef, k1, k0);
    k.m.call(k.b, k.writes, vec![s_inv, udiv8]);
    k.m.call(k.b, k.writes, vec![urem16, pick_dbl]);
    k.m.call(k.b, k.writes, vec![pick_abs, pick_comp]);
    k.m.call(k.b, k.writes, vec![pick_or, pick_undef]);

    let b_then = k.m.new_block();
    let b_else = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(s_not, b_then, b_else));
    k.m.call(b_then, k.writes, vec![k1, k0]);
    k.m.terminate(b_then, Term::Ret);
    k.m.call(b_else, k.writes, vec![k2, k0]);
    k.m.terminate(b_else, Term::Ret);

    k.m.optimise(FOLD | REUSE | FACTS | DEAD);

    let inst_op = |v: V| -> &Op {
        let V::Inst(id) = v else { panic!("expected inst") };
        &k.m.insts[id as usize].op
    };
    assert!(matches!(inst_op(s_and), Op::Bin(Bin::And, a, b) if *a == c && *b == t));
    assert!(matches!(inst_op(s_or), Op::Bin(Bin::Or, a, b) if *a == c && *b == f));
    assert!(
        matches!(inst_op(s_undef), Op::Select(cond, a, b) if *cond == c && *a == bu && *b == bf),
        "select(c, undef, false) must NOT be rewritten to and"
    );
    assert!(
        matches!(inst_op(s_inv), Op::Select(cond, a, b) if *cond == c && *a == y && *b == x),
        "select(xor(c, true), x, y) must invert to select(c, y, x)"
    );
    assert!(
        matches!(inst_op(udiv8), Op::Bin(Bin::LShr, a, s) if *a == x && k.m.int_k(*s) == Some((32, 3))),
        "udiv by 8 must fold to lshr by 3"
    );
    assert!(
        matches!(inst_op(urem16), Op::Bin(Bin::And, a, m) if *a == x && k.m.int_k(*m) == Some((32, 15))),
        "urem by 16 must fold to and with 15"
    );
    assert!(
        matches!(inst_op(pick_dbl), Op::Select(cond, ..) if *cond == c),
        "xor(xor(c, true), true) must collapse to c"
    );
    assert!(
        matches!(inst_op(pick_abs), Op::Select(cond, ..) if *cond == s_and),
        "and(c, and(c, t)) must collapse to inner and"
    );
    assert_eq!(stores(&k.m, k.b)[2][1], k2, "and(c, xor(c, true)) must fold to false -> k2");
    assert!(
        matches!(k.m.blocks[k.b].term, Some(Term::CondBr(cond, a, b)) if cond == c && a == b_else && b == b_then),
        "CondBr(xor(c, true), t, f) must invert to CondBr(c, f, t)"
    );
    k.m.write();

    // 2. learn(Op::Select) with FACTS only (no FOLD rewriting Select -> And/Or).
    let mut k2_kit = kit();
    let (z0, z1, z2) = (k2_kit.m.i32(0), k2_kit.m.i32(1), k2_kit.m.i32(2));
    let (y_true, y_false) = (k2_kit.m.bool(true), k2_kit.m.bool(false));
    let a = k2_kit.m.call(k2_kit.b, k2_kit.reads, vec![z0, z0]);
    let b_val = k2_kit.m.call(k2_kit.b, k2_kit.reads, vec![z0, z1]);
    let c1 = k2_kit.m.cmp(k2_kit.b, pred::NE, a, z0);
    let t1 = k2_kit.m.cmp(k2_kit.b, pred::NE, b_val, z0);
    // select(c1, t1, false): holds == true forces c1 = true and t1 = true;
    // holds == false forces NEITHER.
    let sel_and = k2_kit.m.select(k2_kit.b, c1, t1, y_false);
    let b_true = k2_kit.m.new_block();
    let b_false = k2_kit.m.new_block();
    k2_kit.m.terminate(k2_kit.b, Term::CondBr(sel_and, b_true, b_false));

    let use_c_in_true = k2_kit.m.select(b_true, c1, z1, z0);
    let use_t_in_true = k2_kit.m.select(b_true, t1, z2, z0);
    k2_kit.m.call(b_true, k2_kit.writes, vec![use_c_in_true, use_t_in_true]);
    k2_kit.m.terminate(b_true, Term::Ret);

    let use_c_in_false = k2_kit.m.select(b_false, c1, z1, z0);
    // Also test holds == false on select(c1, true, t1) -> forces c1 = false and t1 = false.
    let sel_or = k2_kit.m.select(b_false, c1, y_true, t1);
    let b_or_t = k2_kit.m.new_block();
    let b_or_f = k2_kit.m.new_block();
    k2_kit.m.call(b_false, k2_kit.writes, vec![use_c_in_false, z0]);
    k2_kit.m.terminate(b_false, Term::CondBr(sel_or, b_or_t, b_or_f));

    let use_c_or_t = k2_kit.m.select(b_or_t, c1, z1, z0);
    k2_kit.m.call(b_or_t, k2_kit.writes, vec![use_c_or_t, z1]);
    k2_kit.m.terminate(b_or_t, Term::Ret);

    let use_c_or_f = k2_kit.m.select(b_or_f, c1, z1, z0);
    let use_t_or_f = k2_kit.m.select(b_or_f, t1, z2, z0);
    k2_kit.m.call(b_or_f, k2_kit.writes, vec![use_c_or_f, use_t_or_f]);
    k2_kit.m.terminate(b_or_f, Term::Ret);

    k2_kit.m.optimise(FACTS | DEAD);
    let sel_cond = |v: V| -> V {
        let V::Inst(id) = v else { unreachable!() };
        match k2_kit.m.insts[id as usize].op {
            Op::Select(cond, ..) => cond,
            _ => panic!("expected select"),
        }
    };
    assert_eq!(sel_cond(use_c_in_true), y_true, "select(c, t, false)==true learns c=true");
    assert_eq!(sel_cond(use_t_in_true), y_true, "select(c, t, false)==true learns t=true");
    assert_eq!(sel_cond(use_c_in_false), c1, "select(c, t, false)==false must not learn c");
    assert_eq!(sel_cond(use_c_or_t), c1, "select(c, true, t)==true must not learn c");
    assert_eq!(sel_cond(use_c_or_f), y_false, "select(c, true, t)==false learns c=false");
    assert_eq!(sel_cond(use_t_or_f), y_false, "select(c, true, t)==false learns t=false");
    k2_kit.m.write();
}

#[test]
fn s4_threads_single_pred_phi_trampoline_and_preserves_invariants() {
    // 1. Safe 1-pred empty trampoline into PHI join threads and rewrites PHI incoming block.
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1) = (k.m.i32(0), k.m.i32(1));
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let y = k.m.call(k.b, k.reads, vec![k0, k1]);
    let cond = k.m.cmp(k.b, pred::IULT, x, y);
    let e = k.m.new_block();
    let other = k.m.new_block();
    let join = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(cond, e, other));
    k.m.terminate(e, Term::Br(join));
    k.m.call(other, k.writes, vec![y, k1]);
    k.m.terminate(other, Term::Br(join));
    let phi = k.m.phi(join, i32t);
    k.m.set_phi(phi, vec![(x, e), (y, other)]);
    k.m.call(join, k.writes, vec![phi, k0]);
    k.m.terminate(join, Term::Ret);

    k.m.optimise(ALL);
    let reached = k.m.reached();
    assert!(!reached[e], "safe 1-pred empty trampoline e into PHI block must thread");
    assert!(reached[k.b] && reached[other] && reached[join]);
    assert!(matches!(k.m.blocks[k.b].term, Some(Term::CondBr(_, a, b)) if a == join && b == other));
    let Op::Phi(inc) = &k.m.insts[match phi {
        V::Inst(id) => id as usize,
        _ => unreachable!(),
    }]
    .op
    else {
        panic!("expected phi");
    };
    assert_eq!(inc, &[(x, k.b), (y, other)]);
    k.m.write();

    // 2. Double trampoline `p -> (e1, e2) -> join` threads at most ONE arm so `p` is not duplicated.
    let mut k2 = kit();
    let i32t = k2.m.int(32);
    let (k0, k1) = (k2.m.i32(0), k2.m.i32(1));
    let x = k2.m.call(k2.b, k2.reads, vec![k0, k0]);
    let y = k2.m.call(k2.b, k2.reads, vec![k0, k1]);
    let cond = k2.m.cmp(k2.b, pred::IULT, x, y);
    let (e1, e2, join) = (k2.m.new_block(), k2.m.new_block(), k2.m.new_block());
    k2.m.terminate(k2.b, Term::CondBr(cond, e1, e2));
    k2.m.terminate(e1, Term::Br(join));
    k2.m.terminate(e2, Term::Br(join));
    let phi = k2.m.phi(join, i32t);
    k2.m.set_phi(phi, vec![(x, e1), (y, e2)]);
    k2.m.call(join, k2.writes, vec![phi, k0]);
    k2.m.terminate(join, Term::Ret);

    k2.m.optimise(ALL);
    let r2 = k2.m.reached();
    assert_eq!(
        usize::from(r2[e1]) + usize::from(r2[e2]),
        1,
        "exactly one of the two trampolines must survive to avoid duplicate pred in PHI"
    );
    k2.m.write();

    // 3. Dedicated loop exit into a multi-pred PHI target MUST NOT be threaded.
    let mut k3 = kit();
    let i32t = k3.m.int(32);
    let (k0, k1, k4) = (k3.m.i32(0), k3.m.i32(1), k3.m.i32(4));
    let init_v = k3.m.call(k3.b, k3.reads, vec![k0, k0]);
    let init_c = k3.m.cmp(k3.b, pred::IULT, init_v, k4);
    let h = k3.m.new_block();
    let exit_edge = k3.m.new_block();
    let other_arm = k3.m.new_block();
    let multi_exit = k3.m.new_block();
    k3.m.terminate(k3.b, Term::CondBr(init_c, h, other_arm));
    let iv = k3.m.phi(h, i32t);
    let next = k3.m.bin(h, Bin::Add, iv, k1);
    let cont = k3.m.cmp(h, pred::IULT, next, k4);
    k3.m.terminate(h, Term::CondBr(cont, h, exit_edge));
    k3.m.set_phi(iv, vec![(k0, k3.b), (next, h)]);
    k3.m.terminate(exit_edge, Term::Br(multi_exit));
    k3.m.call(other_arm, k3.writes, vec![init_v, k1]);
    k3.m.terminate(other_arm, Term::Br(multi_exit));
    let exit_phi = k3.m.phi(multi_exit, i32t);
    k3.m.set_phi(exit_phi, vec![(next, exit_edge), (init_v, other_arm)]);
    k3.m.call(multi_exit, k3.writes, vec![exit_phi, k0]);
    k3.m.terminate(multi_exit, Term::Ret);

    k3.m.optimise(ALL);
    let r3 = k3.m.reached();
    assert!(r3[exit_edge], "dedicated loop exit into multi-pred PHI block must be preserved");
    assert!(matches!(k3.m.blocks[h].term, Some(Term::CondBr(_, back, ex)) if back == h && ex == exit_edge));
    k3.m.write();
}

#[test]
fn known_u32_max_and_f32_finiteness_bounds() {
    let mut k = kit();
    let (i1t, i8t, i32t, f32t) = (k.m.int(1), k.m.int(8), k.m.int(32), k.m.float());
    let (k0, k1, k2, k4, k5) = (k.m.i32(0), k.m.i32(1), k.m.i32(2), k.m.i32(4), k.m.i32(5));
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let y = k.m.call(k.b, k.reads, vec![k0, k1]);
    let cond = k.m.cmp(k.b, pred::NE, x, k0);

    // DXIL intrinsic helpers for known_u32_max.
    let bin_i32_ty = k.m.func_ty(i32t, vec![i32t, i32t, i32t]);
    k.m.ptr(bin_i32_ty);
    let bin_i32 = k.m.function("dx.op.binary.i32", bin_i32_ty, Some(Attr::ReadNone), false);
    let unary_bits_ty = k.m.func_ty(i32t, vec![i32t, i32t]);
    k.m.ptr(unary_bits_ty);
    let unary_bits =
        k.m.function("dx.op.unaryBits.i32", unary_bits_ty, Some(Attr::ReadNone), false);
    let id0_ty = k.m.func_ty(i32t, vec![i32t]);
    k.m.ptr(id0_ty);
    let flat_tid = k.m.function(
        "dx.op.flattenedThreadIdInGroup.i32",
        id0_ty,
        Some(Attr::ReadNone),
        false,
    );
    let lane_fn = k.m.function("dx.op.waveGetLaneIndex", id0_ty, Some(Attr::ReadOnly), false);
    let tid_ty = k.m.func_ty(i32t, vec![i32t, i32t]);
    k.m.ptr(tid_ty);
    let tid_fn = k.m.function("dx.op.threadIdInGroup.i32", tid_ty, Some(Attr::ReadNone), false);

    let op96 = k.m.i32(96);
    let op95 = k.m.i32(95);
    let op111 = k.m.i32(111);
    let op31 = k.m.i32(31);
    let op32 = k.m.i32(32);
    let op39 = k.m.i32(39);
    let op40 = k.m.i32(40);
    let bt = k.m.bool(true);

    let v_flat = k.m.call(k.b, flat_tid, vec![op96]);
    let v_tid = k.m.call(k.b, tid_fn, vec![op95, k0]);
    let v_lane = k.m.call(k.b, lane_fn, vec![op111]);
    let v_cnt = k.m.call(k.b, unary_bits, vec![op31, x]);
    let v_fblo = k.m.call(k.b, unary_bits, vec![op32, x]);
    let v_umax = k.m.call(k.b, bin_i32, vec![op39, v_lane, v_cnt]);
    let v_umin = k.m.call(k.b, bin_i32, vec![op40, x, k4]);
    let v_or44 = k.m.bin(k.b, Bin::Or, v_umin, v_umin);
    let v_lshr_dyn = k.m.bin(k.b, Bin::LShr, v_lane, x);
    let v_mul_ok = k.m.bin(k.b, Bin::Mul, v_flat, k4);
    let v_mul_ovf = k.m.bin(k.b, Bin::Mul, x, k4);
    let v_zext_i1 = k.m.cast(k.b, Cast::ZExt, cond, i32t);
    let v_i8_k = k.m.i8(255);
    let v_zext_i8 = k.m.cast(k.b, Cast::ZExt, v_i8_k, i32t);
    let v_urem = k.m.bin(k.b, Bin::URem, x, k5);
    let v_udiv = k.m.bin(k.b, Bin::UDiv, v_flat, k2);
    let v_add_ok = k.m.bin(k.b, Bin::Add, v_lane, v_cnt);

    assert_eq!(k.m.known_u32_max(bt, 8), 1);
    assert_eq!(k.m.known_u32_max(v_i8_k, 8), 255);
    assert_eq!(k.m.known_u32_max(v_zext_i1, 8), 1);
    assert_eq!(k.m.known_u32_max(v_zext_i8, 8), 255);
    assert_eq!(k.m.known_u32_max(v_flat, 8), 1023);
    assert_eq!(k.m.known_u32_max(v_tid, 8), 1023);
    assert_eq!(k.m.known_u32_max(v_lane, 8), 127);
    assert_eq!(k.m.known_u32_max(v_cnt, 8), 32);
    assert_eq!(k.m.known_u32_max(v_fblo, 8), u32::MAX);
    assert_eq!(k.m.known_u32_max(v_umax, 8), 127);
    assert_eq!(k.m.known_u32_max(v_umin, 8), 4);
    // Critical soundness check: max(a)=4, max(b)=4 -> a|b can be 3|4 = 7, NOT 4!
    assert_eq!(k.m.known_u32_max(v_or44, 8), 7);
    assert_eq!(k.m.known_u32_max(v_lshr_dyn, 8), 127);
    assert_eq!(k.m.known_u32_max(v_mul_ok, 8), 1023 * 4);
    assert_eq!(k.m.known_u32_max(v_mul_ovf, 8), u32::MAX);
    assert_eq!(k.m.known_u32_max(v_urem, 8), 4);
    assert_eq!(k.m.known_u32_max(v_udiv, 8), 1023 / 2);
    assert_eq!(k.m.known_u32_max(v_add_ok, 8), 159);
    assert_eq!(k.m.known_u32_max(v_flat, 0), u32::MAX);

    // S5: f32 nonzero-finite & max_abs_f32 / is_provably_finite_f32 checks.
    let unary_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t]);
    k.m.ptr(unary_f32_ty);
    let unary_f32 = k.m.function("dx.op.unary.f32", unary_f32_ty, Some(Attr::ReadNone), false);
    let bin_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t, f32t]);
    k.m.ptr(bin_f32_ty);
    let bin_f32 = k.m.function("dx.op.binary.f32", bin_f32_ty, Some(Attr::ReadNone), false);
    let ter_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t, f32t, f32t]);
    k.m.ptr(ter_f32_ty);
    let ter_f32 = k.m.function("dx.op.tertiary.f32", ter_f32_ty, Some(Attr::ReadNone), false);

    let f0 = k.m.f32(0.0f32.to_bits());
    let f1 = k.m.f32(1.0f32.to_bits());
    let f1_5 = k.m.f32(1.5f32.to_bits());
    let fn2 = k.m.f32((-2.0f32).to_bits());
    let f_sub = k.m.f32(1);
    let f_huge = k.m.f32(1.0e20f32.to_bits());
    let f_unk = k.m.cast(k.b, Cast::Bitcast, y, f32t);
    let op6 = k.m.i32(6);
    let op7 = k.m.i32(7);
    let op13 = k.m.i32(13);
    let op35 = k.m.i32(35);
    let op36 = k.m.i32(36);
    let op46 = k.m.i32(46);

    let nz_sel_ok = k.m.select(k.b, cond, f1_5, fn2);
    let nz_sel_bad = k.m.select(k.b, cond, f1_5, f0);
    let nz_neg = k.m.bin(k.b, Bin::Sub, f0, f1_5);
    let nz_fabs = k.m.call(k.b, unary_f32, vec![op6, fn2]);
    let nz_fabs_zero = k.m.call(k.b, unary_f32, vec![op6, f0]);

    assert!(k.m.is_provably_nonzero_finite_f32(f1_5));
    assert!(!k.m.is_provably_nonzero_finite_f32(f0));
    assert!(!k.m.is_provably_nonzero_finite_f32(f_sub));
    assert!(k.m.is_provably_nonzero_finite_f32(nz_sel_ok));
    assert!(!k.m.is_provably_nonzero_finite_f32(nz_sel_bad));
    assert!(k.m.is_provably_nonzero_finite_f32(nz_neg));
    assert!(k.m.is_provably_nonzero_finite_f32(nz_fabs));
    assert!(!k.m.is_provably_nonzero_finite_f32(nz_fabs_zero));

    let f_ui = k.m.cast(k.b, Cast::UiToFp, x, f32t);
    let f_sat = k.m.call(k.b, unary_f32, vec![op7, f_unk]);
    let f_sin_ok = k.m.call(k.b, unary_f32, vec![op13, f_sat]);
    let f_sin_bad = k.m.call(k.b, unary_f32, vec![op13, f_unk]);
    let f_add = k.m.bin(k.b, Bin::Add, f_sat, f1_5);
    let f_mul_ok = k.m.bin(k.b, Bin::Mul, f_sat, fn2);
    let f_mul_ovf = k.m.bin(k.b, Bin::Mul, f_huge, f_huge);
    let f_mad_ok = k.m.call(k.b, ter_f32, vec![op46, f_sat, fn2, f1_5]);
    let f_clamp = {
        let lo = k.m.call(k.b, bin_f32, vec![op35, f_unk, f0]);
        k.m.call(k.b, bin_f32, vec![op36, lo, f1])
    };

    // Acyclic diamond PHI vs cyclic loop PHI.
    let b_l = k.m.new_block();
    let b_r = k.m.new_block();
    let b_j = k.m.new_block();
    let b_loop = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(cond, b_l, b_r));
    k.m.terminate(b_l, Term::Br(b_j));
    k.m.terminate(b_r, Term::Br(b_j));
    let phi_acyc = k.m.phi(b_j, f32t);
    k.m.set_phi(phi_acyc, vec![(f_sat, b_l), (f1_5, b_r)]);
    k.m.terminate(b_j, Term::Br(b_loop));
    let phi_cyc = k.m.phi(b_loop, f32t);
    let cyc_next = k.m.bin(b_loop, Bin::Add, phi_cyc, f1);
    k.m.set_phi(phi_cyc, vec![(f0, b_j), (cyc_next, b_loop)]);
    k.m.terminate(b_loop, Term::Ret);

    let _ = (i1t, i8t);
    assert!(k.m.is_provably_finite_f32(f_ui, 6));
    assert!(k.m.is_provably_finite_f32(f_sat, 6));
    assert!(k.m.is_provably_finite_f32(f_sin_ok, 6));
    assert!(!k.m.is_provably_finite_f32(f_sin_bad, 6));
    assert!(k.m.is_provably_finite_f32(f_add, 6));
    assert!(k.m.is_provably_finite_f32(f_mul_ok, 6));
    assert!(!k.m.is_provably_finite_f32(f_mul_ovf, 6), "1e20 * 1e20 exceeds finite bound");
    assert!(k.m.is_provably_finite_f32(f_mad_ok, 6));
    assert!(k.m.is_provably_finite_f32(f_clamp, 6));
    assert!(k.m.is_provably_finite_f32(phi_acyc, 6), "acyclic finite PHI must be finite");
    assert!(!k.m.is_provably_finite_f32(phi_cyc, 6), "cyclic loop PHI must be rejected");
}

#[test]
fn p3c2_wider_mask_narrowing_cse_and_post_clamp_s3c_coalescing() {
    let mut m = Module::default();
    let void = m.void();
    let i1t = m.int(1);
    let i8t = m.int(8);
    let i32t = m.int(32);
    let bind_ty = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
    let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
    let ptr_i8 = m.ptr(i8t);
    let handle_ty = m.named_struct("dx.types.Handle", vec![ptr_i8]);
    let res_ret = m.named_struct("dx.types.ResRet.i32", vec![i32t, i32t, i32t, i32t, i32t]);

    let main_ty = m.func_ty(void, vec![]);
    m.ptr(main_ty);
    m.function("main", main_ty, None, true);

    let f_bind_ty = m.func_ty(handle_ty, vec![i32t, bind_ty, i32t, i1t]);
    m.ptr(f_bind_ty);
    let f_bind =
        m.function("dx.op.createHandleFromBinding", f_bind_ty, Some(Attr::ReadNone), false);
    let f_heap_ty = m.func_ty(handle_ty, vec![i32t, i32t, i1t, i1t]);
    m.ptr(f_heap_ty);
    let f_heap =
        m.function("dx.op.createHandleFromHeap", f_heap_ty, Some(Attr::ReadNone), false);
    let f_ann_ty = m.func_ty(handle_ty, vec![i32t, handle_ty, props_ty]);
    m.ptr(f_ann_ty);
    let f_ann = m.function("dx.op.annotateHandle", f_ann_ty, Some(Attr::ReadNone), false);
    let f_load_ty = m.func_ty(res_ret, vec![i32t, handle_ty, i32t, i32t, i8t, i32t]);
    m.ptr(f_load_ty);
    let f_load = m.function("dx.op.rawBufferLoad.i32", f_load_ty, Some(Attr::ReadOnly), false);
    let f_store_ty =
        m.func_ty(void, vec![i32t, handle_ty, i32t, i32t, i32t, i32t, i32t, i32t, i8t, i32t]);
    m.ptr(f_store_ty);
    let f_store =
        m.function("dx.op.rawBufferStore.i32", f_store_ty, Some(Attr::NoUnwind), false);
    let f_bin_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
    m.ptr(f_bin_ty);
    let f_bin = m.function("dx.op.binary.i32", f_bin_ty, Some(Attr::ReadNone), false);

    let b = m.new_block();
    let slot_tbl = m.i32(u32::from(SLOT_TABLES));
    let space = m.i32(ROOT_CBV_SPACE);
    let srv_cls = m.i8(0);
    let uav_cls = m.i8(1);
    let c0 = m.i32(0);
    let c1 = m.i32(1);
    let c4 = m.i32(4);
    let c8 = m.i32(8);
    let c11 = m.i32(11);
    let c12 = m.i32(12);
    let c16 = m.i32(16);
    let c255 = m.i32(255);
    let guard = m.i32(0x7fff_ffc0);
    let bind_tbl = m.aggregate(bind_ty, &[slot_tbl, slot_tbl, space, srv_cls]);
    let bind_uav = m.aggregate(bind_ty, &[c1, c1, space, uav_cls]);
    let props_srv = m.aggregate(props_ty, &[c11, c0]);
    let b_false = m.bool(false);
    let op_bind = m.i32(217);
    let op_heap = m.i32(218);
    let op_ann = m.i32(216);
    let op_load = m.i32(139);
    let op_store = m.i32(140);
    let op_umin = m.i32(40);
    let undef = m.undef(i32t);
    let mask1 = m.i8(1);
    let mask3 = m.i8(3);
    let mask15 = m.i8(15);

    let h_tbl_raw = m.call(b, f_bind, vec![op_bind, bind_tbl, slot_tbl, b_false]);
    let h_tbl = m.call(b, f_ann, vec![op_ann, h_tbl_raw, props_srv]);
    let h_uav_raw = m.call(b, f_bind, vec![op_bind, bind_uav, c1, b_false]);
    let h_uav = m.call(b, f_ann, vec![op_ann, h_uav_raw, props_srv]);

    // 1. Wider-mask narrowing CSE: mask=15 followed by mask=1 and mask=3 (no status extract).
    let r_wide = m.call(b, f_load, vec![op_load, h_tbl, c0, undef, mask15, c4]);
    let v_w0 = m.extract(b, r_wide, 0);
    let r_n1 = m.call(b, f_load, vec![op_load, h_tbl, c0, undef, mask1, c4]);
    let v_n1 = m.extract(b, r_n1, 0);
    let r_n3 = m.call(b, f_load, vec![op_load, h_tbl, c0, undef, mask3, c4]);
    let v_n3 = m.extract(b, r_n3, 1);
    // Negative: mask=1 WITH status extract (lane 4) must NOT narrow to mask=15!
    let r_status = m.call(b, f_load, vec![op_load, h_tbl, c0, undef, mask1, c4]);
    let v_st0 = m.extract(b, r_status, 0);
    let v_st4 = m.extract(b, r_status, 4);

    // 2. Post-clamp S3c coalescing on SLOT_TABLES (16B-aligned base -> mask=15, align=16).
    let dyn_idx = m.bin(b, Bin::And, v_w0, c255);
    let base16 = m.bin(b, Bin::Shl, dyn_idx, c4);
    let off_4 = m.bin(b, Bin::Add, base16, c4);
    let off_8 = m.bin(b, Bin::Or, base16, c8);
    let off_12 = m.bin(b, Bin::Add, base16, c12);
    let c_l0 = m.call(b, f_load, vec![op_load, h_tbl, base16, undef, mask1, c4]);
    let c_l1 = m.call(b, f_load, vec![op_load, h_tbl, off_4, undef, mask1, c4]);
    let c_l2 = m.call(b, f_load, vec![op_load, h_tbl, off_8, undef, mask1, c4]);
    let c_l3 = m.call(b, f_load, vec![op_load, h_tbl, off_12, undef, mask1, c4]);
    let cv0 = m.extract(b, c_l0, 0);
    let cv1 = m.extract(b, c_l1, 0);
    let cv2 = m.extract(b, c_l2, 0);
    let cv3 = m.extract(b, c_l3, 0);

    // 3a. POSITIVE: Post-clamp S3c coalescing on direct `heap_view_slot()` handle (2 dwords -> mask=3, align=16).
    let heap_slot = m.i32(heap_view_slot());
    let h_heap_raw = m.call(b, f_heap, vec![op_heap, heap_slot, b_false, b_false]);
    let h_heap = m.call(b, f_ann, vec![op_ann, h_heap_raw, props_srv]);
    let hd0 = m.call(b, f_load, vec![op_load, h_heap, base16, undef, mask1, c4]);
    let hd1 = m.call(b, f_load, vec![op_load, h_heap, off_4, undef, mask1, c4]);
    let hdv0 = m.extract(b, hd0, 0);
    let hdv1 = m.extract(b, hd1, 0);

    // 3b. NEGATIVE: `Op::Select(in_heap, heap_slot, dyn_idx)` MUST NOT coalesce
    //     (when `in_heap == false`, `dyn_idx` is an arbitrary title raw SRV whose
    //     byte length is not guaranteed 16B-aligned).
    let in_heap = m.cmp(b, pred::SLT, v_w0, c0);
    let slot_sel = m.select(b, in_heap, heap_slot, dyn_idx);
    let at_sel = m.select(b, in_heap, base16, c0);
    let h_const_raw = m.call(b, f_heap, vec![op_heap, slot_sel, b_false, b_false]);
    let h_const = m.call(b, f_ann, vec![op_ann, h_const_raw, props_srv]);
    let at_p4 = m.bin(b, Bin::Add, at_sel, c4);
    let tc0 = m.call(b, f_load, vec![op_load, h_const, at_sel, undef, mask1, c4]);
    let tc1 = m.call(b, f_load, vec![op_load, h_const, at_p4, undef, mask1, c4]);
    let tcv0 = m.extract(b, tc0, 0);
    let tcv1 = m.extract(b, tc1, 0);

    // 4. NEGATIVE: separately clamped UMin(x, 0x7fff_ffc0) and UMin(x + 4, 0x7fff_ffc0) MUST NOT coalesce!
    let x_plus4 = m.bin(b, Bin::Add, v_st0, c4);
    let cl0 = m.call(b, f_bin, vec![op_umin, v_st0, guard]);
    let cl1 = m.call(b, f_bin, vec![op_umin, x_plus4, guard]);
    let u_l0 = m.call(b, f_load, vec![op_load, h_tbl, cl0, undef, mask1, c4]);
    let u_l1 = m.call(b, f_load, vec![op_load, h_tbl, cl1, undef, mask1, c4]);
    let uv0 = m.extract(b, u_l0, 0);
    let uv1 = m.extract(b, u_l1, 0);

    // 5. NEGATIVE: reverse order in BB (off+4 before off+0) MUST NOT coalesce (dominance safety).
    let c32 = m.i32(32);
    let c36 = m.i32(36);
    let rev1 = m.call(b, f_load, vec![op_load, h_tbl, c36, undef, mask1, c4]);
    let rev0 = m.call(b, f_load, vec![op_load, h_tbl, c32, undef, mask1, c4]);
    let rv1 = m.extract(b, rev1, 0);
    let rv0 = m.extract(b, rev0, 0);

    // 6. NEGATIVE: adjacent SLOT_TABLES loads separated by > 24 body instructions MUST NOT coalesce!
    let c64 = m.i32(64);
    let c68 = m.i32(68);
    let far0 = m.call(b, f_load, vec![op_load, h_tbl, c64, undef, mask1, c4]);
    let fv0 = m.extract(b, far0, 0);
    let mut pad = fv0;
    for step in 0..26u32 {
        let (op, rhs) = if step.is_multiple_of(2) {
            (Bin::Add, v_w0)
        } else {
            (Bin::Xor, v_st0)
        };
        pad = m.bin(b, op, pad, rhs);
    }
    let far1 = m.call(b, f_load, vec![op_load, h_tbl, c68, undef, mask1, c4]);
    let fv1 = m.extract(b, far1, 0);

    // 7. NEGATIVE: UAV narrowing works before store, NOT across store.
    let uav_w = m.call(b, f_load, vec![op_load, h_uav, c0, undef, mask15, c4]);
    let uav_n_before = m.call(b, f_load, vec![op_load, h_uav, c0, undef, mask1, c4]);
    let uav_v0 = m.extract(b, uav_w, 0);
    let uav_v1 = m.extract(b, uav_n_before, 0);
    let mut acc = v_w0;
    for v in [
        v_n1, v_n3, v_st0, v_st4, cv0, cv1, cv2, cv3, hdv0, hdv1, tcv0, tcv1, uv0, uv1, rv0,
        rv1, pad, fv1, uav_v0, uav_v1,
    ] {
        acc = m.bin(b, Bin::Add, acc, v);
    }
    m.call(b, f_store, vec![op_store, h_uav, c16, undef, acc, acc, acc, acc, mask15, c4]);
    let uav_n_after = m.call(b, f_load, vec![op_load, h_uav, c0, undef, mask1, c4]);
    let uav_v2 = m.extract(b, uav_n_after, 0);
    m.call(
        b,
        f_store,
        vec![op_store, h_uav, c0, undef, uav_v2, uav_v2, uav_v2, uav_v2, mask15, c4],
    );
    m.terminate(b, Term::Ret);

    m.optimise(ALL);

    let raw_loads: Vec<(V, V, u8, u32)> = m.blocks[b]
        .body
        .iter()
        .filter_map(|&id| match &m.insts[id as usize].op {
            Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.rawBufferLoad.i32" => {
                Some((
                    args[1],
                    args[2],
                    m.int_k(args[4]).unwrap().1 as u8,
                    m.int_k(args[5]).unwrap().1 as u32,
                ))
            }
            _ => None,
        })
        .collect();

    // Expected surviving rawBufferLoad.i32 calls (14 total):
    //  1) h_tbl @ c0 mask=15 (r_wide; r_n1 & r_n3 narrowed into it!)
    //  2) h_tbl @ c0 mask=1  (r_status; kept because lane 4 status is extracted!)
    //  3) h_tbl @ base16 mask=15 align=16 (4 scalar loads coalesced into 1!)
    //  4) h_heap @ base16 mask=3 align=16 (2 direct heap_view_slot scalar loads coalesced!)
    //  5-6) h_const @ at_sel mask=1 AND h_const @ at_p4 mask=1 (Select handle NOT coalesced!)
    //  7-8) h_tbl @ cl0 mask=1 AND h_tbl @ cl1 mask=1 (separately clamped UMin NOT coalesced!)
    //  9-10) h_tbl @ c36 mask=1 AND h_tbl @ c32 mask=1 (reverse order NOT coalesced!)
    // 11-12) h_tbl @ c64 mask=1 AND h_tbl @ c68 mask=1 (distance > 24 NOT coalesced!)
    // 13) h_uav @ c0 mask=15 (uav_n_before narrowed into it!)
    // 14) h_uav @ c0 mask=1  (after store, NOT narrowed across store!)
    assert_eq!(
        raw_loads.len(),
        14,
        "unexpected rawBufferLoad.i32 count: {raw_loads:?}"
    );
    assert!(
        raw_loads.iter().any(|&(h, off, mk, al)| h == h_tbl && off == base16 && mk == 15 && al == 16),
        "4 adjacent SLOT_TABLES scalar loads must coalesce to mask=15, align=16: {raw_loads:?}"
    );
    assert!(
        raw_loads.iter().any(|&(h, off, mk, al)| h == h_heap && off == base16 && mk == 3 && al == 16),
        "2 adjacent direct heap_view_slot scalar loads must coalesce to mask=3, align=16: {raw_loads:?}"
    );
    assert_eq!(
        raw_loads.iter().filter(|&&(h, _, mk, _)| h == h_const && mk == 1).count(),
        2,
        "Select-wrapped heap handle must NOT coalesce: {raw_loads:?}"
    );
    assert_eq!(
        raw_loads.iter().filter(|&&(h, off, _, _)| h == h_tbl && (off == cl0 || off == cl1)).count(),
        2,
        "separately clamped UMin offsets must NOT coalesce: {raw_loads:?}"
    );
    assert_eq!(
        raw_loads.iter().filter(|&&(h, off, mk, _)| h == h_tbl && (off == c64 || off == c68) && mk == 1).count(),
        2,
        "loads separated by > 24 body instructions must NOT coalesce: {raw_loads:?}"
    );
    assert_eq!(
        raw_loads.iter().filter(|&&(h, ..)| h == h_uav).count(),
        2,
        "UAV load before store narrows, load after store stays separate: {raw_loads:?}"
    );
    m.write();
}

#[test]
fn p4_3_select_i1_absorption_and_learn_common_conjunct() {
    // 1. learn(Op::Select) common-conjunct & common-disjunct (FACTS | DEAD only, no FOLD).
    let mut k1 = kit();
    let (z0, z1, z2, z3) = (k1.m.i32(0), k1.m.i32(1), k1.m.i32(2), k1.m.i32(3));
    let (bt, bf) = (k1.m.bool(true), k1.m.bool(false));
    let r0 = k1.m.call(k1.b, k1.reads, vec![z0, z0]);
    let r1 = k1.m.call(k1.b, k1.reads, vec![z0, z1]);
    let r2 = k1.m.call(k1.b, k1.reads, vec![z0, z2]);
    let r3 = k1.m.call(k1.b, k1.reads, vec![z0, z3]);
    let a = k1.m.cmp(k1.b, pred::NE, r0, z0);
    let b = k1.m.cmp(k1.b, pred::NE, r1, z0);
    let c = k1.m.cmp(k1.b, pred::NE, r2, z0);
    let d = k1.m.cmp(k1.b, pred::NE, r3, z0);

    // 1a: select(c, a, and(a, b)) -> holds=true learns a=true (not b/c); holds=false learns nothing.
    let ab_and = k1.m.bin(k1.b, Bin::And, a, b);
    let sel_cc1 = k1.m.select(k1.b, c, a, ab_and);
    let b1_t = k1.m.new_block();
    let b1_f = k1.m.new_block();
    k1.m.terminate(k1.b, Term::CondBr(sel_cc1, b1_t, b1_f));

    let t1_a = k1.m.select(b1_t, a, z1, z0);
    let t1_b = k1.m.select(b1_t, b, z1, z0);
    let t1_c = k1.m.select(b1_t, c, z1, z0);
    k1.m.call(b1_t, k1.writes, vec![t1_a, t1_b]);
    k1.m.call(b1_t, k1.writes, vec![t1_c, z0]);
    k1.m.terminate(b1_t, Term::Ret);

    // 1b: inside b1_f (where a is NOT learned), test select(c, and(a, d), and(b, a)).
    let f1_a = k1.m.select(b1_f, a, z1, z0);
    k1.m.call(b1_f, k1.writes, vec![f1_a, z0]);
    let ad_and = k1.m.bin(b1_f, Bin::And, a, d);
    let ba_and = k1.m.bin(b1_f, Bin::And, b, a);
    let sel_cc2 = k1.m.select(b1_f, c, ad_and, ba_and);
    let b2_t = k1.m.new_block();
    let b2_f = k1.m.new_block();
    k1.m.terminate(b1_f, Term::CondBr(sel_cc2, b2_t, b2_f));

    let t2_a = k1.m.select(b2_t, a, z1, z0);
    let t2_d = k1.m.select(b2_t, d, z1, z0);
    k1.m.call(b2_t, k1.writes, vec![t2_a, t2_d]);
    k1.m.terminate(b2_t, Term::Ret);

    // 1c: inside b2_f, test common disjunct select(c, a, or(a, b)) -> holds=false learns a=false.
    let ab_or = k1.m.bin(b2_f, Bin::Or, a, b);
    let sel_cd1 = k1.m.select(b2_f, c, a, ab_or);
    let b3_t = k1.m.new_block();
    let b3_f = k1.m.new_block();
    k1.m.terminate(b2_f, Term::CondBr(sel_cd1, b3_t, b3_f));

    let t3_a = k1.m.select(b3_t, a, z1, z0);
    k1.m.call(b3_t, k1.writes, vec![t3_a, z0]);
    // 1d: inside b3_t (where a is NOT learned), test select(c, or(d, a), or(a, b)).
    let da_or = k1.m.bin(b3_t, Bin::Or, d, a);
    let sel_cd2 = k1.m.select(b3_t, c, da_or, ab_or);
    let b4_t = k1.m.new_block();
    let b4_f = k1.m.new_block();
    k1.m.terminate(b3_t, Term::CondBr(sel_cd2, b4_t, b4_f));

    k1.m.call(b4_t, k1.writes, vec![z1, z0]);
    k1.m.terminate(b4_t, Term::Ret);

    let f4_a = k1.m.select(b4_f, a, z1, z0);
    let f4_d = k1.m.select(b4_f, d, z1, z0);
    k1.m.call(b4_f, k1.writes, vec![f4_a, f4_d]);
    k1.m.terminate(b4_f, Term::Ret);

    let f3_a = k1.m.select(b3_f, a, z1, z0);
    let f3_b = k1.m.select(b3_f, b, z1, z0);
    k1.m.call(b3_f, k1.writes, vec![f3_a, f3_b]);
    k1.m.terminate(b3_f, Term::Ret);

    k1.m.optimise(FACTS | DEAD);
    let sel_cond = |m: &Module, v: V| -> V {
        let V::Inst(id) = v else { unreachable!() };
        match m.insts[id as usize].op {
            Op::Select(cond, ..) => cond,
            _ => panic!("expected select"),
        }
    };
    assert_eq!(sel_cond(&k1.m, t1_a), bt, "select(c, a, a&b)==true must learn a=true");
    assert_eq!(sel_cond(&k1.m, t1_b), b, "select(c, a, a&b)==true must not learn b");
    assert_eq!(sel_cond(&k1.m, t1_c), c, "select(c, a, a&b)==true must not learn c");
    assert_eq!(sel_cond(&k1.m, f1_a), a, "select(c, a, a&b)==false must not learn a");
    assert_eq!(sel_cond(&k1.m, t2_a), bt, "select(c, a&d, b&a)==true must learn a=true");
    assert_eq!(sel_cond(&k1.m, t2_d), d, "select(c, a&d, b&a)==true must not learn d");
    assert_eq!(sel_cond(&k1.m, t3_a), a, "select(c, a, a|b)==true must not learn a");
    assert_eq!(sel_cond(&k1.m, f3_a), bf, "select(c, a, a|b)==false must learn a=false");
    assert_eq!(sel_cond(&k1.m, f3_b), b, "select(c, a, a|b)==false must not learn b");
    assert_eq!(sel_cond(&k1.m, f4_a), bf, "select(c, d|a, a|b)==false must learn a=false");
    assert_eq!(sel_cond(&k1.m, f4_d), d, "select(c, d|a, a|b)==false must not learn d");
    k1.m.write();

    // 2. Zero-alloc simplify() select i1 rules (FOLD | DEAD, zero new inst allocations).
    let mut k2 = kit();
    let i1t = k2.m.int(1);
    let (q0, q1, q2, q3) = (k2.m.i32(0), k2.m.i32(1), k2.m.i32(2), k2.m.i32(3));
    let (qt, qu) = (k2.m.bool(true), k2.m.undef(i1t));
    let v0 = k2.m.call(k2.b, k2.reads, vec![q0, q0]);
    let v1 = k2.m.call(k2.b, k2.reads, vec![q0, q1]);
    let v2 = k2.m.call(k2.b, k2.reads, vec![q0, q2]);
    let v3 = k2.m.call(k2.b, k2.reads, vec![q0, q3]);
    let sc = k2.m.cmp(k2.b, pred::NE, v0, q0);
    let sa = k2.m.cmp(k2.b, pred::NE, v1, q0);
    let sb = k2.m.cmp(k2.b, pred::NE, v2, q0);
    let sx = k2.m.cmp(k2.b, pred::NE, v3, q0);
    let not_sc = k2.m.bin(k2.b, Bin::Xor, sc, qt);

    let and_cx = k2.m.bin(k2.b, Bin::And, sc, sx);
    let or_cx = k2.m.bin(k2.b, Bin::Or, sc, sx);
    let and_a_notc = k2.m.bin(k2.b, Bin::And, sa, not_sc);
    let or_a_c = k2.m.bin(k2.b, Bin::Or, sa, sc);
    let and_a_c = k2.m.bin(k2.b, Bin::And, sa, sc);

    let s_ccf = k2.m.select(k2.b, sc, sc, sb);
    let s_ctc = k2.m.select(k2.b, sc, sa, sc);
    let s_and_f = k2.m.select(k2.b, sc, sa, and_cx);
    let s_or_t = k2.m.select(k2.b, sc, or_cx, sb);
    let s_peel_t = k2.m.select(k2.b, sc, and_cx, sb);
    let s_peel_f = k2.m.select(k2.b, sc, sa, or_cx);
    let s_id_notc = k2.m.select(k2.b, sc, sa, and_a_notc);
    let s_id_orc = k2.m.select(k2.b, sc, sa, or_a_c);
    let s_id_andc = k2.m.select(k2.b, sc, and_a_c, sa);
    let s_undef_f = k2.m.select(k2.b, sc, sc, qu);
    let s_undef_t = k2.m.select(k2.b, sc, qu, and_cx);

    // Keep `and_a_notc` multi-use so `simplify()` (not `factor_select_i1`) collapses `s_id_notc`.
    let p_multi_notc = k2.m.select(k2.b, and_a_notc, q1, q0);
    let p_id_notc = k2.m.select(k2.b, s_id_notc, q1, q0);
    let p_id_orc = k2.m.select(k2.b, s_id_orc, q1, q0);
    let p_id_andc = k2.m.select(k2.b, s_id_andc, q1, q0);
    for v in [
        s_ccf,
        s_ctc,
        s_and_f,
        s_or_t,
        s_peel_t,
        s_peel_f,
        s_undef_f,
        s_undef_t,
    ] {
        let w = k2.m.select(k2.b, v, q1, q0);
        k2.m.call(k2.b, k2.writes, vec![w, q0]);
    }
    k2.m.call(k2.b, k2.writes, vec![p_multi_notc, p_id_notc]);
    k2.m.call(k2.b, k2.writes, vec![p_id_orc, p_id_andc]);
    k2.m.terminate(k2.b, Term::Ret);

    let insts_before = k2.m.insts.len();
    k2.m.optimise(FOLD | DEAD);
    assert_eq!(k2.m.insts.len(), insts_before, "simplify() must allocate zero instructions");

    fn op_of<'a>(m: &'a Module, v: V) -> &'a Op {
        let V::Inst(id) = v else { panic!("expected inst") };
        &m.insts[id as usize].op
    }
    assert!(matches!(op_of(&k2.m, s_ccf), Op::Bin(Bin::Or, x, y) if *x == sc && *y == sb));
    assert!(matches!(op_of(&k2.m, s_ctc), Op::Bin(Bin::And, x, y) if *x == sc && *y == sa));
    assert!(matches!(op_of(&k2.m, s_and_f), Op::Bin(Bin::And, x, y) if *x == sc && *y == sa));
    assert!(matches!(op_of(&k2.m, s_or_t), Op::Bin(Bin::Or, x, y) if *x == sc && *y == sb));
    assert!(matches!(
        op_of(&k2.m, s_peel_t),
        Op::Select(cc, tt, ff) if *cc == sc && *tt == sx && *ff == sb
    ));
    assert!(matches!(
        op_of(&k2.m, s_peel_f),
        Op::Select(cc, tt, ff) if *cc == sc && *tt == sa && *ff == sx
    ));
    assert_eq!(sel_cond(&k2.m, p_id_notc), sa, "select(c, a, a & !c) must collapse to a");
    assert_eq!(sel_cond(&k2.m, p_id_orc), sa, "select(c, a, a | c) must collapse to a");
    assert_eq!(sel_cond(&k2.m, p_id_andc), sa, "select(c, a & c, a) must collapse to a");
    assert!(
        matches!(op_of(&k2.m, s_undef_f), Op::Select(_, _, ff) if *ff == qu),
        "select(c, c, undef) must not rewrite to or"
    );
    assert!(
        matches!(op_of(&k2.m, s_undef_t), Op::Select(_, tt, _) if *tt == qu),
        "select(c, undef, and(c, x)) must not rewrite to and"
    );
    k2.m.write();

    // 3. factor_select_i1() single-use in-place rewrite + multi-use & dominance guards.
    let mut k3 = kit();
    let (p0, p1, p2, p3) = (k3.m.i32(0), k3.m.i32(1), k3.m.i32(2), k3.m.i32(3));
    let m0 = k3.m.call(k3.b, k3.reads, vec![p0, p0]);
    let m1 = k3.m.call(k3.b, k3.reads, vec![p0, p1]);
    let m2 = k3.m.call(k3.b, k3.reads, vec![p0, p2]);
    let m3 = k3.m.call(k3.b, k3.reads, vec![p0, p3]);
    let fa = k3.m.cmp(k3.b, pred::NE, m0, p0);
    let fb = k3.m.cmp(k3.b, pred::NE, m1, p0);
    let fc_early = k3.m.cmp(k3.b, pred::NE, m2, p0);

    // 3a. Single-use `and(a, b)` with dominating `c_early`: rewrites in place to `and(a, or(c, b))`.
    let u_and = k3.m.bin(k3.b, Bin::And, fa, fb);
    let sel_and = k3.m.select(k3.b, fc_early, fa, u_and);

    // 3b. Multi-use `and(a, b)`: MUST NOT rewrite!
    let u_multi = k3.m.bin(k3.b, Bin::And, fa, fb);
    let sel_multi = k3.m.select(k3.b, fc_early, fa, u_multi);

    // 3c. Single-use `and(a, b)` where `c_late` is defined AFTER `u_late`: MUST NOT rewrite!
    let u_late = k3.m.bin(k3.b, Bin::And, fa, fb);
    let fc_late = k3.m.cmp(k3.b, pred::NE, m3, p0);
    let sel_late = k3.m.select(k3.b, fc_late, fa, u_late);

    let w_u_multi = k3.m.select(k3.b, u_multi, p1, p0);
    let w_sel_multi = k3.m.select(k3.b, sel_multi, p1, p0);
    let w_sel_late = k3.m.select(k3.b, sel_late, p1, p0);
    k3.m.call(k3.b, k3.writes, vec![w_u_multi, w_sel_multi]);
    k3.m.call(k3.b, k3.writes, vec![w_sel_late, p0]);

    let bf_t = k3.m.new_block();
    let bf_f = k3.m.new_block();
    let bf2_t = k3.m.new_block();
    let bf2_f = k3.m.new_block();
    k3.m.terminate(k3.b, Term::CondBr(sel_and, bf_t, bf_f));

    let check_a_t = k3.m.select(bf_t, fa, p1, p0);
    k3.m.call(bf_t, k3.writes, vec![check_a_t, p0]);
    k3.m.terminate(bf_t, Term::Ret);

    // 3d. Dual single-use `or(a, b)` with cross-block dominating `c_early`: rewrites to `or(a, and(c, b))`.
    let u_or = k3.m.bin(bf_f, Bin::Or, fa, fb);
    let sel_or = k3.m.select(bf_f, fc_early, u_or, fa);
    k3.m.terminate(bf_f, Term::CondBr(sel_or, bf2_t, bf2_f));

    k3.m.call(bf2_t, k3.writes, vec![p1, p0]);
    k3.m.terminate(bf2_t, Term::Ret);

    let check_a_f = k3.m.select(bf2_f, fa, p1, p2);
    k3.m.call(bf2_f, k3.writes, vec![check_a_f, p0]);
    k3.m.terminate(bf2_f, Term::Ret);

    let k3_insts_before = k3.m.insts.len();
    k3.m.optimise(FOLD | FACTS | DEAD);
    assert_eq!(k3.m.insts.len(), k3_insts_before, "factor_select_i1 must allocate zero instructions");

    assert!(matches!(op_of(&k3.m, u_and), Op::Bin(Bin::Or, x, y) if *x == fc_early && *y == fb));
    assert!(matches!(op_of(&k3.m, sel_and), Op::Bin(Bin::And, x, y) if *x == fa && *y == u_and));
    assert_eq!(stores(&k3.m, bf_t), [[p1, p0]], "factored And unlocks learn(a=true)");

    assert!(matches!(op_of(&k3.m, u_or), Op::Bin(Bin::And, x, y) if *x == fc_early && *y == fb));
    assert!(matches!(op_of(&k3.m, sel_or), Op::Bin(Bin::Or, x, y) if *x == fa && *y == u_or));
    assert_eq!(stores(&k3.m, bf2_f), [[p2, p0]], "factored Or unlocks learn(a=false)");

    assert!(
        matches!(op_of(&k3.m, u_multi), Op::Bin(Bin::And, x, y) if *x == fa && *y == fb),
        "multi-use and(a, b) must NOT be mutated in place"
    );
    assert!(
        matches!(op_of(&k3.m, sel_multi), Op::Select(cc, tt, ff) if *cc == fc_early && *tt == fa && *ff == u_multi),
        "select of multi-use and(a, b) must remain Select"
    );
    assert!(
        matches!(op_of(&k3.m, u_late), Op::Bin(Bin::And, x, y) if *x == fa && *y == fb),
        "u_late must NOT be mutated when c_late does not dominate it"
    );
    assert!(
        matches!(op_of(&k3.m, sel_late), Op::Select(cc, tt, ff) if *cc == fc_late && *tt == fa && *ff == u_late),
        "select with non-dominating c_late must remain Select"
    );
    k3.m.write();
}

/// The legacy-multiply selects keep their compares for finite factors of unknown
/// sign with every `VSECO_HOST_FLOAT` bit: `select(b == 0, 0, a * b)` and
/// `select(a == 0 || b == 0, 0, a * b)` give +0 for `a = -3, b = 0`, the plain
/// product -0.
#[test]
fn legacy_mul_selects_of_signed_finite_factors_stay() {
    struct FloatBitsGuard(Option<u32>);
    impl Drop for FloatBitsGuard {
        fn drop(&mut self) {
            crate::emit::lower::set_test_host_float_bits(self.0);
        }
    }
    let _guard = FloatBitsGuard(crate::emit::lower::set_test_host_float_bits(Some(0)));
    for bits in [0, 2, 7] {
        crate::emit::lower::set_test_host_float_bits(Some(bits));
        let mut k = kit();
        let (i32t, f32t) = (k.m.int(32), k.m.float());
        let (z0, z1) = (k.m.i32(0), k.m.i32(1));
        let a_i = k.m.call(k.b, k.reads, vec![z0, z0]);
        let b_i = k.m.call(k.b, k.reads, vec![z0, z1]);
        // Finite (|x| <= 2^31) and of either sign.
        let a = k.m.cast(k.b, Cast::SiToFp, a_i, f32t);
        let b = k.m.cast(k.b, Cast::SiToFp, b_i, f32t);
        let f0 = k.m.f32(0.0f32.to_bits());
        let m_half = k.m.bin(k.b, Bin::Mul, a, b);
        let b_zero = k.m.cmp(k.b, pred::OEQ, b, f0);
        let half = k.m.select(k.b, b_zero, f0, m_half);
        let m_full = k.m.bin(k.b, Bin::Mul, a, b);
        let a_zero = k.m.cmp(k.b, pred::OEQ, a, f0);
        let b_zero2 = k.m.cmp(k.b, pred::OEQ, b, f0);
        let either = k.m.bin(k.b, Bin::Or, a_zero, b_zero2);
        let full = k.m.select(k.b, either, f0, m_full);
        let out0 = k.m.cast(k.b, Cast::Bitcast, half, i32t);
        let out1 = k.m.cast(k.b, Cast::Bitcast, full, i32t);
        k.m.call(k.b, k.writes, vec![out0, out1]);
        k.m.terminate(k.b, Term::Ret);
        k.m.optimise(ALL);
        let body = &k.m.blocks[k.b].body;
        let count = |f: fn(&Op) -> bool| body.iter().filter(|&&id| f(&k.m.insts[id as usize].op)).count();
        // (the two products and the zero compares of `b` may merge; each select stays)
        assert_eq!(count(|op| matches!(op, Op::Select(..))), 2, "bits={bits}: both selects must stay");
        assert!(count(|op| matches!(op, Op::Cmp(..))) >= 2, "bits={bits}: compares of a and b must stay");
        k.m.write();
    }
}

#[test]
fn p3c3a_rsqrt_fmax_samplecmp_finiteness_and_post_fold_legacy_mul() {
    struct FloatBitsGuard(Option<u32>);
    impl Drop for FloatBitsGuard {
        fn drop(&mut self) {
            crate::emit::lower::set_test_host_float_bits(self.0);
        }
    }
    let _guard = FloatBitsGuard(crate::emit::lower::set_test_host_float_bits(Some(0)));

    // 1. Extended known_u32_max (Phi, Ubfe, Shl+LShr) & f32 finiteness/nonzero bounds.
    let mut k = kit();
    let (i32t, f32t) = (k.m.int(32), k.m.float());
    let (k0, k1, k4, k6, k10, k24, k25, k255) = (
        k.m.i32(0),
        k.m.i32(1),
        k.m.i32(4),
        k.m.i32(6),
        k.m.i32(10),
        k.m.i32(24),
        k.m.i32(25),
        k.m.i32(255),
    );
    let x = k.m.call(k.b, k.reads, vec![k0, k0]);
    let y = k.m.call(k.b, k.reads, vec![k0, k1]);
    let cond = k.m.cmp(k.b, pred::NE, x, k0);

    let ter_i32_ty = k.m.func_ty(i32t, vec![i32t, i32t, i32t, i32t]);
    k.m.ptr(ter_i32_ty);
    let ter_i32 = k.m.function("dx.op.tertiary.i32", ter_i32_ty, Some(Attr::ReadNone), false);
    let op51 = k.m.i32(51);
    let ubfe6 = k.m.call(k.b, ter_i32, vec![op51, k6, k4, x]);
    let ubfe0 = k.m.call(k.b, ter_i32, vec![op51, k0, k4, x]);
    let shl24 = k.m.bin(k.b, Bin::Shl, x, k24);
    let shl_lshr = k.m.bin(k.b, Bin::LShr, shl24, k24);
    assert_eq!(k.m.known_u32_max(ubfe6, 12), 63);
    assert_eq!(k.m.known_u32_max(ubfe0, 12), 0);
    assert_eq!(k.m.known_u32_max(shl_lshr, 12), 255);

    // Acyclic vs cyclic integer PHI in known_u32_max.
    let b_a = k.m.new_block();
    let b_b = k.m.new_block();
    let b_j = k.m.new_block();
    let b_lp = k.m.new_block();
    k.m.terminate(k.b, Term::CondBr(cond, b_a, b_b));
    k.m.terminate(b_a, Term::Br(b_j));
    k.m.terminate(b_b, Term::Br(b_j));
    let iphi_acyc = k.m.phi(b_j, i32t);
    k.m.set_phi(iphi_acyc, vec![(k10, b_a), (k25, b_b)]);
    k.m.terminate(b_j, Term::Br(b_lp));
    let iphi_cyc = k.m.phi(b_lp, i32t);
    let iphi_next = k.m.bin(b_lp, Bin::Add, iphi_cyc, k1);
    k.m.set_phi(iphi_cyc, vec![(k0, b_j), (iphi_next, b_lp)]);
    k.m.terminate(b_lp, Term::Ret);
    assert_eq!(k.m.known_u32_max(iphi_acyc, 12), 25);
    assert_eq!(k.m.known_u32_max(iphi_cyc, 12), u32::MAX);

    // Float bounds: Rsqrt, FDiv, Sqrt, Exp, Log, Dot3, SampleCmp, UiToFp tightening.
    let unary_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t]);
    k.m.ptr(unary_f32_ty);
    let unary_f32 = k.m.function("dx.op.unary.f32", unary_f32_ty, Some(Attr::ReadNone), false);
    let bin_f32_ty = k.m.func_ty(f32t, vec![i32t, f32t, f32t]);
    k.m.ptr(bin_f32_ty);
    let bin_f32 = k.m.function("dx.op.binary.f32", bin_f32_ty, Some(Attr::ReadNone), false);
    let dot3_ty = k.m.func_ty(f32t, vec![i32t, f32t, f32t, f32t, f32t, f32t, f32t]);
    k.m.ptr(dot3_ty);
    let dot3_fn = k.m.function("dx.op.dot3.f32", dot3_ty, Some(Attr::ReadNone), false);
    let res_ret_f32 = k.m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);
    let scmp_ty = k.m.func_ty(res_ret_f32, vec![i32t, f32t]);
    k.m.ptr(scmp_ty);
    let scmp_fn =
        k.m.function("dx.op.sampleCmpLevelZero.f32", scmp_ty, Some(Attr::ReadOnly), false);

    let f0 = k.m.f32(0.0f32.to_bits());
    let feps = k.m.f32(1e-6f32.to_bits());
    let f1 = k.m.f32(1.0f32.to_bits());
    let f10 = k.m.f32(10.0f32.to_bits());
    let f_unk = k.m.cast(k.b, Cast::Bitcast, x, f32t);
    let f_unk2 = k.m.cast(k.b, Cast::Bitcast, y, f32t);
    let (op7, op21, op23, op24, op25, op35, op36, op55, op65) = (
        k.m.i32(7),
        k.m.i32(21),
        k.m.i32(23),
        k.m.i32(24),
        k.m.i32(25),
        k.m.i32(35),
        k.m.i32(36),
        k.m.i32(55),
        k.m.i32(65),
    );

    let f_sat = k.m.call(k.b, unary_f32, vec![op7, f_unk]);
    let f_fmax_eps = k.m.call(k.b, bin_f32, vec![op35, f_unk, feps]);
    let f_fmax_zero = k.m.call(k.b, bin_f32, vec![op35, f_unk, f0]);
    let f_clamp_pos = k.m.call(k.b, bin_f32, vec![op36, f_fmax_eps, f1]);
    let f_rsqrt_ok = k.m.call(k.b, unary_f32, vec![op25, f_fmax_eps]);
    let f_rsqrt_bad = k.m.call(k.b, unary_f32, vec![op25, f_fmax_zero]);
    let f_div_ok = k.m.bin(k.b, Bin::SDiv, f_sat, f_fmax_eps);
    let f_sqrt_ok = k.m.call(k.b, unary_f32, vec![op24, f_clamp_pos]);
    let f_sqrt_bad = k.m.call(k.b, unary_f32, vec![op24, f_unk]);
    let f_fmin10 = k.m.call(k.b, bin_f32, vec![op36, f_unk, f10]);
    let f_exp_ok = k.m.call(k.b, unary_f32, vec![op21, f_fmin10]);
    let f_exp_bad = k.m.call(k.b, unary_f32, vec![op21, f_unk]);
    let f_log_ok = k.m.call(k.b, unary_f32, vec![op23, f_clamp_pos]);
    let f_dot3 = k.m.call(k.b, dot3_fn, vec![op55, f_sat, f_sat, f_sat, f1, f1, f1]);
    let scmp_ret = k.m.call(k.b, scmp_fn, vec![op65, f_unk]);
    let f_scmp = k.m.extract(k.b, scmp_ret, 0);
    let f_one_plus_sat = k.m.bin(k.b, Bin::Add, f1, f_sat);
    let u8_v = k.m.bin(k.b, Bin::And, x, k255);
    let f_ui_tight = k.m.cast(k.b, Cast::UiToFp, u8_v, f32t);

    assert!(k.m.is_provably_finite_f32(f_rsqrt_ok, 6));
    assert!(!k.m.is_provably_finite_f32(f_rsqrt_bad, 6));
    assert!(k.m.is_provably_finite_f32(f_div_ok, 6));
    assert!(k.m.is_provably_finite_f32(f_sqrt_ok, 6));
    assert!(!k.m.is_provably_finite_f32(f_sqrt_bad, 6));
    assert!(k.m.is_provably_finite_f32(f_exp_ok, 6));
    assert!(!k.m.is_provably_finite_f32(f_exp_bad, 6));
    assert!(k.m.is_provably_finite_f32(f_log_ok, 6));
    assert!(k.m.is_provably_finite_f32(f_dot3, 6));
    assert!(k.m.is_provably_finite_f32(f_scmp, 6));
    assert_eq!(k.m.max_abs_f32(f_ui_tight, 4, &mut Vec::new()), Some(255.0));
    assert!(k.m.is_provably_nonzero_finite_f32(f_clamp_pos));
    assert!(k.m.is_provably_nonzero_finite_f32(f_one_plus_sat));
    assert!(
        !k.m.is_provably_nonzero_finite_f32(f_fmax_eps),
        "unbounded FMax(x, eps) can be +Inf and must not be nonzero-finite"
    );

    // 2. Post-fold legacy_mul cleanup in opt.rs simplify():
    let build_legacy_mul_case = |bits: u32| -> (Module, usize, usize) {
        crate::emit::lower::set_test_host_float_bits(Some(bits));
        let mut k2 = kit();
        let (i32t, f32t) = (k2.m.int(32), k2.m.float());
        let (z0, z1) = (k2.m.i32(0), k2.m.i32(1));
        let a_i = k2.m.call(k2.b, k2.reads, vec![z0, z0]);
        let b_i = k2.m.call(k2.b, k2.reads, vec![z0, z1]);
        let fa = k2.m.cast(k2.b, Cast::Bitcast, a_i, f32t);
        let fb = k2.m.cast(k2.b, Cast::Bitcast, b_i, f32t);

        let unary_f32_ty = k2.m.func_ty(f32t, vec![i32t, f32t]);
        k2.m.ptr(unary_f32_ty);
        let unary_f32 =
            k2.m.function("dx.op.unary.f32", unary_f32_ty, Some(Attr::ReadNone), false);
        let bin_f32_ty = k2.m.func_ty(f32t, vec![i32t, f32t, f32t]);
        k2.m.ptr(bin_f32_ty);
        let bin_f32 =
            k2.m.function("dx.op.binary.f32", bin_f32_ty, Some(Attr::ReadNone), false);
        let res_ret_f32 =
            k2.m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);
        let scmp_ty = k2.m.func_ty(res_ret_f32, vec![i32t, f32t]);
        k2.m.ptr(scmp_ty);
        let scmp_fn = k2.m.function(
            "dx.op.sampleCmpLevelZero.f32",
            scmp_ty,
            Some(Attr::ReadOnly),
            false,
        );

        let f0 = k2.m.f32(0.0f32.to_bits());
        let feps = k2.m.f32(1e-6f32.to_bits());
        let f1 = k2.m.f32(1.0f32.to_bits());
        let (op25, op35, op36, op65) =
            (k2.m.i32(25), k2.m.i32(35), k2.m.i32(36), k2.m.i32(65));

        // Half-finite legacy_mul with provably nonzero-finite factor `clamp(fa, 1e-6, 1.0)`:
        let cl_lo = k2.m.call(k2.b, bin_f32, vec![op35, fa, feps]);
        let cl = k2.m.call(k2.b, bin_f32, vec![op36, cl_lo, f1]);
        let m_half = k2.m.bin(k2.b, Bin::Mul, cl, fb);
        let c_half = k2.m.cmp(k2.b, pred::OEQ, cl, f0);
        let sel_half = k2.m.select(k2.b, c_half, f0, m_half);

        // Full legacy_mul with `rsqrt(FMax(fa, 1e-6))` * `sampleCmp`: both finite!
        let rsq = k2.m.call(k2.b, unary_f32, vec![op25, cl_lo]);
        let scmp_r = k2.m.call(k2.b, scmp_fn, vec![op65, fb]);
        let scmp = k2.m.extract(k2.b, scmp_r, 0);
        let m_full = k2.m.bin(k2.b, Bin::Mul, rsq, scmp);
        let c_a = k2.m.cmp(k2.b, pred::OEQ, rsq, f0);
        let c_b = k2.m.cmp(k2.b, pred::OEQ, scmp, f0);
        let c_or = k2.m.bin(k2.b, Bin::Or, c_a, c_b);
        let sel_full = k2.m.select(k2.b, c_or, f0, m_full);

        let out0 = k2.m.cast(k2.b, Cast::Bitcast, sel_half, i32t);
        let out1 = k2.m.cast(k2.b, Cast::Bitcast, sel_full, i32t);
        k2.m.call(k2.b, k2.writes, vec![out0, out1]);
        k2.m.terminate(k2.b, Term::Ret);
        k2.m.optimise(ALL);
        let selects = k2.m.blocks[k2.b]
            .body
            .iter()
            .filter(|&&id| matches!(k2.m.insts[id as usize].op, Op::Select(..)))
            .count();
        let cmps = k2.m.blocks[k2.b]
            .body
            .iter()
            .filter(|&&id| matches!(k2.m.insts[id as usize].op, Op::Cmp(..)))
            .count();
        k2.m.write();
        (k2.m, selects, cmps)
    };

    // At bits=0: half-finite nonzero-finite folds unconditionally (0 selects for it),
    // while finite*finite (rsqrt * sampleCmp) keeps its 1 select + 2 cmps.
    let (_, sel0, cmp0) = build_legacy_mul_case(0);
    assert_eq!(sel0, 1, "at bits=0, nonzero-finite half-finite folds, finite*finite stays guarded");
    assert_eq!(cmp0, 2);

    // At bits=2 the same: finite factors of unknown sign keep both compares, as
    // `-3 * 0` would be -0 where the select gives +0.
    let (_, sel2, cmp2) = build_legacy_mul_case(2);
    assert_eq!(sel2, 1, "at bits=2, finite*finite of unknown sign must stay guarded");
    assert_eq!(cmp2, 2);
    let _ = f_unk2;
}

#[test]
fn canonical_facts_propagate_flipped_comparisons() {
    let Diamond {
        k: Kit { mut m, writes, .. },
        x,
        y,
        then,
        other,
    } = diamond();
    // Entry branches on `x <u y`.
    // In `then`: `y >u x` is true, `y <=u x` is false.
    let flipped_true = m.cmp(then, pred::IUGT, y, x);
    let flipped_false = m.cmp(then, pred::IULE, y, x);
    let s1 = m.select(then, flipped_true, x, y);
    let s2 = m.select(then, flipped_false, x, y);
    m.call(then, writes, vec![s1, s2]);
    // In `other`: `y <=u x` is true, `y >u x` is false.
    let o1 = m.cmp(other, pred::IULE, y, x);
    let o2 = m.cmp(other, pred::IUGT, y, x);
    let s3 = m.select(other, o1, x, y);
    let s4 = m.select(other, o2, x, y);
    m.call(other, writes, vec![s3, s4]);
    m.optimise(FOLD | FACTS | DEAD);
    assert_eq!(stores(&m, then), [[x, y]]);
    assert_eq!(stores(&m, other), [[x, y]]);
    m.write();
}

#[test]
fn canonical_reuse_dedups_flipped_int_and_float_compares() {
    let Kit { mut m, b, reads, writes } = kit();
    let f32t = m.float();
    let (one, two) = (m.i32(1), m.i32(2));
    let x = m.call(b, reads, vec![one, one]);
    let y = m.call(b, reads, vec![two, two]);
    let fx = m.cast(b, Cast::Bitcast, x, f32t);
    let fy = m.cast(b, Cast::Bitcast, y, f32t);

    let ci1 = m.cmp(b, pred::IULT, x, y);
    let ci2 = m.cmp(b, pred::IUGT, y, x);
    let eq1 = m.cmp(b, pred::EQ, x, y);
    let eq2 = m.cmp(b, pred::EQ, y, x);
    let cf1 = m.cmp(b, pred::OLT, fx, fy);
    let cf2 = m.cmp(b, pred::OGT, fy, fx);
    let uf1 = m.cmp(b, pred::ULT, fx, fy);
    let uf2 = m.cmp(b, pred::UGT, fy, fx);

    let s_int = m.select(b, ci2, x, y);
    let s_eq = m.select(b, eq2, x, y);
    let s_ord = m.select(b, cf2, x, y);
    let s_unord = m.select(b, uf2, x, y);
    m.call(b, writes, vec![s_int, s_eq]);
    m.call(b, writes, vec![s_ord, s_unord]);
    m.terminate(b, Term::Ret);

    m.optimise(REUSE | DEAD);
    let body = &m.blocks[b].body;
    assert_eq!(body.iter().filter(|&&id| matches!(m.insts[id as usize].op, Op::Cmp(..))).count(), 4);
    let cmp_conds: Vec<V> = body
        .iter()
        .filter_map(|&id| match m.insts[id as usize].op {
            Op::Select(c, _, _) => Some(c),
            _ => None,
        })
        .collect();
    assert_eq!(cmp_conds, vec![ci1, eq1, cf1, uf1]);
    m.write();
}

fn eval_float_cmp(p: u8, x_bits: u32, y_bits: u32) -> bool {
    let a = f32::from_bits(x_bits);
    let b = f32::from_bits(y_bits);
    if a.is_nan() || b.is_nan() {
        (p & 8) != 0
    } else {
        (p & 1 != 0 && a == b) || (p & 2 != 0 && a > b) || (p & 4 != 0 && a < b)
    }
}

fn eval_int_cmp(p: u8, x: u32, y: u32) -> bool {
    match p {
        pred::EQ => x == y,
        pred::NE => x != y,
        pred::IUGT => x > y,
        pred::IUGE => x >= y,
        pred::IULT => x < y,
        pred::IULE => x <= y,
        pred::SGT => (x as i32) > (y as i32),
        pred::SGE => (x as i32) >= (y as i32),
        pred::SLT => (x as i32) < (y as i32),
        pred::SLE => (x as i32) <= (y as i32),
        _ => panic!("unexpected integer predicate {p}"),
    }
}

#[test]
fn canonical_cmp_preserves_semantics_exhaustively() {
    let float_vals: [u32; 10] = [
        0x7fc0_0001, // +qNaN
        0xffc0_0001, // -qNaN
        0xff80_0000, // -inf
        (-1.0f32).to_bits(),
        0x8000_0000, // -0.0
        0x0000_0000, // +0.0
        0x8000_0001, // -denorm
        0x0000_0001, // +denorm
        1.0f32.to_bits(),
        0x7f80_0000, // +inf
    ];
    for p in 1..=14u8 {
        for (vx, vy) in [(V::Inst(0), V::Inst(1)), (V::Inst(1), V::Inst(0))] {
            let (cp, cx, cy) = canonical_cmp(p, vx, vy);
            let (cp2, cx2, cy2) = canonical_cmp(cp, cx, cy);
            assert_eq!((cp, cx, cy), (cp2, cx2, cy2), "idempotence failed for fcmp {p}");
            for &x in &float_vals {
                for &y in &float_vals {
                    let (rx, ry) = if vx == V::Inst(0) { (x, y) } else { (y, x) };
                    let (cx_bits, cy_bits) = if cx == vx { (rx, ry) } else { (ry, rx) };
                    assert_eq!(
                        eval_float_cmp(p, rx, ry),
                        eval_float_cmp(cp, cx_bits, cy_bits),
                        "fcmp {p} -> {cp} mismatch on ({x:#x}, {y:#x})"
                    );
                }
            }
        }
    }
    let int_vals: [u32; 5] = [0, 1, i32::MAX as u32, i32::MIN as u32, u32::MAX];
    for p in pred::EQ..=pred::SLE {
        for (vx, vy) in [(V::Inst(0), V::Inst(1)), (V::Inst(1), V::Inst(0))] {
            let (cp, cx, cy) = canonical_cmp(p, vx, vy);
            let (cp2, cx2, cy2) = canonical_cmp(cp, cx, cy);
            assert_eq!((cp, cx, cy), (cp2, cx2, cy2), "idempotence failed for icmp {p}");
            for &x in &int_vals {
                for &y in &int_vals {
                    let (rx, ry) = if vx == V::Inst(0) { (x, y) } else { (y, x) };
                    let (cx_bits, cy_bits) = if cx == vx { (rx, ry) } else { (ry, rx) };
                    assert_eq!(
                        eval_int_cmp(p, rx, ry),
                        eval_int_cmp(cp, cx_bits, cy_bits),
                        "icmp {p} -> {cp} mismatch on ({x:#x}, {y:#x})"
                    );
                }
            }
        }
    }
}

#[test]
fn opposite_is_exact_negation() {
    let float_vals: [u32; 8] = [
        0x7fc0_0001,
        0xffc0_0000,
        0xff80_0000,
        0x8000_0000,
        0x0000_0000,
        0x8000_0001,
        1.0f32.to_bits(),
        0x7f80_0000,
    ];
    for p in 1..=14u8 {
        let opp = opposite(p);
        for &x in &float_vals {
            for &y in &float_vals {
                assert_eq!(
                    eval_float_cmp(opp, x, y),
                    !eval_float_cmp(p, x, y),
                    "opposite({p})={opp} failed on ({x:#x}, {y:#x})"
                );
            }
        }
    }
    let int_vals: [u32; 5] = [0, 1, i32::MAX as u32, i32::MIN as u32, u32::MAX];
    for p in pred::EQ..=pred::SLE {
        let opp = opposite(p);
        for &x in &int_vals {
            for &y in &int_vals {
                assert_eq!(
                    eval_int_cmp(opp, x, y),
                    !eval_int_cmp(p, x, y),
                    "opposite({p})={opp} failed on ({x:#x}, {y:#x})"
                );
            }
        }
    }
}

#[test]
fn inst_key_hash_eq_contract_all_cmp_preds() {
    let Kit { mut m, b, reads, .. } = kit();
    let (one, two) = (m.i32(1), m.i32(2));
    let a = m.call(b, reads, vec![one, one]);
    let c = m.call(b, reads, vec![two, two]);
    let preds: Vec<u8> = (1..=14).chain(pred::EQ..=pred::SLE).collect();
    let mut ids = Vec::new();
    for &p in &preds {
        for (x, y) in [(a, c), (c, a), (a, a)] {
            let V::Inst(id) = m.cmp(b, p, x, y) else { unreachable!() };
            ids.push(id);
        }
    }
    let hashes: Vec<u64> = ids
        .iter()
        .map(|&id| inst_key_hash(&m.insts, &m.types, id).expect("cmp keyable"))
        .collect();
    for (i_idx, &id1) in ids.iter().enumerate() {
        for (j_idx, &id2) in ids.iter().enumerate() {
            if inst_key_eq(&m.insts, &m.types, id1, id2) {
                assert_eq!(
                    hashes[i_idx], hashes[j_idx],
                    "hash mismatch for equal cmp instructions {id1} and {id2}"
                );
            }
        }
    }
}

#[test]
fn facts_float_else_arm_keeps_ordered_ge() {
    let Kit { mut m, b, reads, writes } = kit();
    let f32t = m.float();
    let (one, two) = (m.i32(1), m.i32(2));
    let x = m.call(b, reads, vec![one, one]);
    let y = m.call(b, reads, vec![two, two]);
    let fx = m.cast(b, Cast::Bitcast, x, f32t);
    let fy = m.cast(b, Cast::Bitcast, y, f32t);
    let cond = m.cmp(b, pred::OLT, fx, fy);
    let (then, other, join) = (m.new_block(), m.new_block(), m.new_block());
    m.terminate(b, Term::CondBr(cond, then, other));
    m.terminate(join, Term::Ret);

    // `then`: `fx <o fy` holds -> `fy >o fx` is true, `fx >=u fy` is false.
    let t_ogt = m.cmp(then, pred::OGT, fy, fx);
    let t_uge = m.cmp(then, pred::UGE, fx, fy);
    let s_t1 = m.select(then, t_ogt, x, y);
    let s_t2 = m.select(then, t_uge, x, y);
    m.call(then, writes, vec![s_t1, s_t2]);
    m.terminate(then, Term::Br(join));

    // `other`: `!(fx <o fy)` does NOT imply `fx >=o fy` (both false on NaN!),
    // so `OGE(fx, fy)` MUST remain; `UGE(fx, fy)` and `ULE(fy, fx)` fold true,
    // `OGT(fy, fx)` folds false.
    let o_oge = m.cmp(other, pred::OGE, fx, fy);
    let o_uge = m.cmp(other, pred::UGE, fx, fy);
    let o_ule = m.cmp(other, pred::ULE, fy, fx);
    let o_ogt = m.cmp(other, pred::OGT, fy, fx);
    let s_keep = m.select(other, o_oge, x, y);
    let s_uge = m.select(other, o_uge, x, y);
    let s_ule = m.select(other, o_ule, x, y);
    let s_ogt = m.select(other, o_ogt, x, y);
    m.call(other, writes, vec![s_keep, s_uge]);
    m.call(other, writes, vec![s_ule, s_ogt]);
    m.terminate(other, Term::Br(join));

    m.optimise(FOLD | FACTS | DEAD);
    assert_eq!(stores(&m, then), [[x, y]]);
    assert_eq!(stores(&m, other), [[s_keep, x], [x, y]]);
    let V::Inst(oge_id) = o_oge else { unreachable!() };
    assert!(m.blocks[other].body.contains(&oge_id));
    m.write();
}

#[test]
fn facts_symmetric_eq_ord_flipped() {
    // Integer `EQ` / `NE` and float `OEQ` / `UNE` plus `ORD` / `UNO`.
    let Kit { mut m, b, reads, writes } = kit();
    let f32t = m.float();
    let (one, two) = (m.i32(1), m.i32(2));
    let x = m.call(b, reads, vec![one, one]);
    let y = m.call(b, reads, vec![two, two]);
    let fx = m.cast(b, Cast::Bitcast, x, f32t);
    let fy = m.cast(b, Cast::Bitcast, y, f32t);

    let ceq = m.cmp(b, pred::EQ, x, y);
    let (t1, e1, mid) = (m.new_block(), m.new_block(), m.new_block());
    m.terminate(b, Term::CondBr(ceq, t1, e1));
    let t_eq = m.cmp(t1, pred::EQ, y, x);
    let t_ne = m.cmp(t1, pred::NE, y, x);
    let s1 = m.select(t1, t_eq, x, y);
    let s2 = m.select(t1, t_ne, x, y);
    m.call(t1, writes, vec![s1, s2]);
    m.terminate(t1, Term::Br(mid));
    let e_ne = m.cmp(e1, pred::NE, y, x);
    let e_eq = m.cmp(e1, pred::EQ, y, x);
    let s3 = m.select(e1, e_ne, x, y);
    let s4 = m.select(e1, e_eq, x, y);
    m.call(e1, writes, vec![s3, s4]);
    m.terminate(e1, Term::Br(mid));

    let foeq = m.cmp(mid, pred::OEQ, fx, fy);
    let (t2, e2, mid2) = (m.new_block(), m.new_block(), m.new_block());
    m.terminate(mid, Term::CondBr(foeq, t2, e2));
    let ft_eq = m.cmp(t2, pred::OEQ, fy, fx);
    let ft_une = m.cmp(t2, pred::UNE, fy, fx);
    let fs1 = m.select(t2, ft_eq, x, y);
    let fs2 = m.select(t2, ft_une, x, y);
    m.call(t2, writes, vec![fs1, fs2]);
    m.terminate(t2, Term::Br(mid2));
    let fe_une = m.cmp(e2, pred::UNE, fy, fx);
    let fe_oeq = m.cmp(e2, pred::OEQ, fy, fx);
    let fs3 = m.select(e2, fe_une, x, y);
    let fs4 = m.select(e2, fe_oeq, x, y);
    m.call(e2, writes, vec![fs3, fs4]);
    m.terminate(e2, Term::Br(mid2));

    let cord = m.cmp(mid2, pred::ORD, fx, fy);
    let (t3, e3, exit) = (m.new_block(), m.new_block(), m.new_block());
    m.terminate(mid2, Term::CondBr(cord, t3, e3));
    let t_ord = m.cmp(t3, pred::ORD, fy, fx);
    let t_uno = m.cmp(t3, pred::UNO, fy, fx);
    let os1 = m.select(t3, t_ord, x, y);
    let os2 = m.select(t3, t_uno, x, y);
    m.call(t3, writes, vec![os1, os2]);
    m.terminate(t3, Term::Br(exit));
    let e_uno = m.cmp(e3, pred::UNO, fy, fx);
    let e_ord = m.cmp(e3, pred::ORD, fy, fx);
    let os3 = m.select(e3, e_uno, x, y);
    let os4 = m.select(e3, e_ord, x, y);
    m.call(e3, writes, vec![os3, os4]);
    m.terminate(e3, Term::Br(exit));
    m.terminate(exit, Term::Ret);

    m.optimise(FOLD | FACTS | DEAD);
    for blk in [t1, e1, t2, e2, t3, e3] {
        assert_eq!(stores(&m, blk), [[x, y]], "block {blk} failed symmetric facts");
    }
    m.write();
}

#[test]
fn facts_signed_unsigned_not_conflated() {
    let Diamond { k: Kit { mut m, writes, .. }, x, y, then, other } = diamond();
    let sgt = m.cmp(then, pred::SGT, y, x);
    let s = m.select(then, sgt, x, y);
    m.call(then, writes, vec![s, x]);
    m.optimise(FOLD | FACTS | DEAD);
    assert_eq!(stores(&m, then), [[s, x]], "unsigned branch must not fold signed SGT");
    let _ = other;
    m.write();
}

#[test]
fn facts_through_and_or_xor_flipped() {
    let Kit { mut m, b, reads, writes } = kit();
    let f32t = m.float();
    let (one, two) = (m.i32(1), m.i32(2));
    let x = m.call(b, reads, vec![one, one]);
    let y = m.call(b, reads, vec![two, two]);
    let fx = m.cast(b, Cast::Bitcast, x, f32t);
    let fy = m.cast(b, Cast::Bitcast, y, f32t);
    let tr = m.bool(true);

    let ci = m.cmp(b, pred::IULT, x, y);
    let cf = m.cmp(b, pred::OLT, fx, fy);
    let conj = m.bin(b, Bin::And, ci, cf);
    let (then_and, next1, join1) = (m.new_block(), m.new_block(), m.new_block());
    m.terminate(b, Term::CondBr(conj, then_and, next1));
    let ci_flip = m.cmp(then_and, pred::IUGT, y, x);
    let cf_flip = m.cmp(then_and, pred::OGT, fy, fx);
    let ci_neg = m.cmp(then_and, pred::IULE, y, x);
    let cf_neg = m.cmp(then_and, pred::ULE, fy, fx);
    let sa1 = m.select(then_and, ci_flip, x, y);
    let sa2 = m.select(then_and, cf_flip, x, y);
    let sa3 = m.select(then_and, ci_neg, x, y);
    let sa4 = m.select(then_and, cf_neg, x, y);
    m.call(then_and, writes, vec![sa1, sa2]);
    m.call(then_and, writes, vec![sa3, sa4]);
    m.terminate(then_and, Term::Br(join1));

    let disj = m.bin(next1, Bin::Or, ci, cf);
    let (then_or, else_or) = (m.new_block(), m.new_block());
    m.terminate(next1, Term::CondBr(disj, then_or, else_or));
    m.terminate(then_or, Term::Br(join1));
    let ci_le = m.cmp(else_or, pred::IULE, y, x);
    let cf_ule = m.cmp(else_or, pred::ULE, fy, fx);
    let ci_pos = m.cmp(else_or, pred::IUGT, y, x);
    let cf_pos = m.cmp(else_or, pred::OGT, fy, fx);
    let so1 = m.select(else_or, ci_le, x, y);
    let so2 = m.select(else_or, cf_ule, x, y);
    let so3 = m.select(else_or, ci_pos, x, y);
    let so4 = m.select(else_or, cf_pos, x, y);
    m.call(else_or, writes, vec![so1, so2]);
    m.call(else_or, writes, vec![so3, so4]);
    m.terminate(else_or, Term::Br(join1));

    let inv = m.bin(join1, Bin::Xor, ci, tr);
    let (t_xor, e_xor, exit) = (m.new_block(), m.new_block(), m.new_block());
    m.terminate(join1, Term::CondBr(inv, t_xor, e_xor));
    let x_le = m.cmp(t_xor, pred::IULE, y, x);
    let x_gt = m.cmp(t_xor, pred::IUGT, y, x);
    let stx1 = m.select(t_xor, x_le, x, y);
    let stx2 = m.select(t_xor, x_gt, x, y);
    m.call(t_xor, writes, vec![stx1, stx2]);
    m.terminate(t_xor, Term::Br(exit));
    let e_gt = m.cmp(e_xor, pred::IUGT, y, x);
    let e_le = m.cmp(e_xor, pred::IULE, y, x);
    let sex1 = m.select(e_xor, e_gt, x, y);
    let sex2 = m.select(e_xor, e_le, x, y);
    m.call(e_xor, writes, vec![sex1, sex2]);
    m.terminate(e_xor, Term::Br(exit));
    m.terminate(exit, Term::Ret);

    m.optimise(FOLD | FACTS | DEAD);
    assert_eq!(stores(&m, then_and), [[x, x], [y, y]]);
    assert_eq!(stores(&m, else_or), [[x, x], [y, y]]);
    assert_eq!(stores(&m, t_xor), [[x, y]]);
    assert_eq!(stores(&m, e_xor), [[x, y]]);
    m.write();
}

#[test]
fn facts_learn_resolves_replaced_operands() {
    let Kit { mut m, b, reads, writes } = kit();
    let (one, two) = (m.i32(1), m.i32(2));
    let x = m.call(b, reads, vec![one, one]);
    let x_dup = m.call(b, reads, vec![one, one]);
    let y = m.call(b, reads, vec![two, two]);
    let c = m.cmp(b, pred::IULT, x_dup, y);
    let (then, other, join) = (m.new_block(), m.new_block(), m.new_block());
    m.terminate(b, Term::CondBr(c, then, other));
    let t_cmp = m.cmp(then, pred::IUGT, y, x);
    let s_then = m.select(then, t_cmp, x, y);
    m.call(then, writes, vec![s_then, x]);
    m.terminate(then, Term::Br(join));
    let o_cmp = m.cmp(other, pred::IULE, y, x);
    let s_other = m.select(other, o_cmp, x, y);
    m.call(other, writes, vec![s_other, x]);
    m.terminate(other, Term::Br(join));
    m.terminate(join, Term::Ret);

    m.optimise(FOLD | LOADS | FACTS | DEAD);
    assert_eq!(stores(&m, then), [[x, x]]);
    assert_eq!(stores(&m, other), [[x, x]]);
    m.write();
}

#[test]
fn reuse_rejects_wrong_flips() {
    let Kit { mut m, b, reads, writes } = kit();
    let f32t = m.float();
    let (one, two) = (m.i32(1), m.i32(2));
    let x = m.call(b, reads, vec![one, one]);
    let y = m.call(b, reads, vec![two, two]);
    let fx = m.cast(b, Cast::Bitcast, x, f32t);
    let fy = m.cast(b, Cast::Bitcast, y, f32t);

    let c_ogt = m.cmp(b, pred::OGT, fx, fy);
    let c_ult = m.cmp(b, pred::ULT, fy, fx);
    let c_olt = m.cmp(b, pred::OLT, fx, fy);
    let c_iugt = m.cmp(b, pred::IUGT, x, y);
    let c_sgt = m.cmp(b, pred::SGT, x, y);
    let s1 = m.select(b, c_ogt, x, y);
    let s2 = m.select(b, c_ult, x, y);
    let s3 = m.select(b, c_olt, x, y);
    let s4 = m.select(b, c_iugt, x, y);
    let s5 = m.select(b, c_sgt, x, y);
    m.call(b, writes, vec![s1, s2]);
    m.call(b, writes, vec![s3, s4]);
    m.call(b, writes, vec![s5, x]);
    m.terminate(b, Term::Ret);

    m.optimise(REUSE | DEAD);
    let cmp_count = m.blocks[b]
        .body
        .iter()
        .filter(|&&id| matches!(m.insts[id as usize].op, Op::Cmp(..)))
        .count();
    assert_eq!(cmp_count, 5, "distinct compare variants must not merge");
    m.write();
}

#[test]
fn reuse_symmetric_const_operand_order() {
    let Kit { mut m, b, reads, writes } = kit();
    let f32t = m.float();
    let one = m.i32(1);
    let k42 = m.i32(42);
    let fk42 = m.f32(42.0f32.to_bits());
    let x = m.call(b, reads, vec![one, one]);
    let fx = m.cast(b, Cast::Bitcast, x, f32t);

    let e1 = m.cmp(b, pred::EQ, k42, x);
    let e2 = m.cmp(b, pred::EQ, x, k42);
    let fe1 = m.cmp(b, pred::OEQ, fk42, fx);
    let fe2 = m.cmp(b, pred::OEQ, fx, fk42);
    let s1 = m.select(b, e1, x, one);
    let s2 = m.select(b, e2, x, one);
    let s3 = m.select(b, fe1, x, one);
    let s4 = m.select(b, fe2, x, one);
    m.call(b, writes, vec![s1, s2]);
    m.call(b, writes, vec![s3, s4]);
    m.terminate(b, Term::Ret);

    m.optimise(REUSE | DEAD);
    let cmp_count = m.blocks[b]
        .body
        .iter()
        .filter(|&&id| matches!(m.insts[id as usize].op, Op::Cmp(..)))
        .count();
    assert_eq!(cmp_count, 2, "symmetric const/inst EQ and OEQ pairs must merge");
    m.write();
}

#[test]
fn fold_float_self_cmp_untouched() {
    let Kit { mut m, b, reads, writes } = kit();
    let f32t = m.float();
    let (one, two) = (m.i32(1), m.i32(2));
    let a = m.call(b, reads, vec![one, one]);
    let y = m.call(b, reads, vec![two, two]);
    let fa = m.cast(b, Cast::Bitcast, a, f32t);

    let i_self = m.cmp(b, pred::EQ, a, a);
    let f_oeq = m.cmp(b, pred::OEQ, fa, fa);
    let f_olt = m.cmp(b, pred::OLT, fa, fa);
    let s_i = m.select(b, i_self, a, y);
    let s_oeq = m.select(b, f_oeq, a, y);
    let s_olt = m.select(b, f_olt, a, y);
    m.call(b, writes, vec![s_i, s_oeq]);
    m.call(b, writes, vec![s_olt, y]);
    m.terminate(b, Term::Ret);

    m.optimise(FOLD | DEAD);
    assert_eq!(stores(&m, b), [[a, s_oeq], [s_olt, y]]);
    m.write();
}

#[test]
fn canonical_reuse_ab_reduces_live_flipped_compares_and_inst_count() {
    let build = || {
        let Kit { mut m, b, reads, writes } = kit();
        let f32t = m.float();
        let (one, two) = (m.i32(1), m.i32(2));
        let a = m.call(b, reads, vec![one, one]);
        let y = m.call(b, reads, vec![two, two]);
        let fa = m.cast(b, Cast::Bitcast, a, f32t);
        let fy = m.cast(b, Cast::Bitcast, y, f32t);

        // Both sides of each equivalent reversed pair (`a < b` vs `b > a`)
        // are consumed by distinct live selects so `DEAD` alone keeps all 8.
        let pairs = [
            (m.cmp(b, pred::SLT, a, y), m.cmp(b, pred::SGT, y, a)),
            (m.cmp(b, pred::IULE, a, y), m.cmp(b, pred::IUGE, y, a)),
            (m.cmp(b, pred::OLT, fa, fy), m.cmp(b, pred::OGT, fy, fa)),
            (m.cmp(b, pred::ULE, fa, fy), m.cmp(b, pred::UGE, fy, fa)),
        ];
        let mut kept = Vec::with_capacity(pairs.len());
        for (c1, c2) in pairs {
            let s1 = m.select(b, c1, a, y);
            let s2 = m.select(b, c2, y, a);
            m.call(b, writes, vec![s1, s2]);
            kept.push(c1);
        }
        m.terminate(b, Term::Ret);
        (m, b, kept)
    };

    let cmp_count = |m: &Module, b: usize| {
        m.blocks[b]
            .body
            .iter()
            .filter(|&&id| matches!(m.insts[id as usize].op, Op::Cmp(..)))
            .count()
    };

    let (mut baseline, b_base, _) = build();
    baseline.optimise(DEAD);
    let base_cmps = cmp_count(&baseline, b_base);
    let base_insts = baseline.blocks[b_base].body.len();
    let base_bytes = baseline.write().len();

    let (mut optimized, b_opt, kept) = build();
    optimized.optimise(REUSE | DEAD);
    let opt_cmps = cmp_count(&optimized, b_opt);
    let opt_insts = optimized.blocks[b_opt].body.len();
    let opt_bytes = optimized.write().len();

    assert_eq!(base_cmps, 8);
    assert_eq!(opt_cmps, 4, "all 4 reversed live compare pairs must deduplicate");
    assert_eq!(
        opt_insts,
        base_insts - 4,
        "deduplicating 4 live reversed compares must remove 4 instructions"
    );
    assert!(
        opt_bytes < base_bytes,
        "deduplicated bitcode ({opt_bytes} B) must be smaller than baseline ({base_bytes} B)"
    );

    let select_conds: Vec<V> = optimized.blocks[b_opt]
        .body
        .iter()
        .filter_map(|&id| match optimized.insts[id as usize].op {
            Op::Select(c, _, _) => Some(c),
            _ => None,
        })
        .collect();
    let expected: Vec<V> = kept.into_iter().flat_map(|c| [c, c]).collect();
    assert_eq!(select_conds, expected);
}

#[test]
fn hoist_lifts_sibling_handles_to_their_dominator_and_keeps_the_rest() {
    let Diamond {
        k: Kit {
            mut m,
            b: entry,
            writes,
            ..
        },
        x,
        y,
        then,
        other,
    } = diamond();
    let h = heap_fns(&mut m);
    let (row0, row1, row2, off) = (m.i32(0), m.i32(1), m.i32(2), m.i32(4));
    let slot = m.i32(0);

    // The same uniform handle in both branches: one, in `entry`.
    let [r1, sum1, idx1, h1, a1] = heap_handle(&mut m, &h, then, row0, writes);
    let [r2, sum2, idx2, h2, a2] = heap_handle(&mut m, &h, other, row0, writes);
    // Handles of different rows: one of each, so each stays.
    let [r_one, .., h_one, _] = heap_handle(&mut m, &h, then, row1, writes);
    let [r_two, .., h_two, _] = heap_handle(&mut m, &h, other, row2, writes);
    // A non-uniform handle of the same index stays.
    let h_nu = m.call(then, h.heap, vec![h.op_heap, idx1, h.no, h.yes]);
    m.call(then, writes, vec![h_nu, off]);
    // A constant buffer row at a dynamic index, and a division (it
    // can trap on a divisor the branch excluded), stay in both.
    let mut stays = Vec::new();
    for b in [then, other] {
        let dyn_row = m.call(b, h.cb, vec![h.op_cb, slot, x]);
        let h_dyn = m.call(b, h.heap, vec![h.op_heap, dyn_row, h.no, h.no]);
        m.call(b, writes, vec![h_dyn, off]);
        let q = m.bin(b, Bin::UDiv, x, y);
        let h_div = m.call(b, h.heap, vec![h.op_heap, q, h.no, h.no]);
        m.call(b, writes, vec![h_div, off]);
        stays.extend([(dyn_row, b), (h_dyn, b), (q, b), (h_div, b)]);
    }

    let before = written(&m);
    m.optimise(HOIST | REUSE | DEAD);
    let shared = stores(&m, then)[0][0];
    assert_eq!(shared, stores(&m, other)[0][0], "both branches store one handle");
    assert!(shared == a1 || shared == a2);
    for v in [r1, sum1, idx1, h1, a1, r2, sum2, idx2, h2, a2] {
        assert!(home(&m, v).is_none_or(|b| b == entry), "{v:?} must leave the branch");
    }
    assert_eq!(home(&m, shared), Some(entry));
    assert_eq!(home(&m, r_one), Some(entry));
    assert_eq!(home(&m, h_one), Some(then));
    assert_eq!(home(&m, r_two), Some(entry));
    assert_eq!(home(&m, h_two), Some(other));
    assert_eq!(home(&m, h_nu), Some(then));
    for (v, b) in stays {
        assert_eq!(home(&m, v), Some(b), "{v:?} must stay in its branch");
    }
    // The second copy of the row read, sum, clamp, handle, annotation.
    assert_eq!(written(&m), before - 5);
    m.write();
}

#[test]
fn hoist_lifts_loop_invariant_handles_and_keeps_varying_ones() {
    let mut k = kit();
    let (head, count) = counted(&mut k.m, k.b);
    let h = heap_fns(&mut k.m);
    let (row, off) = (k.m.i32(4), k.m.i32(4));
    // Made from a constant buffer row alone: out of the loop.
    let chain = heap_handle(&mut k.m, &h, head, row, k.writes);
    // Indexed by the loop's counter: stays.
    let h_count = k.m.call(head, h.heap, vec![h.op_heap, count, h.no, h.no]);
    k.m.call(head, k.writes, vec![h_count, off]);
    // Indexed by a buffer read after a store in the loop: stays (the
    // read is not moved over the store, nor out of the loop).
    k.m.call(head, k.writes, vec![off, off]);
    let read = k.m.call(head, k.reads, vec![off, off]);
    let h_read = k.m.call(head, h.heap, vec![h.op_heap, read, h.no, h.no]);
    k.m.call(head, k.writes, vec![h_read, off]);
    // A shift by an amount not known to be below the width: stays.
    let shifted = k.m.bin(head, Bin::Shl, chain[1], count);
    let h_shift = k.m.call(head, h.heap, vec![h.op_heap, shifted, h.no, h.no]);
    k.m.call(head, k.writes, vec![h_shift, off]);

    k.m.optimise(HOIST);
    for v in chain {
        assert_eq!(home(&k.m, v), Some(k.b), "{v:?} must leave the loop");
    }
    for v in [h_count, read, h_read, shifted, h_shift] {
        assert_eq!(home(&k.m, v), Some(head), "{v:?} must stay in the loop");
    }
    k.m.write();
}

#[test]
fn hoist_keeps_handles_whose_index_a_branch_makes() {
    let Diamond {
        k: Kit {
            mut m, reads, writes, ..
        },
        x,
        y,
        then,
        other,
    } = diamond();
    let h = heap_fns(&mut m);
    let (row, off) = (m.i32(3), m.i32(4));
    // One copy below one branch: no loop to leave, no copy to share.
    let single = heap_handle(&mut m, &h, then, row, writes);
    let mut stays = Vec::new();
    for b in [then, other] {
        // A buffer read after a store in each branch: alike, but two
        // values, each made below its branch.
        m.call(b, writes, vec![off, off]);
        let read = m.call(b, reads, vec![off, off]);
        let h_read = m.call(b, h.heap, vec![h.op_heap, read, h.no, h.no]);
        m.call(b, writes, vec![h_read, off]);
        // A select (a guarded register write) in each branch.
        let c = m.cmp(b, pred::IULT, x, y);
        let sel = m.select(b, c, x, y);
        let h_sel = m.call(b, h.heap, vec![h.op_heap, sel, h.no, h.no]);
        m.call(b, writes, vec![h_sel, off]);
        stays.extend([(read, b), (h_read, b), (sel, b), (h_sel, b)]);
    }

    m.optimise(HOIST | REUSE | DEAD);
    assert_eq!(home(&m, single[0]), Some(0));
    for v in single.into_iter().skip(1) {
        assert_eq!(home(&m, v), Some(then), "{v:?} must stay in its branch");
    }
    for (v, b) in stays {
        assert_eq!(home(&m, v), Some(b), "{v:?} must stay in its branch");
    }
    m.write();
}

#[test]
fn hoist_keeps_cbv_load_below_a_loop_entry_guard() {
    let Kit { mut m, b: entry, reads, writes } = kit();
    let h = heap_fns(&mut m);
    let zero = m.i32(0);
    let x = m.call(entry, reads, vec![zero, zero]);
    let cbv = m.call(entry, h.heap, vec![h.op_heap, x, h.no, h.no]);
    let (header, body, exit) = (m.new_block(), m.new_block(), m.new_block());
    m.terminate(entry, Term::Br(header));
    let condition = m.cmp(header, pred::IULT, x, zero);
    m.terminate(header, Term::CondBr(condition, body, exit));
    let row = m.call(body, h.cb, vec![h.op_cb, cbv, zero]);
    let derived = m.call(body, h.heap, vec![h.op_heap, row, h.no, h.no]);
    m.call(body, writes, vec![derived, zero]);
    m.terminate(body, Term::Br(header));
    m.terminate(exit, Term::Ret);

    m.optimise(ALL);
    assert_eq!(home(&m, row), Some(body), "CBV access must remain below its entry guard");
    assert_eq!(home(&m, derived), Some(body));
    m.write();
}

#[test]
fn hoist_bounds_shared_index_signatures_across_handles() {
    let Diamond { k: Kit { mut m, .. }, x, then, .. } = diamond();
    let h = heap_fns(&mut m);
    let mut index = x;
    let mut handles = Vec::new();
    for _ in 0..48 {
        index = m.bin(then, Bin::Add, index, index);
        let V::Inst(handle) = m.call(then, h.heap, vec![h.op_heap, index, h.no, h.no]) else {
            panic!("expected a handle instruction");
        };
        handles.push(handle);
    }
    let mut memo = vec![None; m.insts.len()];
    let mut skipped = 0;
    for handle in handles {
        if let Some(sig) = m.inst_handle_sig(handle, 16, &mut memo) {
            assert!(sig.nodes() <= 256, "shared index expanded beyond the signature budget");
        } else {
            skipped += 1;
        }
    }
    assert!(skipped > 0, "oversized index signatures must be skipped");
}

#[test]
fn hoist_is_bit_128_and_127_runs_every_other_pass() {
    assert_eq!(HOIST, 128);
    assert_eq!((DEAD | FOLD | REUSE | FACTS | LOADS | FIRST | FIXED) & HOIST, 0);
    assert_eq!(MODULE & HOIST, HOIST);
    assert_eq!(DEFAULT, 127);
    assert_eq!(ALL, 1023);
    assert_eq!(crate::emit::parse_shader_opt(None), DEFAULT);
    assert_eq!(crate::emit::parse_shader_opt(Some("invalid")), DEFAULT);
    assert_eq!(crate::emit::parse_shader_opt(Some("127")), DEFAULT);
    assert_eq!(crate::emit::parse_shader_opt(Some("0x80")), HOIST);

    // The module `Shader::finish` optimises, by `VSECO_SHADER_OPT`.
    let build = || {
        let mut k = kit();
        let (head, _) = counted(&mut k.m, k.b);
        let h = heap_fns(&mut k.m);
        let row = k.m.i32(4);
        let chain = heap_handle(&mut k.m, &h, head, row, k.writes);
        (k, head, chain)
    };
    let (mut k, head, chain) = build();
    k.m.optimise(crate::emit::parse_shader_opt(Some("127")) & MODULE);
    assert_eq!(home(&k.m, chain[0]), Some(k.b));
    for v in chain.into_iter().skip(1) {
        assert_eq!(home(&k.m, v), Some(head), "{v:?} must stay with 127");
    }
    let without = k.m.write();

    let (mut k, _, chain) = build();
    k.m.optimise(crate::emit::parse_shader_opt(Some("255")) & MODULE);
    for v in chain {
        assert_eq!(home(&k.m, v), Some(k.b), "{v:?} must leave the loop when explicitly enabled");
    }
    assert_ne!(k.m.write(), without);
}

fn select_operands(m: &Module, v: V) -> Option<(V, V, V)> {
    let V::Inst(i) = v else { return None };
    match m.insts.get(i as usize)?.op {
        Op::Select(c, t, f) => Some((c, t, f)),
        _ => None,
    }
}

#[test]
fn guarded_demand_unwraps_chains_conjunctions_and_bitcast_selects() {
    let Kit {
        mut m,
        b,
        reads,
        writes,
    } = kit();
    let (i32t, f32t) = (m.int(32), m.float());
    let (z, k1, k2, k3, k4, k5, k6, k7) = (
        m.i32(0),
        m.i32(1),
        m.i32(2),
        m.i32(3),
        m.i32(4),
        m.i32(5),
        m.i32(6),
        m.i32(7),
    );
    let r0 = m.call(b, reads, vec![z, k1]);
    let r1 = m.call(b, reads, vec![z, k2]);
    let r2 = m.call(b, reads, vec![z, k3]);
    let old1 = m.call(b, reads, vec![z, k4]);
    let old2 = m.call(b, reads, vec![z, k5]);
    let x1 = m.call(b, reads, vec![z, k6]);
    let x2 = m.call(b, reads, vec![z, k7]);

    let c0 = m.cmp(b, pred::NE, r0, z);
    let c1 = m.cmp(b, pred::NE, r1, z);
    let c2 = m.cmp(b, pred::NE, r2, z);
    let vcc = m.cmp(b, pred::IUGT, x1, x2);
    let g1 = m.bin(b, Bin::And, c0, c1);
    let g2_tail = m.bin(b, Bin::And, c1, c2);
    let g2 = m.bin(b, Bin::And, c0, g2_tail);

    let f1 = m.cast(b, Cast::Bitcast, x1, f32t);
    let f2 = m.cast(b, Cast::Bitcast, x2, f32t);
    let f1_i = m.cast(b, Cast::Bitcast, f1, i32t);
    let s1 = m.select(b, g1, f1_i, old1);

    let s1_f = m.cast(b, Cast::Bitcast, s1, f32t);
    let sum = m.bin(b, Bin::Add, s1_f, f2);
    let sum_i = m.cast(b, Cast::Bitcast, sum, i32t);
    let prod = m.bin(b, Bin::Mul, sum, f2);
    let prod_i = m.cast(b, Cast::Bitcast, prod, i32t);
    let out_branch = m.select(b, vcc, prod_i, sum_i);
    let out = m.select(b, g2, out_branch, old2);

    m.call(b, writes, vec![out, z]);
    m.terminate(b, Term::Ret);

    m.optimise(GUARDED | FOLD | REUSE | DEAD);
    let selects: Vec<_> = m.blocks[b]
        .body
        .iter()
        .filter(|&&i| matches!(m.insts[i as usize].op, Op::Select(..)))
        .copied()
        .collect();
    assert_eq!(selects.len(), 2, "expected 2 selects, got {}", selects.len());
    m.write();
}

#[test]
fn guard_facts_keep_true_arm_guard_after_false_arm_use() {
    let Kit {
        mut m,
        b,
        reads,
        writes,
    } = kit();
    let (z, k1, k2, k3, k4, k5, k6, k7) = (
        m.i32(0),
        m.i32(1),
        m.i32(2),
        m.i32(3),
        m.i32(4),
        m.i32(5),
        m.i32(6),
        m.i32(7),
    );
    let r0 = m.call(b, reads, vec![z, k1]);
    let r1 = m.call(b, reads, vec![z, k2]);
    let a = m.call(b, reads, vec![z, k3]);
    let oa = m.call(b, reads, vec![z, k4]);
    let old = m.call(b, reads, vec![z, k5]);
    let y = m.call(b, reads, vec![z, k6]);
    let g0 = m.cmp(b, pred::NE, r0, z);
    let g1 = m.cmp(b, pred::NE, r1, z);
    let inner = m.select(b, g0, a, oa);
    let x = m.bin(b, Bin::Add, inner, k7);
    let s0 = m.select(b, g0, x, old);
    let s1 = m.select(b, g1, y, s0);
    m.call(b, writes, vec![s0, z]);
    m.call(b, writes, vec![s1, k1]);
    m.terminate(b, Term::Ret);
    m.optimise(GUARDED | FOLD | REUSE | DEAD);
    m.write();
    let selects = m.blocks[b]
        .body
        .iter()
        .filter(|&&i| matches!(m.insts[i as usize].op, Op::Select(..)))
        .count();
    assert_eq!(selects, 2, "monotone demand must unwrap inner select, leaving 2");
    assert!(select_operands(&m, inner).is_some());
}

#[test]
fn guarded_demand_negative_controls_preserve_traps_lanes_reads_derivatives_and_narrowed_false_arm() {
    let Kit {
        mut m,
        b,
        reads,
        writes,
    } = kit();
    let (i32t, f32t) = (m.int(32), m.float());
    let fty = m.func_ty(i32t, vec![i32t, i32t]);
    m.ptr(fty);
    let wave_sum = m.function("dx.op.waveActiveAllOp.i32", fty, Some(Attr::NoUnwind), false);
    let unary_fty = m.func_ty(f32t, vec![i32t, f32t]);
    m.ptr(unary_fty);
    let unary_f32 = m.function("dx.op.unary.f32", unary_fty, Some(Attr::ReadNone), false);

    let (z, k1, k2, k3, k4) = (m.i32(0), m.i32(1), m.i32(2), m.i32(3), m.i32(4));
    let r0 = m.call(b, reads, vec![z, k1]);
    let r1 = m.call(b, reads, vec![z, k2]);
    let d = m.call(b, reads, vec![z, k3]);
    let old = m.call(b, reads, vec![z, k4]);
    let g1 = m.cmp(b, pred::NE, r0, z);
    let c2 = m.cmp(b, pred::NE, r1, z);
    let g2 = m.bin(b, Bin::And, g1, c2);

    // 1. Trapping integer UDiv: must NOT unwrap guarded divisor.
    let safe_div = m.select(b, g1, d, k1);
    let q = m.bin(b, Bin::UDiv, r1, safe_div);
    let out_div = m.select(b, g1, q, old);

    // 2. Cross-lane wave op: must NOT unwrap operand under `g1`.
    let lane_in = m.select(b, g1, d, z);
    let wsum = m.call(b, wave_sum, vec![k1, lane_in]);
    let out_wave = m.select(b, g1, wsum, old);

    // 3. Memory read (`Effect::Reads`): must NOT unwrap address/index under `g1`.
    let safe_idx = m.select(b, g1, d, k2);
    let loaded = m.call(b, reads, vec![safe_idx, k1]);
    let out_load = m.select(b, g1, loaded, old);

    // 4. False arm of narrowed guard `g2 = g1 & c2`: `g2 == false` does NOT
    //    imply `g1 == false`.
    let outer_g1 = m.select(b, g1, d, old);
    let out_narrow_f = m.select(b, g2, r1, outer_g1);

    // 5. Screen derivatives (`dx.op.unary.f32` opcodes 83..=86): read neighbor
    //    quad lanes and must NOT unwrap guarded operands, whereas pure per-lane
    //    `FAbs` (opcode 6) MUST unwrap.
    let zero_f = m.f32(0.0f32.to_bits());
    let d_f = m.cast(b, Cast::Bitcast, d, f32t);
    let mut deriv_sum = zero_f;
    let mut deriv_calls = Vec::new();
    for (idx, op_deriv) in [83u32, 84, 85, 86].into_iter().enumerate() {
        let op_k = m.i32(op_deriv);
        let old_slot = m.i32(10 + idx as u32);
        let old_read = m.call(b, reads, vec![z, old_slot]);
        let old_f = m.cast(b, Cast::Bitcast, old_read, f32t);
        let guarded_f = m.select(b, g1, d_f, old_f);
        let dv = m.call(b, unary_f32, vec![op_k, guarded_f]);
        deriv_calls.push(dv);
        deriv_sum = m.bin(b, Bin::Add, deriv_sum, dv);
    }
    let deriv_i = m.cast(b, Cast::Bitcast, deriv_sum, i32t);
    let out_deriv = m.select(b, g1, deriv_i, old);

    let fabs_k = m.i32(6);
    let k14 = m.i32(14);
    let fabs_old_i = m.call(b, reads, vec![z, k14]);
    let fabs_old = m.cast(b, Cast::Bitcast, fabs_old_i, f32t);
    let fabs_in = m.select(b, g1, d_f, fabs_old);
    let fabs_v = m.call(b, unary_f32, vec![fabs_k, fabs_in]);
    let fabs_i = m.cast(b, Cast::Bitcast, fabs_v, i32t);
    let out_fabs = m.select(b, g1, fabs_i, old);

    let s1 = m.bin(b, Bin::Add, out_div, out_wave);
    let s2 = m.bin(b, Bin::Add, out_load, out_narrow_f);
    let s3 = m.bin(b, Bin::Add, out_deriv, out_fabs);
    let s12 = m.bin(b, Bin::Add, s1, s2);
    let total = m.bin(b, Bin::Add, s12, s3);
    m.call(b, writes, vec![total, z]);
    m.terminate(b, Term::Ret);

    m.optimise(GUARDED | FOLD | REUSE | DEAD);
    let selects = m.blocks[b]
        .body
        .iter()
        .filter(|&&i| matches!(m.insts[i as usize].op, Op::Select(..)))
        .count();
    assert_eq!(
        selects, 14,
        "8 baseline + 4 derivative-guarded selects + out_deriv + out_fabs (14) must remain while fabs_in unwraps"
    );
    for dv in deriv_calls {
        let V::Inst(call_id) = dv else { unreachable!() };
        let Op::Call(_, args) = &m.insts[call_id as usize].op else {
            panic!()
        };
        assert!(
            select_operands(&m, args[1]).is_some(),
            "derivative call {dv:?} must keep its guarded Select operand"
        );
    }
    let V::Inst(fabs_call_id) = fabs_v else { unreachable!() };
    let Op::Call(_, fabs_args) = &m.insts[fabs_call_id as usize].op else {
        panic!()
    };
    assert_eq!(fabs_args[1], d_f, "pure per-lane unary opcode 6 (FAbs) must unwrap to d_f");
    m.write();
}

#[test]
fn guarded_demand_crossing_max_set_stays_sound_and_conservative() {
    for true_arm in [true, false] {
        let Kit {
            mut m,
            b,
            reads,
            writes,
        } = kit();
        let z = m.i32(0);
        let preds: Vec<V> = (1..=10)
            .map(|k| {
                let kk = m.i32(k);
                let r = m.call(b, reads, vec![z, kk]);
                m.cmp(b, pred::NE, r, z)
            })
            .collect();
        let (k20, k21, k22, k23) = (m.i32(20), m.i32(21), m.i32(22), m.i32(23));
        let a_hi = m.call(b, reads, vec![z, k20]);
        let b_hi = m.call(b, reads, vec![z, k21]);
        let c_hi = m.call(b, reads, vec![z, k22]);
        let d_hi = m.call(b, reads, vec![z, k23]);
        let olds: Vec<V> = (30..40)
            .map(|k| {
                let kk = m.i32(k);
                m.call(b, reads, vec![z, kk])
            })
            .collect();

        // `preds[0]` fits within `MAX_SET = 8`; `preds[9]` overflows it and must
        // be conservatively dropped rather than folded unsoundly.
        let inner_kept = if true_arm {
            m.select(b, preds[0], a_hi, b_hi)
        } else {
            m.select(b, preds[0], b_hi, a_hi)
        };
        let inner_overflow = if true_arm {
            m.select(b, preds[9], c_hi, d_hi)
        } else {
            m.select(b, preds[9], d_hi, c_hi)
        };
        let leaf = m.bin(b, Bin::Add, inner_kept, inner_overflow);

        let mut cur = leaf;
        for i in (0..10).rev() {
            cur = if true_arm {
                m.select(b, preds[i], cur, olds[i])
            } else {
                m.select(b, preds[i], olds[i], cur)
            };
        }
        m.call(b, writes, vec![cur, z]);
        m.terminate(b, Term::Ret);

        m.optimise(GUARDED | FOLD | REUSE | DEAD);
        let selects: Vec<V> = m.blocks[b]
            .body
            .iter()
            .filter(|&&i| matches!(m.insts[i as usize].op, Op::Select(..)))
            .map(|&i| V::Inst(i))
            .collect();
        assert_eq!(
            selects.len(),
            11,
            "true_arm={true_arm}: 10 outer selects + saturated inner_overflow must remain"
        );
        assert!(
            !selects.contains(&inner_kept),
            "true_arm={true_arm}: predicate within MAX_SET=8 must still unwrap"
        );
        assert!(
            selects.contains(&inner_overflow),
            "true_arm={true_arm}: predicate past MAX_SET=8 must stay conservatively guarded"
        );
        let V::Inst(leaf_id) = leaf else { panic!("leaf must be inst") };
        assert!(
            matches!(
                m.insts[leaf_id as usize].op,
                Op::Bin(Bin::Add, x, y) if x == a_hi && y == inner_overflow
            ),
            "true_arm={true_arm}: unwrapped arm must keep a_hi and preserve inner_overflow"
        );
        m.write();
    }
}

#[test]
fn guarded_demand_multiblock_phi_overflow_stays_sound() {
    struct Probes {
        phi1: V,
        unwrapped: [V; 8],
        overflow_kept: [V; 8],
        required_kept: [V; 6],
        over_t8_else: V,
    }

    fn eval_module(m: &Module, slots: &FxHashMap<u32, u32>) -> Vec<(u32, u32)> {
        let mut vals = vec![0u32; m.insts.len()];
        let mut outputs = Vec::new();
        let val_of = |vals: &[u32], v: V| -> u32 {
            match v {
                V::Const(c) => match m.consts[c as usize].1 {
                    Const::Int(k) => k as u32,
                    _ => panic!("unexpected non-int constant"),
                },
                V::Inst(i) => vals[i as usize],
                _ => panic!("unexpected value kind"),
            }
        };
        let (mut prev, mut cur) = (usize::MAX, 0usize);
        for _ in 0..64 {
            let mut phi_updates = Vec::with_capacity(m.blocks[cur].phis.len());
            for &p in &m.blocks[cur].phis {
                let Op::Phi(ref inc) = m.insts[p as usize].op else {
                    panic!("expected phi");
                };
                let &(v, _) = inc
                    .iter()
                    .find(|&&(_, from)| from == prev)
                    .expect("missing incoming phi edge");
                phi_updates.push((p, val_of(&vals, v)));
            }
            for (p, v) in phi_updates {
                vals[p as usize] = v;
            }
            for &i in &m.blocks[cur].body {
                vals[i as usize] = match &m.insts[i as usize].op {
                    Op::Call(f, args) => match m.funcs[*f as usize].name.as_str() {
                        "dx.op.bufferLoad.i32" => {
                            let slot = val_of(&vals, args[1]);
                            slots.get(&slot).copied().unwrap_or(0)
                        }
                        "dx.op.bufferStore.i32" => {
                            outputs.push((val_of(&vals, args[0]), val_of(&vals, args[1])));
                            0
                        }
                        other => panic!("unexpected call {other}"),
                    },
                    Op::Cmp(p, a, b) => {
                        let (va, vb) = (val_of(&vals, *a), val_of(&vals, *b));
                        match *p {
                            pred::EQ => u32::from(va == vb),
                            pred::NE => u32::from(va != vb),
                            _ => panic!("unexpected cmp {p}"),
                        }
                    }
                    Op::Bin(op, a, b) => {
                        let (va, vb) = (val_of(&vals, *a), val_of(&vals, *b));
                        let raw = match op {
                            Bin::Add => va.wrapping_add(vb),
                            Bin::Xor => va ^ vb,
                            Bin::And => va & vb,
                            Bin::Or => va | vb,
                            _ => panic!("unexpected bin {op:?}"),
                        };
                        if matches!(m.types[m.insts[i as usize].ty.0 as usize], TypeDef::Int(1))
                        {
                            raw & 1
                        } else {
                            raw
                        }
                    }
                    Op::Select(c, t, f) => {
                        if (val_of(&vals, *c) & 1) != 0 {
                            val_of(&vals, *t)
                        } else {
                            val_of(&vals, *f)
                        }
                    }
                    other => panic!("unexpected op {other:?}"),
                };
            }
            match m.blocks[cur].term.expect("missing block terminator") {
                Term::Ret => return outputs,
                Term::Br(dst) => {
                    prev = cur;
                    cur = dst;
                }
                Term::CondBr(c, t, f) => {
                    let dst = if (val_of(&vals, c) & 1) != 0 { t } else { f };
                    prev = cur;
                    cur = dst;
                }
            }
        }
        panic!("evaluation exceeded step bound");
    }

    let build = || -> (Module, Probes) {
        let Kit {
            mut m,
            b: entry,
            reads,
            writes,
        } = kit();
        let i32t = m.int(32);
        let z = m.i32(0);
        let k1 = m.i32(1);

        let load_slot = |m: &mut Module, blk: usize, slot: u32| -> V {
            let s = m.i32(slot);
            m.call(blk, reads, vec![z, s])
        };
        let load_pred = |m: &mut Module, blk: usize, slot: u32| -> V {
            let v = load_slot(m, blk, slot);
            m.cmp(blk, pred::NE, v, z)
        };

        let br0 = load_pred(&mut m, entry, 1);
        let br1 = load_pred(&mut m, entry, 2);
        let br2 = load_pred(&mut m, entry, 3);
        let t: Vec<V> = (0..11).map(|i| load_pred(&mut m, entry, 10 + i)).collect();
        let f: Vec<V> = (0..11).map(|i| load_pred(&mut m, entry, 30 + i)).collect();
        let t_only_then = load_pred(&mut m, entry, 50);
        let t_only_else = load_pred(&mut m, entry, 51);
        let f_only_then = load_pred(&mut m, entry, 52);
        let f_only_else = load_pred(&mut m, entry, 53);
        let t_req = load_pred(&mut m, entry, 54);
        let f_req = load_pred(&mut m, entry, 55);

        let arms: Vec<(V, V)> = (0..22)
            .map(|i| {
                let a = load_slot(&mut m, entry, 60 + 2 * i);
                let b = load_slot(&mut m, entry, 61 + 2 * i);
                (a, b)
            })
            .collect();
        let tag_b2_then = load_slot(&mut m, entry, 110);
        let tag_b2_else = load_slot(&mut m, entry, 111);
        let tag_b3_then = load_slot(&mut m, entry, 112);
        let tag_b3_else = load_slot(&mut m, entry, 113);
        let base_fb = load_slot(&mut m, entry, 114);
        let mut fb_seq = 0u32;
        let mut next_fb = |m: &mut Module| -> V {
            fb_seq += 1;
            let c = m.i32(fb_seq);
            m.bin(entry, Bin::Add, base_fb, c)
        };

        let b1_then = m.new_block();
        let b1_else = m.new_block();
        let join1 = m.new_block();
        let b2_then = m.new_block();
        let b2_else = m.new_block();
        let join2 = m.new_block();
        let b3_then = m.new_block();
        let b3_else = m.new_block();
        let exit = m.new_block();
        m.terminate(entry, Term::CondBr(br0, b1_then, b1_else));

        // Diamond 1 (`b1_then` / `b1_else` -> `join1`):
        // `t[0..=6]` and `f[0..=6]` fit within `MAX_SET = 8` on every path through
        // `phi3 -> phi2 -> phi1` and unwrap. `t[7..=10]` and `f[7..=10]` overflow
        // `MAX_SET = 8` (directly in `b3` or via DFS Visit-1 saturation before `phi2`
        // shrinks from 8 to 7) and stay conservatively guarded.
        let kept_t0_then = m.select(b1_then, t[0], arms[0].0, arms[0].1);
        let kept_t4_then = m.select(b1_then, t[4], arms[20].0, arms[20].1);
        let kept_f0_then = m.select(b1_then, f[0], arms[2].1, arms[2].0);
        let kept_f4_then = m.select(b1_then, f[4], arms[21].1, arms[21].0);
        let over_t7_then = m.select(b1_then, t[7], arms[4].0, arms[4].1);
        let over_t9_then = m.select(b1_then, t[9], arms[1].0, arms[1].1);
        let over_t10_then = m.select(b1_then, t[10], arms[5].0, arms[5].1);
        let over_f7_then = m.select(b1_then, f[7], arms[6].1, arms[6].0);
        let over_f9_then = m.select(b1_then, f[9], arms[3].1, arms[3].0);
        let over_f10_then = m.select(b1_then, f[10], arms[7].1, arms[7].0);
        let req_path_t = m.select(b1_then, t_only_then, arms[8].0, arms[8].1);
        let req_path_f = m.select(b1_then, f_only_then, arms[9].1, arms[9].0);
        let v1_then = [
            kept_t0_then,
            kept_t4_then,
            kept_f0_then,
            kept_f4_then,
            over_t7_then,
            over_t9_then,
            over_t10_then,
            over_f7_then,
            over_f9_then,
            over_f10_then,
            req_path_t,
            req_path_f,
        ]
        .into_iter()
        .reduce(|acc, x| m.bin(b1_then, Bin::Add, acc, x))
        .unwrap();

        // `phi_shared` merges a saturated 8-guard consumer (`b3_then`) with a narrow
        // 3-guard consumer (`exit`), so `t[5]` / `f[5]` must stay guarded.
        let sh_kept_t0 = m.select(b1_then, t[0], arms[16].0, arms[16].1);
        let sh_kept_f0 = m.select(b1_then, f[0], arms[17].1, arms[17].0);
        let sh_req_t5 = m.select(b1_then, t[5], arms[18].0, arms[18].1);
        let sh_req_f5 = m.select(b1_then, f[5], arms[19].1, arms[19].0);
        let sh_then = [sh_kept_t0, sh_kept_f0, sh_req_t5, sh_req_f5]
            .into_iter()
            .reduce(|acc, x| m.bin(b1_then, Bin::Add, acc, x))
            .unwrap();
        m.terminate(b1_then, Term::Br(join1));

        // Direct select chain on `b1_else` incoming edge exercises PHI-operand rewriting.
        let req_unheld_t = m.select(b1_else, t_req, arms[10].0, arms[10].1);
        let req_unheld_f = m.select(b1_else, f_req, arms[11].1, arms[11].0);
        let core_else = m.bin(b1_else, Bin::Add, req_unheld_t, req_unheld_f);
        let over_f8_else = m.select(b1_else, f[8], arms[12].1, core_else);
        let over_t8_else = m.select(b1_else, t[8], over_f8_else, arms[13].1);
        let kept_f6_else = m.select(b1_else, f[6], arms[14].1, over_t8_else);
        let kept_t6_else = m.select(b1_else, t[6], kept_f6_else, arms[15].1);
        let sh_else = m.bin(b1_else, Bin::Xor, arms[0].0, arms[19].0);
        m.terminate(b1_else, Term::Br(join1));

        let phi1 = m.phi(join1, i32t);
        m.set_phi(phi1, vec![(v1_then, b1_then), (kept_t6_else, b1_else)]);
        let phi_shared = m.phi(join1, i32t);
        m.set_phi(phi_shared, vec![(sh_then, b1_then), (sh_else, b1_else)]);
        m.terminate(join1, Term::CondBr(br1, b2_then, b2_else));

        let mut wrap_guards =
            |m: &mut Module, blk: usize, inner: V, t_gs: &[V], f_gs: &[V]| -> V {
                let mut cur = inner;
                for &fg in f_gs.iter().rev() {
                    let fb = next_fb(m);
                    cur = m.select(blk, fg, fb, cur);
                }
                for &tg in t_gs.iter().rev() {
                    let fb = next_fb(m);
                    cur = m.select(blk, tg, cur, fb);
                }
                cur
            };

        // Diamond 2 (`b2_then` / `b2_else` -> `join2`): refills slot 8 with `t[9]` / `f[9]`
        // and overflows again on `t[10]` / `f[10]`.
        let s2_then_in = m.bin(b2_then, Bin::Add, phi1, tag_b2_then);
        let s2_then = wrap_guards(&mut m, b2_then, s2_then_in, &[t[9], t[10]], &[f[9], f[10]]);
        m.terminate(b2_then, Term::Br(join2));

        let s2_else_in = m.bin(b2_else, Bin::Xor, phi1, tag_b2_else);
        let s2_else = wrap_guards(&mut m, b2_else, s2_else_in, &[t[9], t[10]], &[f[9], f[10]]);
        m.terminate(b2_else, Term::Br(join2));

        let phi2 = m.phi(join2, i32t);
        m.set_phi(phi2, vec![(s2_then, b2_then), (s2_else, b2_else)]);
        m.terminate(join2, Term::CondBr(br2, b3_then, b3_else));

        // Diamond 3 (`b3_then` / `b3_else` -> `exit`): each arm saturates `MAX_SET = 8`
        // with 4 exit guards + 4 arm guards, dropping `t[7..=8]` and `f[7..=8]`, before
        // `phi2` intersects away `t_only_*` / `f_only_*` down to 7 shared guards.
        let b3_then_sum = m.bin(b3_then, Bin::Add, phi2, phi_shared);
        let b3_then_in = m.bin(b3_then, Bin::Add, b3_then_sum, tag_b3_then);
        let s3_then = wrap_guards(
            &mut m,
            b3_then,
            b3_then_in,
            &[t[4], t[5], t[6], t_only_then, t[7], t[8]],
            &[f[4], f[5], f[6], f_only_then, f[7], f[8]],
        );
        m.terminate(b3_then, Term::Br(exit));

        let b3_else_in = m.bin(b3_else, Bin::Xor, phi2, tag_b3_else);
        let s3_else = wrap_guards(
            &mut m,
            b3_else,
            b3_else_in,
            &[t[4], t[5], t[6], t_only_else, t[7], t[8]],
            &[f[4], f[5], f[6], f_only_else, f[7], f[8]],
        );
        m.terminate(b3_else, Term::Br(exit));

        let phi3 = m.phi(exit, i32t);
        m.set_phi(phi3, vec![(s3_then, b3_then), (s3_else, b3_else)]);
        let out_main = wrap_guards(&mut m, exit, phi3, &t[0..4], &f[0..4]);
        m.call(exit, writes, vec![out_main, z]);

        let narrow_hop = m.bin(exit, Bin::Add, phi_shared, tag_b2_then);
        let out_narrow = wrap_guards(&mut m, exit, narrow_hop, &t[0..3], &f[0..3]);
        m.call(exit, writes, vec![out_narrow, k1]);
        m.terminate(exit, Term::Ret);

        let probes = Probes {
            phi1,
            unwrapped: [
                kept_t0_then,
                kept_t4_then,
                kept_f0_then,
                kept_f4_then,
                kept_t6_else,
                kept_f6_else,
                sh_kept_t0,
                sh_kept_f0,
            ],
            overflow_kept: [
                over_t7_then,
                over_t9_then,
                over_t10_then,
                over_f7_then,
                over_f9_then,
                over_f10_then,
                over_t8_else,
                over_f8_else,
            ],
            required_kept: [
                req_path_t,
                req_path_f,
                req_unheld_t,
                req_unheld_f,
                sh_req_t5,
                sh_req_f5,
            ],
            over_t8_else,
        };
        (m, probes)
    };

    let (m_ref, _) = build();
    m_ref.write();

    for passes in [GUARDED | FOLD | REUSE | DEAD, ALL] {
        let (mut m_opt, probes) = build();
        m_opt.optimise(passes);
        m_opt.write();

        assert_eq!(
            m_opt.reached().iter().filter(|&&r| r).count(),
            10,
            "passes={passes}: all 10 multi-diamond blocks must remain reachable"
        );
        let live_selects: Vec<V> = m_opt
            .blocks
            .iter()
            .flat_map(|blk| &blk.body)
            .filter(|&&i| matches!(m_opt.insts[i as usize].op, Op::Select(..)))
            .map(|&i| V::Inst(i))
            .collect();

        for v in probes.unwrapped {
            assert!(
                !live_selects.contains(&v),
                "passes={passes}: within-cap select {v:?} must unwrap across PHIs"
            );
        }
        for v in probes.overflow_kept {
            assert!(
                live_selects.contains(&v),
                "passes={passes}: overflow select {v:?} past MAX_SET=8 must stay guarded"
            );
        }
        for v in probes.required_kept {
            assert!(
                live_selects.contains(&v),
                "passes={passes}: semantically required select {v:?} must never be removed"
            );
        }
        let V::Inst(phi1_id) = probes.phi1 else {
            panic!("phi1 must be inst");
        };
        let Op::Phi(ref phi1_inc) = m_opt.insts[phi1_id as usize].op else {
            panic!("phi1 must remain a phi");
        };
        assert!(
            phi1_inc.iter().any(|&(v, _)| v == probes.over_t8_else),
            "passes={passes}: phi1 else-edge must unwrap within-cap guards and stop at overflow select"
        );

        let base_env = |br_mask: u32| -> FxHashMap<u32, u32> {
            let mut env = FxHashMap::default();
            for bit in 0..3u32 {
                env.insert(1 + bit, (br_mask >> bit) & 1);
            }
            for i in 0..11u32 {
                env.insert(10 + i, 1);
                env.insert(30 + i, 0);
            }
            env.insert(50, 1);
            env.insert(51, 1);
            env.insert(52, 0);
            env.insert(53, 0);
            env.insert(54, 1);
            env.insert(55, 0);
            for slot in 60..=114u32 {
                env.insert(slot, slot.wrapping_mul(0x9E37_79B9) ^ 0xA5A5_5A5A);
            }
            env
        };

        // Verify every required select is observable and preserved across flips.
        for (br_mask, slot, flipped, out_idx) in [
            (0b011u32, 50u32, 0u32, 0usize),
            (0b011, 52, 1, 0),
            (0b010, 54, 0, 0),
            (0b010, 55, 1, 0),
            (0b111, 15, 0, 1),
            (0b111, 35, 1, 1),
        ] {
            let env_base = base_env(br_mask);
            let mut env_flip = env_base.clone();
            env_flip.insert(slot, flipped);
            let ref_base = eval_module(&m_ref, &env_base);
            let ref_flip = eval_module(&m_ref, &env_flip);
            assert_ne!(
                ref_base[out_idx], ref_flip[out_idx],
                "slot {slot} must be semantically observable in output {out_idx}"
            );
            assert_eq!(eval_module(&m_opt, &env_base), ref_base);
            assert_eq!(eval_module(&m_opt, &env_flip), ref_flip);
        }

        // All 8 CFG branch paths and single-predicate perturbations across all 28 predicates.
        let all_pred_slots: Vec<u32> = (10..21).chain(30..41).chain(50..=55).collect();
        for br_mask in 0..8u32 {
            let env = base_env(br_mask);
            assert_eq!(eval_module(&m_opt, &env), eval_module(&m_ref, &env));
            for &slot in &all_pred_slots {
                let mut tweaked = env.clone();
                tweaked.insert(slot, tweaked[&slot] ^ 1);
                assert_eq!(
                    eval_module(&m_opt, &tweaked),
                    eval_module(&m_ref, &tweaked),
                    "passes={passes}, br_mask={br_mask:#b}, flipped slot={slot}"
                );
            }
        }

        // Pseudo-random truth assignments mixing true/false guards and branch paths.
        let mut rng = 0xD1B5_4A32_D192_ED03u64;
        for seed in 0..256u32 {
            let mut env = FxHashMap::default();
            for slot in (1..=3).chain(10..21).chain(30..41).chain(50..=55) {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                env.insert(slot, (rng & 1) as u32);
            }
            for slot in 60..=114u32 {
                rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
                env.insert(slot, (rng >> 32) as u32 ^ seed);
            }
            assert_eq!(
                eval_module(&m_opt, &env),
                eval_module(&m_ref, &env),
                "passes={passes}: mismatch on random assignment {seed}"
            );
        }
    }
}

#[test]
fn guarded_demand_same_block_header_cond_not_used_on_backedge() {
    for use_header_phi in [false, true] {
        let Kit { mut m, b, reads, writes } = kit();
        let i32t = m.int(32);
        let i1t = m.int(1);
        let (z, k1, k2, k3) = (m.i32(0), m.i32(1), m.i32(2), m.i32(3));
        let init_v = m.call(b, reads, vec![z, k1]);
        let a = m.call(b, reads, vec![z, k2]);
        let b_val = m.call(b, reads, vec![z, k3]);
        let init_c = m.cmp(b, pred::NE, init_v, z);

        let head = m.new_block();
        let latch = m.new_block();
        let exit = m.new_block();
        m.terminate(b, Term::Br(head));

        let p = m.phi(head, i32t);
        let step = m.call(head, reads, vec![k1, z]);
        let cmp_c = m.cmp(head, pred::NE, step, z);
        let (c, c_phi) = if use_header_phi {
            let cp = m.phi(head, i1t);
            (cp, Some(cp))
        } else {
            (cmp_c, None)
        };
        m.terminate(head, Term::CondBr(c, latch, exit));

        // Back-edge value guarded by `c` defined in `head` (same block as `p`!):
        // on the back edge `c` comes from the previous iteration relative to `p`'s entry.
        let v = m.select(latch, c, a, b_val);
        let next_c = m.cmp(latch, pred::NE, a, z);
        m.terminate(latch, Term::Br(head));
        m.set_phi(p, vec![(init_v, b), (v, latch)]);
        if let Some(cp) = c_phi {
            m.set_phi(cp, vec![(init_c, b), (next_c, latch)]);
        }

        let out = m.select(exit, c, p, k3);
        m.call(exit, writes, vec![out, z]);
        m.terminate(exit, Term::Ret);

        m.optimise(GUARDED | FOLD | DEAD);
        let Op::Phi(inc) = &m.insts[match p {
            V::Inst(id) => id as usize,
            _ => unreachable!(),
        }]
        .op
        else {
            panic!()
        };
        assert!(
            inc.iter().any(|&(val, from)| from == latch && val == v),
            "use_header_phi={use_header_phi}: same-block header condition must not unwrap back-edge select v"
        );
        assert!(select_operands(&m, v).is_some());
        m.write();
    }
}

#[test]
fn guarded_demand_and_does_not_unwrap_into_poison_cone() {
    for use_shift in [false, true] {
        let Kit { mut m, b, reads, writes } = kit();
        let (i32t, f32t) = (m.int(32), m.float());
        let (z, k1, k2) = (m.i32(0), m.i32(1), m.i32(2));
        let r0 = m.call(b, reads, vec![z, k1]);
        let r1 = m.call(b, reads, vec![z, k2]);
        let g = m.cmp(b, pred::NE, r0, z);

        let rhs = if use_shift {
            let inner = m.select(b, g, r1, z);
            let shifted = m.bin(b, Bin::Shl, k1, inner);
            m.cmp(b, pred::NE, shifted, z)
        } else {
            let xf = m.cast(b, Cast::Bitcast, r1, f32t);
            let zf = m.f32(0.0f32.to_bits());
            let inner = m.select(b, g, xf, zf);
            let conv = m.cast(b, Cast::FpToSi, inner, i32t);
            m.cmp(b, pred::NE, conv, z)
        };
        let cond = m.bin(b, Bin::And, g, rhs);
        let (t_blk, f_blk) = (m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(cond, t_blk, f_blk));
        m.call(t_blk, writes, vec![k1, z]);
        m.terminate(t_blk, Term::Ret);
        m.call(f_blk, writes, vec![z, z]);
        m.terminate(f_blk, Term::Ret);

        m.optimise(GUARDED | FOLD | DEAD);
        let has_select = m.blocks[b]
            .body
            .iter()
            .any(|&i| matches!(m.insts[i as usize].op, Op::Select(..)));
        assert!(
            has_select,
            "use_shift={use_shift}: and(g, rhs) must keep inner select guarding poison-capable op"
        );
        m.write();
    }

    // Direct `and(g, select(g, icmp(fptosi(x), 0), fallback))`: must keep select
    // (uses a dynamic fallback arm so upstream `select(c, t, false) -> and(c, t)`
    // does not rewrite it before `guarded_demand` runs).
    let Kit { mut m, b, reads, writes } = kit();
    let (i32t, f32t) = (m.int(32), m.float());
    let (z, k1, k2, k3) = (m.i32(0), m.i32(1), m.i32(2), m.i32(3));
    let r0 = m.call(b, reads, vec![z, k1]);
    let r1 = m.call(b, reads, vec![z, k2]);
    let r2 = m.call(b, reads, vec![z, k3]);
    let g = m.cmp(b, pred::NE, r0, z);
    let xf = m.cast(b, Cast::Bitcast, r1, f32t);
    let conv = m.cast(b, Cast::FpToSi, xf, i32t);
    let cmp = m.cmp(b, pred::NE, conv, z);
    let fallback = m.cmp(b, pred::NE, r2, z);
    let inner = m.select(b, g, cmp, fallback);
    let cond = m.bin(b, Bin::And, g, inner);
    let (t_blk, f_blk) = (m.new_block(), m.new_block());
    m.terminate(b, Term::CondBr(cond, t_blk, f_blk));
    m.call(t_blk, writes, vec![k1, z]);
    m.terminate(t_blk, Term::Ret);
    m.call(f_blk, writes, vec![z, z]);
    m.terminate(f_blk, Term::Ret);

    m.optimise(GUARDED | FOLD | DEAD);
    assert!(
        m.blocks[b].body.iter().any(|&i| matches!(m.insts[i as usize].op, Op::Select(..))),
        "direct and(g, select(g, icmp(fptosi(x), 0), fallback)) must keep select"
    );
    m.write();
}

#[test]
fn guarded_demand_xor_true_and_or_false_arms() {
    let Kit { mut m, b, reads, writes } = kit();
    let z = m.i32(0);
    let (k1, k2, k3, k4, k5) = (m.i32(1), m.i32(2), m.i32(3), m.i32(4), m.i32(5));
    let ra = m.call(b, reads, vec![z, k1]);
    let rb = m.call(b, reads, vec![z, k2]);
    let va = m.call(b, reads, vec![z, k3]);
    let vb = m.call(b, reads, vec![z, k4]);
    let old = m.call(b, reads, vec![z, k5]);
    let g = m.cmp(b, pred::NE, ra, z);
    let h = m.cmp(b, pred::NE, rb, z);

    // 1. `select(g, select(xor(g, true), a, b), old)` -> outer takes `g == true` => `xor(g, true) == false` => `b`.
    let bt = m.bool(true);
    let neg_g = m.bin(b, Bin::Xor, g, bt);
    let inner1 = m.select(b, neg_g, va, vb);
    let s1 = m.select(b, g, inner1, old);

    // 2. `select(or(g, h), old, select(g, va, vb))` -> false arm knows `g == false` & `h == false` => `vb`.
    let or_gh = m.bin(b, Bin::Or, g, h);
    let inner2 = m.select(b, g, va, vb);
    let s2 = m.select(b, or_gh, old, inner2);

    let sum = m.bin(b, Bin::Add, s1, s2);
    m.call(b, writes, vec![sum, z]);
    m.terminate(b, Term::Ret);

    m.optimise(GUARDED | FOLD | DEAD);
    assert_eq!(select_operands(&m, s1), Some((g, vb, old)));
    assert_eq!(select_operands(&m, s2), Some((or_gh, old, vb)));
    m.write();
}

#[test]
fn speculatable_name_table() {
    let mut m = Module::default();
    let x = m.i32(42);
    for (name, opcode, want) in [
        ("unary.f32", Some(6u32), true),
        ("unary.f32", Some(29), true),
        ("unary.f32", Some(5), false),
        ("unary.f32", Some(31), false),
        ("unary.f32", Some(83), false),
        ("unary.f32", Some(84), false),
        ("unary.f32", Some(85), false),
        ("unary.f32", Some(86), false),
        ("binary.f32", Some(35), true),
        ("binary.f32", Some(36), true),
        ("binary.i32", Some(37), true),
        ("binary.i32", Some(38), true),
        ("binary.i32", Some(39), true),
        ("binary.i32", Some(40), true),
        ("binary.i32", Some(34), false),
        ("binary.i32", Some(41), false),
        ("binary.i32", Some(0), false),
        ("unaryBits.i32", Some(0), true),
        ("tertiary.i32", Some(0), true),
        ("dot4.f32", None, true),
        ("binaryWithTwoOuts.i32", None, false),
        ("createHandle", None, false),
        ("loadInput.f32", None, false),
        ("cbufferLoadLegacy.i32", None, false),
    ] {
        let args = match opcode {
            Some(op) => vec![m.i32(op), x],
            None => vec![x],
        };
        assert_eq!(
            m.is_speculatable_pure_call(name, &args),
            want,
            "{name} opcode={opcode:?}"
        );
    }
    // Non-constant or missing opcodes on `unary` and `binary` must be rejected.
    let b = m.new_block();
    let one = m.i32(1);
    let dyn_op = m.bin(b, Bin::Add, x, one);
    assert!(!m.is_speculatable_pure_call("unary.f32", &[dyn_op, x]));
    assert!(!m.is_speculatable_pure_call("unary.f32", &[]));
    assert!(!m.is_speculatable_pure_call("binary.i32", &[dyn_op, x, x]));
    assert!(!m.is_speculatable_pure_call("binary.i32", &[]));
}

#[test]
fn guarded_demand_binary_opcode_whitelist_and_zero_divisor() {
    // (a) Non-whitelisted and non-constant `dx.op.binary.*` opcodes must NOT
    //     propagate left-hand `and` facts across them.
    for dynamic_opcode in [false, true] {
        let Kit { mut m, b, reads, writes } = kit();
        let i32t = m.int(32);
        let bin_fty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
        m.ptr(bin_fty);
        let bin_i32 = m.function("dx.op.binary.i32", bin_fty, Some(Attr::ReadNone), false);
        let (z, k1, k2, k3) = (m.i32(0), m.i32(1), m.i32(2), m.i32(3));
        let r0 = m.call(b, reads, vec![z, k1]);
        let r1 = m.call(b, reads, vec![z, k2]);
        let r2 = m.call(b, reads, vec![z, k3]);
        let g = m.cmp(b, pred::NE, r0, z);
        let inner = m.select(b, g, r1, k1);
        let op_arg = if dynamic_opcode { r2 } else { m.i32(41) };
        let res = m.call(b, bin_i32, vec![op_arg, r2, inner]);
        let rhs = m.cmp(b, pred::NE, res, z);
        let cond = m.bin(b, Bin::And, g, rhs);
        let (t_blk, f_blk) = (m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(cond, t_blk, f_blk));
        m.call(t_blk, writes, vec![k1, z]);
        m.terminate(t_blk, Term::Ret);
        m.call(f_blk, writes, vec![z, z]);
        m.terminate(f_blk, Term::Ret);

        m.optimise(GUARDED | FOLD | DEAD);
        assert!(
            m.blocks[b]
                .body
                .iter()
                .any(|&i| matches!(m.insts[i as usize].op, Op::Select(..))),
            "dynamic_opcode={dynamic_opcode}: non-whitelisted dx.op.binary must keep guarded select"
        );
        m.write();
    }

    // (b1) Whitelisted `dx.op.binary.*` (`IMin` = 38 and `FMax` = 35) remain
    //      speculatable and unwrap inner guarded selects under `and(g, rhs)`.
    {
        let Kit { mut m, b, reads, writes } = kit();
        let i32t = m.int(32);
        let bin_fty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
        m.ptr(bin_fty);
        let bin_i32 = m.function("dx.op.binary.i32", bin_fty, Some(Attr::ReadNone), false);
        let (z, k1, k2, k3) = (m.i32(0), m.i32(1), m.i32(2), m.i32(3));
        let r0 = m.call(b, reads, vec![z, k1]);
        let r1 = m.call(b, reads, vec![z, k2]);
        let r2 = m.call(b, reads, vec![z, k3]);
        let g = m.cmp(b, pred::NE, r0, z);
        let inner = m.select(b, g, r1, k1);
        let imin = m.i32(38);
        let res = m.call(b, bin_i32, vec![imin, r2, inner]);
        let rhs = m.cmp(b, pred::NE, res, z);
        let cond = m.bin(b, Bin::And, g, rhs);
        let (t_blk, f_blk) = (m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(cond, t_blk, f_blk));
        m.call(t_blk, writes, vec![k1, z]);
        m.terminate(t_blk, Term::Ret);
        m.call(f_blk, writes, vec![z, z]);
        m.terminate(f_blk, Term::Ret);

        m.optimise(GUARDED | FOLD | DEAD);
        assert!(
            !m.blocks[b]
                .body
                .iter()
                .any(|&i| matches!(m.insts[i as usize].op, Op::Select(..))),
            "whitelisted dx.op.binary IMin (38) must unwrap guarded select under and"
        );
        let V::Inst(res_id) = res else { unreachable!() };
        assert!(matches!(
            &m.insts[res_id as usize].op,
            Op::Call(_, args) if args.as_slice() == [imin, r2, r1]
        ));
        m.write();
    }
    {
        let Kit { mut m, b, reads, writes } = kit();
        let (i32t, f32t) = (m.int(32), m.float());
        let bin_fty = m.func_ty(f32t, vec![i32t, f32t, f32t]);
        m.ptr(bin_fty);
        let bin_f32 = m.function("dx.op.binary.f32", bin_fty, Some(Attr::ReadNone), false);
        let (z, k1, k2, k3) = (m.i32(0), m.i32(1), m.i32(2), m.i32(3));
        let r0 = m.call(b, reads, vec![z, k1]);
        let r1 = m.call(b, reads, vec![z, k2]);
        let r2 = m.call(b, reads, vec![z, k3]);
        let r1_f = m.cast(b, Cast::Bitcast, r1, f32t);
        let r2_f = m.cast(b, Cast::Bitcast, r2, f32t);
        let zf = m.f32(0.0f32.to_bits());
        let one_f = m.f32(1.0f32.to_bits());
        let g = m.cmp(b, pred::NE, r0, z);
        let inner = m.select(b, g, r1_f, one_f);
        let fmax = m.i32(35);
        let res = m.call(b, bin_f32, vec![fmax, r2_f, inner]);
        let rhs = m.cmp(b, pred::ONE, res, zf);
        let cond = m.bin(b, Bin::And, g, rhs);
        let (t_blk, f_blk) = (m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(cond, t_blk, f_blk));
        m.call(t_blk, writes, vec![k1, z]);
        m.terminate(t_blk, Term::Ret);
        m.call(f_blk, writes, vec![z, z]);
        m.terminate(f_blk, Term::Ret);

        m.optimise(GUARDED | FOLD | DEAD);
        assert!(
            !m.blocks[b]
                .body
                .iter()
                .any(|&i| matches!(m.insts[i as usize].op, Op::Select(..))),
            "whitelisted dx.op.binary FMax (35) must unwrap guarded select under and"
        );
        let V::Inst(res_id) = res else { unreachable!() };
        assert!(matches!(
            &m.insts[res_id as usize].op,
            Op::Call(_, args) if args.as_slice() == [fmax, r2_f, r1_f]
        ));
        m.write();
    }

    // (b2) Guarded integer div/rem with a potential zero divisor (`sdiv` / `urem`)
    //      under `and(denom != 0, icmp(op(num, select(denom != 0, denom, 1)), 0))`
    //      must NOT speculate/unwrap the divisor guard.
    for op in [Bin::SDiv, Bin::URem] {
        let Kit { mut m, b, reads, writes } = kit();
        let (z, k1, k2) = (m.i32(0), m.i32(1), m.i32(2));
        let denom = m.call(b, reads, vec![z, k1]);
        let num = m.call(b, reads, vec![z, k2]);
        let g = m.cmp(b, pred::NE, denom, z);
        let safe_denom = m.select(b, g, denom, k1);
        let q = m.bin(b, op, num, safe_denom);
        let rhs = m.cmp(b, pred::NE, q, z);
        let cond = m.bin(b, Bin::And, g, rhs);
        let (t_blk, f_blk) = (m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(cond, t_blk, f_blk));
        m.call(t_blk, writes, vec![k1, z]);
        m.terminate(t_blk, Term::Ret);
        m.call(f_blk, writes, vec![z, z]);
        m.terminate(f_blk, Term::Ret);

        m.optimise(GUARDED | FOLD | DEAD);
        assert!(
            select_operands(&m, safe_denom).is_some(),
            "{op:?}: and(denom != 0, rhs) must keep guarded non-zero divisor select"
        );
        m.write();
    }
}

#[test]
fn guarded_demand_sdiv_urem_divisor_kept_and_fdiv_unwrapped() {
    let Kit { mut m, b, reads, writes } = kit();
    let (i32t, f32t) = (m.int(32), m.float());
    let (z, k1, k2, k3, k4) = (m.i32(0), m.i32(1), m.i32(2), m.i32(3), m.i32(4));
    let cond_v = m.call(b, reads, vec![z, k1]);
    let num = m.call(b, reads, vec![z, k2]);
    let denom = m.call(b, reads, vec![z, k3]);
    let old = m.call(b, reads, vec![z, k4]);
    let g = m.cmp(b, pred::NE, cond_v, z);

    // Integer SDiv and URem must keep their guarded nonzero divisor.
    let safe_sdiv = m.select(b, g, denom, k1);
    let q_s = m.bin(b, Bin::SDiv, num, safe_sdiv);
    let out_s = m.select(b, g, q_s, old);

    let safe_urem = m.select(b, g, denom, k2);
    let q_u = m.bin(b, Bin::URem, num, safe_urem);
    let out_u = m.select(b, g, q_u, old);

    // Float division (`Op::Bin(Bin::SDiv, ..)` on `TypeDef::Float`) never traps and unwraps.
    let num_f = m.cast(b, Cast::Bitcast, num, f32t);
    let denom_f = m.cast(b, Cast::Bitcast, denom, f32t);
    let one_f = m.f32(1.0f32.to_bits());
    let safe_fdiv = m.select(b, g, denom_f, one_f);
    let q_f = m.bin(b, Bin::SDiv, num_f, safe_fdiv);
    let q_fi = m.cast(b, Cast::Bitcast, q_f, i32t);
    let out_f = m.select(b, g, q_fi, old);

    let su = m.bin(b, Bin::Add, out_s, out_u);
    let sum = m.bin(b, Bin::Add, su, out_f);
    m.call(b, writes, vec![sum, z]);
    m.terminate(b, Term::Ret);

    m.optimise(GUARDED | FOLD | REUSE | DEAD);
    assert!(select_operands(&m, safe_sdiv).is_some(), "int SDiv divisor must stay guarded");
    assert!(select_operands(&m, safe_urem).is_some(), "int URem divisor must stay guarded");
    let V::Inst(q_f_id) = q_f else { unreachable!() };
    assert!(matches!(
        m.insts[q_f_id as usize].op,
        Op::Bin(Bin::SDiv, a, b) if a == num_f && b == denom_f
    ));
    m.write();
}

#[test]
fn guarded_demand_opt_in_default_mask_is_127() {
    assert_eq!(GUARDED, 512);
    assert_eq!(DEFAULT, 127);
    assert_eq!(MODULE, 991);
    assert_eq!(ALL, 1023);
    assert_eq!(crate::emit::parse_shader_opt(None), DEFAULT);
    assert_eq!(crate::emit::parse_shader_opt(Some("invalid")), DEFAULT);
    assert_eq!(crate::emit::parse_shader_opt(Some("127")) & GUARDED, 0);
    assert_eq!(crate::emit::parse_shader_opt(Some("512")), GUARDED);
    assert_eq!(crate::emit::parse_shader_opt(Some("639")), DEFAULT | GUARDED);
    assert_eq!(crate::emit::parse_shader_opt(Some("1023")), ALL);
}

#[test]
fn guarded_demand_dead_select_sharing_operand_with_live_arm() {
    // Regression: outer `select(cond, mid, fallback)` makes
    // inner `mid = select(cond, op(v), v)` dead on the false arm while `v` is also
    // shared by the live fallback arm; backward demand must preserve the live arm.
    let Kit { mut m, b, reads, writes } = kit();
    let (z, k1, k2, k7) = (m.i32(0), m.i32(1), m.i32(2), m.i32(7));
    let r0 = m.call(b, reads, vec![z, k1]);
    let r1 = m.call(b, reads, vec![z, k2]);
    let cond = m.cmp(b, pred::NE, r0, z);
    let v = m.select(b, cond, r1, k7);
    let op_v = m.bin(b, Bin::Add, v, k1);
    let mid = m.select(b, cond, op_v, v);
    let fallback = m.bin(b, Bin::Add, v, k2);
    let outer = m.select(b, cond, mid, fallback);
    m.call(b, writes, vec![outer, z]);
    m.terminate(b, Term::Ret);

    m.optimise(ALL);
    m.write();
    // When `cond == false`, `v == 7`, so `fallback == 9` (must NOT become `r1 + 2`).
    let stored = stores(&m, b);
    assert_eq!(stored.len(), 1);
    let (c, t, f) = select_operands(&m, stored[0][0]).expect("outer select kept");
    assert_eq!(c, cond);
    assert_eq!(m.int_k(f), Some((32, 9)), "false arm must stay 7 + 2 = 9, not r1 + 2");
    let V::Inst(tid) = t else { panic!("expected add(r1, 1) on true arm, got {t:?}") };
    assert!(
        matches!(m.insts[tid as usize].op, Op::Bin(Bin::Add, a, b) if (a == r1 && b == k1) || (a == k1 && b == r1)),
        "true arm must compute r1 + 1, got {:?}",
        m.insts[tid as usize].op
    );
}

fn inst_id(v: V) -> u32 {
    match v {
        V::Inst(i) => i,
        _ => panic!("expected an instruction, got {v:?}"),
    }
}

fn in_block(m: &Module, b: usize, v: V) -> bool {
    m.blocks[b].body.contains(&inst_id(v))
}

/// `entry: CondBr(n > 0, head, exit)`, `head` a one-block loop holding
/// invariant values that may and may not leave it.
struct GuardedLoop {
    k: Kit,
    head: usize,
    hoist: Vec<V>,
    stay: Vec<V>,
}

fn guarded_loop() -> GuardedLoop {
    let mut k = kit();
    let i32t = k.m.int(32);
    let fty = k.m.func_ty(i32t, vec![i32t, i32t]);
    let cfty = k.m.func_ty(i32t, vec![i32t, i32t, i32t]);
    let inp = k.m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);
    let cb = k.m.function("dx.op.cbufferLoadLegacy.i32", cfty, Some(Attr::ReadOnly), false);
    let wave = k.m.function("dx.op.waveReadLaneFirst.i32", fty, Some(Attr::NoUnwind), false);
    let (k0, k1, k3, k7, k59) = (k.m.i32(0), k.m.i32(1), k.m.i32(3), k.m.i32(7), k.m.i32(59));
    let km1 = k.m.i32(u32::MAX);
    let n = k.m.call(k.b, inp, vec![k0, k0]);
    let a = k.m.call(k.b, inp, vec![k1, k0]);
    // May be 0.
    let d = k.m.call(k.b, inp, vec![k1, k1]);
    let enter = k.m.cmp(k.b, pred::IUGT, n, k0);
    let (head, exit) = (k.m.new_block(), k.m.new_block());
    k.m.terminate(k.b, Term::CondBr(enter, head, exit));

    let idx = k.m.phi(head, i32t);
    let acc = k.m.phi(head, i32t);
    let mul = k.m.bin(head, Bin::Mul, a, k3);
    let add = k.m.bin(head, Bin::Add, mul, k7);
    let div_by_3 = k.m.bin(head, Bin::UDiv, add, k3);
    let sdiv_by_3 = k.m.bin(head, Bin::SDiv, add, k3);
    let row = k.m.call(head, cb, vec![k59, k0, k1]);
    let div_by_d = k.m.bin(head, Bin::UDiv, a, d);
    let div_by_0 = k.m.bin(head, Bin::UDiv, a, k0);
    let rem_by_d = k.m.bin(head, Bin::URem, a, d);
    let rem_by_0 = k.m.bin(head, Bin::URem, a, k0);
    let sdiv_by_d = k.m.bin(head, Bin::SDiv, a, d);
    let sdiv_by_0 = k.m.bin(head, Bin::SDiv, a, k0);
    let sdiv_by_m1 = k.m.bin(head, Bin::SDiv, a, km1);
    let read = k.m.call(head, k.reads, vec![k0, k1]);
    let lane = k.m.call(head, wave, vec![a, k1]);
    let mut sum = acc;
    for v in [
        div_by_3, sdiv_by_3, row, div_by_d, div_by_0, rem_by_d, rem_by_0, sdiv_by_d,
        sdiv_by_0, sdiv_by_m1, read, lane,
    ] {
        sum = k.m.bin(head, Bin::Add, sum, v);
    }
    let next_idx = k.m.bin(head, Bin::Add, idx, k1);
    let more = k.m.cmp(head, pred::IULT, next_idx, n);
    k.m.terminate(head, Term::CondBr(more, head, exit));
    k.m.set_phi(idx, vec![(k0, k.b), (next_idx, head)]);
    k.m.set_phi(acc, vec![(k0, k.b), (sum, head)]);

    let out = k.m.phi(exit, i32t);
    k.m.set_phi(out, vec![(k0, k.b), (sum, head)]);
    // The loop's only write is after it.
    k.m.call(exit, k.writes, vec![k0, out]);
    k.m.terminate(exit, Term::Ret);
    GuardedLoop {
        k,
        head,
        hoist: vec![mul, add, div_by_3, sdiv_by_3, row],
        // `read`: a buffer read through no view known to be read-only.
        stay: vec![
            div_by_d, div_by_0, rem_by_d, rem_by_0, sdiv_by_d, sdiv_by_0, sdiv_by_m1, read,
            lane,
        ],
    }
}

#[test]
fn licm_hoists_invariants_to_a_split_preheader_and_keeps_faulting_ops() {
    let GuardedLoop { mut k, head, hoist, stay } = guarded_loop();
    let entry = k.b;
    k.m.optimise(LICM);
    let Some(Term::CondBr(_, ph, _)) = k.m.blocks[entry].term else {
        panic!("the entry keeps its conditional branch");
    };
    assert_ne!(ph, head, "a conditional entry gets a preheader of its own");
    assert!(matches!(k.m.blocks[ph].term, Some(Term::Br(h)) if h == head));
    for v in hoist {
        assert!(in_block(&k.m, ph, v), "{v:?} leaves the loop");
        assert!(!in_block(&k.m, head, v));
    }
    for v in stay {
        assert!(in_block(&k.m, head, v), "{v:?} stays in the loop");
    }
    for &p in &k.m.blocks[head].phis {
        let Op::Phi(inc) = &k.m.insts[p as usize].op else { unreachable!() };
        assert!(inc.iter().any(|&(_, from)| from == ph));
        assert!(!inc.iter().any(|&(_, from)| from == entry));
    }
    k.m.write();
}

#[test]
fn licm_bit_off_leaves_loops_as_main_does() {
    assert_eq!(LICM, 256);
    assert_eq!(MODULE, 991);
    assert_eq!(DEFAULT, 127);
    assert_eq!(ALL, 1023);
    assert_eq!(ALL & !(HOIST | LICM | GUARDED), 127);
    assert_eq!(crate::emit::parse_shader_opt(Some("127")) & LICM, 0);
    assert_eq!(crate::emit::parse_shader_opt(Some("256")), LICM);
    assert_eq!(crate::emit::parse_shader_opt(Some("383")), DEFAULT | LICM);
    assert_eq!(crate::emit::parse_shader_opt(Some("1023")), ALL);
    assert_eq!(crate::emit::parse_shader_opt(None), DEFAULT);
    assert_eq!(crate::emit::parse_shader_opt(Some("invalid")), DEFAULT);

    // A/B `127` vs `383` on a hoistable loop: bit off adds no preheader and
    // leaves invariants inside the loop; bit on hoists them.
    let GuardedLoop { mut k, head, hoist, stay } = guarded_loop();
    let blocks = k.m.blocks.len();
    k.m.optimise(127);
    assert_eq!(k.m.blocks.len(), blocks);
    for v in hoist.into_iter().chain(stay) {
        assert!(in_block(&k.m, head, v), "{v:?} stays in the loop under 127");
    }
    let bytes_off = k.m.write();

    let GuardedLoop { mut k, head, hoist, stay } = guarded_loop();
    let entry = k.b;
    k.m.optimise(383);
    let Some(Term::CondBr(_, ph, _)) = k.m.blocks[entry].term else {
        panic!("the entry keeps its conditional branch");
    };
    assert_ne!(ph, head);
    for v in hoist {
        assert!(in_block(&k.m, ph, v), "{v:?} leaves the loop under 383");
        assert!(!in_block(&k.m, head, v));
    }
    for v in stay {
        assert!(in_block(&k.m, head, v), "{v:?} stays in the loop under 383");
    }
    let bytes_on = k.m.write();
    assert_ne!(bytes_off, bytes_on);

    // Without a loop (including a 2-hop constant-table load) the bit changes nothing.
    let build = || {
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1, k3) = (k.m.i32(0), k.m.i32(1), k.m.i32(3));
        let row_ty = k.m.array(2, i32t);
        let mat_ty = k.m.array(2, row_ty);
        let r0 = k.m.aggregate(row_ty, &[k0, k1]);
        let r1 = k.m.aggregate(row_ty, &[k1, k3]);
        let mat_init = k.m.aggregate(mat_ty, &[r0, r1]);
        let mat = k.m.constant_global("mat", mat_init);
        let x = k.m.call(k.b, k.reads, vec![k0, k1]);
        let row_p = k.m.element(k.b, mat, x);
        let elem_p = k.m.element(k.b, row_p, k1);
        let ld1 = k.m.load(k.b, elem_p);
        let c = k.m.cmp(k.b, pred::IULT, x, k3);
        let (t, f, join) = (k.m.new_block(), k.m.new_block(), k.m.new_block());
        k.m.terminate(k.b, Term::CondBr(c, t, f));
        let a = k.m.bin(t, Bin::Mul, x, k3);
        let b = k.m.bin(f, Bin::Add, x, k1);
        k.m.terminate(t, Term::Br(join));
        k.m.terminate(f, Term::Br(join));
        let p = k.m.phi(join, i32t);
        k.m.set_phi(p, vec![(a, t), (b, f)]);
        let y = k.m.call(join, k.reads, vec![k0, k1]);
        let ld2 = k.m.load(join, elem_p);
        let s0 = k.m.bin(join, Bin::Add, p, y);
        let s1 = k.m.bin(join, Bin::Add, s0, ld1);
        let s2 = k.m.bin(join, Bin::Add, s1, ld2);
        k.m.call(join, k.writes, vec![k0, s2]);
        k.m.terminate(join, Term::Ret);
        k.m
    };
    let (mut on, mut off) = (build(), build());
    on.optimise(383);
    off.optimise(127);
    assert_eq!(on.write(), off.write());
}

#[test]
fn licm_speculates_only_bounded_constant_rows_and_tables_out_of_branches() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let fty = k.m.func_ty(i32t, vec![i32t, i32t, i32t]);
    let cb = k.m.function("dx.op.cbufferLoadLegacy.i32", fty, Some(Attr::ReadOnly), false);
    let (k0, k1, k2, k3, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(2), k.m.i32(3), k.m.i32(4));
    let (k59, k4095, k4096) = (k.m.i32(59), k.m.i32(4095), k.m.i32(4096));
    let arr = k.m.array(4, i32t);
    let init = k.m.aggregate(arr, &[k0, k1, k2, k3]);
    let tbl = k.m.constant_global("tbl", init);
    let handle = k.m.call(k.b, k.reads, vec![k2, k0]);
    let cond = k.m.call(k.b, k.reads, vec![k1, k0]);
    let dynamic = k.m.call(k.b, k.reads, vec![k3, k0]);
    let p_in = k.m.element(k.b, tbl, k2);
    let p_out = k.m.element(k.b, tbl, k4);
    let p_dyn = k.m.element(k.b, tbl, dynamic);
    let (head, guarded, latch, exit) =
        (k.m.new_block(), k.m.new_block(), k.m.new_block(), k.m.new_block());
    k.m.terminate(k.b, Term::Br(head));
    let idx = k.m.phi(head, i32t);
    let has = k.m.cmp(head, pred::NE, cond, k0);
    k.m.terminate(head, Term::CondBr(has, guarded, latch));
    let row_3 = k.m.call(guarded, cb, vec![k59, handle, k3]);
    let row_last = k.m.call(guarded, cb, vec![k59, handle, k4095]);
    let row_past = k.m.call(guarded, cb, vec![k59, handle, k4096]);
    let row_dyn = k.m.call(guarded, cb, vec![k59, handle, dynamic]);
    let row_idx = k.m.call(guarded, cb, vec![k59, handle, idx]);
    let ld_in = k.m.load(guarded, p_in);
    let ld_out = k.m.load(guarded, p_out);
    let ld_dyn = k.m.load(guarded, p_dyn);
    let mut sum = idx;
    for v in [row_3, row_last, row_past, row_dyn, row_idx, ld_in, ld_out, ld_dyn] {
        sum = k.m.bin(guarded, Bin::Add, sum, v);
    }
    k.m.call(guarded, k.writes, vec![idx, sum]);
    k.m.terminate(guarded, Term::Br(latch));
    let next = k.m.bin(latch, Bin::Add, idx, k1);
    let more = k.m.cmp(latch, pred::IULT, next, k4);
    k.m.terminate(latch, Term::CondBr(more, head, exit));
    k.m.set_phi(idx, vec![(k0, k.b), (next, latch)]);
    k.m.terminate(exit, Term::Ret);

    k.m.optimise(LICM);
    assert!(in_block(&k.m, k.b, ld_in), "{ld_in:?} leaves the branch and the loop");
    for v in [row_3, row_last, row_past, row_dyn, row_idx, ld_out, ld_dyn] {
        assert!(in_block(&k.m, guarded, v), "{v:?} stays behind the branch");
    }
    k.m.write();
}

#[test]
fn licm_stops_at_a_discard() {
    let mut k = kit();
    let (i32t, i1t, void) = (k.m.int(32), k.m.int(1), k.m.void());
    let dty = k.m.func_ty(void, vec![i32t, i1t]);
    let fty = k.m.func_ty(i32t, vec![i32t, i32t, i32t]);
    k.m.ptr(dty);
    let discard = k.m.function("dx.op.discard", dty, Some(Attr::NoUnwind), false);
    let cb = k.m.function("dx.op.cbufferLoadLegacy.i32", fty, Some(Attr::ReadOnly), false);
    let arr = k.m.array(4, i32t);
    let init = k.m.undef(arr);
    let tbl = k.m.constant_global("tbl", init);
    let (k0, k1, k4, k59, k82) = (k.m.i32(0), k.m.i32(1), k.m.i32(4), k.m.i32(59), k.m.i32(82));
    let dynamic = k.m.call(k.b, k.reads, vec![k0, k0]);
    let bad = k.m.cmp(k.b, pred::IUGE, dynamic, k4);
    let p_dyn = k.m.element(k.b, tbl, dynamic);
    let (head, body, exit) = (k.m.new_block(), k.m.new_block(), k.m.new_block());
    k.m.terminate(k.b, Term::Br(head));
    let iter = k.m.phi(head, i32t);
    let before = k.m.call(head, cb, vec![k59, k0, dynamic]);
    k.m.call(head, discard, vec![k82, bad]);
    let after = k.m.call(head, cb, vec![k59, k0, dynamic]);
    let ld_after = k.m.load(head, p_dyn);
    k.m.terminate(head, Term::Br(body));
    let in_body = k.m.call(body, cb, vec![k59, k0, dynamic]);
    let mut sum = iter;
    for v in [before, after, ld_after, in_body] {
        sum = k.m.bin(body, Bin::Add, sum, v);
    }
    k.m.call(body, k.writes, vec![iter, sum]);
    let next = k.m.bin(body, Bin::Add, iter, k1);
    let more = k.m.cmp(body, pred::IULT, next, k4);
    k.m.terminate(body, Term::CondBr(more, head, exit));
    k.m.set_phi(iter, vec![(k0, k.b), (next, body)]);
    k.m.terminate(exit, Term::Ret);

    k.m.optimise(LICM);
    // Every entry into the loop reads the row before the discard.
    assert!(in_block(&k.m, k.b, before));
    assert!(in_block(&k.m, head, after));
    assert!(in_block(&k.m, head, ld_after));
    assert!(in_block(&k.m, body, in_body));
    k.m.write();
}

#[test]
fn licm_hoists_reads_only_of_read_only_views_out_of_loops_that_write_nothing() {
    #[derive(Clone, Copy)]
    enum View {
        Srv,
        Uav,
        SlotMemory,
        HeapSrv,
    }
    #[derive(Clone, Copy)]
    enum SideEffect {
        None,
        StoreCall,
        Barrier,
        LdsStore,
        LdsAtomic,
    }
    let build = |view: View, side: SideEffect| {
        let mut k = kit();
        let (i32t, i1t, void) = (k.m.int(32), k.m.int(1), k.m.void());
        let props_ty = k.m.named_struct("dx.types.ResProps", vec![i32t, i32t]);
        let bind_ty = k.m.named_struct("dx.types.ResBind", vec![i32t; 4]);
        let mk_ty = k.m.func_ty(i32t, vec![i32t, bind_ty, i32t, i1t]);
        let heap_ty = k.m.func_ty(i32t, vec![i32t, i32t, i1t, i1t]);
        let ann_ty = k.m.func_ty(i32t, vec![i32t, i32t, props_ty]);
        let bar_ty = k.m.func_ty(void, vec![i32t, i32t]);
        k.m.ptr(bar_ty);
        let mk = k.m.function("dx.op.createHandleFromBinding", mk_ty, Some(Attr::ReadNone), false);
        let mk_heap = k.m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
        let ann = k.m.function("dx.op.annotateHandle", ann_ty, Some(Attr::ReadNone), false);
        let barrier = k.m.function("dx.op.barrier", bar_ty, Some(Attr::NoUnwind), false);
        let arr = k.m.array(4, i32t);
        let lds = k.m.global("lds", arr, 3);
        let (k0, k1, k4, k80, k216, k217) = (
            k.m.i32(0),
            k.m.i32(1),
            k.m.i32(4),
            k.m.i32(80),
            k.m.i32(216),
            k.m.i32(217),
        );
        let no = k.m.bool(false);
        let bind = match view {
            View::SlotMemory => {
                let slot = k.m.i32(u32::from(SLOT_MEMORY));
                let space = k.m.i32(ROOT_CBV_SPACE);
                k.m.aggregate(bind_ty, &[slot, slot, space, k0])
            }
            View::Srv | View::Uav | View::HeapSrv => k.m.aggregate(bind_ty, &[k0, k0, k0, k0]),
        };
        // A raw buffer SRV, or the same as a UAV.
        let kind = k.m.i32(match view {
            View::Uav => 0x100b,
            View::Srv | View::SlotMemory | View::HeapSrv => 11,
        });
        let props = k.m.aggregate(props_ty, &[kind, k0]);
        let h = match view {
            View::HeapSrv => {
                let k218 = k.m.i32(218);
                k.m.call(k.b, mk_heap, vec![k218, k0, no, no])
            }
            _ => k.m.call(k.b, mk, vec![k217, bind, k0, no]),
        };
        let ah = k.m.call(k.b, ann, vec![k216, h, props]);
        let (head, exit) = (k.m.new_block(), k.m.new_block());
        k.m.terminate(k.b, Term::Br(head));
        let iter = k.m.phi(head, i32t);
        let read = k.m.call(head, k.reads, vec![k1, ah]);
        let p = k.m.element(head, lds, k0);
        let shared = k.m.load(head, p);
        match side {
            SideEffect::None => {}
            SideEffect::StoreCall => {
                k.m.call(head, k.writes, vec![k0, read]);
            }
            SideEffect::Barrier => {
                k.m.call(head, barrier, vec![k80, k1]);
            }
            SideEffect::LdsStore => {
                k.m.store(head, p, read);
            }
            SideEffect::LdsAtomic => {
                k.m.atomic(head, super::super::Rmw::Add, p, k1);
            }
        }
        let next = k.m.bin(head, Bin::Add, iter, k1);
        let more = k.m.cmp(head, pred::IULT, next, k4);
        k.m.terminate(head, Term::CondBr(more, head, exit));
        k.m.set_phi(iter, vec![(k0, k.b), (next, head)]);
        let s = k.m.bin(exit, Bin::Add, read, shared);
        k.m.call(exit, k.writes, vec![k0, s]);
        k.m.terminate(exit, Term::Ret);
        let entry = k.b;
        k.m.optimise(LICM);
        (k.m, entry, head, read, shared)
    };
    let (m, entry, head, read, shared) = build(View::Srv, SideEffect::None);
    assert!(in_block(&m, entry, read));
    // Group-shared memory other threads write stays.
    assert!(in_block(&m, head, shared));
    m.write();
    for (view, side) in [
        (View::Uav, SideEffect::None),
        (View::SlotMemory, SideEffect::None),
        (View::HeapSrv, SideEffect::None),
        (View::Srv, SideEffect::StoreCall),
        (View::Srv, SideEffect::Barrier),
        (View::Srv, SideEffect::LdsStore),
        (View::Srv, SideEffect::LdsAtomic),
    ] {
        let (m, _, head, read, _) = build(view, side);
        assert!(in_block(&m, head, read));
        m.write();
    }
}

#[test]
fn licm_hoists_through_nested_loops_and_their_split_preheaders() {
    let mut k = kit();
    let i32t = k.m.int(32);
    let (k0, k1, k3, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(3), k.m.i32(4));
    let a = k.m.call(k.b, k.reads, vec![k0, k1]);
    let (outer, inner, latch, exit) =
        (k.m.new_block(), k.m.new_block(), k.m.new_block(), k.m.new_block());
    k.m.terminate(k.b, Term::Br(outer));
    let i = k.m.phi(outer, i32t);
    // The inner loop is entered conditionally.
    let odd = k.m.bin(outer, Bin::And, i, k1);
    let enter = k.m.cmp(outer, pred::NE, odd, k0);
    k.m.terminate(outer, Term::CondBr(enter, inner, latch));
    let j = k.m.phi(inner, i32t);
    let inv = k.m.bin(inner, Bin::Mul, a, k3);
    let by_i = k.m.bin(inner, Bin::Mul, i, k3);
    let s0 = k.m.bin(inner, Bin::Add, j, inv);
    let s1 = k.m.bin(inner, Bin::Add, s0, by_i);
    k.m.call(inner, k.writes, vec![j, s1]);
    let next_j = k.m.bin(inner, Bin::Add, j, k1);
    let more_j = k.m.cmp(inner, pred::IULT, next_j, k4);
    k.m.terminate(inner, Term::CondBr(more_j, inner, latch));
    k.m.set_phi(j, vec![(k0, outer), (next_j, inner)]);
    let next_i = k.m.bin(latch, Bin::Add, i, k1);
    let more_i = k.m.cmp(latch, pred::IULT, next_i, k4);
    k.m.terminate(latch, Term::CondBr(more_i, outer, exit));
    k.m.set_phi(i, vec![(k0, k.b), (next_i, latch)]);
    k.m.terminate(exit, Term::Ret);

    k.m.optimise(LICM);
    let Some(Term::CondBr(_, ph, _)) = k.m.blocks[outer].term else {
        panic!("the outer header keeps its conditional branch");
    };
    assert_ne!(ph, inner);
    // Invariant in both loops: before the outer one.
    assert!(in_block(&k.m, k.b, inv));
    // Invariant in the inner loop only: in its preheader, inside the outer.
    assert!(in_block(&k.m, ph, by_i));
    k.m.write();
}

#[cfg(test)]
impl Module {
    pub(crate) fn bin_const_count(&self, op: Bin, rhs: u64) -> usize {
        self.blocks
            .iter()
            .flat_map(|b| &b.body)
            .filter(|&&i| {
                matches!(self.insts[i as usize].op, Op::Bin(o, _, k) if o == op && self.int_k(k).is_some_and(|v| v.1 == rhs))
            })
            .count()
    }

    pub(crate) fn entry_table_base_stats(&self, base_byte: V, table_handle: Option<V>) -> (usize, Vec<u32>) {
        let entry_lshr = self.blocks.first().map_or(0, |b| {
            let V::Inst(base_i) = base_byte else {
                return 0;
            };
            if !b.body.contains(&base_i) {
                return 0;
            }
            let Op::Bin(Bin::Shl, V::Inst(slot_i), k2) = self.insts[base_i as usize].op else {
                return 0;
            };
            if self.int_k(k2).is_none_or(|v| v.1 != 2) || !b.body.contains(&slot_i) {
                return 0;
            }
            usize::from(matches!(
                self.insts[slot_i as usize].op,
                Op::Bin(Bin::LShr, _, k5) if self.int_k(k5).is_some_and(|v| v.1 == 5)
            ))
        });
        let mut offs = Vec::new();
        for blk in &self.blocks {
            for &i in &blk.body {
                let Op::Call(f, args) = &self.insts[i as usize].op else { continue };
                if !self.funcs[*f as usize].name.starts_with("dx.op.rawBufferLoad.") || args.len() < 3 {
                    continue;
                }
                if table_handle.is_some_and(|h| args[1] != h) {
                    continue;
                }
                let (base, delta) = self.decompose_raw_offset(args[2]);
                if base == Some(base_byte) {
                    offs.push(delta);
                }
            }
        }
        (entry_lshr, offs)
    }
}

#[cfg(test)]
mod legacy_mul_fold_tests {
    use super::*;
    use crate::emit::shader::Shader;

    fn emit_legacy_mul(s: &mut Shader, b: usize, a: V, b_val: V) -> V {
        let zero = s.m.f32(0);
        let m = s.m.bin(b, Bin::Mul, a, b_val);
        let az = s.m.cmp(b, pred::OEQ, a, zero);
        let bz = s.m.cmp(b, pred::OEQ, b_val, zero);
        let z = s.m.bin(b, Bin::Or, az, bz);
        s.m.select(b, z, zero, m)
    }

    fn emit_legacy_mul_fmin(s: &mut Shader, b: usize, a: V, b_val: V) -> V {
        let f32t = s.t.f32;
        let zero = s.m.f32(0);
        let m = s.m.bin(b, Bin::Mul, a, b_val);
        let fa = s.op(b, "unary.f32", Attr::ReadNone, f32t, 6, &[a]);
        let fb = s.op(b, "unary.f32", Attr::ReadNone, f32t, 6, &[b_val]);
        let mn = s.op(b, "binary.f32", Attr::ReadNone, f32t, 36, &[fa, fb]);
        let z = s.m.cmp(b, pred::OEQ, mn, zero);
        s.m.select(b, z, zero, m)
    }

    fn count_selects(m: &Module) -> usize {
        m.blocks
            .iter()
            .flat_map(|b| &b.body)
            .filter(|&&i| matches!(m.insts[i as usize].op, Op::Select(..)))
            .count()
    }

    fn sink_f32(s: &mut Shader, b: usize, val: V) {
        let i32t = s.t.i32;
        let zero = s.m.i32(0);
        let h = s.root_uav_handle(1);
        let bits = s.m.cast(b, Cast::Bitcast, val, i32t);
        let undef = s.m.undef(i32t);
        let mask = s.m.i8(1);
        let four = s.m.i32(4);
        s.op(
            b,
            "rawBufferStore.i32",
            Attr::NoUnwind,
            s.t.void,
            140,
            &[h, zero, undef, bits, undef, undef, undef, mask, four],
        );
    }

    fn load_two_u32s(s: &mut Shader, b: usize) -> (V, V) {
        let i32t = s.t.i32;
        let zero = s.m.i32(0);
        let four = s.m.i32(4);
        let h = s.root_srv_handle(0);
        let undef = s.m.undef(i32t);
        let mask = s.m.i8(3);
        let res_i32 = s.m.named_struct("dx.types.ResRet.i32", vec![i32t; 5]);
        let r = s.op(
            b,
            "rawBufferLoad.i32",
            Attr::ReadOnly,
            res_i32,
            139,
            &[h, zero, undef, mask, four],
        );
        (s.m.extract(b, r, 0), s.m.extract(b, r, 1))
    }

    #[test]
    fn bit_exact_oracle_under_ftz0_and_ftz1() {
        let flush = |bits: u32, ftz: bool| -> u32 {
            if ftz && (bits & 0x7f80_0000) == 0 && (bits & 0x007f_ffff) != 0 {
                bits & 0x8000_0000
            } else {
                bits
            }
        };
        let eval_mul = |a_bits: u32, b_bits: u32, ftz: bool| -> u32 {
            let a = f32::from_bits(flush(a_bits, ftz));
            let b = f32::from_bits(flush(b_bits, ftz));
            flush((a * b).to_bits(), ftz)
        };
        let eval_mleg = |a_bits: u32, b_bits: u32, single: bool, ftz: bool| -> u32 {
            let a = f32::from_bits(flush(a_bits, ftz));
            let b = f32::from_bits(flush(b_bits, ftz));
            let zero = if single { a == 0.0 } else { a == 0.0 || b == 0.0 };
            if zero { 0u32 } else { eval_mul(a_bits, b_bits, ftz) }
        };
        let sample_bits: &[u32] = &[
            0x0000_0000, // +0.0
            0x8000_0000, // -0.0
            0x0000_0001, // +min subnormal
            0x8000_0001, // -min subnormal
            0x007f_ffff, // +max subnormal
            0x807f_ffff, // -max subnormal
            0x0080_0000, // +MIN_POSITIVE
            0x8080_0000, // -MIN_POSITIVE
            0x3f00_0000, // +0.5
            0xbf00_0000, // -0.5
            0x3f80_0000, // +1.0
            0xbf80_0000, // -1.0
            0x4000_0000, // +2.0
            0x7f7f_ffff, // +MAX
            0xff7f_ffff, // -MAX
            0x7f80_0000, // +Inf
            0xff80_0000, // -Inf
            0x7fc0_0000, // qNaN
            0x7f80_0001, // sNaN
        ];
        let is_nonneg_finite = |bits: u32| (bits >> 31) == 0 && (bits & 0x7f80_0000) < 0x7f80_0000;
        let is_pos_normal = |bits: u32| (0x0080_0000..0x7f80_0000).contains(&bits);
        let is_nonneg_or_nan = |bits: u32| {
            let f = f32::from_bits(bits);
            f.is_nan() || (bits >> 31) == 0
        };

        for ftz in [false, true] {
            for &a in sample_bits {
                // Rule 0: squaring (`a == b`), both single and two-factor guard.
                for single in [false, true] {
                    assert_eq!(
                        eval_mleg(a, a, single, ftz),
                        eval_mul(a, a, ftz),
                        "square a={a:#010x} single={single} ftz={ftz}"
                    );
                }
                for &b in sample_bits {
                    // Rule 1: both finite and nonneg_zero.
                    if is_nonneg_finite(a) && is_nonneg_finite(b) {
                        assert_eq!(
                            eval_mleg(a, b, false, ftz),
                            eval_mul(a, b, ftz),
                            "both_nonneg_finite a={a:#010x} b={b:#010x} ftz={ftz}"
                        );
                    }
                    // Rule 2: one strictly positive normal constant, other nonneg_zero (may be +Inf/NaN).
                    if is_pos_normal(a) && is_nonneg_or_nan(b) {
                        assert_eq!(
                            eval_mleg(a, b, false, ftz),
                            eval_mul(a, b, ftz),
                            "pos_const_nonneg a={a:#010x} b={b:#010x} ftz={ftz}"
                        );
                    }
                    // Rule 3: single-factor guard on `a` (nonneg_zero, may be +Inf/NaN) and `b` finite nonneg_zero.
                    if is_nonneg_or_nan(a) && is_nonneg_finite(b) {
                        assert_eq!(
                            eval_mleg(a, b, true, ftz),
                            eval_mul(a, b, ftz),
                            "single_guard a={a:#010x} b={b:#010x} ftz={ftz}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn undef_uses_do_not_prove_a_square() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let undef = s.m.undef(s.t.f32);
        let product = s.m.bin(b, Bin::Mul, undef, undef);
        let half = s.m.f32(0.5f32.to_bits());
        assert!(!s.m.legacy_product_is_exact(undef, undef, None));
        assert!(!s.m.legacy_product_is_exact(product, half, Some(product)));

        let (xi, _) = load_two_u32s(&mut s, b);
        let x = s.m.cast(b, Cast::Bitcast, xi, s.t.f32);
        assert!(s.m.legacy_product_is_exact(x, x, None));
    }

    #[test]
    fn undef_select_keeps_the_legacy_square_guard() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let cond = s.m.undef(s.t.i1);
        let pos = s.m.f32(0);
        let neg = s.m.f32(0x8000_0000);
        let x = s.m.select(b, cond, pos, neg);
        let square = s.m.bin(b, Bin::Mul, x, x);
        let half = s.m.f32(0.5f32.to_bits());
        assert!(!s.m.legacy_product_is_exact(square, half, Some(square)));
        let sat = s.op(b, "unary.f32", Attr::ReadNone, s.t.f32, 7, &[x]);
        assert!(!s.m.legacy_product_is_exact(sat, sat, None));
        let out = emit_legacy_mul(&mut s, b, x, x);
        sink_f32(&mut s, b, out);
        s.m.terminate(b, Term::Ret);

        // Independent choices of +0 and -0 multiply to -0, but both compare equal to zero.
        s.m.optimise(FOLD | DEAD);
        assert_eq!(count_selects(&s.m), 2, "both the sign choice and zero guard must survive");
    }

    #[test]
    fn only_defined_raw_load_lanes_prove_a_square() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let h = s.root_srv_handle(0);
        let zero = s.m.i32(0);
        let undef = s.m.undef(s.t.i32);
        for (addr, lane, expected) in [(zero, 0, true), (zero, 1, false), (undef, 0, false)] {
            let load = s.raw_buffer_load_i32(b, h, addr, 1, 4, true);
            let word = s.m.extract(b, load, lane);
            let x = s.m.cast(b, Cast::Bitcast, word, s.t.f32);
            assert_eq!(s.m.legacy_product_is_exact(x, x, None), expected, "{addr:?} lane {lane}");
        }
    }

    #[test]
    fn float_loads_and_arithmetic_require_defined_inputs_to_prove_a_square() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let h = s.root_srv_handle(0);
        let zero = s.m.i32(0);
        let undef = s.m.undef(s.t.i32);
        let mask = s.m.i8(1);
        let align = s.m.i32(4);
        let load = s.op(
            b,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &[h, zero, undef, mask, align],
        );
        let denominator = s.m.f32(2f32.to_bits());
        let signed = s.m.cast(b, Cast::SiToFp, zero, s.t.f32);
        for lane in [0, 1] {
            let value = s.m.extract(b, load, lane);
            let diff = s.m.bin(b, Bin::Sub, signed, value);
            let product = s.m.bin(b, Bin::Mul, diff, value);
            let div = s.m.bin(b, Bin::SDiv, product, denominator);
            assert_eq!(s.m.is_legacy_square(div, div), lane == 0);
        }
        let int_div = s.m.bin(b, Bin::SDiv, align, zero);
        assert!(!s.m.is_legacy_square(int_div, int_div));
    }

    #[test]
    fn shared_inputs_consume_one_proof_slot_per_instruction() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let (xi, _) = load_two_u32s(&mut s, b);
        let mut x = s.m.cast(s.entry, Cast::UiToFp, xi, s.t.f32);
        for _ in 0..5 {
            x = s.m.bin(s.entry, Bin::Add, x, x);
        }
        assert!(s.m.float_nonneg_info(x).nonneg_zero);
        let wider = s.m.bin(s.entry, Bin::Add, x, x);
        assert!(s.m.float_nonneg_info(wider).nonneg_zero);
        assert!(s.m.is_legacy_square(wider, wider));
        let mut memo = ProofMemo::new();
        assert!(s.m.float_nonneg_rec(wider, 8, &mut memo).nonneg_zero);
        assert_eq!(memo.len, 7, "one conversion and six additions");
        let mut deep = wider;
        for _ in 0..32 {
            deep = s.m.bin(b, Bin::Add, deep, deep);
        }
        assert!(!s.m.float_nonneg_info(deep).nonneg_zero);
        assert!(!s.m.is_legacy_square(deep, deep));
    }

    #[test]
    fn phi_and_select_require_every_arm_and_cycles_do_not_prove_a_square() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let ty = s.t.f32;
        let one = s.m.f32(1f32.to_bits());
        let minus_zero = s.m.f32((-0f32).to_bits());
        let (x, y) = load_two_u32s(&mut s, b);
        let cond = s.m.cmp(b, pred::EQ, x, y);
        let positive = s.m.cast(b, Cast::UiToFp, x, ty);
        let select = s.m.select(b, cond, one, positive);
        assert!(s.m.float_nonneg_info(select).nonneg_zero);
        assert!(s.m.is_legacy_square(select, select));
        let signed = s.m.select(b, cond, one, minus_zero);
        assert!(!s.m.float_nonneg_info(signed).nonneg_zero);
        let phi = s.m.phi(b, ty);
        s.m.set_phi(phi, vec![(one, 0), (positive, 1)]);
        assert!(s.m.float_nonneg_info(phi).nonneg_zero);
        assert!(s.m.is_legacy_square(phi, phi));
        let undef = s.m.undef(ty);
        let tainted = s.m.phi(b, ty);
        s.m.set_phi(tainted, vec![(one, 0), (undef, 1)]);
        assert!(!s.m.is_legacy_square(tainted, tainted));
        let cycle = s.m.phi(b, ty);
        s.m.set_phi(cycle, vec![(one, 0), (cycle, 1)]);
        assert!(!s.m.float_nonneg_info(cycle).nonneg_zero);
        assert!(!s.m.is_legacy_square(cycle, cycle));
        for n in [8, 9] {
            let many = s.m.phi(b, ty);
            s.m.set_phi(many, (0..n).map(|i| (one, i)).collect());
            assert_eq!(s.m.float_nonneg_info(many).nonneg_zero, n == 8);
            assert_eq!(s.m.is_legacy_square(many, many), n == 8);
        }
    }

    #[test]
    fn clamp_needs_a_strictly_positive_lower_limit_to_exclude_negative_zero() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let ty = s.t.f32;
        let (bits, _) = load_two_u32s(&mut s, b);
        let x = s.m.cast(b, Cast::Bitcast, bits, ty);
        let one = s.m.f32(1f32.to_bits());
        for lo in [0.0f32, 0.25] {
            let lower = s.m.f32(lo.to_bits());
            let high = s.op(b, "binary.f32", Attr::ReadNone, ty, 36, &[x, one]);
            let low = s.op(b, "binary.f32", Attr::ReadNone, ty, 35, &[x, lower]);
            for clamp in [
                s.op(b, "binary.f32", Attr::ReadNone, ty, 35, &[lower, high]),
                s.op(b, "binary.f32", Attr::ReadNone, ty, 36, &[low, one]),
            ] {
                let proof = s.m.float_nonneg_info(clamp);
                assert_eq!(proof.bound, Some(0.0));
                assert_eq!(proof.nonneg_zero, lo > 0.0);
                assert_eq!(proof.unit_interval, lo > 0.0);
            }
        }
    }

    #[test]
    fn trig_mad_and_bitcasts_keep_sign_and_range_proofs_separate() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let ty = s.t.f32;
        let (bits, _) = load_two_u32s(&mut s, b);
        let f = s.m.cast(b, Cast::UiToFp, bits, ty);
        let word = s.m.cast(b, Cast::Bitcast, f, s.t.i32);
        let round_trip = s.m.cast(b, Cast::Bitcast, word, ty);
        assert!(s.m.float_nonneg_info(round_trip).nonneg_zero);
        let unknown = s.m.cast(b, Cast::Bitcast, bits, ty);
        assert!(!s.m.float_nonneg_info(unknown).nonneg_zero);
        let neg = s.m.f32((-1f32).to_bits());
        for op in [12, 13] {
            let trig = s.op(b, "unary.f32", Attr::ReadNone, ty, op, &[f]);
            let proof = s.m.float_nonneg_info(trig);
            assert_eq!(proof.bound, Some(0.0));
            assert!(!proof.nonneg_zero);
            let unbounded = s.op(b, "unary.f32", Attr::ReadNone, ty, op, &[unknown]);
            assert!(s.m.float_nonneg_info(unbounded).bound.is_none());
            for addend in [f, neg] {
                let mad = s.op(b, "tertiary.f32", Attr::ReadNone, ty, 46, &[trig, trig, addend]);
                let result = s.m.float_nonneg_info(mad);
                assert!(result.bound.is_some());
                assert_eq!(result.nonneg_zero, addend == f);
            }
        }
    }

    #[test]
    fn shifts_need_an_in_range_constant_count_for_a_stable_square() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let (bits, _) = load_two_u32s(&mut s, b);
        for n in [0, 31, 32, 33] {
            let count = s.m.i32(n);
            for op in [Bin::Shl, Bin::LShr] {
                let shifted = s.m.bin(b, op, bits, count);
                let value = s.m.cast(b, Cast::Bitcast, shifted, s.t.f32);
                assert_eq!(s.m.is_legacy_square(value, value), n < 32);
            }
        }
    }

    #[test]
    fn saturate_literal_zero_keeps_its_sign_through_a_single_guard() {
        for (bits, expected_guards) in [(0x8000_0000, 1), (0, 0)] {
            let mut s = Shader::new(false);
            let b = s.entry;
            let x = s.m.f32(bits);
            let sat = s.op(b, "unary.f32", Attr::ReadNone, s.t.f32, 7, &[x]);
            let zero = s.m.f32(0);
            let half = s.m.f32(0.5f32.to_bits());
            let product = s.m.bin(b, Bin::Mul, half, sat);
            let cond = s.m.cmp(b, pred::OEQ, zero, sat);
            let out = s.m.select(b, cond, zero, product);
            sink_f32(&mut s, b, out);
            s.m.terminate(b, Term::Ret);
            s.m.optimise(FOLD | DEAD);
            assert_eq!(count_selects(&s.m), expected_guards, "Saturate({bits:#010x})");
        }
    }

    #[test]
    fn saturate_keeps_signed_zero_guards() {
        // DXC's min(x, 1) then max(result, 0) may keep the first operand
        // on a tie. The guard compares equal but the product has bit 31 set.
        let x = f32::from_bits(0x8000_0000);
        let product = x * 0.5;
        assert_eq!(product.to_bits(), 0x8000_0000);
        assert_eq!((if x == 0.0 { 0.0 } else { product }).to_bits(), 0);

        for case in ["half", "both", "inverse", "exp", "abs", "square"] {
            let mut s = Shader::new(false);
            let b = s.entry;
            let ty = s.t.f32;
            let (xi, yi) = load_two_u32s(&mut s, b);
            let x = s.m.cast(b, Cast::Bitcast, xi, ty);
            let y = s.m.cast(b, Cast::Bitcast, yi, ty);
            let sx = s.op(b, "unary.f32", Attr::ReadNone, ty, 7, &[x]);
            let sy = s.op(b, "unary.f32", Attr::ReadNone, ty, 7, &[y]);
            let half = s.m.f32(0.5f32.to_bits());
            let one = s.m.f32(1.0f32.to_bits());
            let (a, other, guards) = match case {
                "half" => (sx, half, 1),
                "both" => (sx, sy, 1),
                "inverse" => (s.m.bin(b, Bin::Sub, one, sx), sy, 1),
                "exp" => (s.op(b, "unary.f32", Attr::ReadNone, ty, 21, &[sx]), sy, 1),
                "abs" => (s.op(b, "unary.f32", Attr::ReadNone, ty, 6, &[sx]), half, 0),
                _ => (sx, sx, 0),
            };
            let out = emit_legacy_mul(&mut s, b, a, other);
            sink_f32(&mut s, b, out);
            s.m.terminate(b, Term::Ret);
            s.m.optimise(FOLD | DEAD);
            assert_eq!(count_selects(&s.m), guards, "{case}");
        }
    }

    #[test]
    fn saturate_proves_range_separately_from_zero_sign() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let ty = s.t.f32;
        for (bits, clear_sign) in [
            (0x8000_0000, false), // -0
            (0x8000_0001, false), // can flush to -0
            (0x0000_0000, true),
            (0x3f00_0000, true),
            (0x7f80_0000, true), // +Inf clamps to 1
            (0xff80_0000, false), // no sign proof required
            (0x7fc0_0000, false), // no sign proof required
        ] {
            let x = s.m.f32(bits);
            let sat = s.op(b, "unary.f32", Attr::ReadNone, ty, 7, &[x]);
            let p = s.m.float_nonneg_info(sat);
            assert_eq!(p.bound, Some(0.0), "{bits:#x}");
            assert!(p.unit_interval, "{bits:#x}");
            assert_eq!(p.nonneg_zero, clear_sign, "{bits:#x}");
        }
    }

    #[test]
    fn folds_all_bit_exact_positive_cases() {
        let run_case = |kind: u8| -> usize {
            let mut s = Shader::new(false);
            let b = s.entry;
            let f32t = s.t.f32;
            let (xi, yi) = load_two_u32s(&mut s, b);
            let xf = s.m.cast(b, Cast::Bitcast, xi, f32t);
            let yf = s.m.cast(b, Cast::Bitcast, yi, f32t);
            let sat_x = s.op(b, "unary.f32", Attr::ReadNone, f32t, 7, &[xf]);
            let abs_y = s.op(b, "unary.f32", Attr::ReadNone, f32t, 6, &[yf]);
            let sat_y = s.op(b, "unary.f32", Attr::ReadNone, f32t, 7, &[abs_y]);
            let abs_x = s.op(b, "unary.f32", Attr::ReadNone, f32t, 6, &[xf]);
            let half = s.m.f32(0.5f32.to_bits());
            let one = s.m.f32(1.0f32.to_bits());
            let two = s.m.f32(2.0f32.to_bits());

            let out = match kind {
                // 0: Both saturates have an independent sign proof.
                0 => {
                    let sx = s.op(b, "unary.f32", Attr::ReadNone, f32t, 7, &[abs_x]);
                    emit_legacy_mul(&mut s, b, sx, sat_y)
                }
                // 1: (1.0 - saturate(x)) * saturate(abs(y))
                1 => {
                    let inv = s.m.bin(b, Bin::Sub, one, sat_x);
                    emit_legacy_mul(&mut s, b, inv, sat_y)
                }
                // 2: FAbs(x) * 0.5 (single-factor guard after const-fold of 0.5 == 0.0)
                2 => emit_legacy_mul(&mut s, b, abs_x, half),
                // 3: UiToFp(u32) * 2.0
                3 => {
                    let u = s.m.cast(b, Cast::UiToFp, xi, f32t);
                    emit_legacy_mul(&mut s, b, u, two)
                }
                // 4: Sqrt(FAbs(x)) * 0.5
                4 => {
                    let sq = s.op(b, "unary.f32", Attr::ReadNone, f32t, 24, &[abs_x]);
                    emit_legacy_mul(&mut s, b, sq, half)
                }
                // 5: Exp(saturate(x)) * saturate(abs(y))
                5 => {
                    let ex = s.op(b, "unary.f32", Attr::ReadNone, f32t, 21, &[sat_x]);
                    emit_legacy_mul(&mut s, b, ex, sat_y)
                }
                // 6: FMax(x, 0.001) * 0.5
                6 => {
                    let eps = s.m.f32(0.001f32.to_bits());
                    let mx = s.op(b, "binary.f32", Attr::ReadNone, f32t, 35, &[xf, eps]);
                    emit_legacy_mul(&mut s, b, mx, half)
                }
                // 7: (x * x) * 2.0
                7 => {
                    let sq = s.m.bin(b, Bin::Mul, xf, xf);
                    emit_legacy_mul(&mut s, b, sq, two)
                }
                // 8: divide two converted unsigned inputs' first factor by 255.
                8 => {
                    let numerator = s.m.cast(b, Cast::UiToFp, xi, f32t);
                    let factor = s.m.cast(b, Cast::UiToFp, yi, f32t);
                    let k255 = s.m.f32(255.0f32.to_bits());
                    let q = s.m.bin(b, Bin::SDiv, numerator, k255);
                    emit_legacy_mul(&mut s, b, q, factor)
                }
                // 9: squaring `mleg(xf, xf)` (e.g. equal factors after CSE)
                9 => emit_legacy_mul(&mut s, b, xf, xf),
                // 10: Rsqrt(FAbs(x)) * 0.5 (unbounded nonneg_zero with positive normal const)
                _ => {
                    let rsq = s.op(b, "unary.f32", Attr::ReadNone, f32t, 25, &[abs_x]);
                    emit_legacy_mul(&mut s, b, rsq, half)
                }
            };
            sink_f32(&mut s, b, out);
            s.m.terminate(b, Term::Ret);
            s.m.optimise(FOLD | DEAD);
            count_selects(&s.m)
        };

        for kind in 0..=10u8 {
            assert_eq!(run_case(kind), 0, "positive case {kind} must fold away select");
        }
    }

    #[test]
    fn refuses_all_unsafe_neg_zero_subnormal_inf_nan_traps() {
        let run_trap = |trap: u8| -> usize {
            let mut s = Shader::new(false);
            let b = s.entry;
            let f32t = s.t.f32;
            let (xi, yi) = load_two_u32s(&mut s, b);
            let xf = s.m.cast(b, Cast::Bitcast, xi, f32t);
            let yf = s.m.cast(b, Cast::Bitcast, yi, f32t);
            let abs_x = s.op(b, "unary.f32", Attr::ReadNone, f32t, 6, &[xf]);
            // Do not let a missing sign proof mask the trap under test.
            let sat_x = s.op(b, "unary.f32", Attr::ReadNone, f32t, 7, &[abs_x]);
            let abs_y = s.op(b, "unary.f32", Attr::ReadNone, f32t, 6, &[yf]);
            let sat_y = s.op(b, "unary.f32", Attr::ReadNone, f32t, 7, &[abs_y]);
            let half = s.m.f32(0.5f32.to_bits());
            let neg_half = s.m.f32((-0.5f32).to_bits());
            let zero = s.m.f32(0);

            let out = match trap {
                // 0: FMax(x, +0.0) can preserve -0.0 under IEEE-754-2008 maxNum
                0 => {
                    let mx = s.op(b, "binary.f32", Attr::ReadNone, f32t, 35, &[xf, zero]);
                    emit_legacy_mul(&mut s, b, mx, half)
                }
                // 1: SiToFp can be negative -> (-1.0) * (+0.0) = -0.0
                1 => {
                    let si = s.m.cast(b, Cast::SiToFp, xi, f32t);
                    emit_legacy_mul(&mut s, b, si, sat_y)
                }
                // 2: negative constant factor (-0.5) * (+0.0) = -0.0
                2 => emit_legacy_mul(&mut s, b, sat_x, neg_half),
                // 3: dynamic value capped by a positive subnormal can be +0.0/subnormal -> (+0.0) * (+Inf) = NaN
                3 => {
                    let sub = s.m.f32(0x0000_0001);
                    let small = s.op(b, "binary.f32", Attr::ReadNone, f32t, 36, &[sat_y, sub]);
                    emit_legacy_mul(&mut s, b, abs_x, small)
                }
                // 4: Sqrt(unknown) can return -0.0 for x = -0.0
                4 => {
                    let sq = s.op(b, "unary.f32", Attr::ReadNone, f32t, 24, &[xf]);
                    emit_legacy_mul(&mut s, b, sq, half)
                }
                // 5: Rsqrt(unknown) can return -Inf for x = -0.0
                5 => {
                    let rsq = s.op(b, "unary.f32", Attr::ReadNone, f32t, 25, &[xf]);
                    emit_legacy_mul(&mut s, b, rsq, half)
                }
                // 6: Exp(unknown) can be +Inf -> (+Inf) * (+0.0) = NaN
                6 => {
                    let ex = s.op(b, "unary.f32", Attr::ReadNone, f32t, 21, &[xf]);
                    emit_legacy_mul(&mut s, b, ex, sat_y)
                }
                // 7: FDiv by tiny normal constant (1e-35) can overflow UiToFp to +Inf
                7 => {
                    let ui = s.m.cast(b, Cast::UiToFp, xi, f32t);
                    let tiny = s.m.f32(1e-35f32.to_bits());
                    let q = s.m.bin(b, Bin::SDiv, ui, tiny);
                    emit_legacy_mul(&mut s, b, q, sat_y)
                }
                // 8: FDiv sat_x / f32::MIN_POSITIVE hits bound 0 - (-126) = 126 (must stay unbounded)
                8 => {
                    let min_pos = s.m.f32(f32::MIN_POSITIVE.to_bits());
                    let q = s.m.bin(b, Bin::SDiv, sat_x, min_pos);
                    emit_legacy_mul(&mut s, b, q, sat_y)
                }
                // 9: FAbs(x) * saturate(abs(y)): FAbs(x) can be +Inf, and +Inf * +0.0 = NaN
                9 => emit_legacy_mul(&mut s, b, abs_x, sat_y),
                // 10: arbitrary unknown floats
                10 => emit_legacy_mul(&mut s, b, xf, yf),
                // 11: Round(unknown) can return -0.0 for x = -0.1
                11 => {
                    let rn = s.op(b, "unary.f32", Attr::ReadNone, f32t, 26, &[xf]);
                    emit_legacy_mul(&mut s, b, rn, half)
                }
                // 12: Frc(unknown) can be NaN for x = ±Inf
                _ => {
                    let fr = s.op(b, "unary.f32", Attr::ReadNone, f32t, 22, &[xf]);
                    emit_legacy_mul(&mut s, b, fr, sat_y)
                }
            };
            sink_f32(&mut s, b, out);
            s.m.terminate(b, Term::Ret);
            s.m.optimise(FOLD | DEAD);
            count_selects(&s.m)
        };

        for trap in 0..=12u8 {
            assert_eq!(run_trap(trap), 1, "unsafe trap {trap} MUST NOT fold");
        }

        // Direct two-factor check: positive subnormal constant is NOT treated as
        // `is_pos_normal_f32_const`, so `mleg(FAbs(x), +min_subnormal)` must not fold.
        let mut s = Shader::new(false);
        let b = s.entry;
        let f32t = s.t.f32;
        let (xi, _) = load_two_u32s(&mut s, b);
        let xf = s.m.cast(b, Cast::Bitcast, xi, f32t);
        let abs_x = s.op(b, "unary.f32", Attr::ReadNone, f32t, 6, &[xf]);
        let sub = s.m.f32(0x0000_0001);
        assert!(!s.m.legacy_product_is_exact(abs_x, sub, None));

        // `FMin(FAbs(a), FAbs(b)) == 0.0` guard must NOT fold even for non-negative
        // finite factors (DXIL allows FMin to flush subnormals such as 0x0000_0001
        // while fmul(0x0000_0001, f32::MAX) may stay non-zero).
        let mut s_fmin = Shader::new(false);
        let bf = s_fmin.entry;
        let f32t = s_fmin.t.f32;
        let (xi, yi) = load_two_u32s(&mut s_fmin, bf);
        let xf = s_fmin.m.cast(bf, Cast::Bitcast, xi, f32t);
        let yf = s_fmin.m.cast(bf, Cast::Bitcast, yi, f32t);
        let abs_x = s_fmin.op(bf, "unary.f32", Attr::ReadNone, f32t, 6, &[xf]);
        let abs_y = s_fmin.op(bf, "unary.f32", Attr::ReadNone, f32t, 6, &[yf]);
        let sat_x = s_fmin.op(bf, "unary.f32", Attr::ReadNone, f32t, 7, &[abs_x]);
        let sat_y = s_fmin.op(bf, "unary.f32", Attr::ReadNone, f32t, 7, &[abs_y]);
        let out_fmin = emit_legacy_mul_fmin(&mut s_fmin, bf, sat_x, sat_y);
        sink_f32(&mut s_fmin, bf, out_fmin);
        let min_sub = s_fmin.m.f32(0x0000_0001);
        let fmax = s_fmin.m.f32(f32::MAX.to_bits());
        let out_sub = emit_legacy_mul_fmin(&mut s_fmin, bf, min_sub, fmax);
        sink_f32(&mut s_fmin, bf, out_sub);
        s_fmin.m.terminate(bf, Term::Ret);
        s_fmin.m.optimise(FOLD | DEAD);
        assert_eq!(
            count_selects(&s_fmin.m),
            2,
            "FMin(FAbs(a), FAbs(b)) == 0 guard must keep select (including 0x0000_0001 * f32::MAX)"
        );
    }

    #[test]
    fn legacy_fdiv_bounds_straddle_powers_of_two() {
        let mut s = Shader::new(false);
        let one = s.m.f32(1.0_f32.to_bits());
        for exp in [-20, -1, 0, 1, 4, 23, 60] {
            let power = 2.0_f32.powi(exp).to_bits();
            for (bits, top, inverse) in [
                (power - 1, exp, 1 - exp),
                (power, exp, -exp),
                (power + 1, exp + 1, -exp),
            ] {
                let k = s.m.f32(bits);
                let quotient = s.m.bin(s.entry, Bin::SDiv, one, k);
                assert_eq!(s.m.float_nonneg_info(k).bound, Some(top as f32), "{bits:#x}");
                assert_eq!(s.m.float_nonneg_info(quotient).bound, Some(inverse as f32), "1 / {bits:#x}");
            }
        }
    }

    #[test]
    fn legacy_fdiv_keeps_signed_overflow_and_underflow_guards() {
        for d in [-255.0_f32, 0.0, -0.0, f32::MIN_POSITIVE, f32::MAX, f32::INFINITY, f32::NAN] {
            let mut s = Shader::new(false);
            let b = s.entry;
            let (x, y) = load_two_u32s(&mut s, b);
            let x = s.m.cast(b, Cast::UiToFp, x, s.t.f32);
            let y = s.m.cast(b, Cast::UiToFp, y, s.t.f32);
            let k = s.m.f32(d.to_bits());
            let q = s.m.bin(b, Bin::SDiv, x, k);
            let out = emit_legacy_mul(&mut s, b, q, y);
            sink_f32(&mut s, b, out);
            s.m.terminate(b, Term::Ret);
            s.m.optimise(FOLD | DEAD);
            assert_eq!(count_selects(&s.m), 1, "guard lost for divisor {d:?}");
        }
    }

    #[test]
    fn branch_on_negated_condition_swaps_targets() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let then = s.m.new_block();
        let other = s.m.new_block();
        let (x, y) = load_two_u32s(&mut s, b);
        let c = s.m.cmp(b, pred::EQ, x, y);
        let i1t = s.m.int(1);
        let one = s.m.int_const(i1t, 1);
        let not_c = s.m.bin(b, Bin::Xor, c, one);
        s.m.terminate(b, Term::CondBr(not_c, then, other));
        s.m.terminate(then, Term::Ret);
        s.m.terminate(other, Term::Ret);

        assert!(s.m.branch_on_plain_conditions());
        assert!(matches!(
            s.m.blocks[b].term,
            Some(Term::CondBr(cond, t, f)) if cond == c && t == other && f == then
        ));
        assert!(!s.m.branch_on_plain_conditions());

        let not_not_c = s.m.bin(b, Bin::Xor, one, not_c);
        s.m.blocks[b].term = Some(Term::CondBr(not_not_c, then, other));
        assert!(s.m.branch_on_plain_conditions());
        assert!(matches!(
            s.m.blocks[b].term,
            Some(Term::CondBr(cond, t, f)) if cond == c && t == then && f == other
        ));

        s.m.blocks[b].term = Some(Term::CondBr(not_c, then, then));
        assert!(!s.m.branch_on_plain_conditions());
    }
}

/// Direct tests of the helpers every pass leans on, written before the passes
/// move out of this file (`opt/`): they pin what each one answers today.
#[cfg(test)]
mod hot_path_tests {
    use super::*;
    use crate::emit::bitcode::Rmw;

    #[test]
    fn dominates_follows_the_idom_chain_and_rejects_unreached_blocks() {
        // 0 -> {1, 3}; 1 -> 2; 3 -> 5; block 4 is not reached.
        let idom = [0, 0, 1, 0, usize::MAX, 3];
        assert!(dominates(&idom, 0, 2));
        assert!(dominates(&idom, 1, 2));
        assert!(dominates(&idom, 2, 2));
        assert!(dominates(&idom, 0, 0));
        assert!(dominates(&idom, 3, 5));
        assert!(!dominates(&idom, 2, 1));
        assert!(!dominates(&idom, 1, 3));
        assert!(!dominates(&idom, 1, 5));
        assert!(!dominates(&idom, 5, 3));
        // An unreached block neither dominates nor is dominated, itself included.
        assert!(!dominates(&idom, 0, 4));
        assert!(!dominates(&idom, 4, 0));
        assert!(!dominates(&idom, 4, 4));
        // Out of range on either side.
        assert!(!dominates(&idom, 0, 9));
        assert!(!dominates(&idom, 9, 0));
        // A block that is its own dominator without being the entry ends the walk.
        assert!(!dominates(&[0, 1], 0, 1));
        assert!(dominates(&[0, 1], 1, 1));
    }

    #[test]
    fn resolve_follows_replacements_to_the_end_of_the_chain() {
        let repl = [
            Some(V::Inst(1)),
            Some(V::Inst(2)),
            None,
            Some(V::Const(7)),
            Some(V::Func(2)),
        ];
        assert_eq!(resolve(&repl, V::Inst(0)), V::Inst(2));
        assert_eq!(resolve(&repl, V::Inst(1)), V::Inst(2));
        assert_eq!(resolve(&repl, V::Inst(2)), V::Inst(2));
        assert_eq!(resolve(&repl, V::Inst(3)), V::Const(7));
        assert_eq!(resolve(&repl, V::Inst(4)), V::Func(2));
        // Only an instruction is looked up: the rest stand for themselves.
        assert_eq!(resolve(&repl, V::Const(0)), V::Const(0));
        assert_eq!(resolve(&repl, V::Global(1)), V::Global(1));
        assert_eq!(resolve(&repl, V::Func(9)), V::Func(9));
        assert_eq!(resolve(&[], V::Const(3)), V::Const(3));
    }

    #[test]
    fn map_operands_visits_every_operand_once_in_order_for_each_op_kind() {
        let mut m = Module::default();
        let ty = m.int(32);
        let (a, b, c) = (V::Inst(1), V::Const(2), V::Global(3));
        let shift = |v: V| match v {
            V::Inst(n) => V::Inst(n + 100),
            V::Const(n) => V::Const(n + 100),
            V::Global(n) => V::Global(n + 100),
            V::Func(n) => V::Func(n + 100),
        };
        // (the op, the operands in the order it reads them, the op after)
        let cases: Vec<(Op, Vec<V>, Op)> = vec![
            (
                Op::Bin(Bin::Add, a, b),
                vec![a, b],
                Op::Bin(Bin::Add, shift(a), shift(b)),
            ),
            (
                Op::Cmp(pred::IULT, b, a),
                vec![b, a],
                Op::Cmp(pred::IULT, shift(b), shift(a)),
            ),
            (Op::Store(c, a), vec![c, a], Op::Store(shift(c), shift(a))),
            (
                Op::AtomicRmw(Rmw::Add, c, b),
                vec![c, b],
                Op::AtomicRmw(Rmw::Add, shift(c), shift(b)),
            ),
            (
                Op::Cast(Cast::ZExt, a),
                vec![a],
                Op::Cast(Cast::ZExt, shift(a)),
            ),
            (Op::Extract(a, 3), vec![a], Op::Extract(shift(a), 3)),
            (Op::Load(c), vec![c], Op::Load(shift(c))),
            (
                Op::Select(a, b, c),
                vec![a, b, c],
                Op::Select(shift(a), shift(b), shift(c)),
            ),
            (
                Op::CmpXchg(c, a, b),
                vec![c, a, b],
                Op::CmpXchg(shift(c), shift(a), shift(b)),
            ),
            (
                Op::Call(5, vec![a, b, c]),
                vec![a, b, c],
                Op::Call(5, vec![shift(a), shift(b), shift(c)]),
            ),
            (Op::Call(5, vec![]), vec![], Op::Call(5, vec![])),
            // A phi's blocks are not operands.
            (
                Op::Phi(vec![(a, 4), (b, 6)]),
                vec![a, b],
                Op::Phi(vec![(shift(a), 4), (shift(b), 6)]),
            ),
            // A `getelementptr`'s type is not one either; the pointer comes first.
            (
                Op::Gep(ty, c, vec![a, b]),
                vec![c, a, b],
                Op::Gep(ty, shift(c), vec![shift(a), shift(b)]),
            ),
        ];
        for (mut op, order, after) in cases {
            let before = format!("{op:?}");
            let mut seen = Vec::new();
            map_operands(&mut op, |v| {
                seen.push(v);
                shift(v)
            });
            assert_eq!(seen, order, "{before}");
            assert_eq!(format!("{op:?}"), format!("{after:?}"), "{before}");
        }
    }

    #[test]
    fn mask_and_signed_cover_every_width_up_to_64_bits() {
        assert_eq!(mask(0), 0);
        assert_eq!(mask(1), 1);
        assert_eq!(mask(8), 0xff);
        assert_eq!(mask(32), 0xffff_ffff);
        assert_eq!(mask(63), (1 << 63) - 1);
        assert_eq!(mask(64), u64::MAX);
        assert_eq!(mask(100), u64::MAX);
        assert_eq!(signed(1, 1), -1);
        assert_eq!(signed(1, 0), 0);
        assert_eq!(signed(8, 0x7f), 127);
        assert_eq!(signed(8, 0x80), -128);
        assert_eq!(signed(8, 0xff), -1);
        assert_eq!(signed(32, 0x8000_0000), i64::from(i32::MIN));
        assert_eq!(signed(32, 0x7fff_ffff), i64::from(i32::MAX));
        assert_eq!(signed(64, u64::MAX), -1);
        assert_eq!(signed(64, 5), 5);
    }

    fn func(m: &mut Module, name: &str, attr: Option<Attr>) -> Func {
        Func {
            name: name.into(),
            ty: m.int(32),
            attr,
            body: false,
        }
    }

    #[test]
    fn effect_classifies_a_call_by_its_attribute_and_name() {
        let mut m = Module::default();
        let mut e = |name: &str, attr: Option<Attr>| {
            let f = func(&mut m, name, attr);
            effect(&f)
        };
        assert_eq!(e("dx.op.sin.f32", Some(Attr::ReadNone)), Effect::Pure);
        // `readnone` wins even over a wave name.
        assert_eq!(e("dx.op.waveGetLaneIndex", Some(Attr::ReadNone)), Effect::Pure);
        assert_eq!(e("dx.op.cbufferLoadLegacy.f32", Some(Attr::ReadOnly)), Effect::Pure);
        assert_eq!(e("dx.op.getDimensions", Some(Attr::ReadOnly)), Effect::Pure);
        assert_eq!(e("dx.op.bufferLoad.i32", Some(Attr::ReadOnly)), Effect::Reads);
        assert_eq!(e("dx.op.waveReadLaneAt.i32", Some(Attr::ReadOnly)), Effect::Lanes);
        // `readonly` with a quad name is only a read.
        assert_eq!(e("dx.op.quadOp.i32", Some(Attr::ReadOnly)), Effect::Reads);
        // Declared with the attribute of calls that have effects, and have none.
        assert_eq!(e("dx.op.waveActiveOp.i32", Some(Attr::NoUnwind)), Effect::Lanes);
        assert_eq!(e("dx.op.quadOp.i32", None), Effect::Lanes);
        assert_eq!(e("waveAllTrue", None), Effect::Lanes);
        assert_eq!(e("dx.op.bufferStore.i32", Some(Attr::NoUnwind)), Effect::Writes);
        assert_eq!(e("dx.op.barrier", Some(Attr::NoDuplicate)), Effect::Writes);
        assert_eq!(e("unknown", None), Effect::Writes);
    }

    #[test]
    fn may_end_lane_is_false_only_for_barriers_outputs_and_resource_writes() {
        let mut m = Module::default();
        let mut ends = |name: &str| {
            let f = func(&mut m, name, None);
            may_end_lane(&f)
        };
        for name in [
            "dx.op.barrier",
            "barrier",
            "dx.op.storeOutput.f32",
            "dx.op.storeVertexOutput.f32",
            "dx.op.storePrimitiveOutput.f32",
            "dx.op.emitIndices",
            "dx.op.setMeshOutputCounts",
            "dx.op.emitStream",
            "dx.op.cutStream",
            "dx.op.bufferStore.i32",
            "dx.op.rawBufferStore.i32",
            "dx.op.textureStore.f32",
            "dx.op.atomicBinOp.i32",
            "dx.op.atomicCompareExchange.i32",
        ] {
            assert!(!ends(name), "{name}");
        }
        for name in [
            "dx.op.discard",
            "dx.op.bufferLoad.i32",
            "dx.op.waveActiveOp.i32",
            "dx.op.sin.f32",
            "main",
        ] {
            assert!(ends(name), "{name}");
        }
    }

    #[test]
    fn has_effect_holds_for_stores_atomics_and_calls_that_write() {
        let mut m = Module::default();
        let ty = m.int(32);
        let (p, v) = (V::Const(0), V::Const(1));
        let ops = [
            Op::Store(p, v),
            Op::AtomicRmw(Rmw::Add, p, v),
            Op::CmpXchg(p, v, v),
            Op::Call(1, vec![v]),
            Op::Call(0, vec![v]),
            Op::Call(2, vec![v]),
            Op::Call(3, vec![v]),
            Op::Load(p),
            Op::Bin(Bin::Add, v, v),
            Op::Cmp(pred::IULT, v, v),
        ];
        for op in ops {
            m.insts.push(Inst { ty, op });
        }
        let effects = [Effect::Pure, Effect::Writes, Effect::Reads, Effect::Lanes];
        let held: Vec<bool> = (0..m.insts.len() as u32)
            .map(|i| m.has_effect(&effects, i))
            .collect();
        assert_eq!(
            held,
            [true, true, true, true, false, false, false, false, false, false]
        );
    }

    #[test]
    fn int_k_reads_an_integer_constant_at_its_own_width() {
        let mut m = Module::default();
        let b = m.new_block();
        let (k5, kneg) = (m.i32(5), m.i32(u32::MAX));
        let (t, f) = (m.bool(true), m.bool(false));
        let byte = m.i8(0x80);
        assert_eq!(m.int_k(k5), Some((32, 5)));
        assert_eq!(m.int_k(kneg), Some((32, 0xffff_ffff)));
        assert_eq!(m.int_k(t), Some((1, 1)));
        assert_eq!(m.int_k(f), Some((1, 0)));
        assert_eq!(m.int_k(byte), Some((8, 0x80)));
        // An instruction, a global and a function are not constants.
        let sum = m.bin(b, Bin::Add, k5, k5);
        assert_eq!(m.int_k(sum), None);
        assert_eq!(m.int_k(V::Global(0)), None);
        assert_eq!(m.int_k(V::Func(0)), None);
        // `k` makes the constant of a width out of the low bits of a value.
        let ty = m.int(8);
        let wide = m.k(ty, 8, 0x1ff);
        assert_eq!(m.int_k(wide), Some((8, 0xff)));
        assert_eq!(m.k(ty, 8, 0xff), wide);
    }

    struct Bools {
        m: Module,
        b: usize,
    }

    fn bools() -> Bools {
        let mut m = Module::default();
        let b = m.new_block();
        Bools { m, b }
    }

    /// Two unknown comparisons (`x < y`, `y < z` on constants no pass has folded).
    fn two_compares(s: &mut Bools) -> (V, V) {
        let (x, y, z) = (s.m.i32(1), s.m.i32(2), s.m.i32(3));
        let c1 = s.m.cmp(s.b, pred::IULT, x, y);
        let c2 = s.m.cmp(s.b, pred::IULT, y, z);
        (c1, c2)
    }

    fn bit(f: &Facts, v: V) -> u8 {
        let V::Inst(i) = v else { panic!("not an instruction") };
        f.bits[i as usize]
    }

    #[test]
    fn learn_an_and_that_holds_makes_both_terms_hold() {
        let mut s = bools();
        let (c1, c2) = two_compares(&mut s);
        let both = s.m.bin(s.b, Bin::And, c1, c2);
        let repl = vec![None; s.m.insts.len()];
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, both, true, &mut facts, 8);
        assert_eq!([bit(&facts, both), bit(&facts, c1), bit(&facts, c2)], [2, 2, 2]);
        assert_eq!(facts.bits_undo.len(), 3);
        // Each comparison and its opposite are known, by canonical operands.
        for inst in &s.m.insts {
            if let Op::Cmp(p, a, b) = inst.op {
                assert_eq!(facts.compares.get(&canonical_cmp(p, a, b)), Some(&true));
                assert_eq!(facts.compares.get(&canonical_cmp(opposite(p), a, b)), Some(&false));
            }
        }
        assert_eq!(facts.compares.len(), facts.compares_undo.len());
    }

    #[test]
    fn learn_an_and_that_fails_says_nothing_of_its_terms() {
        let mut s = bools();
        let (c1, c2) = two_compares(&mut s);
        let both = s.m.bin(s.b, Bin::And, c1, c2);
        let repl = vec![None; s.m.insts.len()];
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, both, false, &mut facts, 8);
        assert_eq!([bit(&facts, both), bit(&facts, c1), bit(&facts, c2)], [1, 0, 0]);
        assert_eq!(facts.bits_undo, [both_id(both)]);
        assert!(facts.compares.is_empty());
    }

    fn both_id(v: V) -> u32 {
        let V::Inst(i) = v else { panic!("not an instruction") };
        i
    }

    #[test]
    fn learn_an_or_that_fails_makes_both_terms_fail() {
        let mut s = bools();
        let (c1, c2) = two_compares(&mut s);
        let either = s.m.bin(s.b, Bin::Or, c1, c2);
        let repl = vec![None; s.m.insts.len()];
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, either, false, &mut facts, 8);
        assert_eq!([bit(&facts, either), bit(&facts, c1), bit(&facts, c2)], [1, 1, 1]);
        // One that holds says nothing of them.
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, either, true, &mut facts, 8);
        assert_eq!([bit(&facts, either), bit(&facts, c1), bit(&facts, c2)], [2, 0, 0]);
    }

    #[test]
    fn learn_stops_at_depth_zero_and_keeps_a_bit_already_known() {
        let mut s = bools();
        let (c1, c2) = two_compares(&mut s);
        let both = s.m.bin(s.b, Bin::And, c1, c2);
        let repl = vec![None; s.m.insts.len()];
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, both, true, &mut facts, 0);
        assert_eq!([bit(&facts, both), bit(&facts, c1), bit(&facts, c2)], [2, 0, 0]);
        assert!(facts.compares.is_empty());
        // Depth 1 reaches the terms, which get their own bit and no more.
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, both, true, &mut facts, 1);
        assert_eq!([bit(&facts, c1), bit(&facts, c2)], [2, 2]);
        // A bit known already is kept, whatever is learnt after it.
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, both, false, &mut facts, 8);
        s.m.learn(&repl, both, true, &mut facts, 8);
        assert_eq!([bit(&facts, both), bit(&facts, c1), bit(&facts, c2)], [1, 0, 0]);
        assert_eq!(facts.bits_undo.len(), 1);
        // A constant is no instruction: nothing is noted.
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, V::Const(0), true, &mut facts, 8);
        assert!(facts.bits_undo.is_empty());
    }

    #[test]
    fn learn_looks_through_replacements_and_a_xor_with_a_constant() {
        let mut s = bools();
        let (c1, c2) = two_compares(&mut s);
        let yes = s.m.bool(true);
        let not_c1 = s.m.bin(s.b, Bin::Xor, c1, yes);
        let mut repl = vec![None; s.m.insts.len()];
        let mut facts = Facts::new(s.m.insts.len());
        // `!c1` holds, so `c1` does not.
        s.m.learn(&repl, not_c1, true, &mut facts, 8);
        assert_eq!([bit(&facts, not_c1), bit(&facts, c1)], [2, 1]);
        // `c2` stands for `c1` from here on: learning `c2` is learning `c1`.
        repl[both_id(c2) as usize] = Some(c1);
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, c2, true, &mut facts, 8);
        assert_eq!([bit(&facts, c1), bit(&facts, c2)], [2, 0]);
    }

    #[test]
    fn learn_a_select_with_a_constant_arm_pins_the_condition() {
        let mut s = bools();
        let (c, f) = two_compares(&mut s);
        let no = s.m.bool(false);
        let pick = s.m.select(s.b, c, no, f);
        let repl = vec![None; s.m.insts.len()];
        // `select(c, false, f)` holds only by taking `f`: `c` is false, `f` true.
        let mut facts = Facts::new(s.m.insts.len());
        s.m.learn(&repl, pick, true, &mut facts, 8);
        assert_eq!([bit(&facts, pick), bit(&facts, c), bit(&facts, f)], [2, 1, 2]);
    }
}

/// `drop_legacy_guards` (`opt/zero_sign.rs`).
#[cfg(test)]
mod zero_sign_tests {
    use super::*;

    /// How the host may differ and still be right: subnormals flushed or not,
    /// and which zero `FMax` / `FMin` give for two zeros of unlike signs.
    #[derive(Clone, Copy, Debug)]
    struct Host {
        flush: bool,
        first_on_tie: bool,
    }

    const HOSTS: [Host; 4] = [
        Host { flush: false, first_on_tie: false },
        Host { flush: false, first_on_tie: true },
        Host { flush: true, first_on_tie: false },
        Host { flush: true, first_on_tie: true },
    ];

    const EDGES: [u32; 16] = [
        0x0000_0000, 0x8000_0000, 0x3f80_0000, 0xbf80_0000, 0x3f00_0000, 0xc040_0000, 0x0080_0000, 0x8080_0000,
        0x0000_0001, 0x8000_0001, 0x7f7f_ffff, 0xff7f_ffff, 0x7f80_0000, 0xff80_0000, 0x7fc0_0000, 0x1e3c_e508,
    ];

    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 24) as usize % n
        }
    }

    /// A module of float code in one or several blocks, over [`Kit`].
    struct Maker {
        k: Kit,
        unary: V,
        binary: V,
        tertiary: V,
    }

    impl Maker {
        fn new() -> Self {
            let mut k = kit();
            let (i32t, f32t) = (k.m.int(32), k.m.float());
            let mut f = |name: &str, args: usize| {
                let mut types = vec![i32t];
                types.resize(1 + args, f32t);
                let ty = k.m.func_ty(f32t, types);
                k.m.ptr(ty);
                k.m.function(name, ty, Some(Attr::ReadNone), false)
            };
            let unary = f("dx.op.unary.f32", 1);
            let binary = f("dx.op.binary.f32", 2);
            let tertiary = f("dx.op.tertiary.f32", 3);
            Self { k, unary, binary, tertiary }
        }

        fn input_bits(&mut self, slot: u32) -> V {
            let (at, zero) = (self.k.m.i32(slot), self.k.m.i32(0));
            self.k.m.call(self.k.b, self.k.reads, vec![at, zero])
        }

        fn input(&mut self, slot: u32) -> V {
            let bits = self.input_bits(slot);
            let ty = self.k.m.float();
            self.k.m.cast(self.k.b, Cast::Bitcast, bits, ty)
        }

        fn constant(&mut self, x: f32) -> V {
            self.k.m.f32(x.to_bits())
        }

        fn unary(&mut self, code: u32, x: V) -> V {
            let code = self.k.m.i32(code);
            self.k.m.call(self.k.b, self.unary, vec![code, x])
        }

        fn binary(&mut self, code: u32, x: V, y: V) -> V {
            let code = self.k.m.i32(code);
            self.k.m.call(self.k.b, self.binary, vec![code, x, y])
        }

        fn mad(&mut self, x: V, y: V, z: V) -> V {
            let code = self.k.m.i32(46);
            self.k.m.call(self.k.b, self.tertiary, vec![code, x, y, z])
        }

        fn legacy(&mut self, x: V, y: V) -> V {
            let b = self.k.b;
            let zero = self.constant(0.0);
            let product = self.k.m.bin(b, Bin::Mul, x, y);
            let xz = self.k.m.cmp(b, pred::OEQ, x, zero);
            let yz = self.k.m.cmp(b, pred::OEQ, y, zero);
            let either = self.k.m.bin(b, Bin::Or, xz, yz);
            self.k.m.select(b, either, zero, product)
        }

        fn phi(&mut self, block: usize, edges: Vec<(V, usize)>) -> V {
            let ty = self.k.m.float();
            let phi = self.k.m.phi(block, ty);
            let V::Inst(i) = phi else { unreachable!() };
            self.k.m.insts[i as usize].op = Op::Phi(edges);
            phi
        }

        fn store_bits(&mut self, slot: u32, bits: V) {
            let at = self.k.m.i32(slot);
            self.k.m.call(self.k.b, self.k.writes, vec![at, bits]);
        }

        fn store(&mut self, slot: u32, x: V) {
            let ty = self.k.m.int(32);
            let bits = self.k.m.cast(self.k.b, Cast::Bitcast, x, ty);
            self.store_bits(slot, bits);
        }

        fn store_compare(&mut self, slot: u32, x: V, y: V) {
            let ty = self.k.m.int(32);
            let less = self.k.m.cmp(self.k.b, pred::OLT, x, y);
            let bits = self.k.m.cast(self.k.b, Cast::ZExt, less, ty);
            self.store_bits(slot, bits);
        }

        fn finish(mut self) -> Module {
            self.k.m.terminate(self.k.b, Term::Ret);
            self.k.m
        }
    }

    fn selects_and_zero_tests(m: &Module) -> (usize, usize) {
        let count = |f: fn(&Op) -> bool| {
            m.blocks.iter().flat_map(|b| &b.body).filter(|&&i| f(&m.insts[i as usize].op)).count()
        };
        (count(|op| matches!(op, Op::Select(..))), count(|op| matches!(op, Op::Cmp(pred::OEQ, ..))))
    }

    /// What `m` stores for `inputs`, every NaN as one.
    fn evaluate(m: &Module, inputs: &[u32], host: Host) -> Vec<(u32, u32)> {
        let flushed = |x: f32| if host.flush && x.is_subnormal() { 0.0_f32.copysign(x) } else { x };
        let one_nan = |x: f32| if x.is_nan() { 0x7fc0_0000 } else { x.to_bits() };
        let mut values = vec![0u32; m.insts.len()];
        let mut stored = Vec::new();
        let (mut before, mut at) = (usize::MAX, 0usize);
        for _ in 0..64 {
            let get = |values: &[u32], v: V| match v {
                V::Inst(i) => values[i as usize],
                _ => m.float_k(v).map(f32::to_bits).or(m.int_value(v).map(|x| x as u32)).expect("a constant"),
            };
            let joined: Vec<(u32, u32)> = m.blocks[at]
                .phis
                .iter()
                .map(|&p| {
                    let Op::Phi(incoming) = &m.insts[p as usize].op else { unreachable!() };
                    let from = incoming.iter().find(|x| x.1 == before).expect("an edge");
                    (p, get(&values, from.0))
                })
                .collect();
            joined.into_iter().for_each(|(p, x)| values[p as usize] = x);
            for &i in &m.blocks[at].body {
                let inst = &m.insts[i as usize];
                let float = m.types[inst.ty.0 as usize] == TypeDef::Float;
                let bits = |v: V| get(&values, v);
                let real = |v: V| flushed(f32::from_bits(get(&values, v)));
                values[i as usize] = match &inst.op {
                    Op::Bin(op, x, y) if float => {
                        let (x, y) = (real(*x), real(*y));
                        one_nan(flushed(match op {
                            Bin::Add => x + y,
                            Bin::Sub => x - y,
                            Bin::Mul => x * y,
                            Bin::SDiv => x / y,
                            _ => panic!("{op:?}"),
                        }))
                    }
                    Op::Bin(op, x, y) => match op {
                        Bin::And => bits(*x) & bits(*y),
                        Bin::Or => bits(*x) | bits(*y),
                        Bin::Xor => bits(*x) ^ bits(*y),
                        _ => panic!("{op:?}"),
                    },
                    Op::Cmp(p, x, y) if m.types[m.type_of(*x).0 as usize] == TypeDef::Float => {
                        u32::from(eval_float_cmp(*p, real(*x).to_bits(), real(*y).to_bits()))
                    }
                    Op::Cmp(p, x, y) => u32::from(eval_int_cmp(*p, bits(*x), bits(*y))),
                    Op::Select(c, x, y) => bits(if bits(*c) & 1 != 0 { *x } else { *y }),
                    Op::Cast(cast, x) => match cast {
                        Cast::Bitcast | Cast::ZExt => bits(*x),
                        Cast::UiToFp => (bits(*x) as f32).to_bits(),
                        Cast::SiToFp => (bits(*x) as i32 as f32).to_bits(),
                        Cast::FpToSi => real(*x) as i32 as u32,
                        _ => panic!("{cast:?}"),
                    },
                    Op::Call(f, args) => match m.funcs[*f as usize].name.as_str() {
                        "dx.op.bufferLoad.i32" => inputs[bits(args[0]) as usize],
                        "dx.op.bufferStore.i32" => {
                            stored.push((bits(args[0]), bits(args[1])));
                            0
                        }
                        "dx.op.unary.f32" => {
                            let x = real(args[1]);
                            one_nan(flushed(match bits(args[0]) {
                                6 => x.abs(),
                                7 if x.is_nan() => 0.0,
                                7 if x == 0.0 => x,
                                7 => x.clamp(0.0, 1.0),
                                12 => x.cos(),
                                13 => x.sin(),
                                21 => x.exp2(),
                                22 => x - x.floor(),
                                23 => x.log2(),
                                24 => x.sqrt(),
                                25 => 1.0 / x.sqrt(),
                                26 => x.round_ties_even(),
                                27 => x.floor(),
                                28 => x.ceil(),
                                29 => x.trunc(),
                                code => panic!("{code}"),
                            }))
                        }
                        "dx.op.binary.f32" => {
                            let (x, y) = (real(args[1]), real(args[2]));
                            let greater = bits(args[0]) == 35;
                            one_nan(if x.is_nan() {
                                y
                            } else if y.is_nan() {
                                x
                            } else if x == y {
                                if host.first_on_tie { x } else { y }
                            } else if (x > y) == greater {
                                x
                            } else {
                                y
                            })
                        }
                        "dx.op.tertiary.f32" => {
                            let product = flushed(real(args[1]) * real(args[2]));
                            one_nan(flushed(product + real(args[3])))
                        }
                        name => panic!("{name}"),
                    },
                    op => panic!("{op:?}"),
                };
            }
            let next = match m.blocks[at].term.expect("an end") {
                Term::Ret => return stored,
                Term::Br(to) => to,
                Term::CondBr(c, yes, no) => {
                    if get(&values, c) & 1 != 0 {
                        yes
                    } else {
                        no
                    }
                }
            };
            (before, at) = (at, next);
        }
        panic!("no end");
    }

    /// One float of `pool`, or a constant.
    fn pick(k: &mut Maker, rng: &mut Rng, pool: &[V]) -> V {
        const CONSTANTS: [f32; 9] = [0.0, -0.0, 1.0, -2.0, 0.5, 1e-5, 1e30, f32::MIN_POSITIVE, f32::INFINITY];
        if rng.below(5) == 0 {
            k.constant(CONSTANTS[rng.below(CONSTANTS.len())])
        } else {
            pool[rng.below(pool.len())]
        }
    }

    fn step(k: &mut Maker, rng: &mut Rng, pool: &mut Vec<V>) {
        let (x, y, z) = (pick(k, rng, pool), pick(k, rng, pool), pick(k, rng, pool));
        let b = k.k.b;
        let made = match rng.below(20) {
            0..=6 => k.legacy(x, y),
            7 | 8 => k.k.m.bin(b, Bin::Add, x, y),
            9 => k.k.m.bin(b, Bin::Sub, x, y),
            10 => k.k.m.bin(b, Bin::Mul, x, y),
            11 => k.k.m.bin(b, Bin::SDiv, x, y),
            12 | 13 => {
                const CODES: [u32; 15] = [6, 7, 7, 7, 12, 13, 21, 22, 23, 24, 25, 26, 27, 28, 29];
                k.unary(CODES[rng.below(CODES.len())], x)
            }
            14 => {
                let least = k.constant(1e-5);
                k.binary(35, x, least)
            }
            15 => k.binary(35 + rng.below(2) as u32, x, y),
            16 => {
                let c = k.k.m.cmp(b, pred::OLT, x, y);
                k.k.m.select(b, c, y, z)
            }
            17 => {
                let (i32t, f32t) = (k.k.m.int(32), k.k.m.float());
                let bits = k.k.m.cast(b, Cast::Bitcast, x, i32t);
                let magnitude = k.k.m.i32(0x7fff_ffff);
                let bits = k.k.m.bin(b, Bin::And, bits, magnitude);
                k.k.m.cast(b, Cast::Bitcast, bits, f32t)
            }
            _ => k.mad(x, y, z),
        };
        pool.push(made);
    }

    /// Straight code, a branch that joins, or a loop of three rounds.
    fn random_module(seed: u64) -> Module {
        let rng = &mut Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut k = Maker::new();
        let mut pool = vec![k.input(0), k.input(1), k.input(2)];
        let whole = k.input_bits(3);
        let f32t = k.k.m.float();
        pool.push(k.k.m.cast(k.k.b, Cast::UiToFp, whole, f32t));
        pool.push(k.k.m.cast(k.k.b, Cast::SiToFp, whole, f32t));
        let near = k.unary(7, pool[0]);
        pool.push(near);
        for _ in 0..rng.below(6) {
            step(&mut k, rng, &mut pool);
        }
        match rng.below(3) {
            0 => {}
            1 => {
                let (x, y) = (pick(&mut k, rng, &pool), pick(&mut k, rng, &pool));
                let c = k.k.m.cmp(k.k.b, pred::OLT, x, y);
                let (yes, no, join) = (k.k.m.new_block(), k.k.m.new_block(), k.k.m.new_block());
                k.k.m.terminate(k.k.b, Term::CondBr(c, yes, no));
                let mut incoming = Vec::new();
                for side in [yes, no] {
                    k.k.b = side;
                    let mut inside = pool.clone();
                    for _ in 0..1 + rng.below(3) {
                        step(&mut k, rng, &mut inside);
                    }
                    incoming.push((*inside.last().unwrap(), side));
                    k.k.m.terminate(side, Term::Br(join));
                }
                k.k.b = join;
                pool.push(k.phi(join, incoming));
            }
            _ => {
                let (from, head, after) = (k.k.b, k.k.m.new_block(), k.k.m.new_block());
                let start = pick(&mut k, rng, &pool);
                let (zero, one, three) = (k.constant(0.0), k.constant(1.0), k.constant(3.0));
                k.k.m.terminate(from, Term::Br(head));
                k.k.b = head;
                let round = k.phi(head, vec![(zero, from)]);
                let sum = k.phi(head, vec![(start, from)]);
                let mut inside = pool.clone();
                inside.push(sum);
                for _ in 0..1 + rng.below(3) {
                    step(&mut k, rng, &mut inside);
                }
                let next = k.k.m.bin(head, Bin::Add, round, one);
                for (phi, value) in [(round, next), (sum, *inside.last().unwrap())] {
                    let V::Inst(i) = phi else { unreachable!() };
                    let Op::Phi(incoming) = &mut k.k.m.insts[i as usize].op else { unreachable!() };
                    incoming.push((value, head));
                }
                let more = k.k.m.cmp(head, pred::OLT, next, three);
                k.k.m.terminate(head, Term::CondBr(more, head, after));
                k.k.b = after;
                pool.push(*inside.last().unwrap());
            }
        }
        for _ in 0..1 + rng.below(6) {
            step(&mut k, rng, &mut pool);
        }
        let (last, other) = (*pool.last().unwrap(), pick(&mut k, rng, &pool));
        match rng.below(4) {
            0 => k.store(0, last),
            1 => k.store_compare(0, last, other),
            2 => {
                let i32t = k.k.m.int(32);
                let whole = k.k.m.cast(k.k.b, Cast::FpToSi, last, i32t);
                k.store_bits(0, whole);
            }
            _ => {
                let size = k.unary(6, last);
                k.store(0, size);
            }
        }
        k.finish()
    }

    /// The bits stored are the same with and without the guards, for the
    /// edge values of `f32`, whichever way the host treats subnormals and ties.
    #[test]
    fn dropped_guards_change_no_stored_bit() {
        let (mut dropped, mut kept) = (0, 0);
        for seed in 1..=4000u64 {
            let mut m = random_module(seed);
            let plain = random_module(seed);
            // A few rounds of the other passes first, as in `optimise`.
            m.optimise(DEAD);
            let before = selects_and_zero_tests(&m);
            if !m.drop_legacy_guards() {
                kept += 1;
                continue;
            }
            m.optimise(DEAD);
            let after = selects_and_zero_tests(&m);
            assert!(after.1 <= before.1);
            dropped += 1;
            let rng = &mut Rng(seed | 1 << 40);
            for round in 0..48 {
                let mut inputs = [0u32; 4];
                for x in &mut inputs {
                    *x = EDGES[rng.below(EDGES.len())];
                }
                if round % 4 == 0 {
                    inputs[3] = rng.below(5) as u32;
                }
                for host in HOSTS {
                    assert_eq!(
                        evaluate(&m, &inputs, host),
                        evaluate(&plain, &inputs, host),
                        "seed {seed}, inputs {inputs:x?}, {host:?}"
                    );
                }
            }
        }
        assert!(dropped > 400 && kept > 400, "dropped in {dropped}, kept in {kept}");
    }

    /// The whole of `optimise` on the same modules.
    #[test]
    fn optimised_modules_store_the_same_bits() {
        for seed in 5001..=6500u64 {
            let mut m = random_module(seed);
            let plain = random_module(seed);
            m.optimise(DEAD | FOLD | REUSE | FACTS);
            let rng = &mut Rng(seed | 1 << 40);
            for _ in 0..24 {
                let inputs = [(); 4].map(|()| EDGES[rng.below(EDGES.len())]);
                for host in HOSTS {
                    assert_eq!(
                        evaluate(&m, &inputs, host),
                        evaluate(&plain, &inputs, host),
                        "seed {seed}, inputs {inputs:x?}, {host:?}"
                    );
                }
            }
        }
    }

    /// (selects, zero tests) left of one legacy multiply read by `sink`.
    fn left(
        factors: impl FnOnce(&mut Maker) -> (V, V),
        sink: impl FnOnce(&mut Maker, V),
    ) -> (usize, usize) {
        let mut k = Maker::new();
        let (x, y) = factors(&mut k);
        let product = k.legacy(x, y);
        sink(&mut k, product);
        let mut m = k.finish();
        m.optimise(FOLD | DEAD);
        selects_and_zero_tests(&m)
    }

    fn two_finite(k: &mut Maker) -> (V, V) {
        let (x, y) = (k.input(0), k.input(1));
        (k.unary(7, x), k.unary(7, y))
    }

    #[test]
    fn a_guard_stays_where_the_sign_of_its_zero_is_seen() {
        assert_eq!(left(two_finite, |k, p| k.store(0, p)), (1, 2), "stored bits");
        let inverse = |k: &mut Maker, p: V| {
            let one = k.constant(1.0);
            let q = k.k.m.bin(k.k.b, Bin::SDiv, one, p);
            k.store(0, q);
        };
        assert_eq!(left(two_finite, inverse), (1, 2), "1 / -0 is -inf");
        let root = |k: &mut Maker, p: V| {
            let q = k.unary(25, p);
            k.store_compare(0, q, p);
        };
        assert_eq!(left(two_finite, root), (1, 2), "rsqrt(-0) is -inf");
        let unknown_sum = |k: &mut Maker, p: V| {
            let x = k.input(2);
            let q = k.k.m.bin(k.k.b, Bin::Add, p, x);
            k.store(0, q);
        };
        assert_eq!(left(two_finite, unknown_sum), (1, 2), "-0 + -0 is -0");
    }

    #[test]
    fn a_guard_goes_where_either_zero_gives_the_same() {
        let compared = |k: &mut Maker, p: V| {
            let x = k.input(2);
            k.store_compare(0, p, x);
        };
        assert_eq!(left(two_finite, compared), (0, 0), "a comparison");
        let offset = |k: &mut Maker, p: V| {
            let x = k.constant(-0.25);
            let q = k.k.m.bin(k.k.b, Bin::Add, p, x);
            k.store(0, q);
        };
        assert_eq!(left(two_finite, offset), (0, 0), "a sum with a nonzero constant");
        let size = |k: &mut Maker, p: V| {
            let q = k.unary(6, p);
            k.store(0, q);
        };
        assert_eq!(left(two_finite, size), (0, 0), "a magnitude");
        let clear = |k: &mut Maker, p: V| {
            let least = k.constant(1e-5);
            let q = k.binary(35, p, least);
            let q = k.unary(25, q);
            k.store(0, q);
        };
        assert_eq!(left(two_finite, clear), (0, 0), "a root of what is kept above zero");
    }

    #[test]
    fn the_test_that_stands_for_infinity_and_nan_stays() {
        let compared = |k: &mut Maker, p: V| {
            let x = k.input(2);
            k.store_compare(0, p, x);
        };
        let one_unknown = |k: &mut Maker| {
            let (x, y) = (k.input(0), k.input(1));
            (k.unary(7, x), y)
        };
        assert_eq!(left(one_unknown, compared), (1, 1), "0 * inf is NaN");
        let both_unknown = |k: &mut Maker| (k.input(0), k.input(1));
        assert_eq!(left(both_unknown, compared), (1, 2));
        // Finite factors whose own product overflowed.
        let overflow = |k: &mut Maker| {
            let (x, big) = (k.input_bits(0), k.constant(1e38));
            let ty = k.k.m.float();
            let x = k.k.m.cast(k.k.b, Cast::UiToFp, x, ty);
            let x = k.k.m.bin(k.k.b, Bin::Mul, x, big);
            let y = k.input(1);
            (x, k.unary(7, y))
        };
        assert_eq!(left(overflow, compared), (1, 1), "an overflow is infinite");
    }
}

/// The address of a raw access through a view that begins early
/// (`Shader::shifted_offset`, then the clamp of the access) is what
/// `min(carry ? off : off + shift, 0x7fff_ffc0)` gives.
#[test]
fn shifted_offsets_clamp_as_a_sum_tested_for_its_carry() {
    use crate::emit::shader::{CONSTANTS_REACH, Shader};

    fn value(m: &Module, inputs: &[(V, u32)], v: V) -> u32 {
        if let Some(&(_, x)) = inputs.iter().find(|x| x.0 == v) {
            return x;
        }
        if let Some(k) = m.int_value(v) {
            return k as u32;
        }
        let V::Inst(i) = v else { panic!("{v:?}") };
        match &m.insts[i as usize].op {
            Op::Bin(Bin::Add, x, y) => {
                let (sum, carry) = value(m, inputs, *x).overflowing_add(value(m, inputs, *y));
                assert!(!carry, "the sum wraps");
                sum
            }
            Op::Call(_, args) if m.int_value(args[0]) == Some(40) => {
                value(m, inputs, args[1]).min(value(m, inputs, args[2]))
            }
            op => panic!("{op:?}"),
        }
    }

    let reach = CONSTANTS_REACH as u32;
    let mut offsets = vec![0, 1, 4, 0x1_0000, reach, 0x8000_0000, 0x8000_ffff, u32::MAX, u32::MAX - 3];
    for edge in [0x7fff_ffc0u32, u32::MAX - reach, u32::MAX - 12] {
        offsets.extend((0..8).map(|d| edge.wrapping_add(d).wrapping_sub(4)));
    }
    for (shift_max, shifts) in [(12, vec![0, 4, 8, 12]), (reach, vec![0, 16, 0xffc0, 0x4000_0000, reach - 16, reach])] {
        let mut s = Shader::new(false);
        let b = s.entry;
        let i32t = s.t.i32;
        let [off, shift] = [0, 1].map(|k| {
            let k = s.m.i32(k);
            s.op(b, "threadId.i32", Attr::ReadNone, i32t, 93, &[k])
        });
        let sum = s.shifted_offset(b, off, shift, shift_max);
        let most = s.m.i32(0x7fff_ffc0);
        let address = s.op(b, "binary.i32", Attr::ReadNone, i32t, 40, &[sum, most]);
        for &o in &offsets {
            for &d in &shifts {
                let (plain, carry) = o.overflowing_add(d);
                let want = if carry { o } else { plain }.min(0x7fff_ffc0);
                assert_eq!(value(&s.m, &[(off, o), (shift, d)], address), want, "{o:#x} + {d:#x}");
            }
        }
    }
}
