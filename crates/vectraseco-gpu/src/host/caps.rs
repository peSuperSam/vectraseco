//! What the card can do, in one line of the log, and the text a run stops with
//! where no card has the barriers the layer needs.
//!
//! A log from a card nobody here has (Intel Arc above all) must say by itself
//! which of D3D12's optional features its driver offers.

use std::sync::Mutex;

use super::*;

/// A feature's figures as D3D12 fills them in; `None` where it does not know
/// the question.
fn ask<T: Default>(device: &ID3D12Device, feature: D3D12_FEATURE) -> Option<T> {
    let mut data = T::default();
    // SAFETY: a plain query into a structure of its size; each caller names the
    // structure of its feature.
    unsafe { device.CheckFeatureSupport(feature, (&raw mut data).cast(), size_of::<T>() as u32) }
        .ok()
        .map(|()| data)
}

/// The device's optional features that the layer asks about, `None` for each
/// that could not be read.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Caps {
    pub(super) barriers: Option<bool>,
    /// `0x66` for shader model 6.6.
    pub(super) shader_model: Option<i32>,
    pub(super) mesh: Option<bool>,
    pub(super) barycentrics: Option<bool>,
    /// 11 for tier 1.1.
    pub(super) raytracing: Option<i32>,
    pub(super) waves: Option<(u32, u32)>,
    pub(super) heaps: Option<i32>,
    pub(super) tiles: Option<i32>,
    /// Card memory the CPU maps: asks for a large BAR (ReBAR).
    pub(super) upload_heaps: Option<bool>,
}

impl Caps {
    pub(super) fn of(device: &ID3D12Device) -> Self {
        let options: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS> =
            ask(device, D3D12_FEATURE_D3D12_OPTIONS);
        let mesh: Option<D3D12_FEATURE_DATA_D3D12_OPTIONS7> =
            ask(device, D3D12_FEATURE_D3D12_OPTIONS7);
        Caps {
            barriers: ask::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>(
                device,
                D3D12_FEATURE_D3D12_OPTIONS12,
            )
            .map(|o| o.EnhancedBarriersSupported.as_bool()),
            shader_model: shader_model(device),
            mesh: mesh.map(|o| o.MeshShaderTier != D3D12_MESH_SHADER_TIER_NOT_SUPPORTED),
            barycentrics: barycentrics_supported(device),
            raytracing: raytracing_tier(device),
            waves: ask::<D3D12_FEATURE_DATA_D3D12_OPTIONS1>(device, D3D12_FEATURE_D3D12_OPTIONS1)
                .map(|o| (o.WaveLaneCountMin, o.WaveLaneCountMax)),
            heaps: options.map(|o| o.ResourceHeapTier.0),
            tiles: options.map(|o| o.TiledResourcesTier.0),
            upload_heaps: ask::<D3D12_FEATURE_DATA_D3D12_OPTIONS16>(
                device,
                D3D12_FEATURE_D3D12_OPTIONS16,
            )
            .map(|o| o.GPUUploadHeapSupported.as_bool()),
        }
    }
}

/// The highest shader model the device runs, of those the runtime knows: it
/// refuses the question for one newer than itself.
fn shader_model(device: &ID3D12Device) -> Option<i32> {
    (0x60..=0x69).rev().find_map(|asked| {
        let mut model = D3D12_FEATURE_DATA_SHADER_MODEL {
            HighestShaderModel: D3D_SHADER_MODEL(asked),
        };
        // SAFETY: a plain query into a structure of its size.
        unsafe {
            device.CheckFeatureSupport(
                D3D12_FEATURE_SHADER_MODEL,
                (&raw mut model).cast(),
                size_of_val(&model) as u32,
            )
        }
        .ok()
        .map(|()| model.HighestShaderModel.0)
    })
}

impl std::fmt::Display for Caps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let yes = |v: Option<bool>| match v {
            Some(true) => "yes",
            Some(false) => "no",
            None => "not read",
        };
        let or = |v: Option<String>| v.unwrap_or_else(|| "not read".to_owned());
        write!(
            f,
            "enhanced barriers {}, shader model {}, mesh shaders {}, barycentrics {}, ray tracing tier {}, \
             waves {}, resource heap tier {}, tiled resources tier {}, card memory the CPU maps (ReBAR) {}",
            yes(self.barriers),
            or(self.shader_model.map(|m| format!("{}.{}", m >> 4, m & 15))),
            yes(self.mesh),
            yes(self.barycentrics),
            or(self.raytracing.map(tier_text)),
            or(self.waves.map(|(least, most)| format!("{least} to {most}"))),
            or(self.heaps.map(|t| t.to_string())),
            or(self.tiles.map(|t| t.to_string())),
            yes(self.upload_heaps),
        )
    }
}

/// Says the host device's features under its `gpu` line.
pub(super) fn say(device: &ID3D12Device) {
    println!("gpu features   {}", Caps::of(device));
}

/// A card passed over because its driver has no enhanced barriers.
#[derive(Debug, Clone)]
pub(super) struct NoBarriers {
    pub(super) name: String,
    pub(super) vendor: u32,
    pub(super) driver: Option<u64>,
}

/// The cards passed over so, where that alone left the run without a device.
static PASSED_OVER: Mutex<Vec<NoBarriers>> = Mutex::new(Vec::new());

pub(super) fn none_has_barriers(cards: Vec<NoBarriers>) {
    *PASSED_OVER.lock().unwrap_or_else(|e| e.into_inner()) = cards;
}

/// The text a run stops with where cards were found and none has enhanced
/// barriers.
pub(super) fn barriers_refusal(cards: &[NoBarriers], wine: bool) -> String {
    let named: Vec<String> = cards
        .iter()
        .map(|c| format!("{} ({})", c.name.trim(), driver_text(c.vendor, c.driver)))
        .collect();
    let where_from = if cards.iter().any(|c| c.vendor == 0x8086) {
        " Intel's come from its Arc graphics driver; Arc A-series cards may not have them even with the newest."
    } else {
        ""
    };
    format!(
        "host device: unsupported GPU or driver: no D3D12 enhanced barriers on {}, and VectraSeco needs them to \
         draw. This is a missing capability, not a lost device. Install the card maker's newest driver and start \
         again; if this comes back, the card is not supported: {SUPPORTED_GPUS}.{where_from}{}",
        named.join(", "),
        if wine {
            " Under Wine/Proton they come from vkd3d-proton: check that it and the Vulkan driver are current."
        } else {
            ""
        }
    )
}

/// Stops the run whose host device was not made because no card has enhanced
/// barriers: it would go on with a black picture. Returns where the device
/// failed for something else.
pub(super) fn refuse_without_barriers() {
    let cards = PASSED_OVER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    // Tests on such a box go on without a device, as they did.
    if cards.is_empty() || cfg!(test) {
        return;
    }
    // The log is the process' stderr, so this one line reaches both.
    tracing::error!("{}", barriers_refusal(&cards, on_wine()));
    std::process::exit(EXIT_UNSUPPORTED_GPU);
}
