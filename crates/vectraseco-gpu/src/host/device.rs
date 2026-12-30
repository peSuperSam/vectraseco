use super::*;

/// Whether the device supports `SV_Barycentrics`
/// (`D3D12_OPTIONS3.BarycentricsSupported`), `None` if the query fails.
pub(crate) fn barycentrics_supported(device: &ID3D12Device) -> Option<bool> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS3,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    };
    asked
        .is_ok()
        .then_some(options.BarycentricsSupported.as_bool())
}

/// Whether the device runs mesh shaders at shader model 6.6
/// (`D3D12_OPTIONS7.MeshShaderTier` and `D3D12_FEATURE_SHADER_MODEL`), `None`
/// if a required query fails.
pub(crate) fn mesh_shaders_supported(device: &ID3D12Device) -> Option<bool> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
    // SAFETY: a plain query into a struct of its size.
    unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS7,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    }
    .ok()?;
    if options.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
        return Some(false);
    }
    let mut model = D3D12_FEATURE_DATA_SHADER_MODEL {
        HighestShaderModel: D3D_SHADER_MODEL_6_6,
    };
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_SHADER_MODEL,
            (&raw mut model).cast(),
            size_of_val(&model) as u32,
        )
    };
    asked
        .is_ok()
        .then_some(model.HighestShaderModel.0 >= D3D_SHADER_MODEL_6_6.0)
}

/// What a host device's non-optional D3D12 shader capabilities
/// (`SV_Barycentrics` and mesh shaders at SM 6.6) mean for a run.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RequiredShaderCaps {
    Supported,
    Unknown {
        barycentrics_unknown: bool,
        mesh_shaders_unknown: bool,
    },
    Refused {
        missing_barycentrics: bool,
        missing_mesh_shaders: bool,
    },
}

/// The verdict for a device's `SV_Barycentrics` and SM 6.6 mesh shader probes
/// (`None`: the query failed). Any confirmed `Some(false)` refuses startup even
/// if the other query returned `None`.
pub(super) fn required_shader_caps(
    barycentrics: Option<bool>,
    mesh_shaders: Option<bool>,
) -> RequiredShaderCaps {
    let missing_barycentrics = barycentrics == Some(false);
    let missing_mesh_shaders = mesh_shaders == Some(false);
    if missing_barycentrics || missing_mesh_shaders {
        return RequiredShaderCaps::Refused {
            missing_barycentrics,
            missing_mesh_shaders,
        };
    }
    let barycentrics_unknown = barycentrics.is_none();
    let mesh_shaders_unknown = mesh_shaders.is_none();
    if barycentrics_unknown || mesh_shaders_unknown {
        return RequiredShaderCaps::Unknown {
            barycentrics_unknown,
            mesh_shaders_unknown,
        };
    }
    RequiredShaderCaps::Supported
}

pub(super) fn shader_cap_names(barycentrics: bool, mesh_shaders: bool) -> &'static str {
    match (barycentrics, mesh_shaders) {
        (true, true) => "SV_Barycentrics and mesh shaders (SM 6.6)",
        (true, false) => "SV_Barycentrics",
        (false, true) => "mesh shaders (SM 6.6)",
        (false, false) => "required D3D12 shader capabilities",
    }
}

/// Under Wine/Proton these D3D12 shader capabilities come from vkd3d-proton
/// and the underlying Vulkan driver.
pub(super) const WINE_SHADER_CAPS: &str = " Under Wine/Proton these capabilities come from vkd3d-proton: check that \
                                vkd3d-proton and the Vulkan driver are current.";

/// The text a run refused for missing `SV_Barycentrics` and/or SM 6.6 mesh
/// shaders stops with. There is no software fallback for either capability.
pub(super) fn shader_caps_refusal(
    missing_barycentrics: bool,
    missing_mesh_shaders: bool,
    wine: bool,
) -> String {
    let missing = shader_cap_names(missing_barycentrics, missing_mesh_shaders);
    format!(
        "host device: unsupported GPU: it does not support {missing}, which translated pipelines require \
         (D3D12 would refuse them with E_INVALIDARG and the world would not draw). This is a missing GPU \
         capability, not a lost device. GPUs lacking required D3D12 shader capabilities (GTX 10-series, \
         RX 5000 / RDNA 1, Vega, many integrated GPUs) are not supported: {SUPPORTED_GPUS}.{}",
        if wine { WINE_SHADER_CAPS } else { "" }
    )
}

/// Stops the run on a host device missing `SV_Barycentrics` or mesh shaders
/// (SM 6.6), before `require_ray_queries` runs so cards without these
/// capabilities are not told `VSECO_ALLOW_NO_RT=1` can bypass them.
pub(super) fn require_shader_caps(device: &ID3D12Device) {
    let barycentrics = barycentrics_supported(device);
    let mesh_shaders = mesh_shaders_supported(device);
    match required_shader_caps(barycentrics, mesh_shaders) {
        RequiredShaderCaps::Supported => {}
        RequiredShaderCaps::Unknown {
            barycentrics_unknown,
            mesh_shaders_unknown,
        } => {
            tracing::warn!(
                "host device: {} support could not be read; continuing without startup refusal",
                shader_cap_names(barycentrics_unknown, mesh_shaders_unknown),
            );
        }
        RequiredShaderCaps::Refused {
            missing_barycentrics,
            missing_mesh_shaders,
        } => {
            // The log is the process' stderr, so this one line reaches both.
            tracing::error!(
                "{}",
                shader_caps_refusal(missing_barycentrics, missing_mesh_shaders, on_wine())
            );
            // A test binary on such a box fails that test instead of leaving.
            if cfg!(test) {
                panic!("host device missing required shader capabilities");
            }
            std::process::exit(EXIT_UNSUPPORTED_GPU);
        }
    }
}

