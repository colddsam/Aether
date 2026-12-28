//! Wireframe, vertex dots and highlighted selection of the mesh that is being edited.

use aether_core::dcc::{BMesh, SelectMode};
use aether_core::{EntityId, Scene};
use bytemuck::{Pod, Zeroable};
use wgpu::{BufferUsages, ShaderStages};

use crate::extract::rows;
use crate::renderer::{FrameStats, overlay_pipeline};
use crate::target::Msaa;

/// Which mesh to draw editing marks on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditOverlay {
    pub entity: EntityId,
    /// Show marks behind other surfaces as well.
    pub x_ray: bool,
    /// Physical pixels per interface point, which line widths follow.
    pub pixels_per_point: f32,
}

// Styles; their colours and widths are in shaders/overlay.wgsl.
const EDGE: u32 = 0;
const SELECTED_EDGE: u32 = 1;
const SEAM: u32 = 2;
const SHARP: u32 = 3;
const DOT: u32 = 4;
const SELECTED_DOT: u32 = 5;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    model: [[f32; 4]; 3],
    options: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct EdgeMark {
    start: [f32; 3],
    style: u32,
    end: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DotMark {
    position: [f32; 3],
    style: u32,
}

const EDGE_ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Uint32, 2 => Float32x3];
const DOT_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Uint32];
const FACE_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];

const fn layout<'a, T>(
    step_mode: wgpu::VertexStepMode,
    attributes: &'a [wgpu::VertexAttribute],
) -> [Option<wgpu::VertexBufferLayout<'a>>; 1] {
    [Some(wgpu::VertexBufferLayout { array_stride: size_of::<T>() as u64, step_mode, attributes })]
}

/// A growing vertex buffer.
struct Marks {
    buffer: Option<wgpu::Buffer>,
    count: u32,
}

impl Marks {
    const EMPTY: Self = Self { buffer: None, count: 0 };

    fn write<T: Pod>(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[T]) {
        self.count = data.len() as u32;
        let bytes: &[u8] = bytemuck::cast_slice(data);
        if bytes.is_empty() {
            return;
        }
        let size = bytes.len() as u64;
        if self.buffer.as_ref().is_none_or(|b| b.size() < size) {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("edit marks"),
                size: size.next_power_of_two().min(device.limits().max_buffer_size).max(size),
                usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(buffer) = &self.buffer {
            queue.write_buffer(buffer, 0, bytes);
        }
    }
}

pub struct OverlayStore {
    /// Faces, edges and dots, by sample count.
    pipelines: [[wgpu::RenderPipeline; 3]; 2],
    uniform: wgpu::Buffer,
    bindings: wgpu::BindGroup,
    faces: Marks,
    edges: Marks,
    dots: Marks,
    /// Entity, shape and selection that the marks show.
    source: Option<(EntityId, u64, u64)>,
    visible: bool,
    face_scratch: Vec<[f32; 3]>,
    edge_scratch: Vec<EdgeMark>,
    dot_scratch: Vec<DotMark>,
}

impl OverlayStore {
    pub fn new(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        frame_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let group = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("edit marks"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("edit marks"),
            bind_group_layouts: &[Some(frame_layout), Some(&group)],
            immediate_size: 0,
        });
        let (vertex, instance) = (wgpu::VertexStepMode::Vertex, wgpu::VertexStepMode::Instance);
        let pipelines = [Msaa::Off, Msaa::X4].map(|msaa| {
            [
                ("face", layout::<[f32; 3]>(vertex, &FACE_ATTRIBUTES)),
                ("edge", layout::<EdgeMark>(instance, &EDGE_ATTRIBUTES)),
                ("dot_vertex", layout::<DotMark>(instance, &DOT_ATTRIBUTES)),
            ]
            .map(|(entry, buffers)| {
                overlay_pipeline(device, shader, &pipeline_layout, entry, &buffers, msaa)
            })
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("edit marks"),
            size: size_of::<Uniform>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("edit marks"),
            layout: &group,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        Self {
            pipelines,
            uniform,
            bindings,
            faces: Marks::EMPTY,
            edges: Marks::EMPTY,
            dots: Marks::EMPTY,
            source: None,
            visible: false,
            face_scratch: Vec::new(),
            edge_scratch: Vec::new(),
            dot_scratch: Vec::new(),
        }
    }

    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        overlay: Option<EditOverlay>,
    ) {
        self.visible = false;
        let Some(overlay) = overlay else { return };
        let id = overlay.entity;
        let (Some(world), Some(mesh)) = (scene.world_transform(id), scene.editable_mesh(id)) else {
            return;
        };
        self.visible = true;
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::bytes_of(&Uniform {
                model: rows(&world),
                options: [f32::from(overlay.x_ray), overlay.pixels_per_point, 0.0, 0.0],
            }),
        );
        let source = Some((id, mesh.shape_stamp(), mesh.selection_stamp()));
        if self.source == source {
            return;
        }
        self.source = source;
        self.collect(&mesh);
        self.face_scratch.clear();
        if let Some(triangles) = scene.render_mesh(id) {
            let corners = triangles.indices.as_chunks::<3>().0.iter();
            for (corners, &face) in corners.zip(&triangles.triangle_faces) {
                if mesh.face(face).is_some_and(|f| f.selected) {
                    let place = |&i: &u32| triangles.positions[i as usize].to_array();
                    self.face_scratch.extend(corners.iter().map(place));
                }
            }
        }
        self.faces.write(device, queue, &self.face_scratch);
        self.edges.write(device, queue, &self.edge_scratch);
        self.dots.write(device, queue, &self.dot_scratch);
    }

    fn collect(&mut self, mesh: &BMesh) {
        self.edge_scratch.clear();
        self.dot_scratch.clear();
        let place = |v| mesh.position(v).to_array();
        // Highlighted marks come last, on top of the others.
        for selected in [false, true] {
            self.edge_scratch.extend(mesh.edges().filter(|(_, e)| e.selected == selected).map(
                |(_, e)| EdgeMark {
                    start: place(e.verts()[0]),
                    end: place(e.verts()[1]),
                    style: match () {
                        () if e.selected => SELECTED_EDGE,
                        () if e.seam => SEAM,
                        () if e.sharp => SHARP,
                        () => EDGE,
                    },
                },
            ));
            if mesh.mode() == SelectMode::Vertex {
                let style = if selected { SELECTED_DOT } else { DOT };
                self.dot_scratch.extend(
                    mesh.verts()
                        .filter(|(_, v)| v.selected == selected)
                        .map(|(_, v)| DotMark { position: v.position.to_array(), style }),
                );
            }
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, msaa: Msaa, stats: &mut FrameStats) {
        if !self.visible {
            return;
        }
        pass.set_bind_group(1, &self.bindings, &[]);
        let [faces, edges, dots] = &self.pipelines[msaa.index()];
        for (pipeline, marks) in [(faces, &self.faces), (edges, &self.edges), (dots, &self.dots)] {
            let Some(buffer) = marks.buffer.as_ref().filter(|_| marks.count > 0) else { continue };
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(0, buffer.slice(..));
            if std::ptr::eq(marks, &self.faces) {
                pass.draw(0..marks.count, 0..1);
            } else {
                pass.draw(0..6, 0..marks.count);
            }
            stats.draw_calls += 1;
        }
    }
}
