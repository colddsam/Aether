//! GPU copies of editable meshes, updated when a mesh changes.

use std::collections::HashMap;
use std::ops::Range;

use aether_core::asset::TriangleMesh;
#[cfg(feature = "editing")]
use aether_core::dcc::sculpt::SculptSurface;
use aether_core::{EntityId, Geometry, Scene};
use wgpu::BufferUsages;

use crate::gpu_types::{MoreVertex, Vertex};

/// What a GPU mesh was uploaded from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    /// The scene's mesh, by its shape stamp.
    Scene(u64),
    /// A surface that is being sculpted, by its id and version.
    #[cfg(feature = "editing")]
    Sculpt(u64, u64),
}

impl Source {
    fn stamp(self) -> Option<u64> {
        match self {
            Self::Scene(stamp) => Some(stamp),
            #[cfg(feature = "editing")]
            Self::Sculpt(..) => None,
        }
    }
}

pub struct GpuMesh {
    pub vertices: wgpu::Buffer,
    pub indices: wgpu::Buffer,
    pub index_count: u32,
    /// Where the second UVs and colours start in `vertices`, if the mesh has any.
    more: Option<u64>,
    source: Source,
    /// Stamp of the mesh without what bends it. Only the vertices change while it stays.
    shape: u64,
    /// The vertices before the latest change, if the mesh can bend, and the stamp of those.
    before: Option<(wgpu::Buffer, u64)>,
    /// Whether the entity was drawn in the current frame.
    used: bool,
}

#[derive(Default)]
pub struct MeshStore {
    meshes: HashMap<EntityId, GpuMesh>,
    scratch: Vec<Vertex>,
}

pub fn vertices(mesh: &TriangleMesh) -> impl Iterator<Item = Vertex> + '_ {
    vertices_in(mesh, 0..mesh.positions.len())
}

fn vertices_in(mesh: &TriangleMesh, range: Range<usize>) -> impl Iterator<Item = Vertex> + '_ {
    range.map(|i| Vertex {
        position: mesh.positions[i].to_array(),
        normal: mesh.normals[i].to_array(),
        uv: mesh.uvs[i].to_array(),
    })
}

/// The second UV and the colour of each vertex, if the mesh has any of them.
pub fn more_vertices(mesh: &TriangleMesh) -> impl Iterator<Item = MoreVertex> + '_ {
    let count = if has_more(mesh) { mesh.positions.len() } else { 0 };
    (0..count).map(|i| MoreVertex {
        uv: mesh.more_uvs.first().map_or([0.0; 2], |uvs| uvs[i].to_array()),
        color: mesh.colors.get(i).map_or([1.0; 4], |c| c.to_array()),
        padding: [0.0; 2],
    })
}

pub fn has_more(mesh: &TriangleMesh) -> bool {
    !mesh.more_uvs.is_empty() || !mesh.colors.is_empty()
}

/// Replaces `scratch` by everything that the buffer of a mesh holds.
fn fill(scratch: &mut Vec<Vertex>, mesh: &TriangleMesh) {
    scratch.clear();
    scratch.extend(vertices(mesh));
    scratch.extend(more_vertices(mesh).map(bytemuck::cast::<_, Vertex>));
}

impl GpuMesh {
    /// Second UVs and colours. Meshes without them have something else there, which shaders
    /// do not use.
    pub fn more(&self) -> wgpu::BufferSlice<'_> {
        self.vertices.slice(self.more.unwrap_or(0)..)
    }

    /// The vertices that a view with this stamp has shown last, or else the current ones.
    pub fn vertices_at(&self, stamp: u64) -> &wgpu::Buffer {
        let before = self.before.as_ref().filter(|(_, of)| *of == stamp);
        before.map_or(&self.vertices, |(vertices, _)| vertices)
    }
}

impl MeshStore {
    pub fn get(&self, id: EntityId) -> Option<&GpuMesh> {
        self.meshes.get(&id)
    }

    pub fn bytes(&self) -> u64 {
        let before = |m: &GpuMesh| m.before.as_ref().map_or(0, |(b, _)| b.size());
        self.meshes.values().map(|m| m.vertices.size() + m.indices.size() + before(m)).sum()
    }

    /// The shape stamp of an entity's mesh, unless it is being sculpted.
    pub fn stamp(&self, id: EntityId) -> Option<u64> {
        self.meshes.get(&id)?.source.stamp()
    }
    /// Whether bones or a soft body have bent this mesh.
    pub fn is_bent(&self, id: EntityId) -> bool {
        let mesh = self.meshes.get(&id);
        mesh.is_some_and(|m| m.source.stamp().is_some_and(|stamp| stamp != m.shape))
    }

