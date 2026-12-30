use super::*;

/// [`Lower::f16_bits_rne`] on the CPU, op for op; `ftz` flushes the `fadd`'s denormals.
#[cfg(test)]
pub(crate) fn f16_bits_rne_model(x: u32, ftz: bool) -> u32 {
    let flush = |v: u32| if ftz && v & 0x7F80_0000 == 0 { v & 0x8000_0000 } else { v };
    let a = x & 0x7FFF_FFFF;
    let ac = a.min(0x477F_F000);
    let n = (ac >> 23).max(113);
    let cb = (n << 23).wrapping_add(13 << 23);
    let s = flush((f32::from_bits(flush(ac)) + f32::from_bits(cb)).to_bits());
    let h = n.wrapping_mul(F16_RNE_STEP).wrapping_add(s);
    let nan = ((a >> 13) | 0x200).wrapping_add(F16_RNE_K.wrapping_sub(0x38000));
    let h = if a > 0x7F80_0000 { nan } else { h };
    h.wrapping_add(((x >> 16) & 0x8000).wrapping_add(F16_RNE_K.wrapping_neg()))
}

#[cfg(test)]
mod class_tests {
    use super::class_magnitudes;

    /// The class of `x`, as the console numbers them.
    fn class(x: u32, f16: bool) -> u32 {
        let (exp, sign, top, quiet) = if f16 { (10, 15, 0x1F, 1 << 9) } else { (23, 31, 0xFF, 1 << 22) };
        let (e, m) = (x >> exp & top, x & ((1 << exp) - 1));
        if e == top && m != 0 {
            return u32::from(x & quiet != 0);
        }
        let positive = match (e, m) {
            (0, 0) => 6,
            (0, _) => 7,
            (e, _) if e == top => 9,
            _ => 8,
        };
        if x >> sign & 1 != 0 { 11 - positive } else { positive }
    }

    #[test]
    fn a_range_of_magnitudes_answers_as_the_classes_do() {
        let halves: Vec<u32> = (0..=0xFFFF).collect();
        let edges = [0, 1, 0x7F_FFFF, 0x80_0000, 0x3F80_0000, 0x7F7F_FFFF, 0x7F80_0000, 0x7F80_0001];
        let edges = edges.into_iter().chain([0x7FBF_FFFF, 0x7FC0_0000, 0x7FFF_FFFF]);
        let floats: Vec<u32> = edges.flat_map(|x| [x, x | 0x8000_0000]).collect();
        let mut ranges = 0;
        for mask in 0..1 << 10 {
            for (f16, values) in [(true, &halves), (false, &floats)] {
                let Some((lo, end)) = class_magnitudes(mask, f16) else { continue };
                ranges += 1;
                let magnitude = if f16 { 0x7FFF } else { 0x7FFF_FFFF };
                for &x in values {
                    let got = (lo..end).contains(&(x & magnitude));
                    assert_eq!(got, mask >> class(x, f16) & 1 != 0, "{x:#x} of {mask:#x} (f16 {f16})");
                }
            }
        }
        // None, and each run of the six kinds.
        assert_eq!(ranges, 2 * (1 + 21));
        assert_eq!(class_magnitudes(0x204, false), Some((0x7F80_0000, 0x7F80_0001)));
        // One sign alone, and kinds that do not follow each other.
        for mask in [0x200, 0x004, 0x040, 0x264] {
            assert_eq!(class_magnitudes(mask, false), None, "{mask:#x}");
        }
    }
}

#[cfg(test)]
mod rne_tests {
    use super::f16_bits_rne_model;

    /// The bit path of `Lower::f16_bits` to nearest even, op for op.
    fn bit_path(x: u32) -> u32 {
        let sign = (x >> 16) & 0x8000;
        let a = x & 0x7FFF_FFFF;
        let rebased = a.wrapping_sub(0x3800_0000);
        let lsb = (rebased >> 13) & 1;
        let normal = rebased.wrapping_add(0xFFF).wrapping_add(lsb) >> 13;
        let normal = if normal >= 0x7C00 { 0x7C00 } else { normal };
        let normal = if a == 0x7F80_0000 { 0x7C00 } else { normal };
        let e = a >> 23;
        let s = 126u32.wrapping_sub(e).min(31);
        let mant = if e == 0 { 0 } else { (a & 0x7F_FFFF) | 0x80_0000 };
        let q = mant >> s;
        let s1 = s.wrapping_sub(1) & 31;
        let half = (mant >> s1) & 1;
        let rest = u32::from(mant & ((1u32 << s1).wrapping_sub(1)) != 0);
        let den = q.wrapping_add(half & (rest | (q & 1)));
        let r = if a < 0x3880_0000 { den } else { normal };
        let r = if a > 0x7F80_0000 { ((a >> 13) & 0x3FF) | 0x7E00 } else { r };
        r | sign
    }

    #[test]
    fn rounding_in_the_binade_of_c_gives_the_bit_paths_halves() {
        let mut checked = 0u64;
        for hi in 0u32..1 << 16 {
            for m in 0u32..16 {
                for d in [-1i32, 0, 1] {
                    let x = (hi << 16).wrapping_add((m << 12).wrapping_add_signed(d) & 0xFFFF);
                    let want = bit_path(x);
                    for ftz in [false, true] {
                        let got = f16_bits_rne_model(x, ftz);
                        assert_eq!(got, want, "{x:#010x} (ftz {ftz}): {got:#06x}, want {want:#06x}");
                    }
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 3 << 20);
    }
}

/// [`Lower::rcp_rounded`] on bits: `r` (near `1 / a`) moved to the rounded reciprocal.
#[cfg(test)]
fn rcp_rounded_bits(a: u32, r: u32) -> u32 {
    let e = a >> 23 & 0xFF;
    if !(1..=RCP_EXP_MAX).contains(&e) {
        return r;
    }
    let ma = a & 0x7F_FFFF | 0x80_0000;
    let d = ma.wrapping_mul(r & 0x7F_FFFF | 0x80_0000) as i32;
    let inv = f32::from_bits(r & 0x7FFF_FFFF)
        * f32::from_bits(a & 0x7F80_0000)
        * f32::from_bits(0x3400_0000);
    let off = (d as f32 * inv).round_ties_even() as i32;
    let rb = r.wrapping_sub(off as u32);
    let d2 = (ma.wrapping_mul(rb & 0x7F_FFFF | 0x80_0000) << 1) as i32;
    let t = ma as i32;
    rb.wrapping_sub(u32::from(d2 > t)).wrapping_add(u32::from(d2 < -t))
}

#[cfg(test)]
mod rcp_tests {
    use super::rcp_rounded_bits;

    /// The rounded reciprocal, through f64: rounding twice is exact here (53 bits are more
    /// than twice 24 and two).
    fn rounded(a: f32) -> u32 {
        ((1.0 / f64::from(a)) as f32).to_bits()
    }

    #[test]
    fn a_quotient_a_few_ulps_off_is_moved_to_the_rounded_reciprocal() {
        // The widths that went wrong (984: a 1968 wide render) and their neighbours, powers
        // of two and their neighbours (where the reciprocal's ULP changes), the ends of the
        // range, and a spread of others.
        let mut values = vec![984.0f32, 992.0, 1000.0, 1.0, 2.0, 0.5, 3.0, 0.1, -7.3];
        values.extend([1.0f32.next_up(), 2.0f32.next_down(), 2.0f32.next_up()]);
        values.extend([f32::MIN_POSITIVE, f32::MIN_POSITIVE * 1.5, 2.0f32.powi(124) * 1.7]);
        let mut x = 0x1234_5678u32;
        for _ in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let e = 1 + x % 251;
            values.push(f32::from_bits(x & 0x807F_FFFF | e << 23));
        }
        for a in values {
            let want = rounded(a);
            // Every normal quotient within 2.5 ULP of `1 / a`, the ULP taken at `1 / a`
            // (below a power of two that is half the one above, so up to 5 bit steps).
            let exact = 1.0 / f64::from(a);
            let ulp = f64::from_bits(exact.abs().to_bits() >> 52 << 52) / f64::from(1 << 23);
            for off in -6i32..=6 {
                let r = want.wrapping_add_signed(off);
                let err = (f64::from(f32::from_bits(r)) - exact).abs();
                if r & 0x7F80_0000 != 0 && err <= 2.5 * ulp {
                    assert_eq!(rcp_rounded_bits(a.to_bits(), r), want, "1/{a:e}, {off} off");
                }
            }
        }
        assert_eq!(rcp_rounded_bits(984.0f32.to_bits(), 0x3A85_3409), 0x3A85_3408);
        assert_eq!(rcp_rounded_bits(2.0f32.to_bits(), 0x3EFF_FFFB), 0x3F00_0000);
    }

    #[test]
    fn zero_denormals_infinities_and_nans_keep_the_quotient() {
        for a in [0.0f32, -0.0, 1e-40, f32::INFINITY, f32::NAN, 2.0f32.powi(125), f32::MAX] {
            let r = (1.0 / a).to_bits();
            assert_eq!(rcp_rounded_bits(a.to_bits(), r), r, "1/{a:e}");
        }
        // Just past the gate a quotient a step off stays off (its reciprocal is inexact).
        let a = 1.5 * 2.0f32.powi(125);
        let r = rounded(a) + 1;
        assert_eq!(rcp_rounded_bits(a.to_bits(), r), r, "1/{a:e}, one off");
    }
}

#[cfg(test)]
mod color_output_tests {
    use super::*;

