//! AMD's Ray Regeneration (the denoiser of the FidelityFX runtime, 1.2.1) on
//! the title's ray-traced reflections: an option, off by default, for the cards
//! the runtime offers it on (Radeon RX 9000, Windows 11).
//!
//! The title traces about one ray for each texel of a reflection of half the
//! size of its picture, then filters the noise in space
//! (`CS_SpatialFilter_Std` and `CS_SpatialFilter`, [`FILTERS`]) and over the
//! frames. Before the first of the two in a frame ([`before_filter`], from the
//! draw state's indirect execution) the noisy light is taken through the
//! denoiser and put back in its place; the title's own filters then run on it
//! as they are. What each of the title's textures holds was read from those
//! programs: the ray's length is the first channel of its texture (negative:
//! nothing hit), the roughness the fourth of the normals'.
//!
//! - The specular colour given is the same everywhere: the denoiser came nearer
//!   the true reflection with it than with the low one most surfaces have
//!   (`card_tests`), and the title multiplies the light with its own later.
//! - The denoiser's stability is set to 0: its own 1 mixes the lights seen in a
//!   smooth floor.
//! - The context is made on a thread of its own, the first time in some four
//!   seconds; the title's reflections stay as they are until it is there, and
//!   wherever something needed is missing.
//! - The view is read from the constants the filter itself is given, so it is
//!   the reflection's; only the camera's place comes from [`crate::dlssfg`]'s
//!   source.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::ffx::{self, Header, Library, Resource};
use crate::host::{HostList, transition};

const CREATE_DENOISER: u64 = 0x0005_0001;
const CONFIGURE_KEYVALUE: u64 = 0x0005_0021;
const DISPATCH_DENOISER: u64 = 0x0005_0041;
const DISPATCH_INDIRECT_SPECULAR: u64 = 0x0005_0048;
#[cfg(test)]
const QUERY_DEFAULT_KEYVALUE: u64 = 0x0005_0081;
#[cfg(test)]
const QUERY_GPU_MEMORY_USAGE: u64 = 0x0005_0082;
/// `FFX_DENOISER_VERSION` of 1.2.1.
const VERSION: u32 = (1 << 22) | (2 << 12) | 1;
/// `FFX_DENOISER_SIGNAL_INDIRECT_SPECULAR`.
const SIGNAL_INDIRECT_SPECULAR: u32 = 1 << 5;
/// `FFX_DENOISER_DISPATCH_RESET`.
const DISPATCH_RESET: u32 = 1;
/// `FFX_API_CONFIGURE_DENOISER_KEY_STABILITY_BIAS`.
const STABILITY_BIAS: u64 = 2;

/// `ffxCreateContextDescDenoiser`.
#[repr(C)]
struct Create {
    header: Header,
    version: u32,
    max_render_size: [u32; 2],
    signals: u32,
    checkerboard_signals: u32,
    flags: u32,
}

/// `ffxDispatchDescDenoiser`. The matrices are for row vectors, row by row.
#[repr(C)]
struct Dispatch {
    header: Header,
    list: *mut c_void,
    linear_depth: Resource,
    motion_vectors: Resource,
    normals: Resource,
    specular_albedo: Resource,
    diffuse_albedo: Resource,
    motion_vector_scale: [f32; 3],
    jitter: [f32; 2],
    camera_position_delta: [f32; 3],
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    linear_depth_bounds: [f32; 2],
    render_size: [u32; 2],
    frame_index: u32,
    flags: u32,
}

/// `ffxDispatchDescDenoiserIndirectSpecular`, chained to a [`Dispatch`].
#[repr(C)]
struct IndirectSpecular {
    header: Header,
    input: Resource,
    output: Resource,
    checkerboard_origin: u32,
}

/// `ffxConfigureDescDenoiserKeyValue` and `ffxQueryDescDenoiserGetDefaultKeyValue`,
/// of one form.
#[repr(C)]
struct KeyValue {
    header: Header,
    key: u64,
    count: u64,
    data: *mut c_void,
}

/// `ffxQueryDescDenoiserGetGPUMemoryUsage`; `usage` takes the bytes in all and
/// the ones that may be shared.
#[cfg(test)]
#[repr(C)]
struct MemoryUsage {
    header: Header,
    device: *mut c_void,
    max_render_size: [u32; 2],
    signals: u32,
    checkerboard_signals: u32,
    flags: u32,
    usage: *mut [u64; 2],
}

