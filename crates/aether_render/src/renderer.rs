//! Pipelines and the frame: light culling, meshes, sky, grid, selection mask, composite.

use aether_core::dcc::sculpt::SculptSurface;
use aether_core::glam::Vec3;
use aether_core::mesh::primitive_mesh;
use aether_core::{EntityId, GraphId, Primitive, Scene};
use thiserror::Error;
use wgpu::util::DeviceExt;
use wgpu::{BufferUsages, ShaderStages};

use crate::camera::CameraView;
use crate::extract::{Batches, Extracted, MeshKey};
use crate::gpu_types::*;
use crate::graph_store::GraphStore;
use crate::mesh_store::MeshStore;
use crate::overlay::{EditOverlay, OverlayStore};
use crate::target::*;

#[derive(Debug, Error)]
#[error("this graphics device cannot run Aether: it lacks compute shaders (WebGPU is required)")]
pub struct UnsupportedDevice;

pub struct FrameInput<'a> {
    pub scene: &'a Scene,
    pub camera: CameraView,
    /// Outlined together with its descendants.
    pub selected: Option<EntityId>,
    pub show_grid: bool,
    /// An entity that is being sculpted, drawn with this surface instead of its mesh.
    pub sculpted: Option<(EntityId, &'a SculptSurface)>,
    /// Editing marks on one mesh.
    pub overlay: Option<EditOverlay>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    pub draw_calls: u32,
    pub triangles: u64,
    pub instances: u32,
    pub point_lights: u32,
}

/// Where a primitive lives in the shared vertex and index buffers.
#[derive(Clone, Copy, Default)]
struct MeshRange {
    base_vertex: i32,
    first_index: u32,
    index_count: u32,
}

/// Pipelines that depend on the sample count.
struct ScenePipelines {
    mesh: wgpu::RenderPipeline,
    /// Replaces material graphs that do not compile.
    error: wgpu::RenderPipeline,
    sky: wgpu::RenderPipeline,
    grid: wgpu::RenderPipeline,
}

