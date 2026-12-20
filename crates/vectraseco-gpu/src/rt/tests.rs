use super::*;

#[test]
fn unbuilt_rt_guard_defaults_to_radeon_only() {
    assert!(drop_unbuilt_for(true, None));
    assert!(!drop_unbuilt_for(false, None));
    assert!(!drop_unbuilt_for(true, Some(" OFF ")));
    assert!(drop_unbuilt_for(false, Some("1")));
    assert!(!drop_unbuilt_for(false, Some("invalid")));
}

#[cfg(test)]
mod indexed_table_tests {
    use super::next_indexed;

    #[test]
    fn sorted_cursor_matches_linear_lookup_for_sparse_indices() {
        let tables = [(1usize, 10usize), (4, 40), (7, 70)];
        let mut cursor = 0;

        for index in 0..9 {
            let expected = tables
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, value)| value);
            assert_eq!(next_indexed(&tables, &mut cursor, index), expected);
        }
        assert_eq!(cursor, tables.len());
    }

    #[test]
    #[ignore = "microbenchmark; run in release mode with --ignored --nocapture"]
    fn benchmark_sorted_table_cursor() {
        use std::{hint::black_box, time::Instant};

        for (jobs, rounds) in [(64usize, 1_000usize), (256, 250), (1_024, 50), (4_096, 5)] {
            // Half the jobs have a table, matching a sparse set of top-level builds.
            let tables: Vec<(usize, usize)> =
                (0..jobs).step_by(2).map(|index| (index, index)).collect();

            let begin = Instant::now();
            for _ in 0..rounds {
                for job in 0..jobs {
                    black_box(
                        tables
                            .iter()
                            .find(|(at, _)| *at == job)
                            .map(|(_, value)| value),
                    );
                }
            }
            let linear = begin.elapsed();

            let begin = Instant::now();
            for _ in 0..rounds {
                let mut cursor = 0;
                for job in 0..jobs {
                    black_box(next_indexed(&tables, &mut cursor, job));
                }
            }
            let sorted = begin.elapsed();

            println!(
                "rt_table_lookup jobs={jobs} tables={} rounds={rounds} linear_find={:.2} ms sorted_cursor={:.2} ms speedup={:.2}x",
                tables.len(),
                linear.as_secs_f64() * 1_000.0,
                sorted.as_secs_f64() * 1_000.0,
                linear.as_secs_f64() / sorted.as_secs_f64().max(1e-9),
            );
        }
    }
}

#[cfg(test)]
mod live_parts_tests {
    use super::live_parts;

    #[test]
    fn live_parts_keeps_entry_arrays_aligned_and_filters_optional_holds() {
        let buffers = [1u8, 2, 3, 4];
        let leases = [10u8];
        let spans = [20u8];
        let ranges = [30u8, 40];
        let items = [
            (
                true,
                0x01,
                0x101,
                99,
                &buffers[0],
                Some(&leases[0]),
                Some(&spans[0]),
                Some(&ranges[0]),
            ),
            (false, 0x10, 0x110, 1, &buffers[1], None, None, None),
            (
                false,
                0x20,
                0x220,
                2,
                &buffers[2],
                Some(&leases[0]),
                None,
                Some(&ranges[0]),
            ),
            (
                false,
                0x30,
                0x330,
                3,
                &buffers[3],
                None,
                Some(&spans[0]),
                Some(&ranges[1]),
            ),
        ];
        let (table, offsets, buffers, leases, spans, ranges) =
            live_parts(items, 3, |r| usize::from(*r));
        assert_eq!(table, [0x10, 0x110, 0x20, 0x220, 0x30, 0x330]);
        assert_eq!(offsets, [1, 2, 3]);
        assert_eq!(buffers, [2, 3, 4]);
        assert_eq!(leases, [10]);
        assert_eq!(spans, [20]);
        assert_eq!(ranges, [30, 40]);
    }

    #[test]
    fn live_parts_holds_shared_slab_once_without_dropping_ranges() {
        let slab = 7u8;
        let ranges = [10u8, 20];
        let items = [
            (
                false,
                0x10,
                0x110,
                1,
                &slab,
                None::<&u8>,
                None::<&u8>,
                Some(&ranges[0]),
            ),
            (false, 0x20, 0x220, 2, &slab, None, None, Some(&ranges[1])),
        ];
        let (table, offsets, buffers, _, _, ranges) = live_parts(items, 2, |r| usize::from(*r));
        assert_eq!(table, [0x10, 0x110, 0x20, 0x220]);
        assert_eq!(offsets, [1, 2]);
        assert_eq!(buffers, [7]);
        assert_eq!(ranges, [10, 20]);
    }

