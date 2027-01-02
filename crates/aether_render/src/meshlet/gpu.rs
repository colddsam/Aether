//! Culling and drawing with meshlets: which pipelines and buffers that takes.

use aether_core::GraphId;
use aether_core::glam::{Mat3, Vec3, Vec4};
use bytemuck::{Pod, Zeroable};
use wgpu::{BufferUsages, ShaderStages, TextureFormat};

use super::store::{MeshletStore, Placed, SIZE_CLASSES};
use crate::camera::CameraView;
use crate::gpu_types::*;
use crate::pipelines::*;
use crate::readback::Readback;
use crate::renderer::Shared;

pub const VISIBILITY_FORMAT: TextureFormat = TextureFormat::Rg32Uint;
pub const PYRAMID_FORMAT: TextureFormat = TextureFormat::R32Float;
/// Holds material numbers, which this format stores exactly.
pub const MATERIAL_FORMAT: TextureFormat = TextureFormat::Depth16Unorm;
/// Half floats can be added up on any device.
pub const LAYERS_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

const CLASSES: usize = SIZE_CLASSES.len();
/// More meshlets than this are not tested; the remaining meshes are drawn without.
const MAX_TASKS: u32 = 1 << 24;
/// Error on the screen, in pixels, up to which simplified meshlets are used. Shaders start rays and
/// look up shadows that much farther out.
pub const TOLERANCE: f32 = 1.0;

/// Mirrors `Cull` in `/shaders/meshlet_cull.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CullUniform {
    starts: [u32; CLASSES],
    second: u32,
    instances: u32,
    total: u32,
    choose_detail: u32,
    pixels: f32,
    tolerance: f32,
    near: f32,
    padding: f32,
}

/// Mirrors `Work` in the same shader.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Work {
    /// Vertices, instances, first vertex and first instance.
    draws: [[u32; 4]; 2 * CLASSES],
    groups: [u32; 3],
    deferred: u32,
    triangles: u32,
    considered: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshletStats {
    pub drawn: u32,
    /// Not drawn because they are out of view, face away or are hidden.
    pub culled: u32,
    pub triangles: u32,
}

/// What this frame draws with meshlets.
#[derive(Default)]
pub struct Linked {
    pub instances: u32,
    total: u32,
    classes: [u32; CLASSES],
    /// Node materials in use, by material number from [`FIRST_GRAPH_MATERIAL`].
    pub graphs: Vec<GraphId>,
    pub plain: bool,
}

impl Linked {
    fn reset(&mut self) {
        self.graphs.clear();
        let graphs = std::mem::take(&mut self.graphs);
        *self = Self { graphs, ..Self::default() };
    }
}

/// Bindings that depend on the shared buffers.
struct Bindings {
    cull: wgpu::BindGroup,
    geometry: wgpu::BindGroup,
}

pub struct MeshletPasses {
    pub store: MeshletStore,
    pub linked: Linked,
    pub stats: MeshletStats,
    readback: Readback,
    cull_uniform: wgpu::Buffer,
    work: wgpu::Buffer,
    /// A copy, as a buffer cannot be written by the dispatch it sizes.
    second_groups: wgpu::Buffer,
    visible: wgpu::Buffer,
    deferred: wgpu::Buffer,
    /// Meshlets that the lists have room for.
    capacity: u32,
    cull_layout: wgpu::BindGroupLayout,
    pub pyramid_layout: wgpu::BindGroupLayout,
    pub from_depth_layout: wgpu::BindGroupLayout,
    pub from_finer_layout: wgpu::BindGroupLayout,
    pub geometry_layout: wgpu::BindGroupLayout,
    pub visibility_layout: wgpu::BindGroupLayout,
    cull_pipelines: [wgpu::ComputePipeline; 2],
    pub from_depth: wgpu::ComputePipeline,
    pub from_finer: wgpu::ComputePipeline,
    draw_pipeline: wgpu::RenderPipeline,
    layers_pipeline: wgpu::RenderPipeline,
    pub material_pipeline: wgpu::RenderPipeline,
    pub resolve_pipeline: wgpu::RenderPipeline,
    pub error_pipeline: wgpu::RenderPipeline,
    bindings: Option<(Bindings, u32)>,
}

fn storage(device: &wgpu::Device, label: &str, size: u64, more: BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | more,
        mapped_at_creation: false,
    })
}