/// The title's two spatial filters of a reflection, the first readers of its
/// noisy light: most of the picture, and the surfaces of special materials.
const FILTERS: [&str; 2] = ["63381c3250b287fa", "ff6fdf23ce0b9048"];

/// Where the filters' tables name what is read: the root parameter, and the
/// offset in dwords (`crate::draw`'s way of naming an entry).
const LIGHT: (usize, u64) = (1, 64);
const RAY: (usize, u64) = (1, 16);
const DIRECTION: (usize, u64) = (1, 24);
const SURFACE: (usize, u64) = (1, 48);
const DEPTH: (usize, u64) = (1, 56);
const MOTION: (usize, u64) = (0, 528);
const VIEW_CONSTANTS: (usize, u64) = (1, 88);
/// In those constants, the matrix from a place relative to the camera to the
/// screen, for row vectors.
const TO_SCREEN: u64 = 352;

/// What the conversion reads, in its shader's order, with the form it is read
/// in and the typeless one its texture may have.
const INPUTS: [((usize, u64), DXGI_FORMAT, DXGI_FORMAT); 6] = [
    (
        LIGHT,
        DXGI_FORMAT_R11G11B10_FLOAT,
        DXGI_FORMAT_R11G11B10_FLOAT,
    ),
    (RAY, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R16G16_TYPELESS),
    (DIRECTION, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32_TYPELESS),
    (
        SURFACE,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS,
    ),
    (DEPTH, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_TYPELESS),
    (
        MOTION,
        DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R16G16_TYPELESS,
    ),
];

/// The denoiser's inputs of ours, in the shader's order.
const GIVEN: [DXGI_FORMAT; 5] = [
    DXGI_FORMAT_R32_FLOAT,
    DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_FORMAT_R10G10B10A2_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT,
];

/// The state our textures rest in: read by a compute shader.
const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;

static WANTED: AtomicBool = AtomicBool::new(false);
/// Reflections denoised since the start.
static DONE: AtomicU64 = AtomicU64::new(0);

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Turns the option on or off, taken at the next frame's reflection.
pub fn set(on: bool) {
    WANTED.store(on, Relaxed);
    if !on {
        // (its lists hold it until they have run)
        let made = std::mem::replace(&mut *held(&SLOT), Slot::Nothing);
        drop(made);
    }
}

pub(crate) fn wanted() -> bool {
    WANTED.load(Relaxed)
}

/// Whether this PC has it: the runtime loaded with its denoiser beside it, on a
/// card and a Windows it runs on.
pub fn offered() -> bool {
    static OFFERED: OnceLock<bool> = OnceLock::new();
    if ffx::api(Library::Amd).is_none() || crate::host::host().is_none() {
        return false;
    }
    *OFFERED.get_or_init(|| {
        let versions = ffx::versions(Library::Amd, CREATE_DENOISER);
        tracing::info!(
            ?versions,
            "Ray Regeneration: what the FidelityFX runtime offers"
        );
        !versions.is_empty()
    })
}

/// What a reflection is seen from: the axes and place in the world, half the
/// width and height seen at a depth of 1, and the planes.
#[derive(Clone, Copy, Debug)]
struct Eye {
    right: [f64; 3],
    up: [f64; 3],
    forward: [f64; 3],
    at: [f64; 3],
    tangents: [f64; 2],
    near: f64,
    far: f64,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn less(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| a[i] - b[i])
}