    #[test]
    fn triangles_shader_hoists_transform_loads_and_compiles() {
        use super::{D3DCompile, ID3DBlob, PCSTR, TRIANGLES, s};

        let loop_pos = TRIANGLES
            .find("for (uint t = id.x;")
            .expect("triangle loop present");
        let (before_loop, in_loop) = TRIANGLES.split_at(loop_pos);
        assert!(before_loop.contains("if (transform != 0u && id.x < triangles)"));
        assert_eq!(before_loop.matches("tf.Load4(").count(), 3);
        assert_eq!(in_loop.matches("tf.Load4(").count(), 0);

        // Compile the built-in cs_5_1 shader via D3DCompile to verify syntax and
        // register bindings without needing a GPU device.
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: static source string and entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                TRIANGLES.as_ptr().cast(),
                TRIANGLES.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        assert!(res.is_ok(), "TRIANGLES shader failed to compile: {res:?}");
        let blob = code.expect("compiled DXBC blob");
        // SAFETY: valid COM blob returned by D3DCompile.
        assert!(unsafe { blob.GetBufferSize() } > 0);
    }

    #[test]
    fn copy_shader_uses_structured_uav_and_compiles() {
        use super::{COPY, D3DCompile, ID3DBlob, PCSTR, s};

        assert!(COPY.contains("RWStructuredBuffer<uint>"));
        assert!(!COPY.contains("RWByteAddressBuffer"));
        assert!(!COPY.contains(".Load4("));

        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: static source string and entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                COPY.as_ptr().cast(),
                COPY.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        assert!(res.is_ok(), "COPY shader failed to compile: {res:?}");
        let blob = code.expect("compiled DXBC blob");
        // SAFETY: valid COM blob returned by D3DCompile.
        assert!(unsafe { blob.GetBufferSize() } > 0);
    }

    #[test]
    fn batch_needs_barrier_only_on_scratch_or_dest_overlap() {
        use super::batch_needs_barrier;

        let mut scratch = Vec::new();
        let mut dest = Vec::new();

        // Disjoint scratch and destination ranges emit zero barriers.
        assert!(!batch_needs_barrier(
            &mut scratch,
            &mut dest,
            (0x1000, 0x2000),
            (0x10000, 0x11000)
        ));
        assert!(!batch_needs_barrier(
            &mut scratch,
            &mut dest,
            (0x2000, 0x3000),
            (0x11000, 0x12000)
        ));
        assert_eq!(scratch.len(), 2);
        assert_eq!(dest.len(), 2);

        // Overlapping title-supplied scratch range triggers a barrier and resets active sets.
        assert!(batch_needs_barrier(
            &mut scratch,
            &mut dest,
            (0x1800, 0x2800),
            (0x12000, 0x13000)
        ));
        assert_eq!(scratch, vec![(0x1800, 0x2800)]);
        assert_eq!(dest, vec![(0x12000, 0x13000)]);

        // Previous ranges before the barrier no longer collide.
        assert!(!batch_needs_barrier(
            &mut scratch,
            &mut dest,
            (0x1000, 0x1800),
            (0x10000, 0x11000)
        ));

        // Overlapping destination range (e.g. build + update on same AS) triggers a barrier.
        assert!(batch_needs_barrier(
            &mut scratch,
            &mut dest,
            (0x4000, 0x5000),
            (0x12800, 0x13800)
        ));
        assert_eq!(scratch, vec![(0x4000, 0x5000)]);
        assert_eq!(dest, vec![(0x12800, 0x13800)]);
    }