impl MeshletPasses {
    pub fn new(device: &wgpu::Device, shared: &Shared) -> Self {
        use entry::*;
        let compute = ShaderStages::COMPUTE;
        let cull_layout = bind_group_layout(
            device,
            "meshlet cull",
            compute,
            &[UNIFORM, UNIFORM, READ, READ, READ_WRITE, READ_WRITE, READ_WRITE],
        );
        let pyramid_layout = bind_group_layout(device, "depth pyramid", compute, &[EXACT]);
        let written = write_texture(PYRAMID_FORMAT);
        let from_depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("depth to pyramid"),
            entries: &[binding(0, compute, DEPTH), binding(2, compute, written)],
        });
        let from_finer_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pyramid level"),
            entries: &[binding(1, compute, EXACT), binding(2, compute, written)],
        });
        let geometry_layout = bind_group_layout(
            device,
            "meshlet geometry",
            ShaderStages::VERTEX_FRAGMENT | compute,
            &[READ; 6],
        );
        let fragment = ShaderStages::FRAGMENT;
        let visibility_layout =
            bind_group_layout(device, "visibility", fragment | compute, &[INTEGER]);

        let cull_shader = shader!(device, "meshlet_cull");
        let layout = pipeline_layout(device, "cull", &[Some(&cull_layout), Some(&pyramid_layout)]);
        let cull_pipelines = ["cull_first", "cull_second"]
            .map(|entry| compute_pipeline(device, &cull_shader, &layout, entry));
        let pyramid_shader = shader!(device, "hiz_downsample");
        let pyramid = |entry, layout: &wgpu::BindGroupLayout| {
            let layout = pipeline_layout(device, "depth pyramid", &[Some(layout)]);
            compute_pipeline(device, &pyramid_shader, &layout, entry)
        };
        let frame = Some(&shared.frame_layout);
        let geometry = Some(&geometry_layout);
        let draw_layout = pipeline_layout(device, "meshlets", &[frame, None, geometry]);
        let draw_shader = shader!(device, "visibility");
        let resolve_layout =
            pipeline_layout(device, "resolve", &[frame, None, geometry, Some(&visibility_layout)]);
        let capacity = 1 << 12;
        let [visible, deferred] = Self::lists(device, capacity);
        let indirect = BufferUsages::INDIRECT;
        Self {
            store: MeshletStore::new(device),
            linked: Linked::default(),
            stats: MeshletStats::default(),
            readback: Readback::new(device, "meshlet statistics", size_of::<Work>() as u64),
            cull_uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("meshlet cull"),
                size: size_of::<CullUniform>() as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            work: storage(
                device,
                "meshlet draws",
                size_of::<Work>() as u64,
                indirect | BufferUsages::COPY_SRC,
            ),
            second_groups: storage(device, "second cull", 12, indirect),
            visible,
            deferred,
            capacity,
            cull_pipelines,
            from_depth: pyramid("from_depth", &from_depth_layout),
            from_finer: pyramid("from_finer", &from_finer_layout),
            draw_pipeline: PipelineSpec {
                label: "visibility",
                depth: DepthRule::NEAREST,
                ..PipelineSpec::fullscreen(&draw_shader, &draw_layout, &[VISIBILITY_FORMAT])
            }
            .build(device),
            layers_pipeline: PipelineSpec {
                label: "overdraw",
                fragment: Some("overdraw"),
                blend: Some(ADD),
                ..PipelineSpec::fullscreen(&draw_shader, &draw_layout, &[LAYERS_FORMAT])
            }
            .build(device),
            material_pipeline: PipelineSpec {
                label: "material numbers",
                depth: Some(DepthRule {
                    write: true,
                    compare: wgpu::CompareFunction::Always,
                    slope_bias: 0.0,
                }),
                depth_format: MATERIAL_FORMAT,
                ..PipelineSpec::fullscreen(&shader!(device, "material_id"), &resolve_layout, &[])
            }
            .build(device),
            resolve_pipeline: resolve_pipeline(
                device,
                &shader!(device, "vis_resolve"),
                &resolve_layout,
            ),
            error_pipeline: resolve_pipeline(
                device,
                &shader!(device, "vis_resolve_error"),
                &resolve_layout,
            ),
            cull_layout,
            pyramid_layout,
            from_depth_layout,
            from_finer_layout,
            geometry_layout,
            visibility_layout,
            bindings: None,
        }
    }

    /// Visible meshlets, for both passes, and those set aside.
    fn lists(device: &wgpu::Device, capacity: u32) -> [wgpu::Buffer; 2] {
        let list = |label, entries: u64| storage(device, label, entries * 8, BufferUsages::empty());
        let capacity = u64::from(capacity);
        [list("visible meshlets", capacity * 2), list("deferred meshlets", capacity)]
    }

    pub fn begin(&mut self) {
        self.linked.reset();
        let stats = &mut self.stats;
        self.readback.collect(|bytes| {
            let work: Work = bytemuck::pod_read_unaligned(bytes);
            let drawn = work.draws.iter().map(|d| d[1]).sum();
            *stats = MeshletStats {
                drawn,
                culled: work.considered.saturating_sub(drawn),
                triangles: work.triangles,
            };
        });
    }

    /// Registers the next instance in the instance buffer. `placed` is `None` for those
    /// that are drawn without meshlets.
    pub fn link(
        &mut self,
        instance: &mut Instance,
        placed: Option<Placed>,
        graph: Option<GraphId>,
        levels: bool,
        camera: &CameraView,
    ) {
        let linked = &mut self.linked;
        linked.instances += 1;
        instance.links = [0, 0, linked.total, 0];
        let Some(placed) = placed else { return };
        let classes = if levels { placed.all } else { placed.full_detail };
        let count: u32 = classes.iter().sum();
        if linked.total + count > MAX_TASKS {
            return;
        }
        let material = match graph {
            None => {
                linked.plain = true;
                PLAIN_MATERIAL
            }
            // Instances with node materials are sorted by graph.
            Some(graph) => {
                if linked.graphs.last() != Some(&graph) {
                    if linked.graphs.len() as u32 + FIRST_GRAPH_MATERIAL > MAX_MATERIAL {
                        return;
                    }
                    linked.graphs.push(graph);
                }
                linked.graphs.len() as u32 - 1 + FIRST_GRAPH_MATERIAL
            }
        };
        let flags = if hides_back(&instance.model, &placed, camera) { LINK_CLOSED } else { 0 };
        instance.links = [placed.first, count, linked.total, material | flags];
        linked.total += count;
        linked.classes.iter_mut().zip(classes).for_each(|(sum, n)| *sum += n);
    }

    /// Prepares the buffers once all instances are linked.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: &Shared,
        instances: (&wgpu::Buffer, bool),
        view: ViewScale,
    ) {
        let total = self.linked.total;
        let mut is_new = instances.1;
        if total > self.capacity {
            self.capacity = total.next_power_of_two();
            [self.visible, self.deferred] = Self::lists(device, self.capacity);
            is_new = true;
        }
        let generation = self.store.generation;
        if is_new || self.bindings.as_ref().is_none_or(|(_, of)| *of != generation) {
            let [vertices, vertex_indices, triangles, meshlets] = self.store.buffers();
            let bind = |label, layout, buffers: &[&wgpu::Buffer]| {
                let all: Vec<_> = buffers.iter().map(|b| b.as_entire_binding()).collect();
                bind_group(device, label, layout, &all)
            };
            let instances = instances.0;
            let cull = bind(
                "meshlet cull",
                &self.cull_layout,
                &[
                    &shared.frame_buffer,
                    &self.cull_uniform,
                    instances,
                    meshlets,
                    &self.visible,
                    &self.work,
                    &self.deferred,
                ],
            );
            let geometry = bind(
                "meshlet geometry",
                &self.geometry_layout,
                &[&self.visible, instances, meshlets, vertices, vertex_indices, triangles],
            );
            self.bindings = Some((Bindings { cull, geometry }, generation));
        }

        let mut starts = [0; CLASSES];
        for i in 1..CLASSES {
            starts[i] = starts[i - 1] + self.linked.classes[i - 1];
        }
        let uniform = CullUniform {
            starts,
            second: total,
            instances: self.linked.instances,
            total,
            choose_detail: u32::from(view.levels),
            pixels: view.pixels,
            tolerance: view.tolerance,
            near: view.near,
            padding: 0.0,
        };
        queue.write_buffer(&self.cull_uniform, 0, bytemuck::bytes_of(&uniform));
        let draws = std::array::from_fn(|i| {
            let class = i % CLASSES;
            let second = if i < CLASSES { 0 } else { total };
            [SIZE_CLASSES[class] * 3, 0, 0, starts[class] + second]
        });
        let work = Work { draws, groups: [0, 1, 1], ..Work::default() };
        queue.write_buffer(&self.work, 0, bytemuck::bytes_of(&work));
    }

    /// Finds the visible meshlets: in the first pass by the old depth, in the second by the new.
    pub fn cull(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        second: bool,
        pyramid: &wgpu::BindGroup,
    ) {
        let Some((bindings, _)) = &self.bindings else { return };
        if second {
            let from = std::mem::offset_of!(Work, groups) as u64;
            encoder.copy_buffer_to_buffer(&self.work, from, &self.second_groups, 0, 12);
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(if second { "second cull" } else { "first cull" }),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.cull_pipelines[usize::from(second)]);
        pass.set_bind_group(0, &bindings.cull, &[]);
        pass.set_bind_group(1, pyramid, &[]);
        if second {
            pass.dispatch_workgroups_indirect(&self.second_groups, 0);
        } else if self.linked.total > 0 {
            let groups = self.linked.total.div_ceil(64);
            let columns = groups.min(1024);
            pass.dispatch_workgroups(columns, groups.div_ceil(columns), 1);
        }
    }

    pub fn geometry(&self) -> Option<&wgpu::BindGroup> {
        self.bindings.as_ref().map(|(b, _)| &b.geometry)
    }

    /// Draws what a cull pass found. The frame must be bound.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, second: bool, layers: bool) -> u32 {
        let Some(geometry) = self.geometry() else { return 0 };
        pass.set_pipeline(if layers { &self.layers_pipeline } else { &self.draw_pipeline });
        pass.set_bind_group(2, geometry, &[]);
        let mut calls = 0;
        for class in (0..CLASSES).filter(|&c| self.linked.classes[c] > 0) {
            let index = class + if second { CLASSES } else { 0 };
            pass.draw_indirect(&self.work, index as u64 * 16);
            calls += 1;
        }
        calls
    }

    pub fn read_statistics(&self, encoder: &mut wgpu::CommandEncoder) {
        self.readback.copy(encoder, &self.work);
    }

    pub fn bytes(&self) -> u64 {
        self.store.bytes() + self.visible.size() + self.deferred.size()
    }
}