/// What a host device's ray-tracing tier means for a run.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RayQueries {
    /// Tier 1.1 or above: the host runs the title's ray queries.
    Supported,
    /// Tier 1.0: the title reaches gameplay, but host ray tracing is off
    /// (`crate::rt` needs 1.1), so indirectly lit places go dark.
    Partial,
    /// The tier could not be read: the run goes on, host ray tracing off.
    Unknown,
    /// No ray tracing, run anyway (`VSECO_ALLOW_NO_RT`).
    AllowedWithout,
    /// No ray tracing: the run stops before the title stalls or crashes in
    /// its first 3D scene.
    Refused,
}

/// The verdict for a device whose ray-tracing tier (`D3D12_RAYTRACING_TIER`,
/// e.g. 11 for 1.1) is `tier` (`None`: the query failed), given
/// `VSECO_ALLOW_NO_RT`.
pub(super) fn ray_queries(tier: Option<i32>, allow_without: bool) -> RayQueries {
    match tier {
        None => RayQueries::Unknown,
        Some(t) if t >= D3D12_RAYTRACING_TIER_1_1.0 => RayQueries::Supported,
        Some(t) if t >= D3D12_RAYTRACING_TIER_1_0.0 => RayQueries::Partial,
        Some(_) if allow_without => RayQueries::AllowedWithout,
        Some(_) => RayQueries::Refused,
    }
}

/// The device's ray-tracing tier (`D3D12_OPTIONS5.RaytracingTier`), `None`
/// if the query fails.
pub(crate) fn raytracing_tier(device: &ID3D12Device) -> Option<i32> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS5,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )
    };
    asked.is_ok().then_some(options.RaytracingTier.0)
}

/// A ray-tracing tier as it is written, `1.1` for 11.
pub(crate) fn tier_text(tier: i32) -> String {
    format!("{}.{}", tier / 10, tier % 10)
}

/// Where the GPUs larp supports are listed.
pub(super) const SUPPORTED_GPUS: &str =
    "see docs/guides/troubleshooting.md for the supported GPUs";

/// Under Wine/Proton the tier is vkd3d-proton's answer, which settings can
/// lower on a capable card.
pub(super) const WINE_TIER: &str = " Under Wine/Proton the tier comes from vkd3d-proton: check that VKD3D_CONFIG has no \
                         `nodxr` and that the driver is current.";

/// The text a refused run stops with: the tier found, what larp needs, the
/// cards it hits, where the supported GPUs are listed and how to run anyway.
pub(super) fn ray_queries_refusal(tier: i32, wine: bool) -> String {
    format!(
        "host device: unsupported GPU: it reports no DirectX ray tracing (DXR tier {}), and VectraSeco needs DXR \
         (tier 1.1 for full lighting); without it the title stalls or crashes once it reaches its first 3D scene. \
         This is a missing GPU capability, not a lost device. GPUs below DXR 1.1 (GTX 10- and 16-series, \
         RX 5000 / RDNA 1, many integrated GPUs) are not supported: {SUPPORTED_GPUS}. VSECO_ALLOW_NO_RT=1 starts \
         the title anyway, with host ray tracing off.{}",
        tier_text(tier),
        if wine { WINE_TIER } else { "" }
    )
}

/// The warning a tier-1.0 run goes on with.
pub(super) fn ray_queries_partial(wine: bool) -> String {
    format!(
        "host device: DXR tier 1.0: the title runs, but host ray tracing needs tier 1.1 and stays off, so \
         indirectly lit places are dark. GPUs below DXR 1.1 are not supported: {SUPPORTED_GPUS}.{}",
        if wine { WINE_TIER } else { "" }
    )
}

/// Stops the run on a host device with no ray tracing, unless
/// `VSECO_ALLOW_NO_RT` allows it: the title's ray-traced work would otherwise
/// be dropped and the title led into a stall or crash. Warns at tier 1.0 or
/// when the tier can't be read. `create()` has one caller, `host()`, which
/// runs this; vectraseco_shader's `Host` makes its own device and is not checked.
pub(super) fn require_ray_queries(device: &ID3D12Device) {
    let tier = raytracing_tier(device);
    let wine = on_wine();
    match ray_queries(tier, vectraseco_core::switch::on("VSECO_ALLOW_NO_RT")) {
        RayQueries::Supported => {}
        RayQueries::Partial => tracing::warn!("{}", ray_queries_partial(wine)),
        RayQueries::Unknown => {
            tracing::warn!(
                "host device: the ray-tracing tier could not be read; host ray tracing stays off"
            )
        }
        RayQueries::AllowedWithout => tracing::warn!(
            tier = %tier_text(tier.unwrap_or(0)),
            "host device: no DXR, run anyway (VSECO_ALLOW_NO_RT): host ray tracing is off and its work is \
             dropped; expect stalls or a crash in 3D scenes"
        ),
        RayQueries::Refused => {
            // The log is the process' stderr, so this one line reaches both.
            tracing::error!("{}", ray_queries_refusal(tier.unwrap_or(0), wine));
            // A test binary on such a box fails that test instead of leaving.
            if cfg!(test) {
                panic!("host device below DXR tier 1.0");
            }
            std::process::exit(EXIT_UNSUPPORTED_GPU);
        }
    }
}