    fn routes(rows: &[u32], cb_shader_mask: u32, slots: &[u8]) -> [Option<usize>; 8] {
        let stage = StageIo::Ps {
            inputs: vec![],
            input_addr: 0,
            db_shader_control: 0,
            cb_shader_mask,
            patches: vec![],
        };
        // Put a non-color element first so an element ID cannot be mistaken for a row.
        let output = |kind, row: Option<u32>| SigElement {
            name: String::new(), index: row.unwrap_or(0), kind, comp: 9, interp: 0,
            row, col: 0, cols: 4, usage: 0, half: false,
        };
        let outputs: Vec<_> = std::iter::once(output(17, None))
            .chain(rows.iter().map(|&row| output(16, Some(row))))
            .collect();
        let exports: Vec<_> = slots.iter().copied().map(Target::Color)
            .chain([Target::Depth, Target::Null])
            .map(|target| Export {
                site: (0, 0), target, values: [None; 4], compressed: false, done: false,
            })
            .collect();
        color_outputs(&stage, &outputs, &exports)
    }

    #[test]
    fn compact_and_direct_exports_for_every_target_mask() {
        for mask in 0u16..256 {
            // Deliberately reverse the signature and instruction order. Only the
            // hardware slot number and the logical target's row determine routing.
            let rows: Vec<u32> = (0..8).rev().filter(|r| mask & (1 << r) != 0).collect();
            let channels = rows.iter().fold(0, |m, r| m | (0x5 << (4 * r)));
            let count = rows.len();
            let dense: Vec<_> = (0..count as u8).rev().collect();
            let direct: Vec<_> = rows.iter().map(|&row| row as u8).collect();
            let compact_routes = routes(&rows, channels, &dense);
            let direct_routes = routes(&rows, channels, &direct);
            for (n, &row) in rows.iter().rev().enumerate() {
                assert_eq!(compact_routes[n], Some(count - n), "compact {mask:#x}");
                assert_eq!(direct_routes[row as usize], Some(count - n), "direct {mask:#x}");
            }
        }
    }

    #[test]
    fn ambiguous_exports_keep_direct_rows() {
        let rows = [0, 2, 4];
        for (mask, slots) in [(0xf0f0f, &[0, 2][..]), (0xf000f0f, &[0, 1, 2])] {
            let map = routes(&rows, mask, slots);
            assert_eq!(map, [Some(1), None, Some(2), None, Some(3), None, None, None]);
        }
        // A dual-source PS exposes two output semantics for one blended attachment.
        assert_eq!(&routes(&[0, 1], 0xf, &[0, 1])[..2], &[Some(1), Some(2)]);
    }

    #[test]
    fn repeated_exports_and_declared_but_disabled_rows() {
        let map = routes(&[0, 1, 2, 3, 4], 0xf0f0f, &[2, 0, 1, 2]);
        assert_eq!(&map[..3], &[Some(1), Some(3), Some(5)]);
    }
}

#[cfg(test)]
mod int_image_load_tests {
    use crate::native::{
        ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
    };
    use crate::{io, ir, resource, structure};

    const S_ENDPGM: u32 = 0xBF81_0000;

    const fn s_mov_b32(sdst: u8, src0: u8) -> u32 {
        0xBE80_0000 | (sdst as u32) << 16 | 0x03 << 8 | src0 as u32
    }

    const fn s_load_dwordx4(dst: u8, base: u8) -> [u32; 2] {
        [
            0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1),
            125 << 25,
        ]
    }

    const fn s_load_dwordx8(dst: u8, base: u8) -> [u32; 2] {
        [
            0x3D << 26 | 0x03 << 18 | (dst as u32) << 6 | (base as u32 >> 1),
            125 << 25,
        ]
    }