    #[test]
    fn update_compatible_rejects_flag_and_geometry_mismatches() {
        use super::{
            D3D12_RAYTRACING_GEOMETRY_DESC, D3D12_RAYTRACING_GEOMETRY_DESC_0,
            D3D12_RAYTRACING_GEOMETRY_FLAG_NONE, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC, D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32_FLOAT,
            geom_signature, update_compatible,
        };

        let make_tri = |vcount, icount, ifmt, transform, flags| D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: flags,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: transform,
                    IndexFormat: ifmt,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: icount,
                    VertexCount: vcount,
                    IndexBuffer: 0,
                    VertexBuffer: Default::default(),
                },
            },
        };

        let base_geom = [make_tri(
            100,
            300,
            DXGI_FORMAT_R16_UINT,
            0,
            D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
        )];
        let sig_base = geom_signature(false, 1, &base_geom);
        let existing = (false, true, 0x05, sig_base); // ALLOW_UPDATE | PREFER_FAST_TRACE

        // Exact match with PERFORM_UPDATE (0x20) set is allowed.
        assert!(update_compatible(existing, false, 0x25, sig_base));
        // Moving vertex/index addresses (not hashed) with identical topology stays compatible.
        assert!(update_compatible(
            existing,
            false,
            0x25,
            geom_signature(false, 1, &base_geom)
        ));
        // Mismatched non-update build flags (e.g. PREFER_FAST_BUILD vs PREFER_FAST_TRACE) rejected.
        assert!(!update_compatible(existing, false, 0x29, sig_base));
        // Mismatched level or non-updatable structure rejected.
        assert!(!update_compatible(existing, true, 0x25, sig_base));
        assert!(!update_compatible(
            (false, false, 0x05, sig_base),
            false,
            0x25,
            sig_base
        ));
        // Any topology/format/flag/transform-presence change invalidates the signature.
        let diff_vcount = [make_tri(
            101,
            300,
            DXGI_FORMAT_R16_UINT,
            0,
            D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
        )];
        let diff_icount = [make_tri(
            100,
            303,
            DXGI_FORMAT_R16_UINT,
            0,
            D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
        )];
        let diff_ifmt = [make_tri(
            100,
            300,
            DXGI_FORMAT_R32_UINT,
            0,
            D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
        )];
        let diff_xform = [make_tri(
            100,
            300,
            DXGI_FORMAT_R16_UINT,
            0x1000,
            D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
        )];
        let diff_gflag = [make_tri(
            100,
            300,
            DXGI_FORMAT_R16_UINT,
            0,
            D3D12_RAYTRACING_GEOMETRY_FLAG_NONE,
        )];
        for alt in [
            &diff_vcount,
            &diff_icount,
            &diff_ifmt,
            &diff_xform,
            &diff_gflag,
        ] {
            let sig = geom_signature(false, 1, alt);
            assert!(!update_compatible(existing, false, 0x25, sig));
        }
        // TLAS instance count mismatch also rejected (VUID-vkCmdBuildAccelerationStructuresKHR-primitiveCount-03769).
        let tlas_sig_10 = geom_signature(true, 10, &[]);
        let tlas_sig_11 = geom_signature(true, 11, &[]);
        assert!(update_compatible(
            (true, true, 0x01, tlas_sig_10),
            true,
            0x21,
            tlas_sig_10
        ));
        assert!(!update_compatible(
            (true, true, 0x01, tlas_sig_10),
            true,
            0x21,
            tlas_sig_11
        ));
    }

    #[test]
    fn pre_copy_uav_targets_includes_dest_and_positions_pool_without_duplicates() {
        use super::pre_copy_uav_targets;

        // Distinct AS buffers + positions copy: barriers all three in one batch.
        let (targets, len) = pre_copy_uav_targets(1u32, 2, Some(3));
        assert_eq!(&targets[..len], &[1, 2, 3]);

        // Distinct AS buffers without positions copy: barriers source and destination.
        let (targets, len) = pre_copy_uav_targets(1u32, 2, None);
        assert_eq!(&targets[..len], &[1, 2]);

        // Suballocated source and destination in the same buffer + positions copy: deduplicates AS buffer.
        let (targets, len) = pre_copy_uav_targets(1u32, 1, Some(3));
        assert_eq!(&targets[..len], &[1, 3]);

        // Same AS buffer and no positions copy: single barrier.
        let (targets, len) = pre_copy_uav_targets(1u32, 1, None);
        assert_eq!(&targets[..len], &[1]);
    }

    #[test]
    fn counts_buffer_uses_device_local_vram_without_diagnostics_and_covers_all_slots() {
        use super::{
            COUNT_DWORDS, COUNTS_BYTES, COUNTS_DWORDS, CountsHeap, POSITION_COUNTS,
            POSITION_COUNTS_AT, counts_heap_for,
        };

        assert_eq!(counts_heap_for(false), CountsHeap::DeviceLocal);
        assert_eq!(counts_heap_for(true), CountsHeap::CpuShared);
        #[cfg(not(feature = "diagnostics"))]
        assert_eq!(
            counts_heap_for(cfg!(feature = "diagnostics")),
            CountsHeap::DeviceLocal
        );
        #[cfg(feature = "diagnostics")]
        assert_eq!(
            counts_heap_for(cfg!(feature = "diagnostics")),
            CountsHeap::CpuShared
        );

        // Buffer must cover both translated-site + instance-miss counters and the 16 replacement
        // position counters starting at byte 34000 (RT_COUNTS_AT).
        assert_eq!(COUNTS_BYTES, u64::from(COUNTS_DWORDS) * 4);
        assert!(COUNTS_BYTES >= u64::from(COUNT_DWORDS) * 4);
        assert!(COUNTS_BYTES >= 34000 + u64::from(POSITION_COUNTS) * 4);
        assert_eq!(POSITION_COUNTS_AT * 4, 34000);
    }

    #[test]
    fn effective_build_flags_prefers_fast_trace_only_for_static_blas() {
        use super::{
            ALLOW_COMPACTION, ALLOW_UPDATE, PERFORM_UPDATE, PREFER_FAST_BUILD, PREFER_FAST_TRACE,
            effective_build_flags,
        };

        // Static BLAS gets PREFER_FAST_TRACE and strips PREFER_FAST_BUILD.
        assert_eq!(effective_build_flags(false, 0), PREFER_FAST_TRACE);
        assert_eq!(
            effective_build_flags(false, PREFER_FAST_BUILD),
            PREFER_FAST_TRACE
        );
        assert_eq!(
            effective_build_flags(false, ALLOW_COMPACTION | PREFER_FAST_BUILD),
            ALLOW_COMPACTION | PREFER_FAST_TRACE
        );

        // Dynamic/updatable BLAS keeps its original flags intact.
        assert_eq!(
            effective_build_flags(false, ALLOW_UPDATE | PREFER_FAST_BUILD),
            ALLOW_UPDATE | PREFER_FAST_BUILD
        );
        assert_eq!(
            effective_build_flags(false, PERFORM_UPDATE | PREFER_FAST_BUILD),
            PERFORM_UPDATE | PREFER_FAST_BUILD
        );

        // TLAS keeps its flags intact (masked to 0x3F).
        assert_eq!(
            effective_build_flags(true, PREFER_FAST_BUILD),
            PREFER_FAST_BUILD
        );
        assert_eq!(effective_build_flags(true, 0xFF), 0x3F);
    }

    #[test]
    fn updates_of_compacted_structures_write_no_compacted_size() {
        use super::{ALLOW_COMPACTION, ALLOW_UPDATE, takes_size};
        let flags = ALLOW_UPDATE | ALLOW_COMPACTION;
        // A full build, and an update of a structure that may still be compacted: sized.
        assert!(takes_size(flags, None, false));
        assert!(takes_size(flags | 0x20, Some(true), false));
        // An update of a compacted structure: no size, unless the title asks for one.
        assert!(!takes_size(flags | 0x20, Some(false), false));
        assert!(takes_size(flags | 0x20, Some(false), true));
        // Never without ALLOW_COMPACTION.
        assert!(!takes_size(ALLOW_UPDATE, None, true));
    }

    #[test]
    fn kept_indices_serve_only_the_same_decodes() {
        use super::same_decodes;
        let kept = [(0usize, 0x1000u64, 64u32, false), (2, 0x1100, 9, true)];
        let decodes = [
            (0usize, (0xa000u64, 12u64), 64u32, false),
            (2, (0xb000, 12), 9, true),
        ];
        // The source's address may change between build and update: the same decodes.
        let moved = [
            (0usize, (0xc000u64, 4u64), 64u32, false),
            (2, (0xd000, 4), 9, true),
        ];
        assert!(same_decodes(&kept, &decodes));
        assert!(same_decodes(&kept, &moved));
        // Another geometry, triangle count, corner swap or number of decodes: not these indices.
        assert!(!same_decodes(
            &kept,
            &[(1, (0xa000, 12), 64, false), (2, (0xb000, 12), 9, true)]
        ));
        assert!(!same_decodes(
            &kept,
            &[(0, (0xa000, 12), 63, false), (2, (0xb000, 12), 9, true)]
        ));
        assert!(!same_decodes(
            &kept,
            &[(0, (0xa000, 12), 64, true), (2, (0xb000, 12), 9, true)]
        ));
        assert!(!same_decodes(&kept, &decodes[..1]));
    }

    #[test]
    fn take_prev_if_gen_is_none_when_unmapped() {
        // A SwapShown/Remake for a dest that is gone (or never mapped) must not panic.
        assert!(super::take_prev_if_gen(u64::MAX, 1).is_none());
    }
}