/// The process' exit code for a GPU without ray tracing (not 3: that is
/// `abort()`'s on Windows and under Wine).
pub(super) const EXIT_UNSUPPORTED_GPU: i32 = 78;

/// Native driver blob compatibility for the adapter selected by D3D12.
pub(crate) fn windows_pipeline_identity(
    adapter: &IDXGIAdapter3,
    pix: bool,
) -> Option<WindowsIdentity> {
    // SAFETY: the live adapter fills a descriptor with value fields.
    let desc = unsafe { adapter.GetDesc1() }.ok()?;
    // The LUID addresses this adapter in the current boot. Windows returns a
    // device interface path, which identifies the instance across boots.
    let mut name = DISPLAYCONFIG_ADAPTER_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
            size: size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as u32,
            adapterId: desc.AdapterLuid,
            id: 0,
        },
        ..Default::default()
    };
    // SAFETY: the header starts a writable packet of its declared size.
    let status = unsafe { DisplayConfigGetDeviceInfo((&raw mut name).cast()) };
    let display_path = (status == 0).then_some(name.adapterDevicePath.as_slice());
    let (identity_name, used_description) = adapter_identity_name(&desc, display_path);
    if used_description {
        tracing::debug!(
            status,
            "host adapter: using DXGI description for native pipeline identity"
        );
    }
    // SAFETY: DXGI accepts this IID to report the selected adapter's driver
    // package version, shared by its D3D9, D3D11 and D3D12 UMDs since WDDM 2.3.
    let driver = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }
        .inspect_err(|error| tracing::debug!(%error, "host adapter: no driver package version"))
        .ok()? as u64;
    adapter_identity(&desc, &identity_name, driver, pix)
}

// A display-less adapter still has a stable DXGI description. Prefix it so
// it cannot collide with a display path; the identity also hashes its PCI IDs.
pub(super) fn adapter_identity_name(
    desc: &DXGI_ADAPTER_DESC1,
    display_path: Option<&[u16]>,
) -> (Vec<u16>, bool) {
    if let Some(path) = display_path
        && let Some(end) = path
            .iter()
            .position(|&unit| unit == 0)
            .filter(|&end| end != 0)
    {
        return (path[..=end].to_vec(), false);
    }
    let mut name: Vec<u16> = "desc:".encode_utf16().collect();
    name.extend(
        desc.Description
            .iter()
            .copied()
            .take_while(|&unit| unit != 0),
    );
    name.push(0);
    (name, true)
}

pub(super) fn adapter_identity(
    desc: &DXGI_ADAPTER_DESC1,
    name: &[u16],
    driver: u64,
    pix: bool,
) -> Option<WindowsIdentity> {
    if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 | DXGI_ADAPTER_FLAG_REMOTE.0) as u32 != 0
        || desc.VendorId == 0
        || desc.DeviceId == 0
        || driver == 0
    {
        return None;
    }
    let end = name
        .iter()
        .position(|&unit| unit == 0)
        .filter(|&end| end != 0)?;
    let mut hash = blake3::Hasher::new();
    for id in [desc.VendorId, desc.DeviceId, desc.SubSysId, desc.Revision] {
        hash.update(&id.to_le_bytes());
    }
    for &unit in &name[..end] {
        let unit = u8::try_from(unit).map_or(unit, |ascii| u16::from(ascii.to_ascii_lowercase()));
        hash.update(&unit.to_le_bytes());
    }
    Some(WindowsIdentity {
        adapter: *hash.finalize().as_bytes(),
        driver,
        pix,
    })
}

