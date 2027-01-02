//! Sorts surfaces that light passes through in every pixel. Their fragments go into a list for
//! each pixel (`/shaders/glass_store.wgsl`), which a last pass sorts and blends over the image
//! (`/shaders/glass_resolve.wgsl`). So surfaces that cross each other, or themselves, are right.
//! Devices whose fragment shaders cannot write into buffers sort whole objects instead.

use wgpu::{BindingResource, BufferUsages, ShaderStages};

use crate::pipelines::*;
use crate::readback::Readback;
use crate::renderer::Shared;
use crate::target::{HDR_FORMAT, ViewTarget};

/// Bytes of a fragment in a list.
const NODE: u64 = 12;
/// The most that lists of a view take. Their links cannot count further either.
const MOST_BYTES: u64 = NODE << 23;
/// Fragments for which there is room, for each pixel on average.
const LAYERS: u32 = 4;
/// Storage buffers that a fragment shader binds: two of the frame and two for the lists.
const STORAGE_BUFFERS: u32 = 4;

pub struct GlassPasses {
    /// By [`SceneTargets`].
    pub layouts: [wgpu::BindGroupLayout; SceneTargets::COUNT],
    resolve_layout: wgpu::BindGroupLayout,
    /// For images with one sample in each pixel, and with four.
    resolve: [wgpu::RenderPipeline; 2],
    /// In place of volumes and images that a view does not have.
    blank: wgpu::TextureView,
    blank_image: wgpu::TextureView,
    /// Room for each pixel, or 0 to sort whole objects.
    layers: u32,
    /// Whether the device can shade each sample of a pixel.
    shades_samples: bool,
}

/// The lists of one view.
pub struct GlassLists {
    /// The number of fragments, then the start of the list of each pixel.
    heads: wgpu::Buffer,
    nodes: wgpu::Buffer,
    /// By parity of the frame.
    keep: [wgpu::BindGroup; 2],
    sort: wgpu::BindGroup,
    readback: Readback,
    layers: u32,
    /// Fragments without room in a recent frame, which were blended in the order of their
    /// objects.
    pub left_out: u32,
}

/// What only some devices accept.
const SAMPLES: &str = "@fragment
fn main(@builtin(sample_index) index: u32) -> @location(0) vec4<f32> {
    return vec4<f32>(f32(index));
}";

/// Whether the device allowed what was done since the scope began. Browsers answer later, but all
/// that have WebGPU can do what is asked of them here.
fn is_accepted(scope: wgpu::ErrorScopeGuard) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        drop(scope.pop());
        true
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::task::{Context, Poll, Waker};
        let mut answer = std::pin::pin!(scope.pop());
        let context = &mut Context::from_waker(Waker::noop());
        matches!(answer.as_mut().poll(context), Poll::Ready(None))
    }
}

impl GlassPasses {
    /// Returns `None` if the device cannot do it.
    pub fn new(device: &wgpu::Device, shared: &Shared) -> Option<Self> {
        use entry::*;
        if device.limits().max_storage_buffers_per_shader_stage < STORAGE_BUFFERS {
            return None;
        }
        let fragment = ShaderStages::FRAGMENT;
        let layout = |label, types: &[_]| bind_group_layout(device, label, fragment, types);
        // A device does not say whether fragment shaders can write, except by refusing this.
        // Every browser with WebGPU can do it.
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let layouts = [
            layout("transparent surfaces", &[READ_WRITE, READ_WRITE, DEPTH]),
            layout("transparent surfaces", &[READ_WRITE, READ_WRITE, DEPTH_SAMPLES]),
            layout(
                "transparent surfaces with reflected light",
                &[READ_WRITE, READ_WRITE, DEPTH, FILTER, VOLUME, VOLUME, VOLUME, VOLUME, EXACT],
            ),
        ];
        if !is_accepted(scope) {
            return None;
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let _ = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("samples"),
            source: wgpu::ShaderSource::Wgsl(SAMPLES.into()),
        });
        let shades_samples = is_accepted(scope);