impl Eye {
    /// From the matrix that takes a place relative to the camera to the screen
    /// (row vectors; it may hold the frame's jitter, which is left out), with
    /// the camera's place and planes. `None` if it is no such matrix.
    fn of(to_screen: &[[f32; 4]; 4], at: [f32; 3], planes: [f32; 2]) -> Option<Eye> {
        let column = |c: usize| [0, 1, 2].map(|row| f64::from(to_screen[row][c]));
        let at = at.map(f64::from);
        let forward = column(3);
        let side = |c: usize| {
            let v = column(c);
            let along = dot(v, forward);
            let v = [0, 1, 2].map(|i| v[i] - forward[i] * along);
            let long = dot(v, v).sqrt();
            (v.map(|x| x / long), 1.0 / long)
        };
        let ((right, wide), (up, high)) = (side(0), side(1));
        let (near, far) = (
            f64::from(planes[0].min(planes[1])),
            f64::from(planes[0].max(planes[1])),
        );
        // (written so that a NaN anywhere fails)
        let sound = (dot(forward, forward) - 1.0).abs() < 0.01
            && dot(right, up).abs() < 0.01
            && (0.01..100.0).contains(&wide)
            && (0.01..100.0).contains(&high)
            && at.iter().all(|v| v.is_finite())
            && near > 0.0
            && far > near
            && far.is_finite();
        sound.then_some(Eye {
            right,
            up,
            forward,
            at,
            tangents: [wide, high],
            near,
            far,
        })
    }

    /// What a point's place before this camera (right, up, forward, 1) is
    /// multiplied with for its depth before the camera `before`.
    fn depth_in(&self, before: &Eye) -> [f32; 4] {
        [
            dot(self.right, before.forward),
            dot(self.up, before.forward),
            dot(self.forward, before.forward),
            dot(less(self.at, before.at), before.forward),
        ]
        .map(|v| v as f32)
    }

    /// Whether the picture was cut from `before` to this: no play turns or
    /// moves a camera so far in a frame.
    fn cut_from(&self, before: &Eye) -> bool {
        let way = less(self.at, before.at);
        dot(way, way) > 100.0 || dot(self.forward, before.forward) < 0.85
    }

    /// The world to the view, with depth growing forward.
    fn view(&self) -> [[f32; 4]; 4] {
        let axes = [self.right, self.up, self.forward];
        let mut m = [[0.0; 4]; 4];
        for (row, m) in m.iter_mut().take(3).enumerate() {
            for (k, axis) in axes.iter().enumerate() {
                m[k] = axis[row] as f32;
            }
        }
        for (k, axis) in axes.iter().enumerate() {
            m[3][k] = -dot(self.at, *axis) as f32;
        }
        m[3][3] = 1.0;
        m
    }

    fn projection(&self) -> [[f32; 4]; 4] {
        let deep = self.far - self.near;
        [
            [1.0 / self.tangents[0], 0.0, 0.0, 0.0],
            [0.0, 1.0 / self.tangents[1], 0.0, 0.0],
            [0.0, 0.0, -self.near / deep, 1.0],
            [0.0, 0.0, self.near * self.far / deep, 0.0],
        ]
        .map(|row| row.map(|v| v as f32))
    }
}

/// `Constants` of `convert.hlsl`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constants {
    half: [u32; 2],
    full: [u32; 2],
    tangents: [f32; 2],
    far: f32,
    pad: u32,
    depth_before: [f32; 4],
}
const CONSTANTS: u32 = (size_of::<Constants>() / 4) as u32;

/// A table of the conversion's: its read textures, then its written ones.
const READS: u32 = INPUTS.len() as u32;
const TABLE: u32 = READS + GIVEN.len() as u32;
/// Tables in our heap, used as a ring: each lasts until its list has run.
const TABLES: u32 = 64;

/// The conversion's root signature, two pipelines and heap, made once.
struct Convert {
    root: ID3D12RootSignature,
    pipelines: [ID3D12PipelineState; 2],
    views: ID3D12DescriptorHeap,
    step: u32,
    next: AtomicU32,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Convert {}
// SAFETY: as above.
unsafe impl Sync for Convert {}

fn convert() -> Result<&'static Convert, String> {
    static CONVERT: OnceLock<Result<Convert, String>> = OnceLock::new();
    CONVERT
        .get_or_init(|| Convert::new().map_err(|e| format!("its conversion ({e})")))
        .as_ref()
        .map_err(Clone::clone)
}