pub(super) fn create() -> windows::core::Result<Host> {
    // Before the device: vkd3d-proton reads its options when it is made.
    crate::pipeline::prepare_host();
    // And PIX's capture libraries hook its making.
    crate::pix::load();
    // And NVIDIA's Aftermath takes no device made before it was enabled.
    #[cfg(feature = "aftermath")]
    crate::aftermath::enable();
    // SAFETY: plain D3D12 object creation with valid descriptions.
    unsafe {
        // The debug layer under its switch, in every build: a fault that
        // shows only at a release build's frame times is looked for there.
        let debug = d3d12_debug_on();
        if debug {
            let mut layer: Option<ID3D12Debug> = None;
            match D3D12GetDebugInterface(&mut layer) {
                Ok(()) => match &layer {
                    Some(l) => {
                        l.EnableDebugLayer();
                        tracing::info!("D3D12 debug layer: on (VSECO_D3D12_DEBUG)");
                    }
                    None => tracing::warn!(
                        "D3D12 debug layer: not available, no interface (VSECO_D3D12_DEBUG)"
                    ),
                },
                Err(e) => {
                    tracing::warn!(error = %e, "D3D12 debug layer: not available (VSECO_D3D12_DEBUG)")
                }
            }
            // GPU-based validation (`VSECO_D3D12_GBV`): out-of-range
            // descriptor heap indices and the like become messages naming
            // the command instead of page faults. Without state tracking
            // (directly indexed textures are not transitioned).
            if d3d12_gbv_on()
                && let Some(l) = &layer
            {
                if let Ok(d1) = l.cast::<ID3D12Debug1>() {
                    d1.SetEnableGPUBasedValidation(true);
                    tracing::info!("D3D12 debug layer: GPU-based validation on (VSECO_D3D12_GBV)");
                } else {
                    tracing::warn!(
                        "D3D12 debug layer: GPU-based validation not available (VSECO_D3D12_GBV)"
                    );
                }
                if let Ok(d2) = l.cast::<ID3D12Debug2>() {
                    d2.SetGPUBasedValidationFlags(
                        D3D12_GPU_BASED_VALIDATION_FLAGS_DISABLE_STATE_TRACKING,
                    );
                }
            }
        }
        // Device-removed data (the command that faulted, the faulting
        // address), read when the device is removed.
        if dred_on() {
            let mut dred: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
            if D3D12GetDebugInterface(&mut dred).is_ok()
                && let Some(dred) = dred
            {
                dred.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                dred.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                tracing::info!(
                    "device-removed data on (VSECO_D3D12_DRED): breadcrumbs and page faults"
                );
            } else {
                tracing::warn!(
                    "device-removed data asked (VSECO_D3D12_DRED) but this D3D12 gave no settings for it"
                );
            }
        }
        // Streamline, only on explicit opt-in (`VSECO_FG_BACKEND=streamline`):
        // loaded before the device. Unset, nothing of it is loaded or run.
        if crate::slfg::backend_streamline() {
            crate::slfg::init();
        }
        tracing::info!(
            build = build_name(),
            "VectraSeco (vectraseco build {})",
            build_name()
        );
        let native = !on_wine();
        // PIX can also launch this process with the GPU capturer already loaded.
        let pix = native
            && (crate::pix::capturing() || GetModuleHandleW(w!("WinPixGpuCapturer.dll")).is_ok());
        if pix || (native && GetModuleHandleW(w!("WinPixTimingCapturer.dll")).is_ok()) {
            crate::pix::mark_attached();
        }
        let device = create_host_device()?;
        // Before anything else has a static sampler.
        crate::pipeline::samplers::prime(&device);
        crate::tdr::log();
        #[cfg(feature = "aftermath")]
        crate::aftermath::initialize(&device);
        // The runtime's background work (the driver compiling shaders again
        // on the "D3D Background Thread"s, for minutes after pipelines were
        // made or loaded) is left as it is: while those threads ran, the
        // same shot took 1,000-1,200 ms a frame, and 830-950 ms from the
        // moment they stopped (one run), but whether
        // the card is slower with the shaders it then keeps is not known.
        // the widest wave the GPU runs: 32 (NVIDIA) gets console wave64 compute programs whose
        // cross-lane code stays in 32-lane halves translated for waves of 32
        let mut o1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        if device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS1,
                (&raw mut o1).cast(),
                size_of_val(&o1) as u32,
            )
            .is_ok()
        {
            let override_wave = vectraseco_core::env::var("VSECO_HOST_MAX_WAVE")
                .or_else(|_| vectraseco_core::env::var("VSECO_HOST_WAVE"))
                .ok()
                .and_then(|v| v.trim().parse::<u32>().ok())
                .filter(|&w| {
                    w >= o1.WaveLaneCountMin && w <= o1.WaveLaneCountMax && w.is_power_of_two()
                });
            let effective_wave = override_wave.unwrap_or(o1.WaveLaneCountMax);
            tracing::info!(
                min = o1.WaveLaneCountMin,
                max = o1.WaveLaneCountMax,
                effective = effective_wave,
                "host device: wave lanes"
            );
            vectraseco_shader::emit::set_host_max_wave(effective_wave);
        }
        let messages = debug
            .then(|| device.cast::<ID3D12InfoQueue>().ok())
            .flatten();
        if let Some(messages) = &messages {
            validation::filter(messages);
        }
        // With Streamline's frame generation the direct queue is made through
        // its device proxy (the native queue behind it is ours to submit on).
        let queue: ID3D12CommandQueue = match crate::slfg::device_made(&device) {
            Some(queue) => queue,
            None => device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })?,
        };
        let compute: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
            Type: crate::queues::compute_type(),
            ..Default::default()
        })?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let compute_fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let copy_queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COPY,
                ..Default::default()
            })?;
        let copy_fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let tiles_fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let event = CreateEventW(None, false, false, None)?;
        let rtv_size = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
        let adapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter3>(device.GetAdapterLuid()))
            .ok();
        let vendor_id = adapter
            .as_ref()
            .and_then(|a| a.GetDesc1().ok())
            .map(|d| d.VendorId);
        let is_amd = vendor_id == Some(0x1002);
        vectraseco_shader::emit::set_host_amd(is_amd);
        if is_amd {
            tracing::info!(
                bvh_fences = vectraseco_shader::emit::bvh_fences_enabled(),
                heap_first_lane = vectraseco_shader::emit::heap_first_lane_enabled(),
                "host device: AMD GPU detected (AMD workarounds active; NVIDIA unaffected)"
            );
        }
        let is_intel = vendor_id == Some(0x8086);
        vectraseco_shader::emit::set_host_intel(is_intel);
        if is_intel {
            tracing::info!("host device: Intel GPU detected (Intel workarounds active; AMD's and NVIDIA's are not)");
        }
        if let Some(programs) = vectraseco_shader::emit::no_live_quads_key() {
            tracing::info!(
                programs,
                "shader translation: killed pixels leave at the kill, not with their quad (VSECO_NO_LIVE_QUADS; 0 turns it off)"
            );
        }
        let unread = vectraseco_shader::emit::no_live_quads_unread();
        if !unread.is_empty() {
            tracing::warn!(
                ?unread,
                "VSECO_NO_LIVE_QUADS: entries that are no 16-digit shader hash (nor all); the value is read as unset unless all is in it"
            );
        }
        // NVIDIA's graphics stages read user data at rows the driver cannot know
        // (`vectraseco_shader::emit::USER_ZERO`), whichever way the device was chosen;
        // `VSECO_HOST_FLOAT` defaults to `0b101` on AMD and is opt-in on NVIDIA.
        let nvidia = vendor_id == Some(0x10de);
        vectraseco_shader::emit::set_host_nvidia(nvidia);
        if nvidia || is_amd {
            tracing::info!(
                vendor = if nvidia { "NVIDIA" } else { "AMD" },
                bits = vectraseco_shader::emit::host_float_bits(),
                "host float forms in use, 0 for none (VSECO_HOST_FLOAT: FMax/FMin, med3 clamp, legacy_mul)"
            );
        }
        if native {
            set_windows_identity(
                adapter
                    .as_ref()
                    .and_then(|adapter| windows_pipeline_identity(adapter, pix)),
            );
        }
        say_card(adapter.as_ref());
        caps::say(&device);
        tracing::info!("host device: D3D12 device made");
        Ok(Host {
            device,
            queues: [queue, compute],
            fences: [fence, compute_fence],
            submitted: Mutex::new([0; 2]),
            signalled: [const { std::sync::atomic::AtomicU64::new(0) }; 2],
            waited: Mutex::new([0; 2]),
            ordered: [const { std::sync::atomic::AtomicU64::new(0) }; 2],
            sends_made: std::sync::atomic::AtomicBool::new(false),
            sends_at: std::sync::atomic::AtomicU64::new(0),
            copy_queue,
            copy_fence,
            copy_sent: std::sync::atomic::AtomicU64::new(0),
            copy_waited: Mutex::new([0; 2]),
            tiles_fence,
            tiles_sent: std::sync::atomic::AtomicU64::new(0),
            tiles_waited: std::sync::atomic::AtomicU64::new(0),
            event,
            rtv_size,
            messages,
            presenter: Mutex::new(None),
            pix_queue_events: [Mutex::default(), Mutex::default()],
            adapter,
        })
    }
}

