//! What a graphics device can do, and what to ask of it.

use aether_core::{RenderSupport, RenderTier};

/// Features that are used where they exist. The compressed textures of games are unpacked on
/// devices without theirs.
const OPTIONAL_FEATURES: wgpu::Features = wgpu::Features::INDIRECT_FIRST_INSTANCE
    .union(crate::profiler::Profiler::FEATURES)
    .union(wgpu::Features::TEXTURE_COMPRESSION_BC)
    .union(wgpu::Features::TEXTURE_COMPRESSION_ASTC);

/// Storage buffers that Tier 1 and 2 shaders bind at once.
const STORAGE_BUFFERS: u32 = 12;
/// Room for the meshlets and vertices of a whole scene.
const STORAGE_SIZE: u64 = 1 << 30;

/// A device description that enables everything Aether can use. Baseline limits are raised
/// only as far as the adapter allows, so this never fails where the baseline works.
pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    let base = wgpu::Limits::default();
    let has = adapter.limits();
    wgpu::DeviceDescriptor {
        label: Some("aether"),
        required_features: adapter.features() & OPTIONAL_FEATURES,
        required_limits: wgpu::Limits {
            max_texture_dimension_2d: has.max_texture_dimension_2d.min(16384),
            max_storage_buffers_per_shader_stage: has
                .max_storage_buffers_per_shader_stage
                .clamp(base.max_storage_buffers_per_shader_stage, 16),
            max_storage_buffer_binding_size: has
                .max_storage_buffer_binding_size
                .clamp(base.max_storage_buffer_binding_size, STORAGE_SIZE),
            max_buffer_size: has.max_buffer_size.clamp(base.max_buffer_size, STORAGE_SIZE),
            ..base
        },
        ..Default::default()
    }
}

/// Whether a device can draw with meshlets, which Tier 1 and 2 do.
pub fn runs_meshlets(device: &wgpu::Device) -> bool {
    !cfg!(target_arch = "wasm32")
        && device.features().contains(wgpu::Features::INDIRECT_FIRST_INSTANCE)
        && device.limits().max_storage_buffers_per_shader_stage >= STORAGE_BUFFERS
}

/// Finds the tiers that a device can run.
pub fn detect(adapter: &wgpu::AdapterInfo, device: &wgpu::Device) -> RenderSupport {
    judge(adapter.backend, adapter.device_type, device.features(), &device.limits())
}

fn judge(
    backend: wgpu::Backend,
    kind: wgpu::DeviceType,
    features: wgpu::Features,
    limits: &wgpu::Limits,
) -> RenderSupport {
    let missing = if backend == wgpu::Backend::BrowserWebGpu {
        "browsers run Tier 0 only"
    } else if !features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE) {
        "it cannot start indirect draws at an instance"
    } else if limits.max_storage_buffers_per_shader_stage < STORAGE_BUFFERS {
        "its shaders cannot use enough storage buffers"
    } else {
        ""
    };
    if !missing.is_empty() {
        return RenderSupport { missing: missing.into(), ..RenderSupport::default() };
    }
    let automatic = match kind {
        // The emulator says that a phone has the graphics card of the computer.
        _ if cfg!(target_os = "android") => RenderTier::Tier0,
        wgpu::DeviceType::DiscreteGpu => RenderTier::Tier2,
        // Meshlets and reflected light cost integrated GPUs more than they save.
        wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::Cpu => RenderTier::Tier0,
        _ => RenderTier::Tier1,
    };
    RenderSupport { automatic, best: RenderTier::Tier2, missing: "".into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::{Backend, DeviceType, Features, Limits};

    #[test]
    fn tiers_follow_the_device() {
        let full = Limits { max_storage_buffers_per_shader_stage: 16, ..Limits::default() };
        let indirect = Features::INDIRECT_FIRST_INSTANCE;
        let tiers = |backend, kind, features, limits: &Limits| {
            let support = judge(backend, kind, features, limits);
            assert_eq!(support.missing.is_empty(), support.best == RenderTier::Tier2);
            (support.automatic, support.best)
        };
        use RenderTier::*;
        let (vulkan, discrete) = (Backend::Vulkan, DeviceType::DiscreteGpu);
        assert_eq!(tiers(vulkan, discrete, indirect, &full), (Tier2, Tier2));
        assert_eq!(tiers(vulkan, DeviceType::IntegratedGpu, indirect, &full), (Tier0, Tier2));
        assert_eq!(tiers(vulkan, DeviceType::Cpu, indirect, &full), (Tier0, Tier2));
        assert_eq!(tiers(vulkan, discrete, Features::empty(), &full), (Tier0, Tier0));
        assert_eq!(tiers(vulkan, discrete, indirect, &Limits::default()), (Tier0, Tier0));
        assert_eq!(tiers(Backend::BrowserWebGpu, discrete, indirect, &full), (Tier0, Tier0));
    }
}
