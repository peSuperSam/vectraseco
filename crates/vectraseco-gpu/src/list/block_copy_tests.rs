//! A readback item's copy ([`super::copy_to_block`]) of what the same list
//! just drew, on the card: the title's phone photo.

use std::sync::Arc;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use crate::resource::HostTexture;

const SIZE: [u32; 2] = [960, 536];
const ROUNDS: u64 = 40;

/// Slow enough that a copy which does not wait overtakes it.
const SOURCE: &str = "\
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(i == 1 ? 3 : -1, i == 2 ? 3 : -1, 0, 1);
}
float4 shade(float4 at : SV_Position) : SV_Target {
    float k = 0;
    [loop] for (int i = 0; i < 300; i++) k += sin(at.x * i + k);
    return k == 12345.678 ? 0 : float4(0.25, 0.5, 0.75, 1);
}";

fn bytecode(code: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE {
        pShaderBytecode: code.as_ptr().cast(),
        BytecodeLength: code.len(),
    }
}

fn pipeline(device: &ID3D12Device) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1")).expect("a vertex shader");
    let ps = crate::host::compile(SOURCE, s!("shade"), s!("ps_5_1")).expect("a pixel shader");
    let one = DXGI_SAMPLE_DESC {
        Count: 1,
        Quality: 0,
    };
    // SAFETY: plain object creation; the descriptions outlive the calls.
    unsafe {
        let mut blob = None;
        D3D12SerializeRootSignature(
            &D3D12_ROOT_SIGNATURE_DESC::default(),
            D3D_ROOT_SIGNATURE_VERSION_1,
            &mut blob,
            None,
        )
        .expect("a root signature");
        let blob = blob.expect("a root signature");
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        let root: ID3D12RootSignature = device
            .CreateRootSignature(0, bytes)
            .expect("a root signature");
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            VS: bytecode(&vs),
            PS: bytecode(&ps),
            SampleMask: u32::MAX,
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            SampleDesc: one,
            ..Default::default()
        };
        desc.RasterizerState.FillMode = D3D12_FILL_MODE_SOLID;
        desc.RasterizerState.CullMode = D3D12_CULL_MODE_NONE;
        desc.BlendState.RenderTarget[0].RenderTargetWriteMask = 15;
        desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
        let state = device
            .CreateGraphicsPipelineState(&desc)
            .expect("a pipeline");
        (root, state)
    }
}

/// How many of [`ROUNDS`] photos come out whole.
fn whole() -> u64 {
    let host = crate::host::host().expect("a D3D12 device with enhanced barriers");
    let (root, state) = pipeline(&host.device);
    let [width, height] = SIZE;
    let device: ID3D12Device10 = windows::core::Interface::cast(&host.device).expect("a device");
    let target_layout = crate::barriers::state_layout(0x4);
    let desc = D3D12_RESOURCE_DESC1 {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let bytes = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: u64::from(width * 4 * height),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: desc.SampleDesc,
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let heap = |kind| D3D12_HEAP_PROPERTIES {
        Type: kind,
        ..Default::default()
    };
    let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 0,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: desc.Format,
            Width: width,
            Height: height,
            Depth: 1,
            RowPitch: width * 4,
        },
    };
    let mut good = 0;
    // SAFETY: plain object creation on the live device; each list is
    // recorded, closed and waited for before what it names goes.
    unsafe {
        let views: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .expect("a heap");
        let view = views.GetCPUDescriptorHandleForHeapStart();
        let fence: ID3D12Fence = device
            .CreateFence(0, D3D12_FENCE_FLAG_NONE)
            .expect("a fence");
        for round in 1..=ROUNDS {
            let mut target: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource3(
                    &heap(D3D12_HEAP_TYPE_DEFAULT),
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_BARRIER_LAYOUT_RENDER_TARGET,
                    None,
                    None,
                    None,
                    &mut target,
                )
                .expect("a target");
            let target = target.expect("a target");
            let mut block: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &heap(D3D12_HEAP_TYPE_READBACK),
                    D3D12_HEAP_FLAG_NONE,
                    &bytes,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut block,
                )
                .expect("a buffer");
            let block = block.expect("a buffer");
            device.CreateRenderTargetView(&target, None, view);
            let copy = Arc::new(HostTexture::for_test(target, target_layout));
            let list = host.new_list().expect("a list");
            let l = &list.list;
            l.OMSetRenderTargets(1, Some(&view), false, None);
            l.RSSetViewports(&[D3D12_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]);
            l.RSSetScissorRects(&[RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            }]);
            l.ClearRenderTargetView(view, &[0.0; 4], None);
            l.SetGraphicsRootSignature(&root);
            l.SetPipelineState(&state);
            l.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            l.DrawInstanced(3, 1, 0, 0);
            // As a draw of the title's notes its target.
            list.uses(std::ptr::null(), &copy, 0x4);
            let layout = list.layout_to_copy_from(&copy, 0);
            assert_eq!(layout, Some(target_layout));
            super::copy_to_block(&list, &copy, 0, layout, &block, footprint);
            l.Close().expect("a closed list");
            host.run_own(l, &fence, round).expect("a submission");
            fence
                .SetEventOnCompletion(round, windows::Win32::Foundation::HANDLE::default())
                .expect("the card's end");
            let mut data = std::ptr::null_mut();
            block.Map(0, None, Some(&mut data)).expect("a mapping");
            let texels = std::slice::from_raw_parts(data.cast::<u32>(), (width * height) as usize);
            good += u64::from(texels.iter().all(|&t| t == texels[0] && t >> 24 == 0xFF));
            block.Unmap(0, None);
        }
    }
    good
}

#[test]
#[ignore = "requires a D3D12 device with enhanced barriers"]
fn a_photo_is_whole_in_its_items_block() {
    assert_eq!(whole(), ROUNDS);
}

/// As above under the debug layer, which says nothing of the barriers.
#[test]
#[ignore = "requires D3D12 with the debug layer (Graphics Tools); run alone"]
fn the_debug_layer_accepts_the_copy() {
    // SAFETY: set before the host is made, on the one test thread that uses it.
    unsafe { std::env::set_var("VSECO_D3D12_DEBUG", "1") };
    let host = crate::host::host().expect("a D3D12 host");
    assert!(host.says_messages(), "the debug layer is on");
    let _ = host.log_messages();
    assert_eq!(whole(), ROUNDS);
    assert_eq!(host.log_messages(), None);
}