    /// Uploads new and changed meshes and frees those of removed entities. The mesh of
    /// `sculpted` is left as it is.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        sculpted: Option<EntityId>,
    ) {
        let Self { meshes, scratch } = self;
        meshes.values_mut().for_each(|m| m.used = false);
        scene.for_each_mesh(|instance| {
            let Geometry::Custom(mesh) = instance.geometry else { return };
            let (id, source) = (instance.id, Source::Scene(mesh.stamp));
            let is_new = meshes.get(&id).is_none_or(|gpu| gpu.source != source);
            if let Some(gpu) = meshes.get_mut(&id).filter(|gpu| {
                let count = mesh.positions.len() * if has_more(mesh) { 2 } else { 1 };
                let bytes = (count * size_of::<Vertex>()) as u64;
                let is_bent = instance.can_bend && gpu.shape == instance.shape;
                is_new && sculpted != Some(id) && is_bent && gpu.vertices.size() >= bytes
            }) {
                if let Some(old) = gpu.source.stamp() {
                    let (mut other, _) = gpu.before.take().unwrap_or_else(|| {
                        let size = gpu.vertices.size();
                        let usage = BufferUsages::VERTEX | BufferUsages::COPY_DST;
                        (buffer(device, "vertices before", size, usage), 0)
                    });
                    std::mem::swap(&mut other, &mut gpu.vertices);
                    gpu.before = Some((other, old));
                }
                fill(scratch, mesh);
                queue.write_buffer(&gpu.vertices, 0, bytemuck::cast_slice(scratch));
                gpu.source = source;
            } else if is_new && sculpted != Some(id) {
                upload(meshes, scratch, device, queue, id, mesh, source);
            }
            meshes.entry(id).and_modify(|gpu| {
                gpu.used = true;
                if is_new && sculpted != Some(id) {
                    gpu.shape = instance.shape;
                }
            });
        });
        meshes.retain(|_, m| m.used);
    }

    /// Replaces the mesh of an entity with a surface that is being sculpted. Only its changed
    /// parts are uploaded.
    #[cfg(feature = "editing")]
    pub fn update_sculpted(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: EntityId,
        surface: &SculptSurface,
    ) {
        let Self { meshes, scratch } = self;
        let source = Source::Sculpt(surface.id(), surface.version());
        match meshes.get_mut(&id) {
            Some(gpu) if gpu.source == source => {}
            Some(GpuMesh { vertices, source: Source::Sculpt(of, version), .. })
                if *of == surface.id() =>
            {
                for range in surface.changed_since(*version) {
                    scratch.clear();
                    scratch.extend(vertices_in(surface.render_mesh(), range.clone()));
                    let offset = (range.start * size_of::<Vertex>()) as u64;
                    queue.write_buffer(vertices, offset, bytemuck::cast_slice(scratch));
                }
                *version = surface.version();
            }
            _ => upload(meshes, scratch, device, queue, id, surface.render_mesh(), source),
        }
    }
}

fn buffer(device: &wgpu::Device, label: &str, size: u64, usage: BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

/// Uploads a whole mesh, into the existing buffers if they are large enough.
fn upload(
    meshes: &mut HashMap<EntityId, GpuMesh>,
    scratch: &mut Vec<Vertex>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    id: EntityId,
    mesh: &TriangleMesh,
    source: Source,
) {
    fill(scratch, mesh);
    let more = has_more(mesh).then_some((mesh.positions.len() * size_of::<Vertex>()) as u64);
    let vertex_bytes: &[u8] = bytemuck::cast_slice(scratch);
    let index_bytes: &[u8] = bytemuck::cast_slice(&mesh.indices);
    let index_count = mesh.indices.len() as u32;
    if let Some(gpu) = meshes.get_mut(&id)
        && gpu.vertices.size() >= vertex_bytes.len() as u64
        && gpu.indices.size() >= index_bytes.len() as u64
    {
        queue.write_buffer(&gpu.vertices, 0, vertex_bytes);
        queue.write_buffer(&gpu.indices, 0, index_bytes);
        (gpu.index_count, gpu.source, gpu.more) = (index_count, source, more);
        // Another shape, or one that is being sculpted.
        (gpu.shape, gpu.before) = (0, None);
        return;
    }
    let filled = |label, bytes: &[u8], usage| {
        let buffer = buffer(device, label, bytes.len() as u64, usage | BufferUsages::COPY_DST);
        queue.write_buffer(&buffer, 0, bytes);
        buffer
    };
    let gpu = GpuMesh {
        vertices: filled("mesh vertices", vertex_bytes, BufferUsages::VERTEX),
        indices: filled("mesh indices", index_bytes, BufferUsages::INDEX),
        index_count,
        more,
        source,
        shape: 0,
        before: None,
        used: true,
    };
    meshes.insert(id, gpu);
}