impl Convert {
    fn new() -> windows::core::Result<Convert> {
        let device = &crate::host::host()
            .ok_or_else(windows::core::Error::empty)?
            .device;
        let range = |kind, count, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: count,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        let ranges = [
            range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, READS, 0),
            range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, TABLE - READS, READS),
        ];
        let params = [
            crate::host::root_param_constants(0, CONSTANTS),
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
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: the description points at the live parameters and ranges; the
        // blob's bytes are used before it is dropped; plain creation and queries.
        let (root, views, step): (ID3D12RootSignature, ID3D12DescriptorHeap, u32) = unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            (
                device.CreateRootSignature(0, bytes)?,
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: TABLE * TABLES,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?,
                device.GetDescriptorHandleIncrementSize(kind),
            )
        };
        let pipeline = |pass: u32| -> windows::core::Result<ID3D12PipelineState> {
            let source = format!(
                "#define PASS {pass}\n{}",
                include_str!("rayregen/convert.hlsl")
            );
            let (main, target) = (windows::core::s!("main"), windows::core::s!("cs_5_1"));
            let code = crate::host::compile(&source, main, target)?;
            // SAFETY: the description points at the live code and root
            // signature through the call.
            unsafe {
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                })
            }
        };
        Ok(Convert {
            pipelines: [pipeline(0)?, pipeline(1)?],
            root,
            views,
            step,
            next: AtomicU32::new(0),
        })
    }

    /// Records `pass` over a reflection of the constants' size.
    fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        pass: usize,
        constants: &Constants,
        reads: &[(&ID3D12Resource, DXGI_FORMAT)],
        writes: &[(&ID3D12Resource, DXGI_FORMAT)],
    ) {
        let Some(host) = crate::host::host() else {
            return;
        };
        let device = &host.device;
        let table = self.next.fetch_add(1, Relaxed) % TABLES * TABLE;
        // SAFETY: an open list; live textures, viewed in slots of our heap no
        // list still to run reads; our own root signature and pipelines.
        unsafe {
            let cpu = self.views.GetCPUDescriptorHandleForHeapStart().ptr;
            let slot = |n: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: cpu + ((table + n) * self.step) as usize,
            };
            for (n, (texture, format)) in (0..).zip(reads) {
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: *format,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MipLevels: 1,
                            ..Default::default()
                        },
                    },
                };
                device.CreateShaderResourceView(*texture, Some(&desc), slot(n));
            }
            for (n, (texture, format)) in (READS..).zip(writes) {
                let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: *format,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                let none = None::<&ID3D12Resource>;
                device.CreateUnorderedAccessView(*texture, none, Some(&desc), slot(n));
            }
            list.SetDescriptorHeaps(&[Some(self.views.clone())]);
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(&self.pipelines[pass]);
            list.SetComputeRoot32BitConstants(0, CONSTANTS, (&raw const *constants).cast(), 0);
            let gpu = self.views.GetGPUDescriptorHandleForHeapStart().ptr;
            list.SetComputeRootDescriptorTable(
                1,
                D3D12_GPU_DESCRIPTOR_HANDLE {
                    ptr: gpu + u64::from(table * self.step),
                },
            );
            let [x, y] = constants.half.map(|v| v.div_ceil(8));
            list.Dispatch(x, y, 1);
        }
    }
}

/// The reflection before, for the next: what it was seen from, when, and how
/// many the context has had.
#[derive(Default)]
struct Before {
    eye: Option<Eye>,
    at: Option<Instant>,
    count: u32,
}

/// The denoiser for reflections of one size, and our textures around it.
struct Runtime {
    half: [u32; 2],
    /// One caller at a time (`crate::ffx::Api`).
    context: Mutex<ffx::Context>,
    given: Vec<ID3D12Resource>,
    denoised: ID3D12Resource,
    /// The result in the title's form, which rests as a copy's source.
    out: ID3D12Resource,
    before: Mutex<Before>,
}

// SAFETY: the runtime's handle is used under its lock; D3D12 objects are
// free-threaded.
unsafe impl Send for Runtime {}
// SAFETY: as above.
unsafe impl Sync for Runtime {}

impl Drop for Runtime {
    fn drop(&mut self) {
        let Some(api) = ffx::api(Library::Amd) else {
            return;
        };
        let context = self.context.get_mut().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a context the runtime made, named by no list still to run
        // (each holds a share of this).
        let code = unsafe { (api.destroy)(context, std::ptr::null()) };
        if code != ffx::OK {
            tracing::warn!(code, "Ray Regeneration: its context could not be destroyed");
        }
    }
}