/// How large things appear.
#[derive(Clone, Copy)]
pub struct ViewScale {
    pub levels: bool,
    /// Largest error on the screen, in pixels.
    pub tolerance: f32,
    /// Pixels that a length of 1 covers at distance 1.
    pub pixels: f32,
    pub near: f32,
}

/// Sums up what is drawn.
pub const ADD: wgpu::BlendState = {
    let add = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState { color: add, alpha: add }
};

/// Whether the far sides of a mesh are behind its near ones.
pub fn hides_back(model: &[[f32; 4]; 3], placed: &Placed, camera: &CameraView) -> bool {
    // An orthographic view can begin inside of a mesh anywhere.
    placed.closed && !camera.is_flat() && is_outside(model, placed, camera.eye, camera.near)
}

/// Whether a model matrix turns left into right, and with it the normals inwards.
pub fn is_mirrored(model: &[[f32; 4]; 3]) -> bool {
    let [x, y, z] = model.map(|row| Vec4::from(row).truncate());
    x.cross(y).dot(z) < 0.0
}

/// Whether the camera, with some distance, is outside the box around a mesh. From inside, even
/// a closed mesh shows its back.
fn is_outside(model: &[[f32; 4]; 3], placed: &Placed, eye: Vec3, near: f32) -> bool {
    let [x, y, z] = model.map(Vec4::from);
    let linear = Mat3::from_cols(x.truncate(), y.truncate(), z.truncate()).transpose();
    if linear.determinant().abs() < 1e-20 {
        return false;
    }
    let inverse = linear.inverse();
    let local = inverse * (eye - Vec3::new(x.w, y.w, z.w));
    // The corners of the near plane are at most this far away, for any usual field of view.
    let margin = Vec3::from_array(std::array::from_fn(|i| inverse.row(i).length())) * near * 4.0;
    local.cmplt(placed.bounds.min - margin).any() || local.cmpgt(placed.bounds.max + margin).any()
}