    const fn vop1(op: u16, vdst: u8, src0: u16) -> u32 {
        0x7E00_0000 | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    const fn vop2(op: u8, vdst: u8, vsrc1: u8, src0: u16) -> u32 {
        (op as u32) << 25 | (vdst as u32) << 17 | (vsrc1 as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    const fn vop3(op: u16, vdst: u8, src0: u16, src1: u16, src2: u16) -> [u32; 2] {
        [
            0x35 << 26 | (op as u32 & 0x3FF) << 16 | vdst as u32,
            (src2 as u32 & 0x1FF) << 18 | (src1 as u32 & 0x1FF) << 9 | (src0 as u32 & 0x1FF),
        ]
    }

    const fn s_cmp_eq_u32(src0: u8, src1: u8) -> u32 {
        0xBF00_0000 | 0x06 << 16 | (src1 as u32) << 8 | src0 as u32
    }

    const fn s_cbranch_scc0(rel_dwords: i16) -> u32 {
        0xBF80_0000 | 0x04 << 16 | (rel_dwords as u16) as u32
    }

    const fn image_load_2d(vdata: u8, vaddr: u8, srsrc: u8, dmask: u8) -> [u32; 2] {
        [
            0x3C << 26 | (dmask as u32 & 0xF) << 8 | 1 << 3,
            ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8 | vaddr as u32,
        ]
    }

    const fn image_load_mip_2d(vdata: u8, vaddr: u8, srsrc: u8, dmask: u8) -> [u32; 2] {
        [
            0x3C << 26 | 1 << 18 | (dmask as u32 & 0xF) << 8 | 1 << 3,
            ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8 | vaddr as u32,
        ]
    }

    const fn buffer_store_dword(vdata: u8, srsrc: u8, byte_off: u16) -> [u32; 2] {
        [
            0x38 << 26 | 0x1C << 18 | (byte_off as u32 & 0xFFF),
            0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8,
        ]
    }

    fn emit_image_load_cs_with(load: [u32; 2], body: &[u32]) -> Vec<u8> {
        lower_image_load_cs_with(load, body).dxil
    }

    fn lower_image_load_cs_with(load: [u32; 2], body: &[u32]) -> super::Lowered {
        // s0..s3: root constants -> v1..v4 (v1,v2 = 2D coords, v3 = mip/aux, v4 = aux2)
        // s4: UAV output table -> s[8:11]
        // s6: SRV image table  -> s[16:23]
        let mut words = vec![s_mov_b32(5, 0x80), s_mov_b32(7, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        words.extend_from_slice(&s_load_dwordx8(16, 6));
        for i in 0..4u8 {
            words.push(vop1(0x001, i + 1, i as u16));
        }
        words.extend_from_slice(&load);
        words.extend_from_slice(body);
        words.extend_from_slice(&buffer_store_dword(0, 8, 0));
        words.push(S_ENDPGM);

        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 8,
            layout: vec![
                RootParam {
                    root: RootType::Constants,
                    table_offset_dwords: 0,
                    sgprs: 4,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                },
                RootParam {
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    sgprs: 1,
                    base_register: 0,
                    user_data: 4,
                    slot: 1,
                },
                RootParam {
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    sgprs: 1,
                    base_register: 0,
                    user_data: 6,
                    slot: 2,
                },
            ],
            used: vec![
                UsedResource {
                    kind: ResourceType::Uav,
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    lower_bound: 0,
                    stride: 0,
                    dwords: 4,
                    user_data: 4,
                    slot: 1,
                },
                UsedResource {
                    kind: ResourceType::Srv,
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    lower_bound: 0,
                    stride: 0,
                    dwords: 8,
                    user_data: 6,
                    slot: 2,
                },
            ],
            io: StageIo::Cs(ComputeIo {
                rsrc2: 7 << 1,
                threads: [1, 1, 1],
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st))
            .expect("resource::track");
        let stage_io = io::raise(&p, &native).expect("io::raise");
        super::lower(&super::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &stage_io,
            res: &res,
            inputs: Vec::new(),
            outputs: Vec::new(),
            prims: Vec::new(),
            mesh_stride: 0,
        })
        .expect("lower")
    }

    /// The program's user data and DXIL, lowered with user-data rows adding the host's zero
    /// (`wanted`) or not.
    fn lower_with_user_zero(wanted: bool) -> (Vec<super::UserData>, Vec<u8>) {
        super::TEST_USER_ZERO.set(Some(wanted));
        let lowered = lower_image_load_cs_with(image_load_2d(5, 1, 16, 1), &[vop1(0x006, 0, 256 + 5)]);
        super::TEST_USER_ZERO.set(None);
        (lowered.user_data, lowered.dxil)
    }

    #[test]
    fn user_data_rows_add_the_host_zero() {
        // When wanted, every user-data read adds the host's zero dword to its row (`USER_ZERO`,
        // #433): the program reads several user-data dwords and asks for the zero once.
        let zero = RootType::Other(crate::emit::USER_ZERO);
        let (user_data, _) = lower_with_user_zero(true);
        assert_eq!(user_data.iter().filter(|u| u.root == zero).count(), 1, "{user_data:?}");
        assert!(user_data.iter().any(|u| u.root != zero), "{user_data:?}");
        // Otherwise the translation is the one without it: no zero dword, the same DXIL as
        // with the host's own choice for a compute program (never wanted).
        let (user_data, dxil) = lower_with_user_zero(false);
        assert!(user_data.iter().all(|u| u.root != zero), "{user_data:?}");
        assert_eq!(dxil, emit_image_load_cs_with(image_load_2d(5, 1, 16, 1), &[vop1(0x006, 0, 256 + 5)]));
    }

    /// A pixel program that reads its four root constants (user data 0 to 3, `s0..s3`) and
    /// writes them to its target, lowered on a host that is NVIDIA's (`nvidia`) or not: the
    /// stage and vendor go through [`super::user_zero_wanted`] as on a real host.
    fn lower_user_data_ps(nvidia: bool) -> super::Lowered {
        // v_mov_b32 v4..v7, s0..s3; exp mrt0 v4, v5, v6, v7 done vm
        let mut words: Vec<u32> = (0..4u8).map(|i| vop1(0x001, 4 + i, i as u16)).collect();
        words.extend_from_slice(&[0xF800_180F, 0x0706_0504, S_ENDPGM]);
        let native = NativeProgram {
            stage: HwStage::Ps,
            wave64: false,
            vgprs: 8,
            layout: vec![RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            }],
            used: Vec::new(),
            io: StageIo::Ps {
                inputs: Vec::new(),
                input_addr: 0,
                db_shader_control: 0,
                cb_shader_mask: 0xf,
                patches: Vec::new(),
            },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st))
            .expect("resource::track");
        let stage_io = io::raise(&p, &native).expect("io::raise");
        let target = super::SigElement {
            name: "SV_Target".into(),
            index: 0,
            kind: 16,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        };
        super::TEST_HOST_NVIDIA.set(Some(nvidia));
        let lowered = super::lower(&super::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &stage_io,
            res: &res,
            inputs: Vec::new(),
            outputs: vec![target],
            prims: Vec::new(),
            mesh_stride: 0,
        });
        super::TEST_HOST_NVIDIA.set(None);
        lowered.expect("lower")
    }

    /// The user-data reads of `l` (its loads but the zero's own), as (row, whether the row is
    /// `row + USER_ZERO`), checking that every added value is the same one (the zero, loaded
    /// once, at a constant row).
    fn user_reads(l: &super::Lowered) -> Vec<(i64, bool)> {
        let added: std::collections::BTreeSet<_> = l.user_rows.iter().filter_map(|&(_, z)| z).collect();
        assert!(added.len() <= 1, "one zero, added to each row: {:?}", l.user_rows);
        let zero_loads = l.user_rows.iter().filter(|&&(_, z)| z.is_none()).count();
        let mut reads: Vec<_> = l.user_rows.iter().map(|&(row, z)| (row, z.is_some())).collect();
        if !added.is_empty() {
            assert!(zero_loads >= 1, "{:?}", l.user_rows);
            // The zero's own load is the one at a constant row (and only that one).
            assert_eq!(zero_loads, 1, "a read left at its constant row: {:?}", l.user_rows);
            reads.retain(|&(_, adds)| adds);
        }
        reads
    }

    #[test]
    fn each_user_data_row_adds_the_host_zero() {
        // The rows themselves, not only the zero dword being asked for: with the zero wanted,
        // every user-data read of the lowered IR loads at `row + USER_ZERO`, and none does
        // without it. Without the `add` the reads would stay at the constant rows the driver
        // can see (#433). (The IR is checked before its clean-up, which folds `0 + zero` and
        // merges equal loads, so the emitted DXIL no longer shows one `add` per read.)
        let load = |wanted| {
            super::TEST_USER_ZERO.set(Some(wanted));
            let lowered = lower_image_load_cs_with(image_load_2d(5, 1, 16, 1), &[vop1(0x006, 0, 256 + 5)]);
            super::TEST_USER_ZERO.set(None);
            lowered
        };
        let (on, off) = (load(true), load(false));
        let (on, off) = (user_reads(&on), user_reads(&off));
        let rows = |r: &[(i64, bool)]| r.iter().map(|&(row, _)| row).collect::<Vec<_>>();
        assert!(rows(&on).iter().collect::<std::collections::BTreeSet<_>>().len() >= 2, "reads on more than one row: {on:?}");
        assert!(on.iter().all(|&(_, adds)| adds), "{on:?}");
        assert_eq!(rows(&on), rows(&off));
        assert!(off.iter().all(|&(_, adds)| !adds), "{off:?}");
    }

    #[test]
    fn an_nvidia_pixel_program_adds_the_host_zero_to_each_row() {
        // A graphics stage through the real predicate: on an NVIDIA host the pixel program
        // asks for the zero once and loads each of its four root constants at `row + zero`;
        // on another host it is translated as before, with no zero and no `add`.
        let zero = RootType::Other(crate::emit::USER_ZERO);
        let (nv, other) = (lower_user_data_ps(true), lower_user_data_ps(false));
        assert_eq!(nv.user_data.iter().filter(|u| u.root == zero).count(), 1, "{:?}", nv.user_data);
        assert_eq!(user_reads(&nv), [(0, true); 4], "{:?}", nv.user_rows);
        assert!(other.user_data.iter().all(|u| u.root != zero), "{:?}", other.user_data);
        assert_eq!(user_reads(&other), [(0, false); 4], "{:?}", other.user_rows);
        // The vendor alone does not turn it on for compute: the same NVIDIA predicate leaves
        // a compute program as it was.
        super::TEST_HOST_NVIDIA.set(Some(true));
        let cs = lower_image_load_cs_with(image_load_2d(5, 1, 16, 1), &[vop1(0x006, 0, 256 + 5)]);
        super::TEST_HOST_NVIDIA.set(None);
        assert!(cs.user_data.iter().all(|u| u.root != zero), "{:?}", cs.user_data);
        assert!(cs.user_rows.iter().all(|&(_, z)| z.is_none()), "{:?}", cs.user_rows);
    }

    #[test]
    fn user_zero_is_for_nvidia_graphics_stages_only() {
        for (nvidia, stage, wanted) in [
            (true, HwStage::Ps, true),
            (true, HwStage::Ms, true),
            (true, HwStage::Vs, true),
            (true, HwStage::Cs, false),
            (false, HwStage::Ps, false),
            (false, HwStage::Ms, false),
            (false, HwStage::Cs, false),
        ] {
            assert_eq!(super::user_zero_for(nvidia, stage), wanted, "nvidia {nvidia}, {stage:?}");
        }
    }

    fn emit_image_load_cs(body: &[u32]) -> Vec<u8> {
        emit_image_load_cs_with(image_load_2d(5, 1, 16, 1), body)
    }

    /// Calls `record` with the enclosing block's id, the code and the operands of
    /// every record of a DXIL bitcode stream produced by `emit::bitcode::Module`
    /// (unabbreviated LLVM 3.7 records).
    fn dxil_records(dxil: &[u8], mut record: impl FnMut(Option<u64>, u64, &[u64])) {
        // Bitcode begins at the `BC\xc0\xde` magic inside the DXIL part.
        let start = dxil
            .windows(4)
            .position(|w| w == b"BC\xc0\xde")
            .expect("BC magic in DXIL");
        let bc = &dxil[start + 4..];
        struct Bits<'a> {
            data: &'a [u8],
            pos: usize,
        }
        impl Bits<'_> {
            fn read(&mut self, n: usize) -> u64 {
                let mut v = 0u64;
                for i in 0..n {
                    let byte = self.data[self.pos / 8];
                    let bit = (byte >> (self.pos % 8)) & 1;
                    v |= u64::from(bit) << i;
                    self.pos += 1;
                }
                v
            }
            fn vbr(&mut self, width: usize) -> u64 {
                let mask = (1u64 << (width - 1)) - 1;
                let mut v = 0u64;
                let mut shift = 0;
                loop {
                    let chunk = self.read(width);
                    v |= (chunk & mask) << shift;
                    if chunk >> (width - 1) == 0 {
                        return v;
                    }
                    shift += width - 1;
                }
            }
            fn align32(&mut self) {
                let rem = self.pos % 32;
                if rem != 0 {
                    self.pos += 32 - rem;
                }
            }
        }
        let mut b = Bits { data: bc, pos: 0 };
        let mut stack: Vec<(u64, usize)> = Vec::new();
        while b.pos + 2 <= bc.len() * 8 {
            let width = stack.last().map_or(2, |s| s.1);
            let abbrev = b.read(width);
            match abbrev {
                0 => {
                    b.align32();
                    if stack.pop().is_none() {
                        break;
                    }
                }
                1 => {
                    let id = b.vbr(8);
                    let new_width = b.vbr(4) as usize;
                    b.align32();
                    let _len_words = b.read(32);
                    stack.push((id, new_width));
                }
                3 => {
                    let code = b.vbr(6);
                    let n = b.vbr(6) as usize;
                    let mut ops = Vec::with_capacity(n);
                    for _ in 0..n {
                        ops.push(b.vbr(6));
                    }
                    record(stack.last().map(|s| s.0), code, &ops);
                }
                _ => break,
            }
        }
    }

    /// Binary operations in the emitted function (FUNCTION_BLOCK `INST_BINOP` records): the
    /// reciprocal correction ([`super::Lower::rcp_rounded`]) adds about twenty (its compares,
    /// casts and selects are other records).
    fn binops(dxil: &[u8]) -> usize {
        let mut n = 0;
        dxil_records(dxil, |blk, code, _| n += usize::from(blk == Some(12) && code == 2));
        n
    }

    #[test]
    fn a_reciprocal_is_corrected_only_where_a_rounding_reads_it_soon() {
        const V: u16 = 256;
        let rcp = |op| vop1(op, 6, V + 1); // v6 = rcp(v1)
        let mul = vop2(0x08, 6, 2, V + 6); // v6 = v6 * v2
        let ceil = vop1(0x22, 0, V + 6); // v0 = ceil(v6)
        let mov = vop1(0x01, 0, V + 6); // v0 = v6
        let ceiled = binops(&emit_image_load_cs(&[rcp(0x2A), mul, ceil]));
        let plain = binops(&emit_image_load_cs(&[rcp(0x2A), mul, mov]));
        let far = binops(&emit_image_load_cs(&[rcp(0x2A), mul, mul, ceil]));
        let iflag = binops(&emit_image_load_cs(&[rcp(0x2B), mul, ceil]));
        // v6 = v6 * v2 + 0.5 (the literal follows the instruction)
        let mk = vop2(0x21, 6, 2, V + 6);
        let madak = binops(&emit_image_load_cs(&[rcp(0x2A), mk, 0x3F00_0000, ceil]));
        let madak_plain = binops(&emit_image_load_cs(&[rcp(0x2A), mk, 0x3F00_0000, mov]));
        // vcc = v1 > v2; v6 = vcc ? v7 : v6 around the multiply: the shape at the bug site
        let cmp = 0x7C00_0000 | 0x04 << 17 | 2 << 9 | (V + 1) as u32;
        let sel = vop2(0x01, 6, 7, V + 6);
        let selected = binops(&emit_image_load_cs(&[cmp, rcp(0x2A), sel, mul, sel, ceil]));
        let sel_plain = binops(&emit_image_load_cs(&[cmp, rcp(0x2A), sel, mul, sel, mov]));
        // The correction's own binary operations: the estimate and the check.
        const CORRECTION: usize = 21;
        assert_eq!(ceiled - plain, CORRECTION, "ceil(x * rcp(y)): {ceiled} vs {plain} binops");
        assert_eq!(selected - sel_plain, CORRECTION, "rcp, select, mul, select, ceil");
        assert!(far <= plain + 2, "two multiplies before the ceil: {far} vs {plain}");
        assert!(iflag <= plain + 2, "v_rcp_iflag_f32: {iflag} vs {plain}");
        let k = madak - madak_plain;
        assert_eq!(k, CORRECTION, "ceil(x * rcp(y) + k): {madak} vs {madak_plain}");
    }

    /// Extract symbol and named-struct strings from a DXIL bitcode stream
    /// ([`dxil_records`]).
    fn dxil_names(dxil: &[u8]) -> Vec<String> {
        let mut names = Vec::new();
        dxil_records(dxil, |blk, code, ops| {
            if blk == Some(14) && code == 1 && ops.len() > 1 {
                // VALUE_SYMTAB_BLOCK: [val_id, chars...]
                let s: String = ops[1..].iter().map(|&c| c as u8 as char).collect();
                names.push(s);
            } else if blk == Some(17) && code == 19 && !ops.is_empty() {
                // TYPE_BLOCK STRUCT_NAME: [chars...]
                let s: String = ops.iter().map(|&c| c as u8 as char).collect();
                names.push(s);
            }
        });
        names
    }

    /// The `and` instructions of the emitted function.
    fn dxil_ands(dxil: &[u8]) -> usize {
        let mut ands = 0;
        dxil_records(dxil, |blk, code, ops| {
            // FUNCTION_BLOCK INST_BINOP: [lhs, rhs, opcode(, flags)], opcode 10 = and
            if blk == Some(12) && code == 2 && ops.get(2) == Some(&10) {
                ands += 1;
            }
        });
        ands
    }

    /// A pixel program that writes its lane's own number to its target, as a
    /// console wave of 32 or of 64 lanes: the count of all lanes below this one
    /// in the wave's low half (`lo`), in its high half (`hi`), or in both, which
    /// is how the number of a lane of a 64-lane wave is taken.
    fn emit_lane_number_ps(wave64: bool, lo: bool, hi: bool) -> Vec<u8> {
        // (v_mbcnt_lo_u32_b32 v4, -1, 0;) (v_mbcnt_hi_u32_b32 v4, -1, 0 or v4;)
        // v_cvt_f32_u32 v4, v4; exp mrt0 v4, v4, v4, v4 done vm
        let mut words = Vec::new();
        if lo {
            words.extend_from_slice(&vop3(0x365, 4, 193, 128, 128));
        }
        if hi {
            words.extend_from_slice(&vop3(0x366, 4, 193, if lo { 256 + 4 } else { 128 }, 128));
        }
        words.extend_from_slice(&[vop1(0x006, 4, 256 + 4), 0xF800_180F, 0x0404_0404, S_ENDPGM]);
        let native = NativeProgram {
            stage: HwStage::Ps,
            wave64,
            vgprs: 8,
            layout: Vec::new(),
            used: Vec::new(),
            io: StageIo::Ps {
                inputs: Vec::new(),
                input_addr: 0,
                db_shader_control: 0,
                cb_shader_mask: 0xf,
                patches: Vec::new(),
            },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st))
            .expect("resource::track");
        let stage_io = io::raise(&p, &native).expect("io::raise");
        let target = super::SigElement {
            name: "SV_Target".into(),
            index: 0,
            kind: 16,
            comp: 9,
            interp: 0,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        };
        let lowered = super::lower(&super::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &stage_io,
            res: &res,
            inputs: Vec::new(),
            outputs: vec![target],
            prims: Vec::new(),
            mesh_stride: 0,
        })
        .expect("lower");
        lowered.dxil
    }

    #[test]
    fn wave32_pixel_lane_number_stays_in_the_console_wave() {
        // A pixel program cannot declare its wave size, and the host may run a
        // wave32 one in waves of 64 lanes (RADV does). Its lane's own number,
        // `v_mbcnt_lo_u32_b32 vN, -1, x`, is 0 to 31 on the console, so the host
        // lane is masked to the console's wave: one `and` more than the same
        // program as wave64, whose lanes count to 63. Without it lanes 32 to 63
        // all get 32, and glass that dithers by lane number shows bands.
        let ands = |wave64, lo, hi| dxil_ands(&emit_lane_number_ps(wave64, lo, hi));
        let (wave32, wave64) = (ands(false, true, false), ands(true, true, false));
        assert_eq!(wave32, wave64 + 1, "`and`s, low half: wave32 {wave32}, wave64 {wave64}");
        // `v_mbcnt_hi_u32_b32 vN, -1, x` counts the lanes below from lane 32 on.
        // It takes the same lane, so in a wave32 program it is masked too (one
        // `and` more): no lane of the console's wave is past 31, and it adds
        // nothing, where the host's lanes 32 to 63 would have added 0 to 31.
        let (wave32, wave64) = (ands(false, false, true), ands(true, false, true));
        assert_eq!(wave32, wave64 + 1, "`and`s, high half: wave32 {wave32}, wave64 {wave64}");
        // The pair, low half then high half added to it, is how a 64-lane wave's
        // lane number is taken. Both instructions use the one masked lane: one
        // `and` more for the two of them.
        let (wave32, wave64) = (ands(false, true, true), ands(true, true, true));
        assert_eq!(wave32, wave64 + 1, "`and`s, the pair: wave32 {wave32}, wave64 {wave64}");
    }

    /// A pixel program that interpolates a 16-bit input (attribute 0's x, at the
    /// perspective center: i and j in v0 and v1) into a half of v3, whose old value is
    /// v1, and writes v3 to its target. `opsel`, `clamp` and `omod` are the
    /// `v_interp_p2_f16`'s VOP3 fields.
    fn emit_interp_f16_ps(opsel: u8, clamp: bool, omod: u8) -> Vec<u8> {
        // v_mov_b32 v3, v1
        // v_interp_p1ll_f16 v2, v0, attr0.x
        // v_interp_p2_f16 v3, v1, attr0.x, v2 (op_sel, clamp, omod)
        // exp mrt0 v3, v3, v3, v3 done vm
        let mut words = vec![vop1(0x001, 3, 256 + 1)];
        words.extend_from_slice(&vop3(0x342, 2, 0, 256, 0));
        let mut p2 = vop3(0x35a, 3, 0, 256 + 1, 256 + 2);
        p2[0] |= u32::from(clamp) << 15 | u32::from(opsel & 0xF) << 11;
        p2[1] |= u32::from(omod & 3) << 27;
        words.extend_from_slice(&p2);
        words.extend_from_slice(&[0xF800_180F, 0x0303_0303, S_ENDPGM]);
        let native = NativeProgram {
            stage: HwStage::Ps,
            wave64: false,
            vgprs: 8,
            layout: Vec::new(),
            used: Vec::new(),
            io: StageIo::Ps {
                inputs: vec![crate::native::PsInput {
                    usage: crate::native::Usage::Generic,
                    row: 0,
                    mask: 1,
                    attr: 0,
                    flat: false,
                    fp16: true,
                    pack2: false,
                    row2: 0,
                }],
                // PERSP_CENTER_ENA: i and j in v0 and v1.
                input_addr: 1 << 1,
                db_shader_control: 0,
                cb_shader_mask: 0xf,
                patches: Vec::new(),
            },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st))
            .expect("resource::track");
        let stage_io = io::raise(&p, &native).expect("io::raise");
        let element = |name: &str, kind, interp, usage| super::SigElement {
            name: name.into(),
            index: 0,
            kind,
            comp: 9,
            interp,
            row: Some(0),
            col: 0,
            cols: 4,
            usage,
            half: false,
        };
        let lowered = super::lower(&super::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &stage_io,
            res: &res,
            inputs: vec![element("TEXCOORD", 0, 2, 1)],
            outputs: vec![element("SV_Target", 16, 0, 15)],
            prims: Vec::new(),
            mesh_stride: 0,
        })
        .expect("lower");
        lowered.dxil
    }

    /// The integer constants of the emitted module (CONSTANTS_BLOCK `CST_CODE_INTEGER`
    /// records, signed VBR), as their low 32 bits.
    fn dxil_int_constants(dxil: &[u8]) -> Vec<u32> {
        let mut ks = Vec::new();
        dxil_records(dxil, |blk, code, ops| {
            if blk == Some(11) && code == 4 && !ops.is_empty() {
                let v = ops[0] >> 1;
                ks.push(if ops[0] & 1 != 0 { v.wrapping_neg() } else { v } as u32);
            }
        });
        ks
    }

    /// The binary operations of the emitted function with LLVM opcode `op` (7 `shl`).
    fn dxil_binops(dxil: &[u8], op: u64) -> usize {
        let mut n = 0;
        dxil_records(dxil, |blk, code, ops| n += usize::from(blk == Some(12) && code == 2 && ops.get(2) == Some(&op)));
        n
    }

    /// The calls of the emitted function (FUNCTION_BLOCK `INST_CALL` records).
    fn dxil_calls(dxil: &[u8]) -> usize {
        let mut n = 0;
        dxil_records(dxil, |blk, code, _| n += usize::from(blk == Some(12) && code == 34));
        n
    }

    #[test]
    fn interp_p2_f16_op_sel_writes_the_high_half_and_keeps_the_low() {
        // op_sel[3] of `v_interp_p2_f16` puts the f16 result in the destination's high
        // half and keeps its low half, as every other 16-bit VOP3 result does
        // (`write_half`). It used to be ignored: the result always went to the low half
        // and the high half was kept, so both forms translated alike.
        let (low, high) = (emit_interp_f16_ps(0, false, 0), emit_interp_f16_ps(8, false, 0));
        assert_ne!(low, high, "op_sel[3] changes nothing");
        let (kl, kh) = (dxil_int_constants(&low), dxil_int_constants(&high));
        // The low half written: the old value's high half kept (`& 0xFFFF0000`).
        assert!(kl.contains(&0xFFFF_0000), "low: {kl:x?}");
        // The high half written: the old value's low half kept (`& 0xFFFF`), the result
        // moved up 16 bits, and no mask that keeps the old high half.
        assert!(!kh.contains(&0xFFFF_0000), "high: {kh:x?}");
        assert!(kh.contains(&0xFFFF) && kh.contains(&16), "high: {kh:x?}");
        let shl = |d: &[u8]| dxil_binops(d, 7);
        assert_eq!(shl(&high), shl(&low) + 1, "`shl`s: high {}, low {}", shl(&high), shl(&low));
    }

    #[test]
    fn interp_p2_f16_clamp_and_omod_apply_before_the_rounding() {
        // clamp saturates the f32 sum before it is rounded to 16 bits (one
        // `dx.op.unary.f32` saturate call); omod scales it first (one `fmul` more).
        let plain = emit_interp_f16_ps(0, false, 0);
        let clamped = emit_interp_f16_ps(0, true, 0);
        assert!(!dxil_names(&plain).iter().any(|n| n == "dx.op.unary.f32"));
        assert!(dxil_names(&clamped).iter().any(|n| n == "dx.op.unary.f32"));
        assert_eq!(dxil_calls(&clamped), dxil_calls(&plain) + 1);
        // FMul is LLVM binop 2 on floats (the same code as `mul`).
        let doubled = emit_interp_f16_ps(0, false, 1);
        assert_eq!(dxil_binops(&doubled, 2), dxil_binops(&plain, 2) + 1);
        // Clamp and the high half together.
        let both = emit_interp_f16_ps(8, true, 0);
        assert_eq!(dxil_calls(&both), dxil_calls(&plain) + 1);
        assert!(!dxil_int_constants(&both).contains(&0xFFFF_0000));
    }

    #[test]
    fn int_image_load_emits_texture_load_i32() {
        // v_cvt_f32_u32 v0, v5
        let names = dxil_names(&emit_image_load_cs(&[vop1(0x006, 0, 256 + 5)]));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
        assert!(names.iter().any(|n| n == "dx.types.ResRet.i32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
    }

    #[test]
    fn int_image_load_signed_cvt_emits_texture_load_i32() {
        // v_cvt_f32_i32 v0, v5
        let names = dxil_names(&emit_image_load_cs(&[vop1(0x005, 0, 256 + 5)]));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
    }

    #[test]
    fn int_image_load_mip_emits_texture_load_i32() {
        // image_load_mip v5, v[1:3], s[16:23] dmask:0x1; v_cvt_f32_u32 v0, v5
        let names = dxil_names(&emit_image_load_cs_with(
            image_load_mip_2d(5, 1, 16, 1),
            &[vop1(0x006, 0, 256 + 5)],
        ));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
    }

    #[test]
    fn int_image_load_sparse_dmask_emits_texture_load_i32() {
        // image_load v[5:6], v[1:2], s[16:23] dmask:0xA (G, A); v_add_nc_u32 v0, v5, v6
        let names = dxil_names(&emit_image_load_cs_with(
            image_load_2d(5, 1, 16, 0xA),
            &[vop2(0x25, 0, 6, 256 + 5)],
        ));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
    }

    #[test]
    fn int_image_load_through_bitwise_mask_emits_texture_load_i32() {
        // v_and_b32 v6, 0xff, v5 (literal); v_cvt_f32_u32 v0, v6
        let names = dxil_names(&emit_image_load_cs(&[
            vop2(0x1b, 6, 5, 255),
            0xff,
            vop1(0x006, 0, 256 + 6),
        ]));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
    }

    #[test]
    fn int_image_load_through_permlanex16_wave_or_emits_texture_load_i32() {
        // Matches deferred PBR 3D light-grid bitmask reduction:
        // v_or_b32 v6, v5, v3; v_permlanex16_b32 v7, v6, 0, 0;
        // v_or_b32 v6, v7, v6; v_readlane_b32 s2, v6, 0;
        // s_cmp_eq_u32 s2, 0; v_cvt_f32_u32 v0, s2
        let mut body = vec![vop2(0x1c, 6, 3, 256 + 5)];
        body.extend_from_slice(&vop3(0x378, 7, 256 + 6, 128, 128));
        body.push(vop2(0x1c, 6, 6, 256 + 7));
        body.extend_from_slice(&vop3(0x360, 2, 256 + 6, 128, 0));
        body.push(s_cmp_eq_u32(2, 128));
        body.push(vop1(0x006, 0, 2));
        let names = dxil_names(&emit_image_load_cs(&body));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
    }

    #[test]
    fn int_image_load_through_branch_phi_emits_texture_load_i32() {
        // s_cmp_eq_u32 s0, 0; s_cbranch_scc0 +1; v_mov_b32 v5, v3;
        // (phi on v5) -> v_cvt_f32_u32 v0, v5
        let names = dxil_names(&emit_image_load_cs(&[
            s_cmp_eq_u32(0, 128),
            s_cbranch_scc0(1),
            vop1(0x001, 5, 256 + 3),
            vop1(0x006, 0, 256 + 5),
        ]));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
    }

    #[test]
    fn float_image_load_stays_texture_load_f32() {
        // v_add_f32 v0, v5, v3
        let names = dxil_names(&emit_image_load_cs(&[vop2(0x03, 0, 3, 256 + 5)]));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
    }

    #[test]
    fn float_abs_bit_hack_stays_texture_load_f32() {
        // v_and_b32 v6, 0x7fffffff, v5; v_add_f32 v0, v6, v3
        let names = dxil_names(&emit_image_load_cs(&[
            vop2(0x1b, 6, 5, 255),
            0x7fff_ffff,
            vop2(0x03, 0, 3, 256 + 6),
        ]));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
    }

    #[test]
    fn float_bfi_and_or_sign_ops_stay_texture_load_f32() {
        // copysign idiom: v_bfi_b32 v6, 0x7fffffff, v5, v3; v_add_f32 v0, v6, v4
        let mut bfi_body = Vec::new();
        bfi_body.extend_from_slice(&vop3(0x14a, 6, 255, 256 + 5, 256 + 3));
        bfi_body.push(0x7fff_ffff);
        bfi_body.push(vop2(0x03, 0, 4, 256 + 6));
        let names = dxil_names(&emit_image_load_cs(&bfi_body));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");

        // sign-bit injection: v_and_or_b32 v6, v5, 0x7fffffff, v3; v_add_f32 v0, v6, v4
        let mut and_or_body = Vec::new();
        and_or_body.extend_from_slice(&vop3(0x371, 6, 256 + 5, 255, 256 + 3));
        and_or_body.push(0x7fff_ffff);
        and_or_body.push(vop2(0x03, 0, 4, 256 + 6));
        let names = dxil_names(&emit_image_load_cs(&and_or_body));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
    }

    #[test]
    fn mixed_shift_and_float_stays_texture_load_f32() {
        // v_lshrrev_b32 v6, 16, v5; v_add_f32 v0, v5, v6
        let names = dxil_names(&emit_image_load_cs(&[
            vop2(0x16, 6, 5, 128 + 16),
            vop2(0x03, 0, 6, 256 + 5),
        ]));
        assert!(names.iter().any(|n| n == "dx.op.textureLoad.f32"), "{names:?}");
        assert!(!names.iter().any(|n| n == "dx.op.textureLoad.i32"), "{names:?}");
    }
}

#[cfg(test)]
mod walked_tests {
    use super::{MAX_KNOWN, Walked};
    use crate::ir::Value;
    use std::collections::HashMap;

    /// A small xorshift generator: the same walks on every run.
    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    /// [`Walked`] answers as the lists it replaced: a walk is old when every condition of a
    /// list walked from its join before is among its own, repeats and order aside.
    #[test]
    fn walked_is_the_subset_test_of_every_list_kept() {
        let mut state = 0x2545_F491_4F6C_DD1D;
        let mut walked = Walked::default();
        let mut lists: HashMap<Value, Vec<Vec<(u32, bool)>>> = HashMap::new();
        let (mut new, mut old) = (0, 0);
        for _ in 0..20_000 {
            let v = Value(next(&mut state) as u32 % 64);
            // (now and then no condition at all, which every later walk from the join is under)
            let r = next(&mut state) as usize;
            let len = if r.is_multiple_of(64) { 0 } else { 1 + r % MAX_KNOWN };
            let known: Vec<(u32, bool)> = (0..len)
                .map(|_| {
                    let r = next(&mut state);
                    (r as u32 % 8, r >> 32 & 1 != 0)
                })
                .collect();
            let done = lists.entry(v).or_default();
            let expected = !done.iter().any(|d| d.iter().all(|c| known.contains(c)));
            if expected {
                done.push(known.clone());
                new += 1;
            } else {
                old += 1;
            }
            assert_eq!(walked.first(v, &known), expected, "{v:?} {known:?}");
        }
        // (both answers came up often)
        assert!(new > 100 && old > 100, "{new} new, {old} old");
    }

    #[test]
    fn walked_takes_a_set() {
        let mut walked = Walked::default();
        assert!(walked.first(Value(1), &[(3, true), (1, false)]));
        // the same conditions in another order, and with a repeat: walked
        assert!(!walked.first(Value(1), &[(1, false), (3, true), (1, false)]));
        // more conditions (fewer lanes): walked; another join: not
        assert!(!walked.first(Value(1), &[(1, false), (2, true), (3, true)]));
        assert!(walked.first(Value(2), &[(1, false), (3, true)]));
        // fewer conditions (more lanes): new, and then it covers what it is part of
        assert!(walked.first(Value(1), &[(3, true)]));
        assert!(!walked.first(Value(1), &[(3, true), (0, true)]));
        // no condition: new once, then every walk from that join is old
        assert!(walked.first(Value(1), &[]));
        assert!(!walked.first(Value(1), &[(0, false)]));
    }
}

#[cfg(test)]
mod norm_quotient_tests {
    use super::norm_quotient_consts;

    /// Exhaustive 0-bit-error check of `norm_quotient_consts` for ALL 131,068 codes
    /// across `w = 2..=16`, under BOTH fused FMA and unfused mul+add, plus SNORM symmetry.
    #[test]
    fn norm_quotient_exact_product_split_is_bit_exact_for_all_widths_2_to_16() {
        let mut checked = 0usize;
        for w in 2..=16u32 {
            let d = (1u64 << w) - 1;
            let (hi_bits, lo_bits) = norm_quotient_consts(w);
            let hi = f32::from_bits(hi_bits);
            let lo = f32::from_bits(lo_bits);
            for a in 0..=d {
                let fa = a as f32;
                let exact = ((a as f64) / (d as f64)) as f32;
                // Fused FMA (`v_fma_f32`)
                let fused = fa.mul_add(hi, fa * lo);
                // Unfused mul+add (`v_mad_f32` / WARP)
                let unfused = (fa * hi) + (fa * lo);
                assert_eq!(
                    fused.to_bits(),
                    exact.to_bits(),
                    "w={w} a={a} fused mismatch: got {:#010x}, want {:#010x}",
                    fused.to_bits(),
                    exact.to_bits()
                );
                assert_eq!(
                    unfused.to_bits(),
                    exact.to_bits(),
                    "w={w} a={a} unfused mismatch: got {:#010x}, want {:#010x}",
                    unfused.to_bits(),
                    exact.to_bits()
                );
                // Negative SNORM symmetry (`-a / d == -(a / d)`)
                if a > 0 {
                    let nfa = -(a as f32);
                    let nexact = -exact;
                    assert_eq!(nfa.mul_add(hi, nfa * lo).to_bits(), nexact.to_bits());
                    assert_eq!(((nfa * hi) + (nfa * lo)).to_bits(), nexact.to_bits());
                }
                checked += 1;
            }
        }
        assert_eq!(checked, 131_068);
    }
}

#[cfg(test)]
mod table_preshift_tests {
    use crate::native::{
        ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
    };
    use crate::{io, ir, resource, structure};

    const S_ENDPGM: u32 = 0xBF81_0000;

    const fn s_mov_b32(sdst: u8, src0: u8) -> u32 {
        0xBE80_0000 | (sdst as u32) << 16 | 0x03 << 8 | src0 as u32
    }

    fn s_load_dwordx4_off(dst: u8, base: u8, byte_off: u32) -> [u32; 2] {
        [
            (0x3D << 26) | (0x02 << 18) | (u32::from(dst) << 6) | (u32::from(base) >> 1),
            (125 << 25) | (byte_off & 0x001F_FFFF),
        ]
    }

    fn s_load_dwordx4_reg(dst: u8, base: u8, soff: u8) -> [u32; 2] {
        [
            (0x3D << 26) | (0x02 << 18) | (u32::from(dst) << 6) | (u32::from(base) >> 1),
            u32::from(soff) << 25,
        ]
    }

    const fn vop1(op: u16, vdst: u8, src0: u16) -> u32 {
        0x7E00_0000 | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    const fn buffer_store_dword(vdata: u8, srsrc: u8, byte_off: u16) -> [u32; 2] {
        [
            0x38 << 26 | 0x1C << 18 | (byte_off as u32 & 0xFFF),
            0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8,
        ]
    }

    #[test]
    fn static_table_slot_uses_preshifted_entry_base() {
        #[derive(Clone, Copy)]
        enum Extra {
            None,
            Unaligned16,
            Dynamic,
        }
        let run = |extra: Extra| -> super::Lowered {
            let mut words = vec![s_mov_b32(5, 0x80)];
            // Two static 32-byte-aligned table entries at byte offsets 32 and 64 (slots 1 and 2).
            words.extend_from_slice(&s_load_dwordx4_off(8, 4, 32));
            words.extend_from_slice(&s_load_dwordx4_off(12, 4, 64));
            words.push(vop1(0x001, 1, 0));
            words.push(vop1(0x001, 2, 1));
            words.extend_from_slice(&buffer_store_dword(1, 8, 0));
            words.extend_from_slice(&buffer_store_dword(2, 12, 4));
            match extra {
                Extra::None => {}
                Extra::Unaligned16 => {
                    // Static non-32-byte-aligned offset (`total = 16`, `total & 31 != 0`):
                    // must fall back to the exact wrapping `heap_slot` path.
                    words.extend_from_slice(&s_load_dwordx4_off(16, 4, 16));
                    words.extend_from_slice(&buffer_store_dword(1, 16, 8));
                }
                Extra::Dynamic => {
                    // Dynamic table entry indexed by root constant s3.
                    words.extend_from_slice(&s_load_dwordx4_reg(16, 4, 3));
                    words.extend_from_slice(&buffer_store_dword(1, 16, 8));
                }
            }
            words.push(S_ENDPGM);
            let native = NativeProgram {
                stage: HwStage::Cs,
                wave64: false,
                vgprs: 8,
                layout: vec![
                    RootParam {
                        root: RootType::Constants,
                        table_offset_dwords: 0,
                        sgprs: 4,
                        base_register: 0,
                        user_data: 0,
                        slot: 0,
                    },
                    RootParam {
                        root: RootType::Table,
                        table_offset_dwords: 0,
                        sgprs: 1,
                        base_register: 0,
                        user_data: 4,
                        slot: 1,
                    },
                ],
                used: vec![
                    UsedResource {
                        kind: ResourceType::Uav,
                        root: RootType::Table,
                        table_offset_dwords: 8,
                        lower_bound: 0,
                        stride: 0,
                        dwords: 4,
                        user_data: 4,
                        slot: 1,
                    },
                    UsedResource {
                        kind: ResourceType::Uav,
                        root: RootType::Table,
                        table_offset_dwords: 16,
                        lower_bound: 0,
                        stride: 0,
                        dwords: 4,
                        user_data: 4,
                        slot: 1,
                    },
                ],
                io: StageIo::Cs(ComputeIo {
                    rsrc2: 5 << 1,
                    threads: [32, 1, 1],
                }),
                code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
            };
            let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir");
            let st = structure::structure(&p).expect("st");
            let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("res");
            let io = io::raise(&p, &native).expect("io");
            let parts = super::Parts {
                native: &native,
                p: &p,
                st: &st,
                io: &io,
                res: &res,
                inputs: Vec::new(),
                outputs: Vec::new(),
                prims: Vec::new(),
                mesh_stride: 0,
            };
            super::lower(&parts).expect("lower")
        };

        let static_only = run(Extra::None);
        let with_unaligned = run(Extra::Unaligned16);
        let with_dyn = run(Extra::Dynamic);
        assert!(!static_only.dxil.is_empty());
        assert!(!with_unaligned.dxil.is_empty());
        assert!(!with_dyn.dxil.is_empty());
        assert_eq!(
            static_only.entry_base_lshr5, 1,
            "entry block must emit exactly one LShr 5 feeding the hoisted table base_byte"
        );
        assert_eq!(
            static_only.shared_base_offsets,
            vec![4, 8],
            "both static 32-byte-aligned table slots (32 -> +4, 64 -> +8) must share the single hoisted base_byte"
        );
        assert_eq!(
            static_only.table_lshr5, 1,
            "two static 32-byte-aligned table slots must share one entry-block LShr 5"
        );
        assert_eq!(with_unaligned.entry_base_lshr5, 1);
        assert_eq!(with_unaligned.shared_base_offsets, vec![4, 8]);
        assert!(
            with_unaligned.table_lshr5 > 1,
            "unaligned static table offset (total = 16) must fall back to wrapping LShr 5 (got {})",
            with_unaligned.table_lshr5
        );
        assert_eq!(with_dyn.entry_base_lshr5, 1);
        assert_eq!(with_dyn.shared_base_offsets, vec![4, 8]);
        assert!(
            with_dyn.table_lshr5 > 1,
            "dynamic table slot must retain its own exact wrapping LShr 5 (got {})",
            with_dyn.table_lshr5
        );
    }

    #[test]
    fn preshifted_table_byte_offset_is_bit_exact_under_host_contract() {
        let user_bases = [
            0u32,
            1,
            4,
            16,
            31,
            32,
            64,
            0x0000_03E0,
            0x0000_03F0,
            0x001F_FFE0,
            0x01FF_FFE0,
            0x01FF_FFFF,
            0x03FF_FFE0,
            0x03FF_FFFF,
        ];
        let aligned_totals = [
            0u32,
            32,
            64,
            96,
            0x0000_1220,
            0x00FF_FFE0,
            0x0100_0000,
        ];
        for &u in &user_bases {
            for &total in &aligned_totals {
                assert_eq!(total & 31, 0);
                let exact = (u.wrapping_add(total) >> 5) << 2;
                let preshifted = ((u >> 5) << 2).wrapping_add((total >> 5) << 2);
                assert_eq!(
                    preshifted, exact,
                    "mismatch for user_data={u:#x}, total={total:#x}"
                );
            }
        }
        let (u_mis, t_mis) = (16u32, 16u32);
        assert_eq!((u_mis.wrapping_add(t_mis) >> 5) << 2, 4);
        assert_eq!(((u_mis >> 5) << 2).wrapping_add((t_mis >> 5) << 2), 0);
    }
}