impl Runtime {
    fn make(half: [u32; 2]) -> Result<Runtime, String> {
        convert()?;
        let api = ffx::api(Library::Amd).ok_or("no FidelityFX runtime")?;
        let mut backend = ffx::backend().ok_or("no host device")?;
        let texture = |format, state, what: &str| {
            let desc =
                crate::mvfg::texture_desc(half, format, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
            crate::mvfg::make_resource(&desc, state, what)
        };
        let given = GIVEN
            .iter()
            .map(|&format| texture(format, READ, "an input of the denoiser"))
            .collect::<Result<Vec<_>, _>>()?;
        let denoised = texture(DXGI_FORMAT_R16G16B16A16_FLOAT, READ, "the denoised light")?;
        let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
        let out = texture(DXGI_FORMAT_R11G11B10_FLOAT, source, "the light given back")?;
        let mut of = Create {
            header: Header {
                kind: CREATE_DENOISER,
                next: &mut backend.header,
            },
            version: VERSION,
            max_render_size: half,
            signals: SIGNAL_INDIRECT_SPECULAR,
            checkerboard_signals: 0,
            flags: 0,
        };
        let mut context: ffx::Context = std::ptr::null_mut();
        // SAFETY: a chain of ours that lives through the call.
        let code = unsafe { (api.create)(&mut context, &mut of.header, std::ptr::null()) };
        if code != ffx::OK || context.is_null() {
            return Err(format!("the runtime refused its context ({code})"));
        }
        let mut made = Runtime {
            half,
            context: Mutex::new(context),
            given,
            denoised,
            out,
            before: Mutex::default(),
        };
        made.stability(0.0)?;
        Ok(made)
    }

    fn stability(&mut self, value: f32) -> Result<(), String> {
        let api = ffx::api(Library::Amd).ok_or("no FidelityFX runtime")?;
        let of = KeyValue {
            header: Header::new(CONFIGURE_KEYVALUE),
            key: STABILITY_BIAS,
            count: 1,
            data: (&raw const value).cast_mut().cast(),
        };
        let context = self.context.get_mut().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a context of ours; one float, as the key says.
        let code = unsafe { (api.configure)(context, &of.header) };
        if code == ffx::OK {
            Ok(())
        } else {
            Err(format!("its stability was refused ({code})"))
        }
    }

    /// Records the denoising of the light in the first of `inputs` (the
    /// title's textures, as [`INPUTS`] names them, each readable by a compute
    /// shader), whose fourth is `full` in size: the result is in
    /// [`Runtime::out`]. The list is left with state of ours and AMD's.
    fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        inputs: &[&ID3D12Resource; INPUTS.len()],
        full: [u32; 2],
        eye: &Eye,
        now: Instant,
    ) -> Result<(), String> {
        let convert = convert()?;
        let api = ffx::api(Library::Amd).ok_or("no FidelityFX runtime")?;
        let mut before = held(&self.before);
        // (more than a second: the menus covered the picture)
        let recent = before
            .at
            .is_some_and(|at| now.saturating_duration_since(at).as_secs() < 1);
        let last = before.eye.filter(|last| recent && !eye.cut_from(last));
        let from = last.unwrap_or(*eye);
        let constants = Constants {
            half: self.half,
            full,
            tangents: eye.tangents.map(|v| v as f32),
            far: eye.far as f32,
            pad: 0,
            depth_before: eye.depth_in(&from),
        };
        let given: Vec<_> = self.given.iter().zip(GIVEN).collect();
        let reads: [_; INPUTS.len()] = std::array::from_fn(|n| (inputs[n], INPUTS[n].1));
        let turn =
            |from, to| -> Vec<_> { self.given.iter().map(|t| transition(t, from, to)).collect() };
        // SAFETY: an open list and textures of ours in the states they rest in.
        unsafe { list.ResourceBarrier(&turn(READ, WRITE)) };
        convert.record(list, 0, &constants, &reads, &given);
        let mut then = turn(WRITE, READ);
        then.push(transition(&self.denoised, READ, WRITE));
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&then) };

        let read = |n: usize| ffx::resource(&self.given[n], ffx::STATE_COMPUTE_READ);
        let mut light = IndirectSpecular {
            header: Header::new(DISPATCH_INDIRECT_SPECULAR),
            input: read(4),
            output: ffx::resource(&self.denoised, ffx::STATE_UNORDERED_ACCESS),
            checkerboard_origin: 0,
        };
        let of = Dispatch {
            header: Header {
                kind: DISPATCH_DENOISER,
                next: &mut light.header,
            },
            list: list.as_raw(),
            linear_depth: read(0),
            motion_vectors: read(1),
            normals: read(2),
            specular_albedo: read(3),
            diffuse_albedo: Resource::NONE,
            motion_vector_scale: [1.0; 3],
            jitter: [0.0; 2],
            camera_position_delta: less(from.at, eye.at).map(|v| v as f32),
            view: eye.view(),
            projection: eye.projection(),
            linear_depth_bounds: [eye.near as f32, eye.far as f32],
            render_size: self.half,
            frame_index: before.count,
            flags: if last.is_none() { DISPATCH_RESET } else { 0 },
        };
        // SAFETY: a context of ours, an open list, live textures in the states
        // named, and a chain that lives through the call.
        let code = unsafe { (api.dispatch)(&mut *held(&self.context), &of.header) };

        let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
        // SAFETY: as above.
        unsafe {
            list.ResourceBarrier(&[
                transition(&self.denoised, WRITE, READ),
                transition(&self.out, source, WRITE),
            ]);
        }
        let form = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let reads = [reads[0], (&self.denoised, form), reads[2]];
        convert.record(list, 1, &constants, &reads, &[(&self.out, INPUTS[0].1)]);
        // SAFETY: as above.
        unsafe { list.ResourceBarrier(&[transition(&self.out, WRITE, source)]) };
        if code != ffx::OK {
            return Err(format!("the runtime refused a frame ({code})"));
        }
        *before = Before {
            eye: Some(*eye),
            at: Some(now),
            count: before.count.wrapping_add(1),
        };
        Ok(())
    }
}