/// The driver's version as DXGI gives it, with NVIDIA's public number for it on
/// an NVIDIA card.
pub(super) fn driver_text(vendor: u32, driver: Option<u64>) -> String {
    match driver {
        Some(v) => {
            let part = |shift: u32| (v >> shift) & 0xffff;
            let mut text = format!("driver {}.{}.{}.{}", part(48), part(32), part(16), part(0));
            if vendor == 0x10de {
                let public = Host::nvidia_driver_version_from_umd(v);
                text.push_str(&format!(" (NVIDIA {}.{:02})", public / 100, public % 100));
            }
            text
        }
        None => "driver version not given by the system".to_owned(),
    }
}

/// The log's `gpu` line: the card the host device is on, as a report needs
/// it: its name, its PCI ids, the driver's version as DXGI gives it (with
/// NVIDIA's public number for it on an NVIDIA card), its own memory and the
/// budget the system gives this process of it.
pub(super) fn card_line(
    name: &str,
    vendor: u32,
    device: u32,
    driver: Option<u64>,
    own_mb: u64,
    budget_mb: Option<u64>,
) -> String {
    let driver = driver_text(vendor, driver);
    let budget = match budget_mb {
        Some(mb) => format!("the system's budget for this process {mb} MB"),
        None => "budget not given by the system".to_owned(),
    };
    format!(
        "gpu            {name} (vendor {vendor:#06x}, device {device:#06x}), {driver}, {own_mb} MB of its own memory, {budget}"
    )
}

/// Says [`card_line`] for the host device's adapter in the log's summary
/// lines, and keeps it for the summary a crashed run ends with.
pub(super) fn say_card(adapter: Option<&IDXGIAdapter3>) {
    // SAFETY: plain queries of a live adapter that fill our structures.
    let line = adapter.and_then(|adapter| unsafe {
        let desc = adapter.GetDesc1().ok()?;
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..end]);
        let driver = adapter
            .CheckInterfaceSupport(&IDXGIDevice::IID)
            .ok()
            .map(|v| v as u64);
        let mut own = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let budget = adapter
            .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut own)
            .is_ok()
            .then_some(own.Budget >> 20);
        Some(card_line(
            name.trim(),
            desc.VendorId,
            desc.DeviceId,
            driver,
            (desc.DedicatedVideoMemory >> 20) as u64,
            budget,
        ))
    });
    let line = line.unwrap_or_else(|| {
        "gpu            the adapter of the host device is not named by the system".to_owned()
    });
    vectraseco_core::runinfo::set("gpu", line["gpu".len()..].trim_start());
    println!("{line}");
}

