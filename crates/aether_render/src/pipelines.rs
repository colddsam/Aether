//! Shorthand for creating render pipelines and passes.

use crate::gpu_types::MATERIAL_LAYOUTS;
use crate::meshlet::MATERIAL_FORMAT;
#[cfg(feature = "editing")]
use crate::target::OUTPUT_FORMAT;
use crate::target::{ALBEDO_FORMAT, DEPTH_FORMAT, HDR_FORMAT, MOTION_FORMAT, NORMAL_FORMAT};
use aether_core::asset::material_graph::SurfaceMode;

/// Creates a shader module from a file in `/shaders`, by its name.
macro_rules! shader {
    ($device:expr, $name:literal) => {
        $device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some($name),
            source: wgpu::ShaderSource::Wgsl(
                include_str!(concat!(env!("OUT_DIR"), "/", $name, ".wgsl")).into(),
            ),
        })
    };
}
pub(crate) use shader;

/// The attachments that scene geometry is drawn into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneTargets {
    /// One sample, with motion vectors.
    Motion,
    /// Four samples of colour.
    Msaa,
    /// Everything later passes need: motion, normals, roughness and reflectance.
    Full,
}

impl SceneTargets {
    pub const COUNT: usize = 3;
    pub const ALL: [Self; Self::COUNT] = [Self::Motion, Self::Msaa, Self::Full];

    pub const fn index(self) -> usize {
        self as usize
    }
    pub const fn samples(self) -> u32 {
        match self {
            Self::Motion | Self::Full => 1,
            Self::Msaa => 4,
        }
    }
    pub const fn formats(self) -> &'static [wgpu::TextureFormat] {
        match self {
            Self::Motion => &[HDR_FORMAT, MOTION_FORMAT],
            Self::Msaa => &[HDR_FORMAT],
            Self::Full => &[HDR_FORMAT, MOTION_FORMAT, NORMAL_FORMAT, ALBEDO_FORMAT],
        }
    }
}

#[derive(Clone, Copy)]
pub struct DepthRule {
    pub write: bool,
    pub compare: wgpu::CompareFunction,
    pub slope_bias: f32,
}

impl DepthRule {
    /// Tests against depth without changing it. Depth is reversed: larger is nearer.
    pub const fn test(compare: wgpu::CompareFunction) -> Option<Self> {
        Some(Self { write: false, compare, slope_bias: 0.0 })
    }
    pub const NEAREST: Option<Self> =
        Some(Self { write: true, compare: wgpu::CompareFunction::Greater, slope_bias: 0.0 });
}

#[derive(Clone, Copy)]
pub struct PipelineSpec<'a> {
    pub label: &'a str,
    pub shader: &'a wgpu::ShaderModule,
    pub layout: &'a wgpu::PipelineLayout,
    pub formats: &'a [wgpu::TextureFormat],
    /// Only the first target is written; the others keep their content.
    pub color_only: bool,
    pub vertex: &'a str,
    pub fragment: Option<&'a str>,
    pub buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    pub depth: Option<DepthRule>,
    pub depth_format: wgpu::TextureFormat,
    pub blend: Option<wgpu::BlendState>,
    pub samples: u32,
    pub cull: Option<wgpu::Face>,
}

impl<'a> PipelineSpec<'a> {
    pub fn fullscreen(
        shader: &'a wgpu::ShaderModule,
        layout: &'a wgpu::PipelineLayout,
        formats: &'a [wgpu::TextureFormat],
    ) -> Self {
        Self {
            label: "",
            shader,
            layout,
            formats,
            color_only: false,
            vertex: "vertex",
            fragment: Some("fragment"),
            buffers: &[],
            depth: None,
            depth_format: DEPTH_FORMAT,
            blend: None,
            samples: 1,
            cull: None,
        }
    }