pub struct Renderer {
    scene_pipelines: [ScenePipelines; 2],
    mask_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    cull_pipeline: wgpu::ComputePipeline,
    composite_layout: wgpu::BindGroupLayout,
    render_bindings: wgpu::BindGroup,
    cull_bindings: wgpu::BindGroup,
    frame_buffer: wgpu::Buffer,
    light_buffer: wgpu::Buffer,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    mesh_ranges: [MeshRange; Primitive::ALL.len()],
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    extracted: Extracted,
    mesh_store: MeshStore,
    graph_store: GraphStore,
    overlay_store: OverlayStore,
    max_texture_size: u32,
}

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

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self, UnsupportedDevice> {
        let limits = device.limits();
        if limits.max_compute_workgroups_per_dimension == 0
            || limits.max_storage_buffers_per_shader_stage < 2
        {
            return Err(UnsupportedDevice);
        }

        let buffer_entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let storage = |read_only| wgpu::BufferBindingType::Storage { read_only };
        let render_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("frame"),
            entries: &[
                buffer_entry(0, ShaderStages::VERTEX_FRAGMENT, wgpu::BufferBindingType::Uniform),
                buffer_entry(1, ShaderStages::FRAGMENT, storage(true)),
                buffer_entry(2, ShaderStages::FRAGMENT, storage(true)),
            ],
        });
        let cull_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cluster cull"),
            entries: &[
                buffer_entry(0, ShaderStages::COMPUTE, wgpu::BufferBindingType::Uniform),
                buffer_entry(1, ShaderStages::COMPUTE, storage(true)),
                buffer_entry(2, ShaderStages::COMPUTE, storage(false)),
            ],
        });
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("composite"),
            entries: &[texture_entry(0), texture_entry(1)],
        });

        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let frame_buffer = buffer("frame", size_of::<FrameUniform>() as u64, BufferUsages::UNIFORM);
        let light_buffer = buffer(
            "point lights",
            (MAX_POINT_LIGHTS * size_of::<PointLightGpu>()) as u64,
            BufferUsages::STORAGE,
        );
        let cluster_buffer = buffer("clusters", CLUSTER_BUFFER_SIZE, BufferUsages::STORAGE);
        let bindings = |label, layout| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: frame_buffer.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: light_buffer.as_entire_binding() },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: cluster_buffer.as_entire_binding(),
                    },
                ],
            })
        };
        let render_bindings = bindings("frame", &render_layout);
        let cull_bindings = bindings("cluster cull", &cull_layout);

        let pipeline_layout = |label, layouts: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                immediate_size: 0,
            })
        };
        let scene_layout = pipeline_layout("scene", &[Some(&render_layout)]);
        let cull_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("cluster cull"),
            layout: Some(&pipeline_layout("cluster cull", &[Some(&cull_layout)])),
            module: &shader!(device, "cluster_cull"),
            entry_point: Some("cull"),
            compilation_options: Default::default(),
            cache: None,
        });

        let mesh_shader = shader!(device, "mesh");
        let error_shader = shader!(device, "mesh_error");
        let sky_shader = shader!(device, "sky");
        let grid_shader = shader!(device, "grid");
        let composite_shader = shader!(device, "composite");
        let scene_pipelines = [Msaa::Off, Msaa::X4].map(|msaa| {
            let samples = msaa.samples();
            ScenePipelines {
                mesh: mesh_pipeline(device, &mesh_shader, &scene_layout, msaa),
                error: mesh_pipeline(device, &error_shader, &scene_layout, msaa),
                sky: PipelineSpec {
                    label: "sky",
                    // Passes only where nothing was drawn: depth is still cleared to 0.
                    depth: Some((false, wgpu::CompareFunction::GreaterEqual)),
                    samples,
                    ..PipelineSpec::fullscreen(&sky_shader, &scene_layout, HDR_FORMAT)
                }
                .build(device),
                grid: PipelineSpec {
                    label: "grid",
                    depth: Some((false, wgpu::CompareFunction::Greater)),
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    samples,
                    ..PipelineSpec::fullscreen(&grid_shader, &scene_layout, HDR_FORMAT)
                }
                .build(device),
            }
        });
        let mask_pipeline = PipelineSpec {
            label: "selection mask",
            fragment: "mask",
            buffers: &VERTEX_LAYOUTS,
            ..PipelineSpec::fullscreen(&mesh_shader, &scene_layout, MASK_FORMAT)
        }
        .build(device);
        let composite_pipeline = PipelineSpec {
            label: "composite",
            ..PipelineSpec::fullscreen(
                &composite_shader,
                &pipeline_layout("composite", &[Some(&render_layout), Some(&composite_layout)]),
                OUTPUT_FORMAT,
            )
        }
        .build(device);

        let (vertex_buffer, index_buffer, mesh_ranges) = upload_primitives(device);
        let instance_capacity = 256;
        Ok(Self {
            scene_pipelines,
            mask_pipeline,
            composite_pipeline,
            cull_pipeline,
            composite_layout,
            render_bindings,
            cull_bindings,
            frame_buffer,
            light_buffer,
            vertex_buffer,
            index_buffer,
            mesh_ranges,
            instance_buffer: create_instance_buffer(device, instance_capacity),
            instance_capacity,
            extracted: Extracted::default(),
            mesh_store: MeshStore::default(),
            graph_store: GraphStore::new(device, queue, &render_layout),
            overlay_store: OverlayStore::new(device, &shader!(device, "overlay"), &render_layout),
            max_texture_size: limits.max_texture_dimension_2d,
        })
    }

    /// Creates the textures for a view; the size is clamped to what the device supports.
    pub fn create_target(
        &self,
        device: &wgpu::Device,
        [width, height]: [u32; 2],
        msaa: Msaa,
    ) -> ViewTarget {
        let max = self.max_texture_size;
        let size = [width.clamp(1, max), height.clamp(1, max)];
        ViewTarget::new(device, &self.composite_layout, size, msaa)
    }

    /// Records one frame. Render to at most one target per submission: the frame's uniforms
    /// and instances are shared between targets.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &ViewTarget,
        input: &FrameInput<'_>,
    ) -> FrameStats {
        self.extracted.update(input.scene, input.selected);
        self.mesh_store.update(device, queue, input.scene, input.sculpted);
        self.graph_store.update(device, queue, input.scene, target.msaa);
        self.overlay_store.update(device, queue, input.scene, input.overlay);
        self.upload(device, queue, target, input);

        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("cluster cull"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.cull_pipeline);
            pass.set_bind_group(0, &self.cull_bindings, &[]);
            let groups = |i: usize| CLUSTERS[i].div_ceil(CULL_WORKGROUP[i]);
            pass.dispatch_workgroups(groups(0), groups(1), groups(2));
        }

        let mut stats = FrameStats {
            instances: self.extracted.meshes.len() as u32,
            point_lights: self.extracted.lights.len() as u32,
            ..FrameStats::default()
        };
        {
            let (view, resolve_target, store) = match &target.hdr_msaa {
                Some(msaa) => (msaa, Some(&target.hdr), wgpu::StoreOp::Discard),
                None => (&target.hdr, None, wgpu::StoreOp::Store),
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let pipelines = &self.scene_pipelines[target.msaa.index()];
            pass.set_bind_group(0, &self.render_bindings, &[]);
            pass.set_pipeline(&pipelines.mesh);
            self.draw(&mut pass, &self.extracted.meshes, 0, &mut stats);
            self.draw_graphed(&mut pass, target.msaa, &mut stats);
            pass.set_pipeline(&pipelines.sky);
            pass.draw(0..3, 0..1);
            stats.draw_calls += 1;
            if input.show_grid {
                pass.set_pipeline(&pipelines.grid);
                pass.draw(0..3, 0..1);
                stats.draw_calls += 1;
            }
            self.overlay_store.draw(&mut pass, target.msaa, &mut stats);
        }
        {
            let mut pass = color_pass(encoder, "selection mask", &target.mask);
            if self.extracted.selected.len() > 0 {
                pass.set_bind_group(0, &self.render_bindings, &[]);
                pass.set_pipeline(&self.mask_pipeline);
                // Selected instances are stored after all scene instances.
                let first = self.extracted.meshes.len() as u32;
                self.draw(&mut pass, &self.extracted.selected, first, &mut stats);
            }
        }
        {
            let mut pass = color_pass(encoder, "composite", &target.output_view);
            pass.set_bind_group(0, &self.render_bindings, &[]);
            pass.set_bind_group(1, &target.composite_bindings, &[]);
            pass.set_pipeline(&self.composite_pipeline);
            pass.draw(0..3, 0..1);
            stats.draw_calls += 1;
        }
        stats
    }

    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &ViewTarget,
        input: &FrameInput<'_>,
    ) {
        let data = &self.extracted;
        let camera = &input.camera;
        let aspect = target.aspect();
        let projection = camera.projection(aspect);
        let view = camera.view();
        let view_proj = projection * view;
        let environment = input.scene.environment();
        let (sun_direction, sun_color) = data.sun.unwrap_or((Vec3::Y, Vec3::ZERO));
        let uniform = FrameUniform {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: view_proj.inverse().to_cols_array_2d(),
            view: view.to_cols_array_2d(),
            camera: camera.eye.extend(camera.near.clamp(0.1, 100.0)).into(),
            viewport: [
                target.size[0] as f32,
                target.size[1] as f32,
                projection.x_axis.x,
                projection.y_axis.y,
            ],
            sun_direction: sun_direction.extend(environment.ambient).into(),
            sun_color: sun_color.extend(environment.exposure.exp2()).into(),
            zenith: environment.zenith.extend(0.0).into(),
            horizon: environment.horizon.extend(0.0).into(),
            ground: environment.ground.extend(0.0).into(),
            counts: [data.lights.len() as u32, 0, 0, 0],
        };
        queue.write_buffer(&self.frame_buffer, 0, bytemuck::bytes_of(&uniform));
        if !data.lights.is_empty() {
            queue.write_buffer(&self.light_buffer, 0, bytemuck::cast_slice(&data.lights));
        }

        let needed = data.meshes.len() + data.selected.len();
        if needed > self.instance_capacity {
            self.instance_capacity = needed.next_power_of_two();
            self.instance_buffer = create_instance_buffer(device, self.instance_capacity);
        }
        let mut offset = 0;
        let mut write = |bytes: &[u8]| {
            queue.write_buffer(&self.instance_buffer, offset, bytes);
            offset += bytes.len() as u64;
        };
        for list in [&data.meshes, &data.selected] {
            list.iter().for_each(|(_, instances)| write(bytemuck::cast_slice(instances)));
            list.custom().iter().for_each(|(_, instance)| write(bytemuck::bytes_of(instance)));
            list.graphed().iter().for_each(|g| write(bytemuck::bytes_of(&g.instance)));
        }
    }

    fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        batches: &Batches,
        mut first: u32,
        stats: &mut FrameStats,
    ) {
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        for (primitive, instances) in batches.iter() {
            let mesh = self.mesh_ranges[primitive];
            let count = instances.len() as u32;
            pass.draw_indexed(
                mesh.first_index..mesh.first_index + mesh.index_count,
                mesh.base_vertex,
                first..first + count,
            );
            first += count;
            stats.draw_calls += 1;
            stats.triangles += u64::from(mesh.index_count / 3) * u64::from(count);
        }
        for (i, (id, _)) in (first..).zip(batches.custom()) {
            let Some(mesh) = self.mesh_store.get(*id) else { continue };
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.index_count, 0, i..i + 1);
            stats.draw_calls += 1;
            stats.triangles += u64::from(mesh.index_count / 3);
        }
    }

    /// Draws the scene instances that have node materials.
    fn draw_graphed(&self, pass: &mut wgpu::RenderPass<'_>, msaa: Msaa, stats: &mut FrameStats) {
        let all = self.extracted.meshes.graphed();
        let mut first = (self.extracted.meshes.len() - all.len()) as u32;
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        let mut active = None;
        for group in all.chunk_by(|a, b| (a.graph, a.mesh) == (b.graph, b.mesh)) {
            let instances = first..first + group.len() as u32;
            first = instances.end;
            let Some(head) = group.first() else { continue };
            if active != Some(head.graph) {
                active = Some(head.graph);
                match self.graph_store.get(head.graph, msaa) {
                    Some((pipeline, bindings)) => {
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(1, bindings, &[]);
                    }
                    None => pass.set_pipeline(&self.scene_pipelines[msaa.index()].error),
                }
            }
            let (vertices, indices, range) = match head.mesh {
                MeshKey::Primitive(p) => {
                    (&self.vertex_buffer, &self.index_buffer, self.mesh_ranges[p])
                }
                MeshKey::Custom(id) => {
                    let Some(mesh) = self.mesh_store.get(id) else { continue };
                    let range = MeshRange { index_count: mesh.index_count, ..MeshRange::default() };
                    (&mesh.vertices, &mesh.indices, range)
                }
            };
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            stats.draw_calls += 1;
            stats.triangles += u64::from(range.index_count / 3) * group.len() as u64;
            let indices = range.first_index..range.first_index + range.index_count;
            pass.draw_indexed(indices, range.base_vertex, instances);
        }
    }

    /// Why a material graph is shown in magenta, if it is.
    pub fn graph_error(&self, graph: GraphId) -> Option<&str> {
        self.graph_store.error(graph)
    }
    /// How many material shaders have been compiled so far.
    pub fn compiled_shaders(&self) -> u64 {
        self.graph_store.compiled()
    }
}