/// Selects the first high-performance hardware D3D12 adapter that supports
/// enhanced barriers (`#852`), so hybrid-GPU laptops do not stall on an iGPU
/// that lacks `D3D12_OPTIONS12.EnhancedBarriersSupported`. Falls back to the
/// default adapter if `IDXGIFactory6` enumeration yields none.
pub(super) unsafe fn create_host_device() -> windows::core::Result<ID3D12Device> {
    let mut last_err: Option<windows::core::Error> = None;
    // The cards without enhanced barriers, and whether one failed for something else.
    let (mut passed_over, mut others_failed) = (Vec::new(), false);
    if let Ok(factory) =
        unsafe { CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) }
    {
        let mut idx = 0u32;
        while let Ok(adapter) = unsafe {
            factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                idx,
                DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            )
        } {
            idx += 1;
            let desc = unsafe { adapter.GetDesc1() }.ok();
            if let Some(ref d) = desc
                && (d.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0
            {
                continue;
            }
            let name = desc
                .as_ref()
                .map(|d| {
                    let end = d
                        .Description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(d.Description.len());
                    String::from_utf16_lossy(&d.Description[..end])
                })
                .unwrap_or_else(|| format!("adapter #{idx}"));
            let vendor = desc.as_ref().map_or(0, |d| d.VendorId);
            let vram_mb = desc.as_ref().map_or(0, |d| d.DedicatedVideoMemory >> 20);
            let mut candidate: Option<ID3D12Device> = None;
            let created =
                unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut candidate) }
                    .and_then(|()| candidate.ok_or_else(windows::core::Error::empty));
            match created {
                Ok(dev) => match enhanced_barriers(&dev) {
                    Ok(()) => {
                        if let Some(ref d) = desc {
                            crate::mfg::set_device_adapter(d.AdapterLuid);
                        } else {
                            // SAFETY: live D3D12 device.
                            crate::mfg::set_device_adapter(unsafe { dev.GetAdapterLuid() });
                        }
                        tracing::info!(
                            adapter = %name,
                            vendor = format_args!("{vendor:#06x}"),
                            vram_mb,
                            "host device: selected high-performance adapter"
                        );
                        return Ok(dev);
                    }
                    Err(e) => {
                        tracing::info!(
                            adapter = %name,
                            vendor = format_args!("{vendor:#06x}"),
                            vram_mb,
                            error = %e,
                            features = %caps::Caps::of(&dev),
                            "host device: skipping adapter without enhanced barriers"
                        );
                        // SAFETY: a plain query of a live adapter.
                        let driver = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) };
                        passed_over.push(caps::NoBarriers {
                            name,
                            vendor,
                            driver: driver.ok().map(|v| v as u64),
                        });
                        last_err = Some(e);
                    }
                },
                Err(e) => {
                    tracing::info!(
                        adapter = %name,
                        vendor = format_args!("{vendor:#06x}"),
                        vram_mb,
                        error = %e,
                        "host device: skipping adapter (D3D12CreateDevice failed)"
                    );
                    others_failed = true;
                    last_err = Some(e);
                }
            }
        }
    }
    let mut device: Option<ID3D12Device> = None;
    unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }
        .map_err(|e| last_err.clone().unwrap_or(e))?;
    let device =
        device.ok_or_else(|| last_err.clone().unwrap_or_else(windows::core::Error::empty))?;
    enhanced_barriers(&device).map_err(|e| {
        if !others_failed {
            caps::none_has_barriers(passed_over);
        }
        last_err.unwrap_or(e)
    })?;
    // SAFETY: live D3D12 device.
    crate::mfg::set_device_adapter(unsafe { device.GetAdapterLuid() });
    Ok(device)
}

/// What the host device must have for the layer's barriers: D3D12 enhanced
/// barriers (`D3D12_OPTIONS12.EnhancedBarriersSupported`), and its lists as
/// `ID3D12GraphicsCommandList7`, whose `Barrier` records them. The title's
/// barrier groups and the layer's own waits go to the host as enhanced
/// barriers (`crate::barriers`), and a title texture's host texture is
/// made in the layout the title names, which `ID3D12Device10` takes. The
/// error names the missing one; a device without it is no host device.
pub(super) fn enhanced_barriers(device: &ID3D12Device) -> windows::core::Result<()> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
    // SAFETY: writes `options` of the given size.
    let ok = unsafe {
        device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS12,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            )
            .is_ok()
    };
    if !ok || !options.EnhancedBarriersSupported.as_bool() {
        return Err(windows::core::Error::new(
            DXGI_ERROR_UNSUPPORTED,
            "the host device has no D3D12 enhanced barriers (D3D12_OPTIONS12.EnhancedBarriersSupported), which \
             the layer requires",
        ));
    }
    device.cast::<ID3D12Device10>().map_err(|e| {
        windows::core::Error::new(
            e.code(),
            "the host device is no ID3D12Device10 (D3D12 enhanced barriers: a texture made in a layout), which the \
             layer requires",
        )
    })?;
    crate::allocators::closed_list(crate::allocators::DIRECT, device)?
        .cast::<ID3D12GraphicsCommandList7>()
        .map(drop)
        .map_err(|e| {
            windows::core::Error::new(
                e.code(),
                "the host device's command lists are no ID3D12GraphicsCommandList7 (D3D12 enhanced barriers), \
                 which the layer requires",
            )
        })
}

