//! Unit tests for `resource`.

use super::*;

#[cfg(test)]
mod texture_at_cache_tests {
    use super::*;

    #[test]
    fn texture_at_cache_defaults_off_and_honors_enable_values() {
        assert!(!parse_texture_at_cache(None));
        assert!(!parse_texture_at_cache(Some("")));
        assert!(!parse_texture_at_cache(Some("0")));
        assert!(!parse_texture_at_cache(Some("off")));
        assert!(!parse_texture_at_cache(Some("FALSE")));
        assert!(!parse_texture_at_cache(Some(" no ")));
        assert!(!parse_texture_at_cache(Some("invalid")));

        assert!(parse_texture_at_cache(Some("1")));
        assert!(parse_texture_at_cache(Some("on")));
        assert!(parse_texture_at_cache(Some("TRUE")));
        assert!(parse_texture_at_cache(Some(" yes ")));
    }

    #[test]
    fn texture_at_tls_cache_hits_canonical_key_skips_none_and_bounds_size() {
        let mut cache = TextureAtCache::new(2);
        let mut raw_a = [0u32; 14];
        raw_a[0] = 3;
        raw_a[1] = 0xDEAD_BEEF; // filler word stripped by placed_desc_key
        raw_a[13] = 0xCAFE_BABE; // filler word stripped by placed_desc_key
        let mut raw_a_other_filler = raw_a;
        raw_a_other_filler[1] = 0x1111_2222;
        raw_a_other_filler[13] = 0x3333_4444;
        let key_a = placed_desc_key(&raw_a);
        assert_eq!(key_a, placed_desc_key(&raw_a_other_filler));

        let mut key_b = key_a;
        key_b[2] = 1024;
        let mut key_c = key_a;
        key_c[2] = 2048;

        let mut misses = 0u32;
        assert_eq!(
            cache.get_or_insert_with(0x1000, key_a, |_, _| {
                misses += 1;
                Some(0xA001)
            }),
            Some(0xA001)
        );
        assert_eq!(misses, 1);

        // Same canonical key hits without calling lookup.
        assert_eq!(
            cache.get_or_insert_with(0x1000, placed_desc_key(&raw_a_other_filler), |_, _| {
                misses += 1;
                Some(0xBAD0)
            }),
            Some(0xA001)
        );
        assert_eq!(misses, 1);

        // None is never cached.
        assert_eq!(
            cache.get_or_insert_with(0x2000, key_a, |_, _| {
                misses += 1;
                None
            }),
            None
        );
        assert_eq!(
            cache.get_or_insert_with(0x2000, key_a, |_, _| {
                misses += 1;
                None
            }),
            None
        );
        assert_eq!(misses, 3);

        // Second distinct entry fills up to max=2; third triggers bounded clear.
        assert_eq!(
            cache.get_or_insert_with(0x1000, key_b, |_, _| {
                misses += 1;
                Some(0xB002)
            }),
            Some(0xB002)
        );
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(
            cache.get_or_insert_with(0x1000, key_c, |_, _| {
                misses += 1;
                Some(0xC003)
            }),
            Some(0xC003)
        );
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(misses, 5);
    }
}

#[cfg(test)]
mod twin_copy_count_tests {
    use super::{PLANES, TWINS, take_twin_copies};
    use std::sync::atomic::Ordering::Relaxed;

    #[test]
    fn twin_copy_counts_are_taken_once() {
        let _ = take_twin_copies();
        TWINS[2].fetch_add(3, Relaxed);
        TWINS[3].fetch_add(5, Relaxed);
        PLANES[0].fetch_add(2, Relaxed);
        assert_eq!(take_twin_copies(), (3, 5, 2));
        assert_eq!(take_twin_copies(), (0, 0, 0));
    }
}

