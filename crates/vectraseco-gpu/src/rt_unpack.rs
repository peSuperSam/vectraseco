//! The RT local shadow atlas unpacked for the lighting shaders, recorded
//! behind the title's last denoise pass (`apps/vectraseco` `rt_shadows`,
//! which hooks it and hands the lighting the target).
//!
//! The title stores `penumbra << 6 | round(sqrt(shadow) * 63)` and its
//! lighting reads the byte as `byte / 255`. The pass writes
//! `round(((byte & 63) / 63)^2 * 255)` to a texture of ours and copies it to
//! the title's target. It records only where the layout of both title
//! textures is known at that point of the list and the target is left in one
//! the lighting can read; else nothing is recorded and the title's own atlas
//! stays bound.
//!
//! The kernel is PengVIn's `rt_shadow_unpack.rs` (GPL-3.0-or-later), from
//! `rt_local_shadow_unpack.comp` of Hufflez's Linux build.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, Once, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::barriers::{
    ACCESS_COMMON, ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_SHADER_RESOURCE,
    ACCESS_UNORDERED_ACCESS, LAYOUT_COMMON, LAYOUT_COPY_SOURCE, LAYOUT_UNORDERED_ACCESS,
    SYNC_ALL, SYNC_COMPUTE_SHADING, SYNC_COPY, Texture, WHOLE,
};

const SHADER: &str = "\
Texture2D<uint> Packed : register(t0);\n\
RWTexture2D<uint> Unpacked : register(u0);\n\
cbuffer cb : register(b0) { uint2 size; };\n\
[numthreads(8, 8, 1)]\n\
void main(uint3 at : SV_DispatchThreadID) {\n\
    if (any(at.xy >= size)) return;\n\
    uint s = Packed.Load(int3(at.xy, 0)) & 63;\n\
    Unpacked[at.xy] = (s * s * 510 + 3969) / 7938;\n\
}\n";

const GROUP: u32 = 8;
/// Views in the heap: two a pass, more passes than lists in flight.
const VIEWS: u32 = 32;

/// What the pass records with, and our texture.
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    unpacked: Mutex<Option<ID3D12Resource>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

impl Pass {
    fn new(device: &ID3D12Device) -> Result<Pass, String> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = |kind, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        let ranges = [
            range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0),
            range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1),
        ];
        let params = [
            crate::host::root_param_constants(0, 2),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: ranges.len() as u32,
                        pDescriptorRanges: ranges.as_ptr(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            ..Default::default()
        };
        let code = crate::host::compile(SHADER, windows::core::s!("main"), windows::core::s!("cs_5_1"))
            .map_err(|e| format!("its shader: {e}"))?;
        let failed = |e: windows::core::Error| format!("its heap, signature or pipeline: {e}");
        // SAFETY: the descriptions point at the live parameters, ranges, blob
        // and code through each call.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)
                .map_err(failed)?;
            let blob = blob.ok_or("no root signature blob")?;
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).map_err(failed)?;
            let pipeline: ID3D12PipelineState = device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                })
                .map_err(failed)?;
            let views: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: VIEWS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(failed)?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                pipeline,
                unpacked: Mutex::new(None),
            })
        }
    }

    /// Our texture of `width` x `height`, resting in the common layout.
    fn unpacked(&self, device: &ID3D12Device, width: u64, height: u32) -> Option<ID3D12Resource> {
        let mut held = self.unpacked.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = held.as_ref() {
            // SAFETY: a live resource.
            let d = unsafe { t.GetDesc() };
            if (d.Width, d.Height) == (width, height) {
                return Some(t.clone());
            }
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8_UINT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a texture.
        let result = unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut made,
            )
        };
        if let Err(e) = result {
            tracing::warn!(error = %e, width, height, "RT local shadow unpack: no texture for it");
            return None;
        }
        let made = made?;
        crate::residency::set_resource(device, &made, crate::residency::Priority::Critical);
        *held = Some(made.clone());
        Some(made)
    }
}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        Pass::new(device)
            .map_err(|e| tracing::warn!("RT local shadow unpack: given up, {e}"))
            .ok()
    })
    .as_ref()
}

/// Whether a title texture of `desc` is one the pass takes: a plain 8-bit
/// single channel 2D texture.
fn takes(desc: &D3D12_RESOURCE_DESC) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.MipLevels == 1
        && desc.SampleDesc.Count == 1
        && matches!(desc.Format, DXGI_FORMAT_R8_UINT | DXGI_FORMAT_R8_TYPELESS)
}

/// Says once why nothing was recorded.
fn refused(why: std::fmt::Arguments) -> bool {
    static SAID: Once = Once::new();
    SAID.call_once(|| {
        tracing::warn!("RT local shadow unpack: nothing recorded, {why} (said once)");
    });
    false
}