    pub fn build(self, device: &wgpu::Device) -> wgpu::RenderPipeline {
        let mut targets = [const { None }; 8];
        for (i, (target, format)) in targets.iter_mut().zip(self.formats).enumerate() {
            let kept = self.color_only && i > 0;
            *target = Some(wgpu::ColorTargetState {
                format: *format,
                blend: self.blend.filter(|_| !kept),
                write_mask: if kept { wgpu::ColorWrites::empty() } else { wgpu::ColorWrites::ALL },
            });
        }
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(self.label),
            layout: Some(self.layout),
            vertex: wgpu::VertexState {
                module: self.shader,
                entry_point: Some(self.vertex),
                compilation_options: Default::default(),
                buffers: self.buffers,
            },
            primitive: wgpu::PrimitiveState { cull_mode: self.cull, ..Default::default() },
            depth_stencil: self.depth.map(|rule| wgpu::DepthStencilState {
                format: self.depth_format,
                depth_write_enabled: Some(rule.write),
                depth_compare: Some(rule.compare),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    constant: 0,
                    slope_scale: rule.slope_bias,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState { count: self.samples, ..Default::default() },
            fragment: self.fragment.map(|entry| wgpu::FragmentState {
                module: self.shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &targets[..self.formats.len()],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

/// How a mesh is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Solid,
    /// Leaves out where the material is too clear.
    Cut,
    /// The same as a light sees it, and blended surfaces as well. Does not depend on the targets.
    CutShadow,
    /// Blended over what is behind it: its far sides, then its near ones.
    Far,
    Near,
    /// Kept in the lists of the pixels, which are sorted later. See `glass.rs`.
    Kept,
}

impl Look {
    pub const COUNT: usize = 6;

    /// What drawing a surface takes, by whether pixels are sorted.
    pub const fn of(surface: SurfaceMode, sorted: bool) -> &'static [Self] {
        match surface {
            SurfaceMode::Opaque => &[Self::Solid],
            SurfaceMode::Mask { .. } => &[Self::Cut, Self::CutShadow],
            SurfaceMode::Blend if sorted => &[Self::Kept, Self::CutShadow],
            SurfaceMode::Blend => &[Self::Far, Self::Near, Self::CutShadow],
        }
    }
}

/// What the depth in shadow maps goes by.
pub const SHADOW_RULE: DepthRule =
    DepthRule { write: true, compare: wgpu::CompareFunction::Less, slope_bias: 1.5 };

/// Adds what [`Look::Kept`] needs for images with several samples to code that includes
/// `mesh_common.wgsl`.
pub fn samples_shader(device: &wgpu::Device, code: &str) -> wgpu::ShaderModule {
    let samples = include_str!(concat!(env!("OUT_DIR"), "/glass_samples.wgsl"));
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("kept mesh"),
        source: wgpu::ShaderSource::Wgsl(format!("{code}{samples}").into()),
    })
}

/// Draws meshes. `shader` includes `mesh_common.wgsl`.
pub fn mesh_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    targets: SceneTargets,
    look: Look,
) -> wgpu::RenderPipeline {
    let solid = PipelineSpec {
        label: "mesh",
        buffers: &MATERIAL_LAYOUTS,
        depth: DepthRule::NEAREST,
        samples: targets.samples(),
        ..PipelineSpec::fullscreen(shader, layout, targets.formats())
    };
    let blended = |cull| PipelineSpec {
        label: "blended mesh",
        fragment: Some("fragment_blended"),
        formats: &[HDR_FORMAT],
        depth: DepthRule::test(wgpu::CompareFunction::GreaterEqual),
        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
        cull: Some(cull),
        ..solid
    };
    match look {
        Look::Solid => solid,
        Look::Cut => {
            PipelineSpec { label: "cut-out mesh", fragment: Some("fragment_cut"), ..solid }
        }
        Look::CutShadow => PipelineSpec {
            label: "cut-out shadow",
            vertex: "vertex_from_light",
            fragment: Some("fragment_cut_shadow"),
            formats: &[],
            depth: Some(SHADOW_RULE),
            samples: 1,
            ..solid
        },
        Look::Far => blended(wgpu::Face::Front),
        Look::Near => blended(wgpu::Face::Back),
        Look::Kept => PipelineSpec {
            label: "kept mesh",
            fragment: Some(match targets {
                SceneTargets::Motion => "fragment_kept",
                SceneTargets::Msaa => "fragment_kept_samples",
                SceneTargets::Full => "fragment_kept_full",
            }),
            formats: &[HDR_FORMAT],
            depth: None,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            ..solid
        },
    }
    .build(device)
}

/// Shades the pixels of one material in the visibility buffer. `shader` includes
/// `vis_resolve_common.wgsl`.
pub fn resolve_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
) -> wgpu::RenderPipeline {
    PipelineSpec {
        label: "resolve",
        depth: DepthRule::test(wgpu::CompareFunction::Equal),
        depth_format: MATERIAL_FORMAT,
        ..PipelineSpec::fullscreen(shader, layout, SceneTargets::Full.formats())
    }
    .build(device)
}