impl Host {
    /// Whether the host runs mesh shaders at shader model 6.6 (translated
    /// mesh shaders need both); logged once.
    pub(crate) fn mesh_shaders(&self) -> bool {
        static MESH: OnceLock<bool> = OnceLock::new();
        *MESH.get_or_init(|| {
            let mesh = mesh_shaders_supported(&self.device).unwrap_or(false);
            tracing::info!(supported = mesh, "host device: mesh shaders");
            mesh
        })
    }

    /// The host device as `ID3D12Device10` if it reports relaxed format
    /// casting (`D3D12_OPTIONS12.RelaxedFormatCastingSupported`): what makes
    /// a texture castable to formats outside its family
    /// (`crate::formatviews`); with the answer and whether the device has
    /// that interface. Asked once.
    pub(crate) fn format_casting(&self) -> (Option<&'static ID3D12Device10>, bool, bool) {
        static CASTING: OnceLock<(Option<ID3D12Device10>, bool, bool)> = OnceLock::new();
        let (device, relaxed, device10) = CASTING.get_or_init(|| {
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
            // SAFETY: writes `options` of the given size.
            let ok = unsafe {
                self.device
                    .CheckFeatureSupport(
                        D3D12_FEATURE_D3D12_OPTIONS12,
                        (&raw mut options).cast(),
                        size_of_val(&options) as u32,
                    )
                    .is_ok()
            };
            let relaxed = ok && options.RelaxedFormatCastingSupported.as_bool();
            let device = self.device.cast::<ID3D12Device10>().ok();
            let device10 = device.is_some();
            (device.filter(|_| relaxed), relaxed, device10)
        });
        (device.as_ref(), *relaxed, *device10)
    }

    /// The host device as `ID3D12Device10`, whose creation calls take a
    /// texture's first layout (`crate::resource` `host_texture`).
    pub(crate) fn device10(&self) -> Option<&'static ID3D12Device10> {
        static DEVICE: OnceLock<Option<ID3D12Device10>> = OnceLock::new();
        DEVICE.get_or_init(|| self.device.cast().ok()).as_ref()
    }

    /// Whether the host GPU supports the depth bounds test; logged once.
    pub(crate) fn depth_bounds(&self) -> bool {
        static BOUNDS: OnceLock<bool> = OnceLock::new();
        *BOUNDS.get_or_init(|| {
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS2::default();
            // SAFETY: writes `options` of the given size.
            let ok = unsafe {
                self.device
                    .CheckFeatureSupport(
                        D3D12_FEATURE_D3D12_OPTIONS2,
                        (&raw mut options).cast(),
                        size_of_val(&options) as u32,
                    )
                    .is_ok()
            };
            let supported = ok && options.DepthBoundsTestSupported.as_bool();
            tracing::info!(supported, "host device: depth bounds test");
            supported
        })
    }
}