/// Records the pass in title list `list`: `packed` (the title's atlas)
/// unpacked into `target`. Whether it was recorded.
pub fn record(list: usize, packed: usize, target: usize) -> bool {
    use crate::object::This;
    let Some(packed) = crate::resource::host_copy(packed as This) else {
        return refused(format_args!("the atlas has no host texture"));
    };
    let Some(target) = crate::resource::host_copy(target as This) else {
        return refused(format_args!("the target has no host texture"));
    };
    let Some(host) = crate::host::host() else {
        return false;
    };
    let Some(pass) = pass(&host.device) else {
        return false;
    };
    // SAFETY: live resources.
    let (from, to) = unsafe { (packed.texture.GetDesc(), target.texture.GetDesc()) };
    if !takes(&from) || !takes(&to) || (from.Width, from.Height) != (to.Width, to.Height) {
        return refused(format_args!("other textures than expected ({from:?}, {to:?})"));
    }
    crate::list::with_recording(list as This, |l, state| {
        let (Some(packed_in), Some(target_in)) = (l.layout_now(&packed), l.layout_now(&target))
        else {
            return refused(format_args!("the layout of a title texture is not known"));
        };
        // The lighting reads the target in the layout it is left in.
        if !crate::barriers::holds(target_in, ACCESS_SHADER_RESOURCE) {
            return refused(format_args!(
                "the target is in layout {target_in}, which the lighting cannot read (the atlas in {packed_in})"
            ));
        }
        let Some(ours) = pass.unpacked(&host.device, from.Width, from.Height) else {
            return false;
        };
        let slot = pass.next.fetch_add(1, Relaxed) % (VIEWS / 2) * 2;
        let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: pass.cpu + ((slot + at) * pass.step) as usize,
        };
        let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8_UINT,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MipLevels: 1,
                    ..Default::default()
                },
            },
        };
        let write = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R8_UINT,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV::default(),
            },
        };
        // The atlas is read where it is if its layout allows, else taken to
        // the shaders' and back.
        let atlas = (!crate::barriers::holds(packed_in, ACCESS_SHADER_RESOURCE)).then(|| {
            crate::barriers::around(&packed.texture, WHOLE, packed_in, ACCESS_SHADER_RESOURCE)
        });
        let [target_there, target_back] =
            crate::barriers::around(&target.texture, WHOLE, target_in, ACCESS_COPY_DEST);
        let write_ours = Texture::own(
            &ours,
            [SYNC_ALL, SYNC_COMPUTE_SHADING],
            [ACCESS_COMMON, ACCESS_UNORDERED_ACCESS],
            [LAYOUT_COMMON, LAYOUT_UNORDERED_ACCESS],
        );
        let copy_ours = Texture::own(
            &ours,
            [SYNC_COMPUTE_SHADING, SYNC_COPY],
            [ACCESS_UNORDERED_ACCESS, ACCESS_COPY_SOURCE],
            [LAYOUT_UNORDERED_ACCESS, LAYOUT_COPY_SOURCE],
        );
        let rest_ours = Texture::own(
            &ours,
            [SYNC_COPY, SYNC_ALL],
            [ACCESS_COPY_SOURCE, ACCESS_COMMON],
            [LAYOUT_COPY_SOURCE, LAYOUT_COMMON],
        );
        let before: Vec<Texture> = atlas
            .iter()
            .map(|&[there, _]| there)
            .chain([write_ours])
            .collect();
        let behind: Vec<Texture> = atlas
            .iter()
            .map(|&[_, back]| back)
            .chain([target_back, rest_ours])
            .collect();
        let location = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let size = [from.Width as u32, from.Height];
        crate::cardzones::own(l, "layer: RT local shadow atlas unpacked");
        #[cfg(feature = "diagnostics")]
        l.note_op(|| "RT local shadow atlas unpacked (ours)".to_owned());
        let commands = &l.list;
        // SAFETY: an open list; slots of our heap; the title's textures and
        // ours, which the list keeps; our heap, signature and pipeline live
        // as long as the process; constants of the signature's count.
        unsafe {
            host.device
                .CreateShaderResourceView(&packed.texture, Some(&read), cpu(0));
            host.device.CreateUnorderedAccessView(
                &ours,
                None::<&ID3D12Resource>,
                Some(&write),
                cpu(1),
            );
            crate::barriers::record_textures(commands, &before);
            commands.SetDescriptorHeaps(&[Some(pass.views.clone())]);
            commands.SetComputeRootSignature(&pass.root);
            commands.SetPipelineState(&pass.pipeline);
            commands.SetComputeRoot32BitConstants(0, 2, size.as_ptr().cast(), 0);
            commands.SetComputeRootDescriptorTable(
                1,
                D3D12_GPU_DESCRIPTOR_HANDLE {
                    ptr: pass.gpu + u64::from(slot * pass.step),
                },
            );
            commands.Dispatch(size[0].div_ceil(GROUP), size[1].div_ceil(GROUP), 1);
            crate::barriers::record_textures(commands, &[copy_ours, target_there]);
            commands.CopyTextureRegion(&location(&target.texture), 0, 0, 0, &location(&ours), None);
            crate::barriers::record_textures(commands, &behind);
        }
        l.keep(&packed.texture);
        l.keep(&target.texture);
        l.keep(&ours);
        state.after_foreign(l);
        static SAID: Once = Once::new();
        SAID.call_once(|| {
            tracing::info!(
                width = size[0],
                height = size[1],
                atlas_layout = packed_in,
                target_layout = target_in,
                "RT local shadow unpack: first atlas unpacked (said once)"
            );
        });
        true
    })
    .unwrap_or_else(|| refused(format_args!("the title's list is none of ours")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_shader_compiles() {
        crate::host::compile(
            super::SHADER,
            windows::core::s!("main"),
            windows::core::s!("cs_5_1"),
        )
        .unwrap_or_else(|e| panic!("{e}"));
    }

    /// The shader's integers are `round(((byte & 63) / 63)^2 * 255)`.
    #[test]
    fn the_unpacked_value_is_the_square_rounded() {
        for byte in 0..=255u32 {
            let s = byte & 63;
            let exact = (f64::from(s) / 63.0).powi(2) * 255.0;
            assert_eq!((s * s * 510 + 3969) / 7938, exact.round() as u32, "{byte}");
        }
    }
}