/// Draws opaque meshes. `shader` includes `mesh_common.wgsl`.
pub fn mesh_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    msaa: Msaa,
) -> wgpu::RenderPipeline {
    PipelineSpec {
        label: "mesh",
        buffers: &VERTEX_LAYOUTS,
        depth: Some((true, wgpu::CompareFunction::Greater)),
        samples: msaa.samples(),
        ..PipelineSpec::fullscreen(shader, layout, HDR_FORMAT)
    }
    .build(device)
}

/// Draws editing marks. The first bind group is the frame, the second the overlay's own.
pub fn overlay_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    vertex: &str,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    msaa: Msaa,
) -> wgpu::RenderPipeline {
    PipelineSpec {
        label: "edit marks",
        vertex,
        buffers,
        // Marks of one kind may overlap without hiding the later, highlighted ones.
        depth: Some((false, wgpu::CompareFunction::GreaterEqual)),
        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
        samples: msaa.samples(),
        ..PipelineSpec::fullscreen(shader, layout, HDR_FORMAT)
    }
    .build(device)
}

fn color_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    view: &wgpu::TextureView,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

struct PipelineSpec<'a> {
    label: &'a str,
    shader: &'a wgpu::ShaderModule,
    layout: &'a wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    vertex: &'a str,
    fragment: &'a str,
    buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    /// Whether to write depth, and the comparison (reverse-Z).
    depth: Option<(bool, wgpu::CompareFunction)>,
    blend: Option<wgpu::BlendState>,
    samples: u32,
}