impl Host {
    /// The card's memory as the system accounts it to this process, in
    /// bytes: the budget and the use of the card's own memory, then of the
    /// PC's memory shared with the card (where the system moves what does
    /// not fit on the card).
    pub(crate) fn video_memory(&self) -> Option<[u64; 4]> {
        let adapter = self.adapter.as_ref()?;
        let mut own = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let mut shared = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: plain queries that fill our structures.
        unsafe {
            adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut own)
                .ok()?;
            adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut shared)
                .ok()?;
        }
        // The card's budget moved by 256 MB or more since the last look:
        // said at once, with what was in use at the last look, so the log
        // has the moment. (It fell from 11,242 MB to some 10,300 MB with
        // the first world frame in seven runs, and the memory line,
        // seconds later, was the first to show it. We reserve nothing
        // and make the swap chain once, at the start.)
        static LAST: [std::sync::atomic::AtomicU64; 3] =
            [const { std::sync::atomic::AtomicU64::new(0) }; 3];
        let now = [own.Budget, own.CurrentUsage, shared.CurrentUsage];
        let last = [0, 1, 2].map(|i| LAST[i].swap(now[i], Ordering::Relaxed));
        if last[0] != 0 && last[0].abs_diff(own.Budget) >= (256u64 << 20) {
            tracing::debug!(
                "card memory: the system changed its budget from {} MB to {} MB (frame {}); at the last look {} MB of \
                 the card's and {} MB of the PC's shared memory were in use",
                last[0] >> 20,
                own.Budget >> 20,
                crate::frame::current(),
                last[1] >> 20,
                last[2] >> 20
            );
            self.log_video_memory("right after that change");
        }
        Some([
            own.Budget,
            own.CurrentUsage,
            shared.Budget,
            shared.CurrentUsage,
        ])
    }

    /// The host adapter's dedicated video memory in bytes (its physical
    /// size), or 0 where it cannot be asked. Unlike [`Self::video_memory`]'s
    /// budget this does not move with other processes or `--card-budget`.
    pub(crate) fn adapter_memory(&self) -> u64 {
        self.adapter
            .as_ref()
            .and_then(|a| unsafe { a.GetDesc1() }.ok())
            .map_or(0, |d| d.DedicatedVideoMemory as u64)
    }

    /// The host adapter's PCI device id, or 0 where it cannot be asked.
    pub(crate) fn adapter_device(&self) -> u32 {
        self.adapter
            .as_ref()
            .and_then(|a| unsafe { a.GetDesc1() }.ok())
            .map_or(0, |d| d.DeviceId)
    }

    /// Whether the host GPU adapter is an AMD GPU ([`amd_adapter`]).
    pub(crate) fn is_amd(&self) -> bool {
        self.adapter
            .as_ref()
            .and_then(|a| unsafe { a.GetDesc1() }.ok())
            .is_some_and(|d| {
                let end = d
                    .Description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(d.Description.len());
                amd_adapter(d.VendorId, &String::from_utf16_lossy(&d.Description[..end]))
            })
    }

    /// Whether the host GPU adapter is a discrete NVIDIA GPU (`VendorId == 0x10de`).
    pub(crate) fn is_discrete_nvidia(&self) -> bool {
        self.adapter
            .as_ref()
            .and_then(|a| unsafe { a.GetDesc1() }.ok())
            .is_some_and(|d| d.VendorId == 0x10de && d.DedicatedVideoMemory > 0)
    }

    /// Whether the active adapter is a native Windows NVIDIA Blackwell GPU
    /// (used to scope `#249`'s `ptxas` OOM workaround away from Ada/Ampere `#1201`).
    pub(crate) fn is_nvidia_blackwell(&self) -> bool {
        static BLACKWELL: OnceLock<bool> = OnceLock::new();
        *BLACKWELL.get_or_init(|| {
            if on_wine() {
                return false;
            }
            let Some(adapter) = self.adapter.as_ref() else {
                return false;
            };
            // SAFETY: plain DXGI descriptor query on live adapter.
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
                return false;
            };
            if desc.VendorId != 0x10de {
                return false;
            }
            let len = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..len]);
            is_nvidia_blackwell_description(&name)
        })
    }

    /// Converts the UMD version returned by DXGI to NVIDIA's public driver version.
    pub(super) fn nvidia_driver_version_from_umd(umd: u64) -> u32 {
        let build = ((umd >> 16) & 0xffff) as u32;
        let revision = (umd & 0xffff) as u32;
        (build % 10) * 10_000 + revision
    }

    /// NVIDIA display driver version (e.g. `61664` for `616.64`) on native
    /// Windows (`VendorId == 0x10de` and `!on_wine()`), via `IDXGIAdapter::CheckInterfaceSupport`.
    pub(crate) fn nvidia_driver_version(&self) -> Option<u32> {
        static VERSION: OnceLock<Option<u32>> = OnceLock::new();
        *VERSION.get_or_init(|| {
            if on_wine() {
                return None;
            }
            let adapter = self.adapter.as_ref()?;
            // SAFETY: plain DXGI descriptor query on live adapter.
            let desc = unsafe { adapter.GetDesc1() }.ok()?;
            if desc.VendorId != 0x10de {
                return None;
            }
            // SAFETY: queries the UMD version for IDXGIDevice on this adapter.
            let umd = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.ok()? as u64;
            Some(Self::nvidia_driver_version_from_umd(umd))
        })
    }

    /// Both of the system's memory groups for this process, in bytes: for
    /// the card's own memory and then for the PC's memory shared with the
    /// card, the budget, the use, what could still be reserved and what
    /// is reserved (the layer reserves none).
    pub(crate) fn video_memory_groups(&self) -> Option<[[u64; 4]; 2]> {
        let adapter = self.adapter.as_ref()?;
        let mut own = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let mut shared = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: plain queries that fill our structures.
        unsafe {
            adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut own)
                .ok()?;
            adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut shared)
                .ok()?;
        }
        let all = |m: &DXGI_QUERY_VIDEO_MEMORY_INFO| {
            [
                m.Budget,
                m.CurrentUsage,
                m.AvailableForReservation,
                m.CurrentReservation,
            ]
        };
        Some([all(&own), all(&shared)])
    }

    /// Logs [`Self::video_memory_groups`], with `when` it is said.
    pub(crate) fn log_video_memory(&self, when: &str) {
        let Some([own, shared]) = self.video_memory_groups() else {
            return;
        };
        tracing::debug!(
            "video memory as the system counts it, {}: the card's own: budget {} MB, in use {} MB, {} MB could still be \
             reserved, {} MB reserved; the PC's shared with the card: budget {} MB, in use {} MB, {} MB could still be \
             reserved, {} MB reserved",
            when,
            own[0] >> 20,
            own[1] >> 20,
            own[2] >> 20,
            own[3] >> 20,
            shared[0] >> 20,
            shared[1] >> 20,
            shared[2] >> 20,
            shared[3] >> 20
        );
    }

}

pub(crate) fn is_nvidia_blackwell_description(description: &str) -> bool {
    let upper = description.to_ascii_uppercase();
    if upper.contains("BLACKWELL") {
        return true;
    }
    if upper.contains("QUADRO")
        || upper.contains("RTX 5000")
        || upper
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "ADA")
    {
        return false;
    }
    upper.contains("RTX 50")
}

/// Whether an adapter with this vendor id and description is AMD's
/// (`VendorId == 0x1002`). Under Wine, DXVK's DXGI reports an NVIDIA card with
/// AMD's vendor id unless NVAPI is enabled (`dxgi.hideNvidiaGpu`); the
/// description keeps the card's name, so such a card is not taken for AMD.
pub(super) fn amd_adapter(vendor: u32, description: &str) -> bool {
    vendor == 0x1002 && !description.to_ascii_uppercase().contains("NVIDIA")
}
