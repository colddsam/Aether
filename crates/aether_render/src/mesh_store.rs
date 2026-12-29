//! GPU copies of editable meshes, updated when a mesh changes.

use std::collections::HashMap;
use std::ops::Range;

use aether_core::asset::TriangleMesh;
#[cfg(feature = "editing")]
use aether_core::dcc::sculpt::SculptSurface;
use aether_core::{EntityId, Geometry, Scene};
use wgpu::BufferUsages;

use crate::gpu_types::Vertex;

/// What a GPU mesh was uploaded from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    /// The scene's mesh, by its shape stamp.
    Scene(u64),
    /// A surface that is being sculpted, by its id and version.
    #[cfg(feature = "editing")]
    Sculpt(u64, u64),
}

pub struct GpuMesh {
    pub vertices: wgpu::Buffer,
    pub indices: wgpu::Buffer,
    pub index_count: u32,
    source: Source,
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

impl MeshStore {
    pub fn get(&self, id: EntityId) -> Option<&GpuMesh> {
        self.meshes.get(&id)
    }

    pub fn bytes(&self) -> u64 {
        self.meshes.values().map(|m| m.vertices.size() + m.indices.size()).sum()
    }

    /// The shape stamp of an entity's mesh, unless it is being sculpted.
    pub fn stamp(&self, id: EntityId) -> Option<u64> {
        match self.meshes.get(&id)?.source {
            Source::Scene(stamp) => Some(stamp),
            #[cfg(feature = "editing")]
            Source::Sculpt(..) => None,
        }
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
            if is_new && sculpted != Some(id) {
                upload(meshes, scratch, device, queue, id, mesh, source);
            }
            meshes.entry(id).and_modify(|gpu| gpu.used = true);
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
    scratch.clear();
    scratch.extend(vertices(mesh));
    let vertex_bytes: &[u8] = bytemuck::cast_slice(scratch);
    let index_bytes: &[u8] = bytemuck::cast_slice(&mesh.indices);
    let index_count = mesh.indices.len() as u32;
    if let Some(gpu) = meshes.get_mut(&id)
        && gpu.vertices.size() >= vertex_bytes.len() as u64
        && gpu.indices.size() >= index_bytes.len() as u64
    {
        queue.write_buffer(&gpu.vertices, 0, vertex_bytes);
        queue.write_buffer(&gpu.indices, 0, index_bytes);
        (gpu.index_count, gpu.source) = (index_count, source);
        return;
    }
    let buffer = |label, bytes: &[u8], usage| {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes.len() as u64,
            usage: usage | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buffer, 0, bytes);
        buffer
    };
    let gpu = GpuMesh {
        vertices: buffer("mesh vertices", vertex_bytes, BufferUsages::VERTEX),
        indices: buffer("mesh indices", index_bytes, BufferUsages::INDEX),
        index_count,
        source,
        used: true,
    };
    meshes.insert(id, gpu);
}