impl<'a> PipelineSpec<'a> {
    fn fullscreen(
        shader: &'a wgpu::ShaderModule,
        layout: &'a wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
    ) -> Self {
        Self {
            label: "",
            shader,
            layout,
            format,
            vertex: "vertex",
            fragment: "fragment",
            buffers: &[],
            depth: None,
            blend: None,
            samples: 1,
        }
    }

    fn build(self, device: &wgpu::Device) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(self.label),
            layout: Some(self.layout),
            vertex: wgpu::VertexState {
                module: self.shader,
                entry_point: Some(self.vertex),
                compilation_options: Default::default(),
                buffers: self.buffers,
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: self.depth.map(|(write, compare)| wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(write),
                depth_compare: Some(compare),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: self.samples, ..Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: self.shader,
                entry_point: Some(self.fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.format,
                    blend: self.blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

fn create_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instances"),
        size: (capacity * size_of::<Instance>()) as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn upload_primitives(
    device: &wgpu::Device,
) -> (wgpu::Buffer, wgpu::Buffer, [MeshRange; Primitive::ALL.len()]) {
    let mut vertices = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let ranges = Primitive::ALL.map(|primitive| {
        let mesh = primitive_mesh(primitive);
        let range = MeshRange {
            base_vertex: vertices.len() as i32,
            first_index: indices.len() as u32,
            index_count: mesh.indices.len() as u32,
        };
        vertices.extend(crate::mesh_store::vertices(mesh));
        indices.extend(&mesh.indices);
        range
    });
    let buffer = |label, contents, usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents,
            usage,
        })
    };
    (
        buffer("vertices", bytemuck::cast_slice(&vertices), BufferUsages::VERTEX),
        buffer("indices", bytemuck::cast_slice(&indices), BufferUsages::INDEX),
        ranges,
    )
}