#[cfg(feature = "editing")]
/// Draws editing marks. The first bind group is the frame, the second the overlay's own.
pub fn overlay_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    vertex: &str,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
) -> wgpu::RenderPipeline {
    PipelineSpec {
        label: "edit marks",
        vertex,
        buffers,
        // Marks of one kind may overlap without hiding the later, highlighted ones.
        depth: DepthRule::test(wgpu::CompareFunction::GreaterEqual),
        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
        ..PipelineSpec::fullscreen(shader, layout, &[OUTPUT_FORMAT])
    }
    .build(device)
}

pub fn pipeline_layout(
    device: &wgpu::Device,
    label: &str,
    layouts: &[Option<&wgpu::BindGroupLayout>],
) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: layouts,
        immediate_size: 0,
    })
}

pub fn compute_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    entry: &str,
) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(entry),
        layout: Some(layout),
        module: shader,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// Bind group layout entries, by what the shader declares.
pub mod entry {
    use wgpu::{BindGroupLayoutEntry, BindingType, BufferBindingType, ShaderStages};

    pub const fn binding(
        binding: u32,
        visibility: ShaderStages,
        ty: BindingType,
    ) -> BindGroupLayoutEntry {
        BindGroupLayoutEntry { binding, visibility, ty, count: None }
    }
    const fn buffer(ty: BufferBindingType) -> BindingType {
        BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }
    }
    pub const UNIFORM: BindingType = buffer(BufferBindingType::Uniform);
    /// A uniform buffer that holds several, chosen by a dynamic offset.
    pub const UNIFORM_AT_OFFSET: BindingType = BindingType::Buffer {
        ty: BufferBindingType::Uniform,
        has_dynamic_offset: true,
        min_binding_size: None,
    };
    pub const READ: BindingType = buffer(BufferBindingType::Storage { read_only: true });
    pub const READ_WRITE: BindingType = buffer(BufferBindingType::Storage { read_only: false });

    const fn sampled(
        sample_type: wgpu::TextureSampleType,
        view_dimension: wgpu::TextureViewDimension,
    ) -> BindingType {
        BindingType::Texture { sample_type, view_dimension, multisampled: false }
    }
    /// A colour texture that may be filtered.
    pub const COLOR: BindingType = sampled(
        wgpu::TextureSampleType::Float { filterable: true },
        wgpu::TextureViewDimension::D2,
    );
    /// A colour texture that is only read texel by texel.
    pub const EXACT: BindingType = sampled(
        wgpu::TextureSampleType::Float { filterable: false },
        wgpu::TextureViewDimension::D2,
    );
    pub const INTEGER: BindingType =
        sampled(wgpu::TextureSampleType::Uint, wgpu::TextureViewDimension::D2);
    /// A 3D texture that may be filtered.
    pub const VOLUME: BindingType = sampled(
        wgpu::TextureSampleType::Float { filterable: true },
        wgpu::TextureViewDimension::D3,
    );
    pub const fn write_volume(format: wgpu::TextureFormat) -> BindingType {
        BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D3,
        }
    }
    pub const fn write_texture(format: wgpu::TextureFormat) -> BindingType {
        BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        }
    }
    pub const DEPTH: BindingType =
        sampled(wgpu::TextureSampleType::Depth, wgpu::TextureViewDimension::D2);
    /// The depth of every sample of a pixel.
    pub const DEPTH_SAMPLES: BindingType = BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Depth,
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: true,
    };
    pub const DEPTH_ARRAY: BindingType =
        sampled(wgpu::TextureSampleType::Depth, wgpu::TextureViewDimension::D2Array);
    pub const FILTER: BindingType = BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
    pub const COMPARE: BindingType = BindingType::Sampler(wgpu::SamplerBindingType::Comparison);
}

pub fn bind_group_layout(
    device: &wgpu::Device,
    label: &str,
    visibility: wgpu::ShaderStages,
    types: &[wgpu::BindingType],
) -> wgpu::BindGroupLayout {
    let entries: Vec<_> =
        (0..).zip(types).map(|(i, ty)| entry::binding(i, visibility, *ty)).collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries,
    })
}

/// Binds resources to consecutive slots.
pub fn bind_group(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    resources: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    let entries: Vec<_> = (0..)
        .zip(resources)
        .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource: resource.clone() })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}