/// The context, as far as it is made.
enum Slot {
    Nothing,
    Making([u32; 2]),
    Ready(Arc<Runtime>),
    /// It could not be made or run: not tried again until the option is turned
    /// off and on.
    Failed,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot::Nothing);

fn failed(why: &str) {
    tracing::warn!(
        "Ray Regeneration: given up until the option is turned off and on, the title's reflections stay as they are: {why}"
    );
    let before = std::mem::replace(&mut *held(&SLOT), Slot::Failed);
    drop(before);
}

/// The context for reflections of size `half`, if it is there; else its making
/// is begun, on a thread of its own.
fn runtime(half: [u32; 2]) -> Option<Arc<Runtime>> {
    let mut slot = held(&SLOT);
    match &*slot {
        Slot::Ready(made) if made.half == half => return Some(made.clone()),
        Slot::Making(_) | Slot::Failed => return None,
        _ => {}
    }
    let old = std::mem::replace(&mut *slot, Slot::Making(half));
    drop(slot);
    drop(old);
    let begun = std::thread::Builder::new()
        .name("vseco-ray-regeneration".into())
        .spawn(move || {
            let started = Instant::now();
            match Runtime::make(half) {
                Ok(made) => {
                    tracing::info!(
                        ms = started.elapsed().as_millis() as u64,
                        "Ray Regeneration: context made for reflections of {}x{}",
                        half[0],
                        half[1]
                    );
                    let made = Arc::new(made);
                    let mut slot = held(&SLOT);
                    // (turned off, or off and on again, meanwhile)
                    if matches!(*slot, Slot::Making(size) if size == half) {
                        *slot = Slot::Ready(made.clone());
                    }
                    drop(slot);
                }
                Err(why) => failed(&why),
            }
        });
    if let Err(e) = begun {
        failed(&format!("no thread to make its context on ({e})"));
    }
    None
}

/// Whether the program `hash` is one of the filters.
pub(crate) fn is_filter(hash: &str) -> bool {
    FILTERS.contains(&hash)
}

