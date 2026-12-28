//! Textures of one rendered view.

use wgpu::{TextureFormat, TextureUsages};

pub const HDR_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
pub const DEPTH_FORMAT: TextureFormat = TextureFormat::Depth32Float;
pub const MASK_FORMAT: TextureFormat = TextureFormat::R8Unorm;
/// Holds sRGB-encoded values in a linear format, which is what egui expects of user textures.
pub const OUTPUT_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

/// Multisample anti-aliasing. WebGPU guarantees exactly these two sample counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Msaa {
    Off,
    #[default]
    X4,
}

impl Msaa {
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Off => 0,
            Self::X4 => 1,
        }
    }
    pub const fn samples(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::X4 => 4,
        }
    }
}

pub struct ViewTarget {
    pub(crate) size: [u32; 2],
    pub(crate) msaa: Msaa,
    /// Multisampled colour, absent without MSAA.
    pub(crate) hdr_msaa: Option<wgpu::TextureView>,
    pub(crate) hdr: wgpu::TextureView,
    pub(crate) depth: wgpu::TextureView,
    pub(crate) mask: wgpu::TextureView,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) output: wgpu::Texture,
    pub(crate) output_view: wgpu::TextureView,
    pub(crate) composite_bindings: wgpu::BindGroup,
}

impl ViewTarget {
    pub(crate) fn new(
        device: &wgpu::Device,
        composite_layout: &wgpu::BindGroupLayout,
        size: [u32; 2],
        msaa: Msaa,
    ) -> Self {
        let texture = |label, format, samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
            })
        };
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let sampled = TextureUsages::TEXTURE_BINDING;
        let none = TextureUsages::empty();

        let hdr = view(&texture("hdr", HDR_FORMAT, 1, sampled));
        let mask = view(&texture("selection mask", MASK_FORMAT, 1, sampled));
        let output =
            texture("viewport output", OUTPUT_FORMAT, 1, sampled | TextureUsages::COPY_SRC);
        let composite_bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("composite"),
            layout: composite_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&hdr),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mask),
                },
            ],
        });
        Self {
            size,
            msaa,
            hdr_msaa: (msaa != Msaa::Off)
                .then(|| view(&texture("hdr msaa", HDR_FORMAT, msaa.samples(), none))),
            hdr,
            depth: view(&texture("depth", DEPTH_FORMAT, msaa.samples(), none)),
            mask,
            output_view: view(&output),
            #[cfg(not(target_arch = "wasm32"))]
            output,
            composite_bindings,
        }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }
    pub fn msaa(&self) -> Msaa {
        self.msaa
    }
    /// The finished image, sRGB-encoded.
    pub fn output_view(&self) -> &wgpu::TextureView {
        &self.output_view
    }
    pub(crate) fn aspect(&self) -> f32 {
        self.size[0] as f32 / self.size[1] as f32
    }
}
