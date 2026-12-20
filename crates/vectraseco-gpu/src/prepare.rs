//! Offline shader-cache warming (`vectraseco prepare-shaders`).
//!
//! Lives beside [`crate::shader_cache`] so Fast/Full preparation can use the
//! same disk keys as `vectraseco run` without editing `shader_cache.rs` (that
//! file is hashed into every translation key).

use std::collections::HashSet;

use vectraseco_shader::emit::HostShader;

/// Resolve the gameplay adapter, wave width and view-heap limits before any
/// persistent shader key is computed — including Fast, which does not compile
/// host pipelines.
pub fn prepare_host_for_cache() -> Result<(), &'static str> {
    crate::host::host().ok_or("VectraSeco could not initialize Direct3D 12.")?;
    crate::descriptor::host::probe_view_limit();
    Ok(())
}

/// Offline pipeline compilation on Play's device. WARP remains an explicit
/// `VSECO_WARP=1` option.
///
/// [`vectraseco_shader::emit::host::Host::new`] must not run once that device
/// exists: it turns the debug layer on when `VSECO_D3D12_DEBUG` is set to
/// anything (the launcher sends `0`), and D3D12 then removes the device.
pub fn pipeline_host() -> Result<vectraseco_shader::emit::host::Host, String> {
    if vectraseco_core::env::var("VSECO_WARP").is_ok_and(|v| v == "1") {
        return vectraseco_shader::emit::host::Host::new();
    }
    let host = crate::host::host().ok_or("VectraSeco could not initialize Direct3D 12.")?;
    Ok(vectraseco_shader::emit::host::Host {
        device: host.device.clone(),
    })
}

/// Translate `container` through the disk shader cache with the same key as Play.
pub fn warm_container(container: &[u8]) -> Result<HostShader, String> {
    crate::shader_cache::host_shader(container)
}

/// Cache hits and freshly translated shaders in this process.
pub fn shader_cache_stats() -> (u64, u64) {
    crate::shader_cache::counts()
}

/// Mesh shaders at SM 6.6 on `device`, `None` if the query fails.
pub fn mesh_shader_support(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
) -> Option<bool> {
    crate::host::mesh_shaders_supported(device)
}

/// Graphics shader hashes from earlier Play sessions (`created-shaders.bin`),
/// only when at least one pipeline was actually drawn. Empty on a first run
/// so Balanced stays compute-only until there is history.
pub fn drawn_shaders_to_prepare() -> HashSet<String> {
    if crate::pipeline::created_drawn().is_empty() {
        return HashSet::new();
    }
    crate::pipeline::created_shader_hashes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_history_is_empty_without_a_pipeline_cache_folder() {
        assert!(drawn_shaders_to_prepare().is_empty());
    }
}
