use super::super::*;

#[test]
fn a_lists_names_are_reported_each_once_and_in_order() {
    let mut names = Names::default();
    for name in ["ps b", "", "cs a", "ps b"] {
        names.push(name);
    }
    assert_eq!(
        names.iter().collect::<Vec<_>>(),
        ["ps b", "", "cs a", "ps b"]
    );
    assert_eq!(format!("{names:?}"), r#"{"", "cs a", "ps b"}"#);
    names.reuse();
    names.push("vs c");
    assert_eq!(format!("{names:?}"), r#"{"vs c"}"#);
}

#[cfg(test)]
mod oversized_generation_tests {
    use super::{downscaled, oversized_generation_warning};

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn an_output_larger_than_its_window_names_the_downscale() {
        // #2445: 4K frames in a 1440p window (a 1440p monitor's whole
        // screen, or a 1440p window on a 4K monitor): two thirds each way,
        // 56% more pixels made than shown.
        let (kw, kh, surplus) = downscaled((3840, 2160), (2560, 1440)).unwrap();
        assert!(close(kw, 2.0 / 3.0) && close(kh, 2.0 / 3.0) && close(surplus, 5.0 / 9.0));
        let said = oversized_generation_warning((3840, 2160), (2560, 1440)).unwrap();
        assert!(
            said.starts_with(
                "frame generation is making 3840x2160 frames shown in a 2560x1440 window, which scales them down (to 67% of their width and 67% of their height): 56% of each generated frame's pixels"
            ),
            "{said}"
        );
        assert!(said.contains("VSECO_RESOLUTION=2560x1440"), "{said}");
        // 4K in a 1080p window: three quarters.
        assert!(close(
            downscaled((3840, 2160), (1920, 1080)).unwrap().2,
            0.75
        ));
    }

    #[test]
    fn a_stretched_window_scales_down_only_one_axis() {
        // 4K stretched across a 5120x1440 ultrawide client: scaled up across
        // (all its columns' samples shown), two thirds down.
        let (kw, kh, surplus) = downscaled((3840, 2160), (5120, 1440)).unwrap();
        assert!(close(kw, 1.0) && close(kh, 2.0 / 3.0) && close(surplus, 1.0 / 3.0));
        let said = oversized_generation_warning((3840, 2160), (5120, 1440)).unwrap();
        assert!(
            said.contains("(to 100% of their width and 67% of their height): 33%"),
            "{said}"
        );
        // A 5120x1440 output in a 3440x1440 window: across only.
        let (kw, kh, _) = downscaled((5120, 1440), (3440, 1440)).unwrap();
        assert!(close(kw, 3440.0 / 5120.0) && close(kh, 1.0));
    }

    #[test]
    fn an_output_that_fits_its_window_or_an_unknown_size_says_nothing() {
        assert_eq!(downscaled((2560, 1440), (2560, 1440)), None);
        // A 1440p output in a 4K window is scaled up: nothing to say.
        assert_eq!(downscaled((2560, 1440), (3840, 2160)), None);
        assert_eq!(downscaled((3840, 2160), (0, 0)), None);
        assert_eq!(
            oversized_generation_warning((1920, 1080), (2560, 1440)),
            None
        );
    }
}

#[cfg(test)]
mod copy_runs_tests {
    use super::*;

    #[test]
    fn copy_spans_bridge_neighbours_and_reject_conflicts_without_mutating() {
        let mut spans = Spans::default();
        let mut scratch = Vec::new();
        for start in [0, 8, 16, 24] {
            assert!(spans.try_add_disjoint(start, start + 4));
        }
        assert!(spans.try_add_disjoint(4, 8));
        assert!(!spans.try_add_disjoint(11, 16));
        assert_eq!(spans.0, [(0, 12), (16, 20), (24, 28)].into());
        assert!(spans.add_if_uncovered(10, 24, &mut scratch));
        assert!(!spans.add_if_uncovered(0, 28, &mut scratch));
        assert_eq!(spans.0, [(0, 28)].into());
    }

    #[test]
    fn repeated_copy_spans_keep_the_last_input_index() {
        let mut batch = Vec::new();
        for _ in 0..32 {
            batch.extend([(1, 12, 7), (2, 12, 7), (1, 19, 7)]);
        }
        let runs = copy_runs_core(batch.len(), |i| batch[i]);
        assert_eq!(runs, vec![vec![93, 94, 95]]);
        assert_eq!(runs, copy_runs_ref(&batch));

        // A shorter write at the same start, a partial overlap, and
        // an empty span must retain the general planner's semantics.
        for tail in [(1, 12, 5), (1, 18, 3), (1, 19, 0)] {
            batch.push(tail);
            assert_eq!(
                copy_runs_core(batch.len(), |i| batch[i]),
                copy_runs_ref(&batch)
            );
            batch.pop();
        }
    }

    fn copy_runs_ref(copies: &[(usize, u64, u64)]) -> Vec<Vec<usize>> {
        if copies.is_empty() {
            return Vec::new();
        }
        if copies.len() == 1 {
            return vec![vec![0]];
        }
        let mut later: std::collections::HashMap<usize, Spans> = std::collections::HashMap::new();
        let mut kept = vec![false; copies.len()];
        let mut scratch = Vec::new();
        for (i, &(to, at, len)) in copies.iter().enumerate().rev() {
            let later = later.entry(to).or_default();
            if !later.covers(at, at + len) {
                kept[i] = true;
                later.add(at, at + len, &mut scratch);
            }
        }
        let mut runs: Vec<Vec<usize>> = Vec::new();
        let mut run: std::collections::HashMap<usize, Spans> = std::collections::HashMap::new();
        for (i, &(to, at, len)) in copies.iter().enumerate().filter(|(i, _)| kept[*i]) {
            if runs.is_empty() || run.get(&to).is_some_and(|s| s.meets(at, at + len)) {
                runs.push(Vec::new());
                run.clear();
            }
            run.entry(to).or_default().add(at, at + len, &mut scratch);
            if let Some(last) = runs.last_mut() {
                last.push(i);
            }
        }
        runs
    }

    #[test]
    fn ordered_copies_preserve_interleaved_destinations_and_reject_ambiguity() {
        let mut batch: Vec<_> = (0..128u64)
            .map(|i| ((i % 8) as usize, i / 8 * 4, 4))
            .collect();
        let check = |batch: &[(usize, u64, u64)], ordered| {
            let items: Vec<_> = batch
                .iter()
                .enumerate()
                .map(|(i, &(id, at, len))| (id, at, at.saturating_add(len), i as u32))
                .collect();
            assert_eq!(ordered_copies(&items), ordered);
            assert_eq!(
                copy_runs_core(batch.len(), |i| batch[i]),
                copy_runs_ref(batch)
            );
        };
        check(&batch, true);
        for tail in [(0, 63, 4), (0, 0, 4), (8, 64, 4), (0, 64, 0)] {
            batch.push(tail);
            check(&batch, false);
            batch.pop();
        }
        assert!(!ordered_copies(&[(0, u64::MAX - 1, u64::MAX, 0)]));
    }

    #[test]
    fn copy_runs_matches_reference_fuzz() {
        let mut seed: u64 = 0x1234_5678_9ABC_DEF0;
        let mut next = || -> u64 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let fixed: Vec<Vec<(usize, u64, u64)>> = vec![
            vec![],
            vec![(1, 0, 16)],
            vec![(1, 0, 20), (1, 0, 10), (1, 10, 10)],
            vec![(1, 5, 10), (1, 0, 10), (1, 10, 10)],
            vec![(1, 0, 10), (1, 10, 10), (1, 5, 10)],
            vec![(1, 5, 0), (1, 0, 5), (1, 5, 10)],
            vec![(1, 0, 5), (1, 5, 0), (1, 5, 10)],
            vec![(1, 0, 10), (2, 0, 10), (1, 0, 10), (3, 0, 10)],
        ];
        for case in &fixed {
            let expected = copy_runs_ref(case);
            let actual = copy_runs_core(case.len(), |i| case[i]);
            assert_eq!(actual, expected, "fixed case failed: {case:?}");
        }
        for _ in 0..2000 {
            let n = (next() % 40) as usize;
            let bufs = 1 + (next() % 5) as usize;
            let max_off = 1 + (next() % 64);
            let mut case = Vec::with_capacity(n);
            for _ in 0..n {
                let to = 1 + (next() as usize % bufs);
                let at = next() % max_off;
                let len = if next() % 20 == 0 {
                    0
                } else {
                    1 + (next() % 16)
                };
                case.push((to, at, len));
            }
            let expected = copy_runs_ref(&case);
            let actual = copy_runs_core(case.len(), |i| case[i]);
            assert_eq!(actual, expected, "fuzz case failed: {case:?}");
        }
    }
}

#[cfg(test)]
mod host_ram_floor_tests {
    use super::*;

    #[test]
    fn the_ram_floor_is_a_megabyte_count_with_a_sane_default() {
        assert_eq!(host_ram_floor_from(None), 768);
        assert_eq!(host_ram_floor_from(Some("512")), 512);
        assert_eq!(host_ram_floor_from(Some(" 0 ")), 0);
        assert_eq!(host_ram_floor_from(Some("soon")), 768);
    }

    #[test]
    fn the_measured_death_state_is_not_room() {
        // 147 MiB resident free with a 768 MiB floor: no new host copies.
        assert!(!host_ram_ok_for(Some(147 << 20), 768));
        assert!(host_ram_ok_for(Some(768 << 20), 768));
        assert!(!host_ram_ok_for(Some((768 << 20) - (1 << 20)), 768));
    }

    #[test]
    fn unknown_ram_and_a_zero_floor_count_as_room() {
        assert!(host_ram_ok_for(None, 768));
        assert!(host_ram_ok_for(Some(0), 0));
        assert!(host_ram_ok_for(None, 0));
    }
}

#[cfg(test)]
#[test]
fn failure_text_detects_existing_dred_report() {
    for report in [
        "; page fault at 0x1234",
        "; breadcrumbs (done/count, list) []",
        "; no device-removed data from this D3D12",
        "; no breadcrumbs (0x887A0004)",
    ] {
        assert!(has_dred_report(report), "{report}");
    }
    assert!(!has_dred_report(
        "host GPU device removed after a submission"
    ));
}

#[cfg(test)]
#[test]
fn early_feed_skips_counters_and_threshold_hold() {
    let mut fired = 0u32;
    crate::heapfeed::try_early(crate::heapfeed::EARLY_BYTES - 1, || fired += 1);
    assert_eq!(fired, 0);
    crate::heapfeed::try_early(crate::heapfeed::EARLY_BYTES, || fired += 1);
    assert_eq!(fired, 1);
    let _ = take_early_skips();
    EARLY_FEED_SKIPS.with(|c| {
        c.busy.fetch_add(2, Ordering::Relaxed);
        c.live.fetch_add(3, Ordering::Relaxed);
    });
    assert_eq!(take_early_skips(), [2, 3]);
    assert_eq!(take_early_skips(), [0, 0]);
}

#[cfg(test)]
#[test]
fn required_shader_caps_covers_all_probe_combinations() {
    assert_eq!(
        required_shader_caps(Some(true), Some(true)),
        RequiredShaderCaps::Supported
    );

    assert_eq!(
        required_shader_caps(Some(false), Some(true)),
        RequiredShaderCaps::Refused {
            missing_barycentrics: true,
            missing_mesh_shaders: false,
        }
    );
    assert_eq!(
        required_shader_caps(Some(true), Some(false)),
        RequiredShaderCaps::Refused {
            missing_barycentrics: false,
            missing_mesh_shaders: true,
        }
    );
    assert_eq!(
        required_shader_caps(Some(false), Some(false)),
        RequiredShaderCaps::Refused {
            missing_barycentrics: true,
            missing_mesh_shaders: true,
        }
    );
    assert_eq!(
        required_shader_caps(Some(false), None),
        RequiredShaderCaps::Refused {
            missing_barycentrics: true,
            missing_mesh_shaders: false,
        }
    );
    assert_eq!(
        required_shader_caps(None, Some(false)),
        RequiredShaderCaps::Refused {
            missing_barycentrics: false,
            missing_mesh_shaders: true,
        }
    );

    assert_eq!(
        required_shader_caps(None, Some(true)),
        RequiredShaderCaps::Unknown {
            barycentrics_unknown: true,
            mesh_shaders_unknown: false,
        }
    );
    assert_eq!(
        required_shader_caps(Some(true), None),
        RequiredShaderCaps::Unknown {
            barycentrics_unknown: false,
            mesh_shaders_unknown: true,
        }
    );
    assert_eq!(
        required_shader_caps(None, None),
        RequiredShaderCaps::Unknown {
            barycentrics_unknown: true,
            mesh_shaders_unknown: true,
        }
    );
}

#[cfg(test)]
#[test]
fn shader_caps_refusal_names_missing_caps_and_cards() {
    for wine in [false, true] {
        let bary_only = shader_caps_refusal(true, false, wine);
        assert!(bary_only.contains("SV_Barycentrics"), "{bary_only}");
        assert!(!bary_only.contains("mesh shaders"), "{bary_only}");

        let mesh_only = shader_caps_refusal(false, true, wine);
        assert!(mesh_only.contains("mesh shaders (SM 6.6)"), "{mesh_only}");
        assert!(!mesh_only.contains("SV_Barycentrics"), "{mesh_only}");

        let both = shader_caps_refusal(true, true, wine);
        assert!(both.contains("SV_Barycentrics"), "{both}");
        assert!(both.contains("mesh shaders (SM 6.6)"), "{both}");

        for msg in [&bary_only, &mesh_only, &both] {
            for part in [
                "E_INVALIDARG",
                "This is a missing GPU capability, not a lost device.",
                "not a lost device",
                SUPPORTED_GPUS,
                "GTX 10-series",
                "RX 5000",
                "RDNA 1",
                "Vega",
                "integrated GPUs",
            ] {
                assert!(msg.contains(part), "{part:?} in {msg}");
            }
            assert!(!msg.contains("VSECO_ALLOW_NO_RT"), "{msg}");
            assert!(!msg.contains("nodxr"), "{msg}");
            assert!(!msg.to_ascii_lowercase().contains("dxr"), "{msg}");
            if wine {
                assert!(msg.contains("vkd3d"), "{msg}");
                assert!(msg.contains("Vulkan"), "{msg}");
            } else {
                assert!(!msg.contains("vkd3d"), "{msg}");
            }
        }
    }
}

#[cfg(test)]
#[test]
fn only_a_device_without_ray_tracing_is_refused() {
    let none = Some(D3D12_RAYTRACING_TIER_NOT_SUPPORTED.0);
    assert_eq!(ray_queries(none, false), RayQueries::Refused);
    assert_eq!(ray_queries(none, true), RayQueries::AllowedWithout);
    for allow in [false, true] {
        assert_eq!(
            ray_queries(Some(D3D12_RAYTRACING_TIER_1_0.0), allow),
            RayQueries::Partial
        );
        assert_eq!(
            ray_queries(Some(D3D12_RAYTRACING_TIER_1_1.0), allow),
            RayQueries::Supported
        );
        assert_eq!(
            ray_queries(Some(D3D12_RAYTRACING_TIER_1_1.0 + 1), allow),
            RayQueries::Supported
        );
        assert_eq!(ray_queries(None, allow), RayQueries::Unknown);
    }
}

#[cfg(test)]
#[test]
fn the_refusal_names_the_tier_the_cards_and_the_way_round() {
    let native = ray_queries_refusal(D3D12_RAYTRACING_TIER_NOT_SUPPORTED.0, false);
    for part in [
        "DXR tier 0.0",
        "tier 1.1",
        "RX 5000",
        "VSECO_ALLOW_NO_RT=1",
        "not a lost device",
        SUPPORTED_GPUS,
    ] {
        assert!(native.contains(part), "{part:?} in {native}");
    }
    assert!(!native.contains("vkd3d"), "{native}");
    assert!(ray_queries_refusal(0, true).contains("nodxr"));
    assert!(
        ray_queries_partial(true).contains("nodxr")
            && !ray_queries_partial(false).contains("nodxr")
    );
}

#[cfg(test)]
#[test]
fn tiers_are_written_as_their_version() {
    assert_eq!(tier_text(D3D12_RAYTRACING_TIER_1_1.0), "1.1");
    assert_eq!(tier_text(D3D12_RAYTRACING_TIER_1_0.0), "1.0");
    assert_eq!(tier_text(0), "0.0");
}

#[cfg(test)]
#[test]
fn windows_pipeline_identity_uses_device_instance_across_luid_changes() {
    let mut desc = DXGI_ADAPTER_DESC1 {
        VendorId: 1,
        DeviceId: 2,
        ..Default::default()
    };
    let a = adapter_identity(&desc, &[65, 0], 1, false).unwrap();
    desc.AdapterLuid.LowPart = 3;
    desc.AdapterLuid.HighPart = 4;
    let restarted = adapter_identity(&desc, &[65, 0], 1, false).unwrap();
    let recased = adapter_identity(&desc, &[97, 0], 1, false).unwrap();
    let other_adapter = adapter_identity(&desc, &[66, 0], 1, false).unwrap();
    assert_eq!(a.adapter, restarted.adapter);
    assert_eq!(a.adapter, recased.adapter);
    assert_ne!(a.adapter, other_adapter.adapter);
    assert!(adapter_identity(&desc, &[0], 1, false).is_none());
    assert!(adapter_identity(&desc, &[65], 1, false).is_none());
    assert!(adapter_identity(&desc, &[65, 0], 0, false).is_none());
}

#[cfg(test)]
#[test]
fn headless_adapters_are_named_by_their_description() {
    let mut desc = DXGI_ADAPTER_DESC1 {
        VendorId: 0x10de,
        DeviceId: 0x1f0b,
        ..Default::default()
    };
    desc.Description[..4].copy_from_slice(&[78, 86, 73, 0]);

    let (fallback, used_description) = adapter_identity_name(&desc, None);
    let expected: Vec<u16> = "desc:NVI".encode_utf16().chain([0]).collect();
    assert!(used_description);
    assert_eq!(fallback, expected);
    let (empty_path, used_description) = adapter_identity_name(&desc, Some(&[0, 0]));
    assert!(used_description);
    assert_eq!(empty_path, fallback);
    let (unterminated_path, used_description) = adapter_identity_name(&desc, Some(&[65]));
    assert!(used_description);
    assert_eq!(unterminated_path, fallback);
    let path = [65, 0];
    let (display_name, used_description) = adapter_identity_name(&desc, Some(&path));
    assert!(!used_description);
    assert_eq!(display_name, path);

    let identity = adapter_identity(&desc, &fallback, 1, false).unwrap();
    desc.AdapterLuid.LowPart = 3;
    desc.AdapterLuid.HighPart = 4;
    let (restarted_name, _) = adapter_identity_name(&desc, None);
    let restarted = adapter_identity(&desc, &restarted_name, 1, false).unwrap();
    assert_eq!(identity.adapter, restarted.adapter);

    desc.Description[0] = 110;
    let (recased_name, _) = adapter_identity_name(&desc, None);
    let recased = adapter_identity(&desc, &recased_name, 1, false).unwrap();
    assert_eq!(identity.adapter, recased.adapter);

    let other = DXGI_ADAPTER_DESC1 {
        VendorId: 0x10de,
        DeviceId: 0x1f02,
        ..desc
    };
    let (other_name, _) = adapter_identity_name(&other, None);
    let other_identity = adapter_identity(&other, &other_name, 1, false).unwrap();
    assert_ne!(identity.adapter, other_identity.adapter);
}

#[cfg(test)]
#[test]
fn the_features_line_says_each_one_or_that_it_was_not_read() {
    let caps = super::super::caps::Caps {
        barriers: Some(true),
        shader_model: Some(0x66),
        mesh: Some(true),
        barycentrics: Some(false),
        raytracing: Some(11),
        waves: Some((8, 32)),
        heaps: Some(2),
        tiles: None,
        upload_heaps: Some(false),
    };
    assert_eq!(
        caps.to_string(),
        "enhanced barriers yes, shader model 6.6, mesh shaders yes, barycentrics no, ray tracing tier 1.1, \
         waves 8 to 32, resource heap tier 2, tiled resources tier not read, card memory the CPU maps (ReBAR) no"
    );
    let unread = super::super::caps::Caps::default().to_string();
    assert_eq!(unread.matches("not read").count(), 9, "{unread}");
}

#[cfg(test)]
#[test]
fn the_barriers_refusal_names_the_card_its_driver_and_what_to_do() {
    use super::super::caps::{NoBarriers, barriers_refusal};
    let card = |name: &str, vendor| NoBarriers {
        name: name.to_owned(),
        vendor,
        driver: Some(0x0020_0000_0065_1a2b),
    };
    let arc = barriers_refusal(&[card("Intel(R) Arc(TM) A770 Graphics", 0x8086)], false);
    for part in [
        "host device: unsupported GPU",
        "Intel(R) Arc(TM) A770 Graphics (driver 32.0.101.6699)",
        "newest driver",
        "Arc A-series",
        "not a lost device",
        SUPPORTED_GPUS,
    ] {
        assert!(arc.contains(part), "{part:?} in {arc}");
    }
    assert!(!arc.contains("vkd3d"), "{arc}");
    let other = barriers_refusal(&[card("A", 0x1002), card("B", 0x10de)], true);
    assert!(
        other.contains("A (driver") && other.contains("B (driver"),
        "{other}"
    );
    assert!(!other.contains("Arc") && other.contains("vkd3d"), "{other}");
}

/// The card the tests run on answers every question, in line with what the
/// start asks it.
#[cfg(test)]
#[test]
fn the_features_of_a_real_device_are_read() {
    let Some(host) = host() else { return };
    let caps = super::super::caps::Caps::of(&host.device);
    println!("{caps}");
    assert_eq!(caps.barriers, Some(true));
    assert!(caps.shader_model.is_some_and(|m| m >= 0x66), "{caps}");
    assert_eq!(caps.raytracing, raytracing_tier(&host.device));
    assert!(
        caps.waves
            .is_some_and(|(least, most)| least <= most && most <= 128),
        "{caps}"
    );
}

#[cfg(test)]
#[test]
fn the_card_line_names_the_card_its_driver_and_its_memory() {
    assert_eq!(
        card_line(
            "NVIDIA GeForce RTX 5060 Laptop GPU",
            0x10de,
            0x2d19,
            Some(0x0020_0000_000f_23b8),
            7899,
            Some(7131)
        ),
        "gpu            NVIDIA GeForce RTX 5060 Laptop GPU (vendor 0x10de, device 0x2d19), driver 32.0.15.9144 (NVIDIA \
         591.44), 7899 MB of its own memory, the system's budget for this process 7131 MB"
    );
    assert_eq!(
        card_line("AMD Radeon RX 7800 XT", 0x1002, 0x747e, None, 16_368, None),
        "gpu            AMD Radeon RX 7800 XT (vendor 0x1002, device 0x747e), driver version not given by the system, \
         16368 MB of its own memory, budget not given by the system"
    );
}

#[cfg(test)]
#[test]
fn scratch_chunks_grow_without_undersizing_a_request() {
    assert_eq!(scratch_chunk_size(None, SCRATCH_FIRST), SCRATCH_FIRST);
    assert_eq!(
        scratch_chunk_size(None, SCRATCH_FIRST + 256),
        SCRATCH_MIDDLE
    );
    assert_eq!(
        scratch_chunk_size(Some(SCRATCH_FIRST), SCRATCH_MIDDLE),
        SCRATCH_MIDDLE,
    );
    assert_eq!(scratch_chunk_size(Some(SCRATCH_MIDDLE), 256), SCRATCH_CHUNK);
    assert_eq!(
        scratch_chunk_size(None, SCRATCH_MIDDLE + 256),
        SCRATCH_CHUNK
    );
    assert_eq!(
        scratch_chunk_size(Some(SCRATCH_FIRST), SCRATCH_MIDDLE + 1),
        SCRATCH_CHUNK,
    );
    assert_eq!(scratch_chunk_size(Some(SCRATCH_CHUNK), 256), SCRATCH_CHUNK);
}

#[cfg(test)]
#[test]
fn scratch_middle_tier_tradeoff_is_visible_for_escalating_lists() {
    // One 256 KiB request, then two 1 MiB requests. The second 1 MiB
    // request forces a 4 MiB chunk after the intermediate chunk fills.
    let first = scratch_chunk_size(None, SCRATCH_FIRST);
    let middle = scratch_chunk_size(Some(first), SCRATCH_MIDDLE);
    let last = scratch_chunk_size(Some(middle), SCRATCH_MIDDLE);
    assert_eq!(
        [first, middle, last],
        [SCRATCH_FIRST, SCRATCH_MIDDLE, SCRATCH_CHUNK],
    );

    // If the list stops after this growth, the 1 MiB tier retains 3 MiB
    // less than the previous 4 MiB allocation.
    let one_growth_with_middle = first + middle;
    let one_growth_without_middle = SCRATCH_FIRST + SCRATCH_CHUNK;
    assert_eq!(one_growth_with_middle, 5 * (1 << 18));
    assert_eq!(
        one_growth_without_middle - one_growth_with_middle,
        3 * (1 << 20),
    );

    let with_middle = first + middle + last;
    // Before the intermediate tier, both 1 MiB requests shared one 4 MiB
    // chunk. This documents the 1 MiB worst-case increase for this pattern.
    let without_middle = SCRATCH_FIRST + SCRATCH_CHUNK;
    assert_eq!(with_middle, 5 * (1 << 20) + (1 << 18));
    assert_eq!(without_middle, 4 * (1 << 20) + (1 << 18));
    assert_eq!(with_middle - without_middle, SCRATCH_MIDDLE);
}

#[cfg(test)]
#[test]
fn card_constants_pool_caps_spare_vram_and_releases_on_reset() {
    let empty = CardConstants::default();
    assert!(empty.slabs.is_empty());
    assert_eq!(empty.used, 0);
    assert!(!empty.readable);
    assert_eq!(CARD_CONST_FIRST, 256 << 10);
    assert_eq!(CARD_CONST_FULL, 1 << 20);
    assert!(CARD_CONST_SPARE_MOST <= 48 << 20);
    assert_eq!(CARD_CONST_SPARE_MOST, 32 << 20);

    let mut pool: CardConstPool<u32> = CardConstPool::new();
    assert_eq!(pool.bytes, 0);
    assert_eq!(pool.take(CARD_CONST_FIRST), None);

    let mut returned = vec![
        (1, CARD_CONST_FIRST),
        (2, CARD_CONST_FIRST),
        (3, CARD_CONST_FULL),
    ];
    pool.give(&mut returned);
    assert!(returned.is_empty(), "slabs within cap must be admitted");
    assert_eq!(pool.bytes, 2 * CARD_CONST_FIRST + CARD_CONST_FULL);
    assert_eq!(pool.take(CARD_CONST_FIRST), Some(2));
    assert_eq!(pool.take(CARD_CONST_FULL), Some(3));
    assert_eq!(pool.bytes, CARD_CONST_FIRST);

    let mut flood: Vec<(u32, u64)> = (10..60).map(|id| (id, CARD_CONST_FULL)).collect();
    pool.give(&mut flood);
    assert!(pool.bytes <= CARD_CONST_SPARE_MOST);
    assert_eq!(pool.bytes, 31 * CARD_CONST_FULL + CARD_CONST_FIRST);
    assert_eq!(
        flood.len(),
        50 - 31,
        "excess slabs above 32 MiB cap must be rejected for release"
    );
    let mut popped = 0u64;
    while pool.take(CARD_CONST_FULL).is_some() {
        popped += 1;
    }
    assert_eq!(popped, 31);
    assert_eq!(pool.bytes, CARD_CONST_FIRST);
    assert_eq!(pool.take(CARD_CONST_FIRST), Some(1));
    assert_eq!(pool.bytes, 0);

    let mut odd = vec![(99, 128 << 10)];
    pool.give(&mut odd);
    assert_eq!(odd, vec![(99, 128 << 10)]);
    assert_eq!(pool.bytes, 0);
}

#[cfg(test)]
#[test]
fn disjoint_declarations_share_flags_only_for_the_same_buffers_pieces() {
    let mut runs = Vec::new();
    let mut next = 7;
    assert_eq!(
        plan_pieces(&mut runs, 0, 0, 0, 1, 2, &mut next, 12),
        Some(7)
    );
    assert_eq!(
        plan_pieces(&mut runs, 0, 1, 0, 2, 2, &mut next, 12),
        Some(8)
    );
    assert_eq!(
        plan_pieces(&mut runs, 0, 2, 0, 6, 1, &mut next, 12),
        Some(10)
    );
    assert_eq!(
        plan_pieces(&mut runs, 2, 3, 0, 6, 1, &mut next, 12),
        Some(11)
    );
    assert_eq!(plan_pieces(&mut runs, 2, 4, 0, 6, 2, &mut next, 12), None);
    assert_eq!(
        plan_pieces(&mut runs, 2, 5, 0, 6, 1, &mut next, 12),
        Some(11)
    );
    assert_eq!(next, 12);
    assert_eq!(
        runs.iter()
            .map(|r| (r.owner, r.first, r.pieces))
            .collect::<Vec<_>>(),
        [(0, 1, 3), (2, 6, 1), (3, 6, 1)]
    );
}

#[cfg(test)]
#[test]
fn different_skews_never_share_compare_flags() {
    for first in [1, 2] {
        // overlapping and adjacent pieces
        let mut runs = Vec::new();
        let mut next = 0;
        assert_eq!(plan_pieces(&mut runs, 0, 0, 4, 1, 1, &mut next, 2), Some(0));
        assert_eq!(
            plan_pieces(&mut runs, 0, 1, 12, first, 1, &mut next, 2),
            Some(1)
        );
        assert_eq!(
            runs.iter().map(|r| (r.owner, r.skew)).collect::<Vec<_>>(),
            [(0, 4), (1, 12)]
        );
    }
}

#[cfg(test)]
mod release_range_tests {
    use super::merge_release_ranges;
    use std::borrow::Cow;

    #[test]
    fn duplicate_ranges_keep_the_borrowed_slice() {
        let back = [(4, 8), (12, 16)];
        let closed = [(4, 8), (12, 16)];
        let mut merged = Cow::Borrowed(&back[..]);
        let mut duplicates = Vec::new();

        merge_release_ranges(&mut merged, &closed, |range| duplicates.push(range));

        assert!(matches!(merged, Cow::Borrowed(_)));
        assert_eq!(&*merged, &back);
        assert_eq!(duplicates, closed);
    }

    #[test]
    fn new_ranges_clone_only_when_the_merge_is_needed() {
        let back = [(4, 8), (12, 16)];
        let closed = [(4, 8), (20, 24)];
        let mut merged = Cow::Borrowed(&back[..]);
        let mut duplicates = Vec::new();

        merge_release_ranges(&mut merged, &closed, |range| duplicates.push(range));

        assert!(matches!(merged, Cow::Owned(_)));
        assert_eq!(&*merged, &[(4, 8), (12, 16), (20, 24)]);
        assert_eq!(duplicates, [(4, 8)]);
    }
}

#[cfg(test)]
mod nvidia_blackwell_tests {
    use super::is_nvidia_blackwell_description;

    #[test]
    fn is_nvidia_blackwell_description_distinguishes_blackwell_from_ada_and_ampere() {
        for blackwell in [
            "NVIDIA GeForce RTX 5060 Laptop GPU",
            "NVIDIA GeForce RTX 5070 Ti",
            "NVIDIA GeForce RTX 5080",
            "NVIDIA GeForce RTX 5090",
            "NVIDIA RTX PRO 6000 Blackwell Workstation Edition",
        ] {
            assert!(is_nvidia_blackwell_description(blackwell), "{blackwell}");
        }
        for other in [
            "NVIDIA GeForce RTX 4070 Ti SUPER",
            "NVIDIA GeForce RTX 4060 Ti",
            "NVIDIA GeForce RTX 3070 Ti",
            "Quadro RTX 5000",
            "NVIDIA RTX 5000 Ada Generation",
        ] {
            assert!(!is_nvidia_blackwell_description(other), "{other}");
        }
    }
}

#[cfg(test)]
mod late_signal_tests {
    use super::{Late, Line, settle_late_signal};
    use crate::object::{self, S_OK, This};

    #[test]
    fn late_signal_retains_fence_until_settled_or_dropped() {
        let make_fence = |initial: u64| -> This {
            let mut out: This = std::ptr::null();
            assert_eq!(
                crate::fence::create(
                    std::ptr::null(),
                    initial,
                    0,
                    &crate::fence::FENCE_IIDS[0],
                    &mut out,
                ),
                S_OK
            );
            out
        };
        let release_com = |obj: This| -> u32 {
            let rel: extern "system" fn(This) -> u32 =
                unsafe { std::mem::transmute(*(*obj).table().add(2)) };
            rel(obj)
        };
        let refs = |obj: This| -> u32 {
            object::add_ref(obj);
            release_com(obj)
        };

        let mut line = Line::new();
        let f1 = make_fence(0);
        let f2 = make_fence(0);
        let f3 = make_fence(0);

        // Idle line does not enqueue or retain.
        assert!(!line.push_signal(f1, 7));
        assert_eq!(refs(f1), 1);

        // While a flight is settling, late signals retain their fence.
        line.settling = true;
        assert!(line.push_signal(f1, 7));
        assert_eq!(refs(f1), 2);
        assert!(line.push_signal(f2, 9));
        assert_eq!(refs(f2), 2);

        // Title releases f1 before settle: the deferred Late::Signal keeps it alive.
        assert_eq!(release_com(f1), 1);
        assert_eq!(crate::fence::value(f1), 0);

        // Settle both signals: f1 is written safely then freed on drop; f2 reaches 9 and drops to 1.
        for item in line.line.drain(..) {
            match item {
                Late::Signal(fence, value) => settle_late_signal(fence, value),
                _ => unreachable!("only Late::Signal items queued"),
            }
        }
        assert_eq!(crate::fence::value(f2), 9);
        assert_eq!(refs(f2), 1);
        assert_eq!(release_com(f2), 0);

        // Dropping an unsettled Late::Signal also releases its fence reference.
        assert!(line.push_signal(f3, 11));
        assert_eq!(refs(f3), 2);
        line.line.clear();
        assert_eq!(refs(f3), 1);
        assert_eq!(release_com(f3), 0);
    }
}