/// The title is about to run one of its two filters of a reflection on `list`,
/// with the tables `table` names by root parameter: the first time in a frame,
/// the light they read is denoised in its place. True if anything was recorded:
/// the list's state is then to be set again.
pub(crate) fn before_filter(list: &HostList, table: impl Fn(usize) -> Option<u64>) -> bool {
    if list.compute || !offered() {
        return false;
    }
    let view = |(root, offset): (usize, u64)| {
        table(root).and_then(|start| crate::descriptor::view(start + offset * 4))
    };
    let Some(crate::descriptor::View::Constant(constants, size)) = view(VIEW_CONSTANTS) else {
        return missing("the view's constants");
    };
    // The two filters of a reflection are given the same constants, and the next
    // frame's others.
    static LAST: AtomicU64 = AtomicU64::new(0);
    if constants == 0 || LAST.swap(constants, Relaxed) == constants {
        return false;
    }
    let mut bytes = [0u8; 64];
    if u64::from(size) < TO_SCREEN + 64
        || !crate::host::read_into((constants + TO_SCREEN) as *const u8, &mut bytes)
    {
        return missing("the view's constants");
    }
    let to_screen: [[f32; 4]; 4] = std::array::from_fn(|row| {
        std::array::from_fn(|c| {
            let at = row * 16 + c * 4;
            f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        })
    });
    let Some(camera) = crate::dlssfg::title_camera() else {
        return missing("the camera");
    };
    let [x, y, z, _] = camera.matrix[3];
    let Some(eye) = Eye::of(&to_screen, [x, y, z], [camera.near, camera.far]) else {
        return missing("a view of the form known");
    };
    let mut found = Vec::with_capacity(INPUTS.len());
    for (entry, format, typeless) in INPUTS {
        let Some(crate::descriptor::View::Shader(resource, _)) = view(entry) else {
            return missing("a texture of the reflection's");
        };
        let resource = resource as crate::object::This;
        let Some((texture, _)) = crate::resource::host_side(resource) else {
            return missing("a host texture of the reflection's");
        };
        // SAFETY: a live texture.
        let desc = unsafe { texture.texture.GetDesc() };
        if desc.Format != format && desc.Format != typeless {
            failed(&format!(
                "a texture of the reflection's ({}, {}) has format {}, not {}",
                entry.0, entry.1, desc.Format.0, format.0
            ));
            return false;
        }
        found.push((resource, texture, [desc.Width as u32, desc.Height]));
    }
    let (half, full) = (found[0].2, found[3].2);
    let fits = [0, 1].map(|i| full[i] == half[i] || full[i].div_ceil(2) == half[i]);
    if fits != [true; 2] || found[5].2 != full || [1, 2, 4].iter().any(|&n| found[n].2 != half) {
        return missing("textures of the sizes known");
    }
    let Some(runtime) = runtime(half) else {
        return false;
    };

    crate::cardzones::own(list, "layer: Ray Regeneration");
    // The title reads them all here or next, so each is in a layout that holds a
    // read, or is brought there and back; its light is written by a copy.
    use crate::barriers::{ACCESS_COPY_DEST, ACCESS_SHADER_RESOURCE, LAYOUT_SHADER_RESOURCE};
    let (mut there, mut back) = (Vec::new(), Vec::new());
    for (resource, texture, _) in &found {
        list.uses(*resource, texture, 0x40);
        let (to, from) = crate::barriers::bracket_in_list(
            list,
            texture,
            LAYOUT_SHADER_RESOURCE,
            ACCESS_SHADER_RESOURCE,
        );
        there.extend(to);
        back.extend(from);
    }
    crate::barriers::record_textures(&list.list, &there);
    let inputs: [&ID3D12Resource; INPUTS.len()] = std::array::from_fn(|n| &found[n].1.texture);
    let done = runtime.record(&list.list, &inputs, full, &eye, Instant::now());
    crate::barriers::record_textures(&list.list, &back);
    list.hold(Box::new(runtime.clone()));
    if let Err(why) = done {
        failed(&why);
        return true;
    }
    let light = &found[0].1;
    let (to, from) =
        crate::barriers::bracket_in_list(list, light, LAYOUT_SHADER_RESOURCE, ACCESS_COPY_DEST);
    crate::barriers::record_textures(&list.list, &to);
    // SAFETY: an open list; two live textures of one size and form, in the
    // states of the copy.
    unsafe { list.list.CopyResource(&light.texture, &runtime.out) };
    crate::barriers::record_textures(&list.list, &from);
    if DONE.fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            ?eye,
            "Ray Regeneration: the title's reflections go through it"
        );
    }
    true
}