#[cfg(test)]
mod resource_desc1_tests {
    use core::mem::{align_of, offset_of, size_of};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_MIP_REGION, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DESC1,
        D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        D3D12_TEXTURE_LAYOUT_UNKNOWN,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_SAMPLER_FEEDBACK_MIN_MIP_OPAQUE,
        DXGI_FORMAT_SAMPLER_FEEDBACK_MIP_REGION_USED_OPAQUE, DXGI_SAMPLE_DESC,
    };

    use super::*;

    fn plain(d: &D3D12_RESOURCE_DESC1) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: d.Dimension,
            Alignment: d.Alignment,
            Width: d.Width,
            Height: d.Height,
            DepthOrArraySize: d.DepthOrArraySize,
            MipLevels: d.MipLevels,
            Format: d.Format,
            SampleDesc: d.SampleDesc,
            Layout: d.Layout,
            Flags: d.Flags,
        }
    }

    #[test]
    fn resource_desc1_matches_d3d12_abi_layout_and_allocation_info2_stride() {
        assert_eq!(size_of::<ResourceDesc>(), size_of::<D3D12_RESOURCE_DESC>());
        assert_eq!(size_of::<D3D12_RESOURCE_DESC>(), 56);
        assert_eq!(size_of::<D3D12_RESOURCE_DESC1>(), 64);
        assert_eq!(
            size_of::<ResourceDesc1>(),
            size_of::<D3D12_RESOURCE_DESC1>()
        );
        assert_eq!(
            align_of::<ResourceDesc1>(),
            align_of::<D3D12_RESOURCE_DESC1>()
        );
        assert_eq!(
            offset_of!(D3D12_RESOURCE_DESC1, Flags) + size_of::<u32>(),
            offset_of!(D3D12_RESOURCE_DESC1, SamplerFeedbackMipRegion),
            "SamplerFeedbackMipRegion follows Flags in D3D12_RESOURCE_DESC's 4-byte tail padding"
        );

        let descs = [
            D3D12_RESOURCE_DESC1 {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Alignment: 0,
                Width: 256,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: Default::default(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: Default::default(),
                SamplerFeedbackMipRegion: D3D12_MIP_REGION {
                    Width: 1,
                    Height: 2,
                    Depth: 3,
                },
            },
            D3D12_RESOURCE_DESC1 {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Alignment: 0,
                Width: 512,
                Height: 256,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: Default::default(),
                SamplerFeedbackMipRegion: D3D12_MIP_REGION {
                    Width: 4,
                    Height: 4,
                    Depth: 1,
                },
            },
            D3D12_RESOURCE_DESC1 {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Alignment: 0,
                Width: 192 * 1024,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: Default::default(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: Default::default(),
                SamplerFeedbackMipRegion: D3D12_MIP_REGION {
                    Width: 8,
                    Height: 8,
                    Depth: 1,
                },
            },
        ];
        assert_eq!(size_of_val(&descs), 3 * 64);

        let plain_descs = descs.each_ref().map(plain);
        let mut expected_total = AllocationInfo {
            size: 0,
            alignment: 0,
        };
        allocation_info(
            &mut expected_total,
            std::ptr::null(),
            0,
            plain_descs.len() as u32,
            plain_descs.as_ptr().cast::<ResourceDesc>(),
        );

        let mut total = AllocationInfo {
            size: 0,
            alignment: 0,
        };
        let mut each = [
            AllocationInfo1 {
                offset: 0,
                alignment: 0,
                size: 0,
            },
            AllocationInfo1 {
                offset: 0,
                alignment: 0,
                size: 0,
            },
            AllocationInfo1 {
                offset: 0,
                alignment: 0,
                size: 0,
            },
        ];
        allocation_info2(
            &mut total,
            std::ptr::null(),
            0,
            descs.len() as u32,
            descs.as_ptr().cast::<ResourceDesc1>(),
            each.as_mut_ptr(),
        );
        assert_eq!(each[0].offset, 0);
        assert_eq!(each[0].size, KIB_64);
        assert_eq!(each[0].alignment, KIB_64);
        assert!(each[1].size >= 512 * 256 * 4);
        assert_eq!(each[1].offset, KIB_64.next_multiple_of(each[1].alignment));
        assert_eq!(
            each[2].offset,
            (each[1].offset + each[1].size).next_multiple_of(KIB_64)
        );
        assert_eq!(each[2].size, 192 * 1024);
        assert_eq!(each[2].alignment, KIB_64);
        assert_eq!(total.size, expected_total.size);
        assert_eq!(total.alignment, expected_total.alignment);
        assert_eq!(total.size, each[2].offset + each[2].size);

        // Also verify `allocation_info2` handles a 4-byte-aligned (not 8-byte-aligned) pointer.
        #[repr(align(8))]
        struct MisalignedBuf([u8; 4 + 3 * 64]);
        let mut unaligned = MisalignedBuf([0u8; 4 + 3 * 64]);
        // SAFETY: `descs` is 192 initialized bytes copied into `unaligned.0[4..196]`.
        unsafe {
            std::ptr::copy_nonoverlapping(
                descs.as_ptr().cast::<u8>(),
                unaligned.0.as_mut_ptr().add(4),
                size_of_val(&descs),
            );
        }
        let unaligned_ptr = unsafe { unaligned.0.as_ptr().add(4) }.cast::<ResourceDesc1>();
        assert_eq!(unaligned_ptr as usize % 8, 4);

        let mut unaligned_total = AllocationInfo {
            size: 0,
            alignment: 0,
        };
        let mut unaligned_each = [
            AllocationInfo1 {
                offset: 0,
                alignment: 0,
                size: 0,
            },
            AllocationInfo1 {
                offset: 0,
                alignment: 0,
                size: 0,
            },
            AllocationInfo1 {
                offset: 0,
                alignment: 0,
                size: 0,
            },
        ];
        allocation_info2(
            &mut unaligned_total,
            std::ptr::null(),
            0,
            descs.len() as u32,
            unaligned_ptr,
            unaligned_each.as_mut_ptr(),
        );
        assert_eq!(unaligned_total.size, total.size);
        assert_eq!(unaligned_total.alignment, total.alignment);
        for i in 0..3 {
            assert_eq!(unaligned_each[i].offset, each[i].offset);
            assert_eq!(unaligned_each[i].alignment, each[i].alignment);
            assert_eq!(unaligned_each[i].size, each[i].size);
        }
    }

    #[test]
    fn create_committed3_and_create_at_address_accept_desc1_without_reading_padding_or_requiring_align8()
     {
        use std::mem::MaybeUninit;

        // Build a raw 16-word `D3D12_RESOURCE_DESC1` image where word 1 (alignment
        // padding) stays `MaybeUninit::uninit()` and words 13..16 hold non-zero
        // `SamplerFeedbackMipRegion` values.
        let mut raw = [MaybeUninit::<u32>::uninit(); 16];
        raw[0].write(3); // TEXTURE2D
        // raw[1] intentionally stays uninitialized padding!
        raw[2].write(0x1_0000);
        raw[3].write(0);
        raw[4].write(512);
        raw[5].write(0);
        raw[6].write(256);
        raw[7].write(1 | (4 << 16)); // depth_or_array_size = 1, mip_levels = 4
        raw[8].write(28); // DXGI_FORMAT_R8G8B8A8_UNORM
        raw[9].write(1);
        raw[10].write(0);
        raw[11].write(0);
        raw[12].write(0x4); // ALLOW_UNORDERED_ACCESS
        raw[13].write(0xCAFE_BABE); // SamplerFeedbackMipRegion.Width
        raw[14].write(0xBAAD_F00D); // SamplerFeedbackMipRegion.Height
        raw[15].write(0x1234_5678); // SamplerFeedbackMipRegion.Depth

        // SAFETY: `raw` is a 64-byte `ResourceDesc1` with all non-padding fields initialized.
        let words = unsafe { desc1_words(raw.as_ptr().cast::<ResourceDesc1>()) };
        assert_eq!(words[0], 3);
        assert_eq!(
            words[1], 0,
            "struct alignment padding word 1 must be zeroed"
        );
        assert_eq!(words[2], 0x1_0000);
        assert_eq!(words[4], 512);
        assert_eq!(words[6], 256);
        assert_eq!(words[7], 1 | (4 << 16));
        assert_eq!(words[8], 28);
        assert_eq!(words[9], 1);
        assert_eq!(words[12], 0x4);
        assert_eq!(
            words[13], 0,
            "SamplerFeedbackMipRegion.Width at word 13 must not leak into 14-word desc"
        );
        assert_eq!(placed_desc_key(&words), words);

        let desc1 = D3D12_RESOURCE_DESC1 {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: 4096,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: Default::default(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: Default::default(),
            SamplerFeedbackMipRegion: D3D12_MIP_REGION {
                Width: 4,
                Height: 8,
                Depth: 1,
            },
        };
        // Place `desc1` at a 4-byte-aligned (not 8-byte-aligned) address to exercise
        // unaligned reads in both `create_committed3` and `create_at_address`.
        #[repr(align(8))]
        struct MisalignedDesc1([u8; 4 + 64]);
        let mut unaligned_desc1 = MisalignedDesc1([0u8; 4 + 64]);
        // SAFETY: `desc1` is 64 initialized bytes copied into `unaligned_desc1.0[4..68]`.
        unsafe {
            std::ptr::copy_nonoverlapping(
                (&raw const desc1).cast::<u8>(),
                unaligned_desc1.0.as_mut_ptr().add(4),
                size_of::<D3D12_RESOURCE_DESC1>(),
            );
        }
        let desc1_ptr = unsafe { unaligned_desc1.0.as_ptr().add(4) }.cast::<ResourceDesc1>();
        assert_eq!(desc1_ptr as usize % 8, 4);

        let heap = HeapProperties {
            kind: 1,
            cpu_pages: 0,
            pool: 0,
            creation_nodes: 1,
            visible_nodes: 1,
        };
        let casts = [28u32, 29u32];

        let mut out = std::ptr::null();
        assert_eq!(
            create_committed3(
                std::ptr::null(),
                &heap,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                std::ptr::null(),
                0,
                std::ptr::null(),
                &RESOURCE_IIDS[0],
                &mut out,
            ),
            E_INVALIDARG
        );
        assert_eq!(
            create_committed3(
                std::ptr::null(),
                &heap,
                0,
                desc1_ptr,
                0,
                std::ptr::null(),
                std::ptr::null(),
                casts.len() as u32,
                casts.as_ptr(),
                &RESOURCE_IIDS[0],
                &mut out,
            ),
            S_OK
        );
        assert!(!out.is_null());
        assert_eq!(resource(out).desc.dimension, BUFFER);
        assert_eq!(resource(out).desc.width, 4096);
        assert_eq!(&*resource(out).host.casts, &casts);
        assert_eq!(resource_release(out), 0);

        let backing = [0u8; 4096];
        let addr = backing.as_ptr() as u64;
        let mut placed_out = std::ptr::null();
        assert_eq!(
            create_at_address(
                std::ptr::null(),
                addr,
                std::ptr::null(),
                0,
                std::ptr::null(),
                &RESOURCE_IIDS[0],
                &mut placed_out,
            ),
            E_INVALIDARG
        );
        assert_eq!(
            create_at_address(
                std::ptr::null(),
                0,
                desc1_ptr,
                0,
                std::ptr::null(),
                &RESOURCE_IIDS[0],
                &mut placed_out,
            ),
            E_INVALIDARG
        );
        assert_eq!(
            create_at_address(
                std::ptr::null(),
                addr,
                desc1_ptr,
                0,
                std::ptr::null(),
                &RESOURCE_IIDS[0],
                &mut placed_out,
            ),
            S_OK
        );
        assert!(!placed_out.is_null());
        assert_eq!(resource(placed_out).desc.dimension, BUFFER);
        assert_eq!(resource(placed_out).desc.width, 4096);
        assert_eq!(gpu_address(placed_out), addr);
        assert_eq!(resource_release(placed_out), 0);
    }

    #[test]
    fn desc1_entry_points_reject_sampler_feedback_formats() {
        let valid_buf = D3D12_RESOURCE_DESC1 {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: 256,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: Default::default(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: Default::default(),
            SamplerFeedbackMipRegion: Default::default(),
        };
        let valid_tex = D3D12_RESOURCE_DESC1 {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: 512,
            Height: 256,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: Default::default(),
            SamplerFeedbackMipRegion: Default::default(),
        };
        let heap = HeapProperties {
            kind: 1,
            cpu_pages: 0,
            pool: 0,
            creation_nodes: 1,
            visible_nodes: 1,
        };
        let backing = [0u8; 4096];
        let addr = backing.as_ptr() as u64;
        let sentinel: This = (&raw const heap).cast::<Object>();

        for format in [
            DXGI_FORMAT_SAMPLER_FEEDBACK_MIN_MIP_OPAQUE,
            DXGI_FORMAT_SAMPLER_FEEDBACK_MIP_REGION_USED_OPAQUE,
        ] {
            let feedback_tex = D3D12_RESOURCE_DESC1 {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Alignment: 0,
                Width: 512,
                Height: 256,
                DepthOrArraySize: 1,
                MipLevels: 4,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                SamplerFeedbackMipRegion: D3D12_MIP_REGION {
                    Width: 4,
                    Height: 4,
                    Depth: 1,
                },
            };
            let descs = [valid_buf, feedback_tex, valid_tex];

            #[repr(align(8))]
            struct MisalignedBuf([u8; 4 + 3 * 64]);
            let mut unaligned = MisalignedBuf([0u8; 4 + 3 * 64]);
            // SAFETY: `descs` is 192 initialized bytes copied into `unaligned.0[4..196]`.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    descs.as_ptr().cast::<u8>(),
                    unaligned.0.as_mut_ptr().add(4),
                    size_of_val(&descs),
                );
            }
            let unaligned_array_ptr =
                unsafe { unaligned.0.as_ptr().add(4) }.cast::<ResourceDesc1>();
            let unaligned_feedback_ptr = unsafe { unaligned_array_ptr.add(1) };
            assert_eq!(unaligned_array_ptr as usize % 8, 4);
            assert_eq!(unaligned_feedback_ptr as usize % 8, 4);
            assert!(!unsafe { unaligned_array_ptr.read_unaligned() }.is_sampler_feedback());
            assert!(unsafe { unaligned_feedback_ptr.read_unaligned() }.is_sampler_feedback());

            let mut single_total = AllocationInfo {
                size: 123,
                alignment: 456,
            };
            let mut single_each = AllocationInfo1 {
                offset: 1,
                alignment: 2,
                size: 3,
            };
            allocation_info2(
                &mut single_total,
                std::ptr::null(),
                0,
                1,
                unaligned_feedback_ptr,
                &mut single_each,
            );
            assert_eq!(
                single_total,
                AllocationInfo {
                    size: u64::MAX,
                    alignment: 0,
                }
            );
            assert_eq!(
                single_each,
                AllocationInfo1 {
                    offset: u64::MAX,
                    alignment: 0,
                    size: u64::MAX,
                }
            );

            let mut multi_total = AllocationInfo {
                size: 123,
                alignment: 456,
            };
            let mut multi_each = [AllocationInfo1 {
                offset: 11,
                alignment: 22,
                size: 33,
            }; 3];
            allocation_info2(
                &mut multi_total,
                std::ptr::null(),
                0,
                descs.len() as u32,
                unaligned_array_ptr,
                multi_each.as_mut_ptr(),
            );
            assert_eq!(
                multi_total,
                AllocationInfo {
                    size: u64::MAX,
                    alignment: 0,
                }
            );
            assert_eq!(
                multi_each[0],
                AllocationInfo1 {
                    offset: 0,
                    alignment: KIB_64,
                    size: KIB_64,
                }
            );
            assert_eq!(
                multi_each[1],
                AllocationInfo1 {
                    offset: u64::MAX,
                    alignment: 0,
                    size: u64::MAX,
                }
            );

            let casts = [28u32];
            let mut committed_out: This = sentinel;
            assert_eq!(
                create_committed3(
                    std::ptr::null(),
                    &heap,
                    0,
                    unaligned_feedback_ptr,
                    0,
                    std::ptr::null(),
                    std::ptr::null(),
                    casts.len() as u32,
                    casts.as_ptr(),
                    &RESOURCE_IIDS[0],
                    &mut committed_out,
                ),
                E_NOTIMPL
            );
            assert!(committed_out.is_null());

            let mut placed_out: This = sentinel;
            assert_eq!(
                create_at_address(
                    std::ptr::null(),
                    addr,
                    unaligned_feedback_ptr,
                    0,
                    std::ptr::null(),
                    &RESOURCE_IIDS[0],
                    &mut placed_out,
                ),
                E_NOTIMPL
            );
            assert!(placed_out.is_null());
        }
    }
}

#[cfg(test)]
mod format_and_placed_characterization_tests {
    use super::*;

    fn texture_words(format: u32, width: u32, height: u32, mips: u32) -> [u32; 14] {
        let mut w = [0u32; 14];
        w[0] = 3; // 2D
        w[4] = width;
        w[6] = height;
        w[7] = 1 | (mips << 16);
        w[8] = format;
        w[9] = 1;
        w
    }

    fn desc_of(words: &[u32; 14]) -> ResourceDesc {
        // SAFETY: 56 bytes in the description's layout.
        unsafe { words.as_ptr().cast::<ResourceDesc>().read_unaligned() }
    }

    #[test]
    fn element_sizes_and_block_widths_by_format() {
        assert_eq!(element(2), Some((16, 1)));
        assert_eq!(element(6), Some((12, 1)));
        assert_eq!(element(10), Some((8, 1)));
        assert_eq!(element(28), Some((4, 1)));
        assert_eq!(element(116), Some((4, 1)));
        assert_eq!(element(118), Some((3, 1)));
        assert_eq!(element(56), Some((2, 1)));
        assert_eq!(element(61), Some((1, 1)));
        assert_eq!(element(71), Some((8, 4)));
        assert_eq!(element(98), Some((16, 4)));
        assert_eq!(element(0), None);
        assert_eq!(element(100), None);
    }

    #[test]
    fn console_depth_formats_have_pc_stand_ins_and_the_rest_pass() {
        assert_eq!(pc_format(118), 45);
        assert_eq!(pc_format(119), 46);
        assert_eq!(pc_format(120), 47);
        assert_eq!(pc_format(117), 117);
        assert_eq!(pc_format(28), 28);
        assert_eq!(pc_format(0), 0);
        // Formats that are not stand-in targets pass through untouched.
        assert_eq!(target_format(28), 28);
        assert_eq!(target_format(45), 45);
    }

    #[test]
    fn family_maps_to_the_typeless_member_and_unknown_formats_to_themselves() {
        assert_eq!(family(2), 1);
        assert_eq!(family(28), 27);
        assert_eq!(family(29), 27);
        assert_eq!(family(87), 90);
        assert_eq!(family(88), 92);
        assert_eq!(family(91), 90);
        assert_eq!(family(98), 97);
        assert_eq!(family(26), 26);
        assert_eq!(family(0), 0);
        assert_eq!(family(500), 500);
        assert_eq!(SRGB, [(29, 28), (91, 87), (93, 88)]);
        assert_eq!(DEPTH_FORMATS, [(20, 19), (40, 39), (45, 44), (55, 53)]);
    }

    #[test]
    fn mip_count_is_the_full_chain_for_zero_and_the_field_otherwise() {
        assert_eq!(mip_count(&desc_of(&texture_words(28, 64, 64, 0))), 7);
        assert_eq!(mip_count(&desc_of(&texture_words(28, 64, 16, 0))), 7);
        assert_eq!(mip_count(&desc_of(&texture_words(28, 1, 1, 0))), 1);
        assert_eq!(mip_count(&desc_of(&texture_words(28, 3, 3, 0))), 2);
        assert_eq!(mip_count(&desc_of(&texture_words(28, 64, 64, 5))), 5);
        let mut volume = texture_words(28, 4, 4, 0);
        volume[0] = TEXTURE_3D;
        volume[7] = 32;
        assert_eq!(mip_count(&desc_of(&volume)), 6);
    }

    #[test]
    fn placed_desc_key_ignores_only_the_two_padding_words() {
        let mut a = texture_words(28, 64, 64, 1);
        let mut b = a;
        a[1] = 0xdead_beef;
        a[13] = 0x1234_5678;
        b[1] = 7;
        b[13] = 9;
        assert_eq!(placed_desc_key(&a), placed_desc_key(&b));
        let key = placed_desc_key(&a);
        assert_eq!((key[1], key[13]), (0, 0));
        let mut c = b;
        c[8] = 29;
        assert_ne!(placed_desc_key(&b), placed_desc_key(&c));
    }

    #[test]
    fn first_mip_reads_the_view_word_for_level_views_and_clamps_it() {
        assert_eq!(first_mip(&[0, 4, 0, 0, 3]), 3);
        assert_eq!(first_mip(&[0, 5, 0, 0, 2, 9]), 2);
        assert_eq!(first_mip(&[0, 8, 0, 0, 1]), 1);
        assert_eq!(first_mip(&[0, 9, 0, 0, 4]), 4);
        assert_eq!(first_mip(&[0, 10, 0, 0, 5]), 5);
        assert_eq!(first_mip(&[0, 4, 0, 0, 200]), 15);
        assert_eq!(first_mip(&[0, 3, 0, 0, 3]), 0);
        assert_eq!(first_mip(&[0, 4, 0, 0]), 0);
        assert_eq!(first_mip(&[]), 0);
    }

    #[test]
    fn placed_bytes_are_none_for_buffers_and_the_laid_out_size_for_textures() {
        let mut buffer = texture_words(0, 4096, 1, 1);
        buffer[0] = BUFFER;
        assert_eq!(placed_bytes(&buffer), None);
        assert_eq!(placed_bytes_from(&buffer, 2), None);
        assert_eq!(placed_bytes(&texture_words(28, 64, 64, 1)), Some(16384));
        assert_eq!(placed_bytes(&texture_words(28, 64, 64, 7)), Some(24576));
        assert_eq!(placed_bytes(&texture_words(71, 64, 64, 1)), Some(4096));
        assert_eq!(placed_bytes(&texture_words(0, 64, 64, 1)), None);
    }

    #[test]
    fn placed_bytes_from_counts_only_the_mips_from_the_first_on() {
        let chain = texture_words(28, 64, 64, 7);
        assert_eq!(placed_bytes_from(&chain, 0), placed_bytes(&chain));
        assert_eq!(placed_bytes_from(&chain, 1), Some(8192));
        let single = texture_words(28, 64, 64, 1);
        assert_eq!(placed_bytes_from(&single, 1), Some(16384));
    }
}

#[cfg(test)]
mod host_texture_characterization_tests {
    use super::*;

    fn make(flags: u32, dimension: u32) -> This {
        let heap = HeapProperties {
            kind: 1,
            cpu_pages: 0,
            pool: 0,
            creation_nodes: 1,
            visible_nodes: 1,
        };
        let desc = ResourceDesc {
            dimension,
            alignment: 0,
            width: 64,
            height: if dimension == BUFFER { 1 } else { 64 },
            depth_or_array_size: 1,
            mip_levels: 1,
            format: if dimension == BUFFER { 0 } else { 28 },
            sample_count: 1,
            sample_quality: 0,
            layout: if dimension == BUFFER { 1 } else { 0 },
            flags,
        };
        let mut out: This = std::ptr::null_mut();
        let hr = committed(
            &heap,
            0,
            &desc,
            0,
            std::ptr::null(),
            &[],
            &RESOURCE_IIDS[0],
            &mut out,
        );
        assert_eq!(hr, S_OK);
        out
    }

    #[test]
    fn a_committed_texture_the_title_fills_is_evented_and_a_target_is_not() {
        let filled = make(0, 3);
        assert!(is_resource(filled));
        assert_eq!(creation(filled), Creation::Committed);
        assert!(!addressed(filled));
        assert!(evented(filled));
        assert!(title_fills(filled));
        assert_eq!(alias_of(filled), None);
        assert_eq!(
            shape(filled),
            "2D 64x64x1 levels 1 format 28 flags 0x0 samples 1"
        );

        let target = make(1, 3);
        assert_eq!(creation(target), Creation::Committed);
        assert!(!evented(target));
        assert!(!title_fills(target));
        assert_eq!(
            shape(target),
            "2D 64x64x1 levels 1 format 28 flags 0x1 samples 1"
        );
    }

    #[test]
    fn a_committed_buffer_is_not_a_texture_the_title_fills() {
        let buffer = make(0, BUFFER);
        assert!(is_resource(buffer));
        assert_eq!(creation(buffer), Creation::Committed);
        assert!(!evented(buffer));
        assert!(!title_fills(buffer));
        assert!(host_side(buffer).is_none());
    }

    #[test]
    fn the_host_write_is_noted_once_per_texture() {
        let t = make(0, 3);
        assert!(!host_wrote(t));
        assert!(note_host_written(t));
        assert!(!note_host_written(t));
        assert!(host_wrote(t));
        assert!(!host_wrote(make(0, 3)));
    }

    #[test]
    fn null_is_no_texture_for_every_accessor() {
        let null: This = std::ptr::null_mut();
        assert!(!is_resource(null));
        assert!(!evented(null));
        assert!(!addressed(null));
        assert!(!title_fills(null));
        assert!(!host_wrote(null));
        assert!(!note_host_written(null));
        assert!(host_resource(null).is_none());
        assert!(host_side(null).is_none());
        assert!(host_copy_made(null).is_none());
    }

    #[test]
    fn texture_shapes_are_compared_by_size_levels_and_texel_width() {
        let wide = ResourceDesc {
            dimension: 3,
            alignment: 0,
            width: 64,
            height: 64,
            depth_or_array_size: 1,
            mip_levels: 1,
            format: 28,
            sample_count: 1,
            sample_quality: 0,
            layout: 0,
            flags: 0,
        };
        assert!(one_texture(&wide));
        assert!(same_shape(&wide, &wide));
        let other_format = ResourceDesc { format: 87, ..wide };
        assert!(same_shape(&wide, &other_format));
        let other_size = ResourceDesc { width: 32, ..wide };
        assert!(!same_shape(&wide, &other_size));
        let target = ResourceDesc { flags: 0x2, ..wide };
        assert!(!same_shape(&target, &wide));
        let block = ResourceDesc { format: 71, ..wide };
        assert!(!same_shape(&block, &block));
        let chain = ResourceDesc {
            mip_levels: 0,
            ..wide
        };
        assert!(!one_texture(&chain));
        let multisampled = ResourceDesc {
            sample_count: 4,
            ..wide
        };
        assert!(!one_texture(&multisampled));
        let buffer = ResourceDesc {
            dimension: BUFFER,
            ..wide
        };
        assert!(!one_texture(&buffer));
        assert!(fills(&wide));
        assert!(!fills(&target));
        assert!(!fills(&buffer));
    }
}