        let resolve_layout = layout("sort transparent surfaces", &[READ, READ]);
        let shader = shader!(device, "glass_resolve");
        let pipelines = pipeline_layout(
            device,
            "sort transparent surfaces",
            &[Some(&shared.frame_layout), Some(&resolve_layout)],
        );
        let resolve = [SceneTargets::Motion, SceneTargets::Msaa].map(|targets| {
            let is_msaa = targets == SceneTargets::Msaa;
            PipelineSpec {
                label: "sort transparent surfaces",
                // Splats follow in the same pass, and need depth.
                depth: DepthRule::test(wgpu::CompareFunction::Always).filter(|_| is_msaa),
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                samples: targets.samples(),
                ..PipelineSpec::fullscreen(&shader, &pipelines, &[HDR_FORMAT])
            }
            .build(device)
        });
        let blank = |dimension| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("blank"),
                size: wgpu::Extent3d::default(),
                mip_level_count: 1,
                sample_count: 1,
                dimension,
                format: HDR_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            texture.create_view(&Default::default())
        };
        Some(Self {
            layouts,
            resolve_layout,
            resolve,
            blank: blank(wgpu::TextureDimension::D3),
            blank_image: blank(wgpu::TextureDimension::D2),
            layers: LAYERS,
            shades_samples,
        })
    }

    /// Whether pixels are sorted for these targets.
    pub fn is_on(&self, targets: SceneTargets) -> bool {
        self.layers > 0 && (self.shades_samples || targets != SceneTargets::Msaa)
    }

    /// Room for each pixel on average. `None` stands for the usual, 0 sorts whole objects.
    pub fn set_layers(&mut self, layers: Option<u32>) {
        self.layers = layers.unwrap_or(LAYERS);
    }

    /// Makes the lists of a view, if it has none that fit.
    pub fn prepare(&self, device: &wgpu::Device, shared: &Shared, target: &mut ViewTarget) {
        if let Some(lists) = target.glass.as_mut().filter(|l| l.layers == self.layers) {
            let left_out = &mut lists.left_out;
            let room = lists.nodes.size() / NODE - 1;
            lists.readback.collect(|bytes| {
                let used: u32 = bytemuck::pod_read_unaligned(bytes);
                *left_out = u64::from(used).saturating_sub(room) as u32;
            });
            return;
        }
        let pixels = u64::from(target.size[0]) * u64::from(target.size[1]);
        let limits = device.limits();
        let most =
            MOST_BYTES.min(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
        // The first one is never used.
        let targets = target.settings.scene_targets();
        let fragments = pixels * u64::from(self.layers) * u64::from(targets.samples());
        let nodes = (fragments + 1).min(most / NODE);
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: BufferUsages::STORAGE | usage,
                mapped_at_creation: false,
            })
        };
        let heads = buffer(
            "transparent pixels",
            (pixels + 1) * 4,
            BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        );
        let nodes = buffer("transparent fragments", nodes * NODE, BufferUsages::empty());
        let to = &target.attachments;
        let keep = [0, 1].map(|parity| {
            let fog = to.fog.as_ref().map_or(&self.blank, |fog| &fog.finished);
            let light = to.glass_light.as_ref().map(|light| &light.grids[parity]);
            let [red, green, blue] =
                light.map_or([&self.blank; 3], |[red, green, blue]| [red, green, blue]);
            let all = [
                heads.as_entire_binding(),
                nodes.as_entire_binding(),
                BindingResource::TextureView(&to.depth),
                BindingResource::Sampler(&shared.linear_sampler),
                BindingResource::TextureView(fog),
                BindingResource::TextureView(red),
                BindingResource::TextureView(green),
                BindingResource::TextureView(blue),
                BindingResource::TextureView(
                    to.behind.as_ref().map_or(&self.blank_image, |behind| &behind.view),
                ),
            ];
            let used = if targets == SceneTargets::Full { all.len() } else { 3 };
            let layout = &self.layouts[targets.index()];
            bind_group(device, "transparent surfaces", layout, &all[..used])
        });
        let sort = bind_group(
            device,
            "sort transparent surfaces",
            &self.resolve_layout,
            &[heads.as_entire_binding(), nodes.as_entire_binding()],
        );
        let readback = Readback::new(device, "transparent fragments", 4);
        target.glass = Some(GlassLists {
            heads,
            nodes,
            keep,
            sort,
            readback,
            layers: self.layers,
            left_out: 0,
        });
    }

    /// Sorts the lists and blends them over the image. The frame must be bound.
    pub fn resolve(&self, pass: &mut wgpu::RenderPass<'_>, lists: &GlassLists, is_msaa: bool) {
        pass.set_pipeline(&self.resolve[usize::from(is_msaa)]);
        pass.set_bind_group(1, &lists.sort, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl GlassLists {
    /// Empties all lists.
    pub fn clear(&self, encoder: &mut wgpu::CommandEncoder) {
        encoder.clear_buffer(&self.heads, 0, None);
    }
    /// What pipelines bind that add to the lists.
    pub fn bindings(&self, parity: usize) -> &wgpu::BindGroup {
        &self.keep[parity]
    }
    /// Asks how many fragments there were.
    pub fn count(&self, encoder: &mut wgpu::CommandEncoder) {
        self.readback.copy(encoder, &self.heads);
    }
    pub fn bytes(&self) -> u64 {
        self.heads.size() + self.nodes.size()
    }
}