/// Something needed is not there: said for the first, and nothing recorded. The
/// next reflection does not follow the one before.
fn missing(what: &'static str) -> bool {
    if let Slot::Ready(runtime) = &*held(&SLOT) {
        held(&runtime.before).eye = None;
    }
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::warn!(
            "Ray Regeneration: a reflection was left as the title made it, without {what} (said once)"
        );
    }
    false
}

#[cfg(test)]
mod card_tests;

/// The sizes and places a C compiler gives AMD's header.
#[test]
fn the_descriptions_are_laid_out_as_amds() {
    use std::mem::{offset_of, size_of};
    assert_eq!(size_of::<Create>(), 40);
    assert_eq!(offset_of!(Create, signals), 28);
    assert_eq!(size_of::<Dispatch>(), 448);
    assert_eq!(offset_of!(Dispatch, linear_depth), 24);
    assert_eq!(offset_of!(Dispatch, motion_vector_scale), 264);
    assert_eq!(offset_of!(Dispatch, view), 296);
    assert_eq!(offset_of!(Dispatch, frame_index), 440);
    assert_eq!(size_of::<IndirectSpecular>(), 120);
    assert_eq!(size_of::<MemoryUsage>(), 56);
}

/// A camera of the title's: heights along the third axis, right-handed.
#[cfg(test)]
fn eye_at(at: [f32; 3], turn: f32, jitter: [f32; 2]) -> Eye {
    let (s, c) = turn.sin_cos();
    let (right, up, forward) = ([c, s, 0.0], [0.0, 0.0, 1.0], [-s, c, 0.0]);
    let m: [[f32; 4]; 4] = std::array::from_fn(|row| match row {
        3 => [0.0, 0.0, 0.1, 0.0],
        _ => [
            right[row] * 1.25 + forward[row] * jitter[0],
            up[row] * 2.0 + forward[row] * jitter[1],
            0.0,
            forward[row],
        ],
    });
    Eye::of(&m, at, [1000.0, 0.1]).expect("a view")
}

#[test]
fn a_view_is_read_from_the_titles_matrix_without_its_jitter() {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-5, "{a} for {b}");
    let eye = eye_at([5.0, -3.0, 2.0], 0.3, [0.002, -0.004]);
    let (s, c) = 0.3f64.sin_cos();
    for (axis, expected) in [
        (eye.right, [c, s, 0.0]),
        (eye.up, [0.0, 0.0, 1.0]),
        (eye.forward, [-s, c, 0.0]),
    ] {
        for k in 0..3 {
            near(axis[k], expected[k]);
        }
    }
    near(eye.tangents[0], 0.8);
    near(eye.tangents[1], 0.5);
    assert_eq!((eye.near, eye.far), (f64::from(0.1f32), 1000.0));
    // A place 10 before the camera, 2 to its right and 1 up, through the matrix.
    let place =
        [0, 1, 2].map(|k| eye.at[k] + eye.forward[k] * 10.0 + eye.right[k] * 2.0 + eye.up[k]);
    let m = eye.view();
    for (k, expected) in [2.0, 1.0, 10.0].into_iter().enumerate() {
        let v = (0..3).map(|r| place[r] * f64::from(m[r][k])).sum::<f64>() + f64::from(m[3][k]);
        near(v, expected);
    }
    let zero = [[0.0f32; 4]; 4];
    assert!(Eye::of(&zero, [0.0; 3], [0.1, 1000.0]).is_none());
    assert!(Eye::of(&[[f32::NAN; 4]; 4], [0.0; 3], [0.1, 1000.0]).is_none());
}

#[test]
fn a_places_depth_in_the_frame_before_follows_the_camera() {
    let before = eye_at([0.0, 0.0, 2.0], 0.0, [0.0; 2]);
    let now = eye_at([0.0, 0.5, 2.0], 0.0, [0.0; 2]);
    // Half a unit forward: everything was that much further.
    assert_eq!(now.depth_in(&before), [0.0, 0.0, 1.0, 0.5]);
    assert_eq!(now.depth_in(&now), [0.0, 0.0, 1.0, 0.0]);
    assert!(!now.cut_from(&before));
    assert!(eye_at([0.0, 30.0, 2.0], 0.0, [0.0; 2]).cut_from(&before));
    assert!(eye_at([0.0, 0.0, 2.0], 1.5, [0.0; 2]).cut_from(&before));
}
