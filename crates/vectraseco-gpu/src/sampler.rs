//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    fn host(&self) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }
    }
}

/// The one level bias the host has, from the console's two: its hardware
/// adds the secondary (signed, 4 fractional bits in 6: -2 to 31/16) to the
/// first. Left out, a sampler sharpened with the secondary alone (far
/// foliage, by their account) reads a coarser level than on the console.
/// Found in ka1qux/clancy-larp 87084edf, after VIctory Bogdy v2.4.0
/// (hodenbaer).
fn level_bias(first: f32, secondary: f32) -> f32 {
    if secondary == 0.0 || !secondary.is_finite() {
        return first;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            first,
            secondary,
            "samplers: the title uses the secondary level bias (said once)"
        );
    });
    let first = if first.is_finite() { first } else { 0.0 };
    (first + secondary.clamp(-2.0, 31.0 / 16.0))
        .clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
}

/// The finest anisotropy of a texture filter (`visual_quality` above the
/// console's): settled once, before the title makes its samplers, as a heap's
/// slot is not made anew while the card may read it.
static FINER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Asks for 16x where the title filters with less; the first ask stands for
/// the run.
pub fn ask_finer_filter(on: bool) {
    let _ = FINER.set(on);
}

/// The anisotropy a sampler of the title's gets: only one that filters so
/// already is raised, and no comparison (shadow) or minimum/maximum one.
fn anisotropy(asked: u32, plain: bool, finer: bool) -> u32 {
    if finer && plain && asked > 1 { asked.max(16) } else { asked }
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: level_bias(f(11), f(12)),
        anisotropy: anisotropy(
            words[13],
            words[5] == 0 && !(2..=7).contains(&words[16]),
            FINER.get() == Some(&true),
        ),
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_anisotropic_sampler_is_raised() {
        assert_eq!(anisotropy(4, true, true), 16);
        assert_eq!(anisotropy(4, true, false), 4);
        assert_eq!(anisotropy(8, false, true), 8);
        assert_eq!(anisotropy(1, true, true), 1);
        assert_eq!(anisotropy(0, true, true), 0);
    }

    #[test]
    fn the_secondary_level_bias_adds_to_the_first() {
        // None: the first passes as it is.
        assert_eq!(level_bias(0.75, 0.0), 0.75);
        assert_eq!(level_bias(0.75, f32::NAN), 0.75);
        assert_eq!(level_bias(0.5, -1.25), -0.75);
        // No more than the hardware's field holds, nor than the host takes.
        assert_eq!(level_bias(0.0, -9.0), -2.0);
        assert_eq!(level_bias(0.0, 9.0), 1.9375);
        assert_eq!(level_bias(15.5, 1.0), D3D12_MIP_LOD_BIAS_MAX);
        let mut words = [0u32; 27];
        words[11] = 0.25f32.to_bits();
        words[12] = (-1.0f32).to_bits();
        assert_eq!(console(&words).MipLODBias, -0.75);
    }
}