/// The depth pyramid of a view. Kept between frames.
pub struct Pyramid {
    pub view: wgpu::TextureView,
    pub all: wgpu::BindGroup,
    pub steps: Vec<(wgpu::BindGroup, [u32; 2])>,
}

impl Pyramid {
    pub fn new(
        device: &wgpu::Device,
        passes: &MeshletPasses,
        view_size: [u32; 2],
        depth: &wgpu::TextureView,
    ) -> Self {
        let [width, height] = size_of_pyramid(view_size);
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let levels = size.max_mips(wgpu::TextureDimension::D2);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth pyramid"),
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: PYRAMID_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let level = |i| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: i,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let steps = (0..levels).map(|i| {
            let finer = i.checked_sub(1).map(level);
            let (layout, binding, source) = match &finer {
                None => (&passes.from_depth_layout, 0, depth),
                Some(finer) => (&passes.from_finer_layout, 1, finer),
            };
            let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("depth pyramid level"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&level(i)),
                    },
                ],
            });
            (bindings, [(width >> i).max(1), (height >> i).max(1)])
        });
        let steps = steps.collect();
        let view = texture.create_view(&Default::default());
        let source = wgpu::BindingResource::TextureView(&view);
        let all = bind_group(device, "depth pyramid", &passes.pyramid_layout, &[source]);
        Self { view, all, steps }
    }
}

pub const fn size_of_pyramid(size: [u32; 2]) -> [u32; 2] {
    // The largest powers of two that fit.
    [1 << size[0].ilog2(), 1 << size[1].ilog2()]
}
