//! The meshlets of all meshes in use, in a few large buffers that every shader can index.

use std::collections::HashMap;
use std::collections::hash_map::Entry::Vacant;
use std::ops::Range;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use aether_core::asset::{BakedMesh, Ties, TriangleMesh};
use aether_core::glam::Vec3;
use aether_core::mesh::primitive_baked;
use aether_core::{Aabb, EntityId, Geometry, MeshSource, Primitive, Scene};
use wgpu::BufferUsages;

use super::{Meshlet, MeshletMesh};
use crate::gpu_types::Vertex;
use crate::rays::{Node, RayMesh, RayTriangle};

/// Triangle counts up to which a meshlet belongs to each size class. Meshlets are drawn
/// with as many vertices as the largest of their class needs.
pub const SIZE_CLASSES: [u32; 4] = [32, 64, 96, super::MAX_TRIANGLES as u32];
/// Frames that a mesh has to stay the same before its meshlets are built.
const PATIENCE: u32 = 3;
/// Frames after which the meshlets of an unused mesh are dropped. Undo often brings it back.
const KEEP: u32 = 600;

/// Where the meshlets of a mesh are, and what the CPU has to know about them.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub first: u32,
    /// Meshlets of the original mesh, by size class.
    pub full_detail: [u32; SIZE_CLASSES.len()],
    /// The same with all levels of detail.
    pub all: [u32; SIZE_CLASSES.len()],
    pub closed: bool,
    pub bounds: Aabb,
    /// Root of the tree for rays, and the error of its triangles.
    pub ray: (u32, f32),
    /// Those triangles, from the first up to the last.
    pub ray_triangles: [u32; 2],
}

/// A buffer that hands out ranges and grows when they run out.
pub(crate) struct Arena {
    label: &'static str,
    stride: u64,
    pub buffer: wgpu::Buffer,
    /// In elements, like all ranges.
    capacity: u64,
    most: u64,
    free: Vec<Range<u64>>,
}

impl Arena {
    pub fn new(device: &wgpu::Device, label: &'static str, stride: usize, capacity: u64) -> Self {
        let stride = stride as u64;
        let limits = device.limits();
        let most = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) / stride;
        let capacity = capacity.min(most);
        let buffer = Self::buffer(device, label, capacity * stride);
        #[allow(clippy::single_range_in_vec_init)]
        let free = vec![0..capacity];
        Self { label, stride, buffer, capacity, most, free }
    }

    fn buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    }

    /// Stores data and returns where, or `None` if the device cannot hold any more.
    pub fn store<T: bytemuck::Pod>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &[T],
    ) -> Option<Range<u64>> {
        let range = self.reserve(device, queue, data.len() as u64)?;
        self.write(queue, &range, data);
        Some(range)
    }

    fn write<T: bytemuck::Pod>(&self, queue: &wgpu::Queue, range: &Range<u64>, data: &[T]) {
        let offset = range.start * self.stride;
        queue.write_buffer(&self.buffer, offset, bytemuck::cast_slice(data));
    }

    fn reserve(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        count: u64,
    ) -> Option<Range<u64>> {
        let fits = |free: &[Range<u64>]| free.iter().position(|r| r.end - r.start >= count);
        let slot = match fits(&self.free) {
            Some(slot) => slot,
            None => {
                self.grow(device, queue, count)?;
                fits(&self.free)?
            }
        };
        let start = self.free[slot].start;
        self.free[slot].start += count;
        if self.free[slot].is_empty() {
            self.free.swap_remove(slot);
        }
        Some(start..start + count)
    }

    fn grow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, needed: u64) -> Option<()> {
        let capacity = (self.capacity * 2).max(self.capacity + needed).min(self.most);
        if capacity < self.capacity + needed {
            return None;
        }
        let buffer = Self::buffer(device, self.label, capacity * self.stride);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.buffer, 0, &buffer, 0, self.capacity * self.stride);
        queue.submit([encoder.finish()]);
        let old = std::mem::replace(&mut self.capacity, capacity);
        self.buffer = buffer;
        self.release(old..capacity);
        Some(())
    }

    /// Makes a range available again, joined with free ones next to it.
    pub fn release(&mut self, mut range: Range<u64>) {
        self.free.retain(|other| {
            let touches = other.end == range.start || range.end == other.start;
            if touches {
                range = range.start.min(other.start)..range.end.max(other.end);
            }
            !touches
        });
        if !range.is_empty() {
            self.free.push(range);
        }
    }
}

enum Entry {
    /// Seen this many times, but not yet built.
    Seen(u32),
    /// `true` if it can bend.
    Building(bool),
    Ready(Box<Ready>),
    /// Too large for the device; drawn without meshlets.
    TooLarge,
}

struct Ready {
    placed: Placed,
    /// Vertices, vertex indices, triangles, meshlets, ray nodes and ray triangles.
    ranges: [Range<u64>; 6],
    /// Only for meshes that can bend.
    topology: Option<Topology>,
}

/// What finding the bounds of bent meshlets takes.
struct Topology {
    vertices: usize,
    vertex_indices: Vec<u32>,
    meshlets: Vec<Meshlet>,
}

/// The meshlets of a mesh that bones or a soft body bend. Only the vertices and the bounds are
/// its own, everything else is shared with the mesh at rest.
struct Bent {
    /// Stamp of the mesh at rest.
    shape: u64,
    /// Stamps of the two shapes that are stored.
    stamps: [u64; 2],
    /// Which of them is the current one.
    now: usize,
    /// Room for both.
    vertices: Range<u64>,
    meshlets: Range<u64>,
    /// Where the vertices of the mesh at rest start.
    base: u32,
    placed: Placed,
    seen: u32,
}

impl Bent {
    /// Where the vertices of a shape start, counted from those of the mesh at rest.
    fn shift(&self, stamp: u64) -> Option<u32> {
        let slot = self.stamps.iter().position(|s| *s == stamp)? as u64;
        let start = self.vertices.start + slot * (self.vertices.end - self.vertices.start) / 2;
        // Shaders add this with wrapping, too.
        Some((start as u32).wrapping_sub(self.base))
    }
}

enum Job {
    Split(TriangleMesh),
    /// Has to be simplified with care for how it moves.
    SplitMoving(MeshSource, Option<Ties>),
    /// Split before the game was exported; only has to be read.
    Read(Arc<BakedMesh>),
}

/// Threads that split meshes, so that editing never waits.
struct Workers {
    jobs: Sender<(u64, Job)>,
    done: Receiver<(u64, MeshletMesh, RayMesh)>,
}

impl Workers {
    fn new() -> Self {
        let (jobs, queue) = channel::<(u64, Job)>();
        let (finished, done) = channel();
        let queue = Arc::new(Mutex::new(queue));
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        for _ in 0..(cores / 2).clamp(1, 4) {
            let (queue, finished) = (queue.clone(), finished.clone());
            std::thread::spawn(move || {
                loop {
                    let Ok(job) = queue.lock().map(|queue| queue.recv()) else { return };
                    let Ok((stamp, job)) = job else { return };
                    let meshlets = match &job {
                        Job::Split(mesh) => super::build(mesh),
                        Job::SplitMoving(mesh, ties) => {
                            let (mesh, point_of) = mesh.triangulate();
                            match ties {
                                Some(ties) => super::build_moving(&mesh, ties, &point_of),
                                None => super::build(&mesh),
                            }
                        }
                        Job::Read(mesh) => MeshletMesh::of_baked(mesh),
                    };
                    let rays = RayMesh::new(&meshlets);
                    if finished.send((stamp, meshlets, rays)).is_err() {
                        return;
                    }
                }
            });
        }
        Self { jobs, done }
    }
}

/// What splitting needs of a mesh.
fn copy_of(mesh: &TriangleMesh) -> TriangleMesh {
    TriangleMesh {
        positions: mesh.positions.clone(),
        normals: mesh.normals.clone(),
        uvs: mesh.uvs.clone(),
        indices: mesh.indices.clone(),
        ..TriangleMesh::default()
    }
}

pub struct MeshletStore {
    vertices: Arena,
    vertex_indices: Arena,
    triangles: Arena,
    meshlets: Arena,
    ray_nodes: Arena,
    ray_triangles: Arena,
    primitives: [Option<Placed>; Primitive::ALL.len()],
    /// By shape stamp, so that copies of a mesh share their meshlets.
    custom: HashMap<u64, (Entry, u32)>,
    bent: HashMap<EntityId, Bent>,
    scratch: Vec<Vertex>,
    bounds: Vec<Meshlet>,
    /// The last shape of each entity that was finished. Rays use it until the next one is.
    latest: HashMap<EntityId, u64>,
    workers: Option<Workers>,
    frame: u32,
    /// Changes whenever one of the buffers is replaced.
    pub generation: u32,
}

impl MeshletStore {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            vertices: Arena::new(device, "meshlet vertices", size_of::<Vertex>(), 1 << 14),
            vertex_indices: Arena::new(device, "meshlet vertex indices", 4, 1 << 16),
            triangles: Arena::new(device, "meshlet triangles", 4, 1 << 16),
            meshlets: Arena::new(device, "meshlets", size_of::<Meshlet>(), 1 << 11),
            ray_nodes: Arena::new(device, "ray nodes", size_of::<Node>(), 1 << 13),
            ray_triangles: Arena::new(device, "ray triangles", size_of::<RayTriangle>(), 1 << 13),
            primitives: Default::default(),
            latest: HashMap::new(),
            custom: HashMap::new(),
            bent: HashMap::new(),
            scratch: Vec::new(),
            bounds: Vec::new(),
            workers: None,
            frame: 0,
            generation: 0,
        }
    }

    /// Vertices, vertex indices, triangles and meshlets.
    pub fn buffers(&self) -> [&wgpu::Buffer; 4] {
        [&self.vertices, &self.vertex_indices, &self.triangles, &self.meshlets].map(|a| &a.buffer)
    }

    pub fn bytes(&self) -> u64 {
        self.buffers().iter().chain(&self.ray_buffers()).map(|b| b.size()).sum()
    }

    /// Nodes and triangles.
    pub fn ray_buffers(&self) -> [&wgpu::Buffer; 2] {
        [&self.ray_nodes.buffer, &self.ray_triangles.buffer]
    }
    /// The shape that rays should see while the current one is not ready.
    pub fn latest(&self, id: EntityId) -> Option<&Placed> {
        self.latest.get(&id).and_then(|stamp| self.custom(*stamp))
    }

    pub fn primitive(&self, index: usize) -> Option<&Placed> {
        self.primitives[index].as_ref()
    }
    fn custom(&self, stamp: u64) -> Option<&Placed> {
        match self.custom.get(&stamp) {
            Some((Entry::Ready(ready), _)) => Some(&ready.placed),
            _ => None,
        }
    }
    /// The meshlets of an entity in the shape with this stamp, at rest or bent.
    pub fn shown(&self, id: EntityId, stamp: u64) -> Option<&Placed> {
        let bent = self.bent.get(&id).filter(|b| b.stamps[b.now] == stamp);
        bent.map(|b| &b.placed).or_else(|| self.custom(stamp))
    }
    /// How far the vertices of an entity are from those of its mesh at rest: in the current
    /// shape, and in the one before. Without the latter, it counts as if nothing moved.
    pub fn shifts(&self, id: EntityId, stamp: u64, before: u64) -> [u32; 2] {
        let Some(bent) = self.bent.get(&id) else { return [0; 2] };
        let of = |stamp| if stamp == bent.shape { Some(0) } else { bent.shift(stamp) };
        let Some(now) = of(stamp) else { return [0; 2] };
        [now, of(before).unwrap_or(now)]
    }

    /// Whether some meshes are still drawn without meshlets, but not for long.
    pub fn is_preparing(&self) -> bool {
        self.custom.values().any(|(e, seen)| {
            matches!(e, Entry::Seen(_) | Entry::Building(_)) && *seen == self.frame
        })
    }

    /// Requests meshlets for new shapes, and uploads those that are finished.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        sculpted: Option<EntityId>,
    ) {
        self.frame = self.frame.wrapping_add(1);
        if self.primitives[0].is_none() {
            self.primitives = Primitive::ALL.map(|primitive| {
                let mesh = MeshletMesh::of_baked(primitive_baked(primitive));
                let rays = RayMesh::new(&mesh);
                self.upload(device, queue, mesh, rays, false).map(|ready| ready.placed)
            });
        }
        while let Some((stamp, mesh, rays)) =
            self.workers.as_ref().and_then(|w| w.done.try_recv().ok())
        {
            if let Some((Entry::Building(can_bend), _)) = self.custom.get(&stamp) {
                let entry = match self.upload(device, queue, mesh, rays, *can_bend) {
                    Some(ready) => Entry::Ready(Box::new(ready)),
                    None => Entry::TooLarge,
                };
                self.custom.entry(stamp).and_modify(|(e, _)| *e = entry);
            }
        }
        let Self { custom, latest, workers, frame, .. } = self;
        let mut outdated = Vec::new();
        scene.for_each_mesh(|instance| {
            let Geometry::Custom(mesh) = instance.geometry else { return };
            if sculpted == Some(instance.id) {
                return;
            }
            let shape = instance.shape;
            let is_bent = shape != mesh.stamp;
            let (entry, seen) = custom.entry(shape).or_insert((Entry::Seen(0), *frame));
            if let Entry::Ready(ready) = entry
                && ready.topology.is_none()
                && is_bent
            {
                // It could not bend when it was split.
                outdated.push(ready.ranges.clone());
                *entry = Entry::Seen(PATIENCE);
            }
            if let Entry::Seen(count) = entry
                && (*seen != *frame || *count == 0)
            {
                *count += 1;
                let baked = instance.rest.baked();
                if *count > PATIENCE || baked.is_some() {
                    let can_bend = instance.can_bend || is_bent;
                    let job = match baked {
                        Some(baked) => Job::Read(baked.clone()),
                        None if can_bend => {
                            let ties = scene.ties_of(instance.id);
                            Job::SplitMoving(instance.rest.clone(), ties)
                        }
                        None => Job::Split(copy_of(mesh)),
                    };
                    let sent = workers.get_or_insert_with(Workers::new).jobs.send((shape, job));
                    *entry = if sent.is_ok() { Entry::Building(can_bend) } else { Entry::TooLarge };
                }
            }
            if matches!(entry, Entry::Ready(..)) {
                latest.insert(instance.id, shape);
            }
            *seen = *frame;
        });
        // Keeps what stands in for a shape that is not ready.
        for stamp in latest.values() {
            if let Some((_, seen)) = custom.get_mut(stamp) {
                *seen = *frame;
            }
        }
        latest.retain(|id, _| scene.contains(*id));
        outdated.into_iter().for_each(|ranges| self.release(ranges));
        self.update_bent(device, queue, scene, sculpted);
        let Self { custom, frame, vertices, vertex_indices, triangles, meshlets, .. } = self;
        let (ray_nodes, ray_triangles) = (&mut self.ray_nodes, &mut self.ray_triangles);
        custom.retain(|_, (entry, seen)| match entry {
            Entry::Ready(ready) if frame.wrapping_sub(*seen) > KEEP => {
                let [v, i, t, m, rn, rt] = &ready.ranges;
                // The GPU may still draw older frames, but later writes wait for those.
                vertices.release(v.clone());
                vertex_indices.release(i.clone());
                triangles.release(t.clone());
                meshlets.release(m.clone());
                ray_nodes.release(rn.clone());
                ray_triangles.release(rt.clone());
                false
            }
            Entry::Ready(..) => true,
            _ => seen == frame,
        });
    }

    fn release(&mut self, [v, i, t, m, rn, rt]: [Range<u64>; 6]) {
        self.vertices.release(v);
        self.vertex_indices.release(i);
        self.triangles.release(t);
        self.meshlets.release(m);
        self.ray_nodes.release(rn);
        self.ray_triangles.release(rt);
    }

    /// Follows the shapes of bent meshes: writes their vertices, and bounds of the meshlets.
    fn update_bent(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        sculpted: Option<EntityId>,
    ) {
        let Self { custom, bent, scratch, bounds, vertices, meshlets, frame, .. } = self;
        let sizes = |v: &Arena, m: &Arena| [v.buffer.size(), m.buffer.size()];
        let before = sizes(vertices, meshlets);
        scene.for_each_mesh(|instance| {
            let Geometry::Custom(mesh) = instance.geometry else { return };
            if instance.shape == mesh.stamp || sculpted == Some(instance.id) {
                return;
            }
            let Some((Entry::Ready(ready), _)) = custom.get(&instance.shape) else { return };
            let Ready { placed: rest, ranges, topology: Some(topology) } = &**ready else {
                return;
            };
            if topology.vertices != mesh.positions.len() {
                return;
            }
            if bent.get(&instance.id).is_some_and(|b| b.shape != instance.shape)
                && let Some(old) = bent.remove(&instance.id)
            {
                vertices.release(old.vertices);
                meshlets.release(old.meshlets);
            }
            if let Vacant(free) = bent.entry(instance.id) {
                let room = topology.vertices as u64 * 2;
                let Some(v) = vertices.reserve(device, queue, room) else { return };
                let count = topology.meshlets.len() as u64;
                let m = meshlets.reserve(device, queue, count);
                // Triangles are packed with 25 bits for the meshlet.
                let Some(m) = m.filter(|m| m.end < 1 << 25) else {
                    return vertices.release(v);
                };
                let new = Bent {
                    shape: instance.shape,
                    stamps: [0; 2],
                    now: 0,
                    vertices: v,
                    placed: Placed {
                        first: m.start as u32,
                        // The simplified triangles for shadows do not bend.
                        ray: (rest.ray.0, f32::INFINITY),
                        ..*rest
                    },
                    meshlets: m,
                    base: ranges[0].start as u32,
                    seen: *frame,
                };
                free.insert(new);
            }
            let Some(entry) = bent.get_mut(&instance.id) else { return };
            entry.seen = *frame;
            if entry.stamps[entry.now] == mesh.stamp {
                return;
            }
            entry.now = 1 - entry.now;
            entry.stamps[entry.now] = mesh.stamp;
            entry.placed.bounds = instance.bounds;
            scratch.clear();
            scratch.extend(crate::mesh_store::vertices(mesh));
            let start = entry.vertices.start + entry.now as u64 * scratch.len() as u64;
            vertices.write(queue, &(start..start + scratch.len() as u64), scratch);
            bounds.clear();
            bounds.extend(topology.meshlets.iter().map(|m| {
                let used = m.vertex_offset as usize..(m.vertex_offset + m.vertex_count) as usize;
                let points = topology.vertex_indices[used].iter();
                let mut new = bent_meshlet(m, &instance.bounds, || {
                    points.clone().map(|&v| mesh.positions[v as usize])
                });
                new.vertex_offset += ranges[1].start as u32;
                new.triangle_offset += ranges[2].start as u32;
                new
            }));
            meshlets.write(queue, &entry.meshlets, bounds);
        });
        bent.retain(|_, b| {
            let is_used = frame.wrapping_sub(b.seen) <= KEEP;
            if !is_used {
                vertices.release(b.vertices.clone());
                meshlets.release(b.meshlets.clone());
            }
            is_used
        });
        if before != sizes(vertices, meshlets) {
            self.generation += 1;
        }
    }

    /// Copies a mesh into the shared buffers.
    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut mesh: MeshletMesh,
        mut rays: RayMesh,
        can_bend: bool,
    ) -> Option<Ready> {
        let topology = can_bend.then(|| Topology {
            vertices: mesh.vertices.len(),
            vertex_indices: mesh.vertex_indices.clone(),
            meshlets: mesh.meshlets.clone(),
        });
        let sizes = |s: &Self| {
            (s.buffers().map(wgpu::Buffer::size), s.ray_buffers().map(wgpu::Buffer::size))
        };
        let before = sizes(self);
        let bounds = Aabb::from_points(mesh.vertices.iter().map(|v| v.position.into()));
        let vertices = self.vertices.store(device, queue, &mesh.vertices);
        let base = vertices.as_ref().map_or(0, |r| r.start as u32);
        mesh.vertex_indices.iter_mut().for_each(|i| *i += base);
        let indices = self.vertex_indices.store(device, queue, &mesh.vertex_indices);
        let triangles = self.triangles.store(device, queue, &mesh.triangles);
        for meshlet in &mut mesh.meshlets {
            meshlet.vertex_offset += indices.as_ref().map_or(0, |r| r.start as u32);
            meshlet.triangle_offset += triangles.as_ref().map_or(0, |r| r.start as u32);
        }
        let meshlets = self.meshlets.store(device, queue, &mesh.meshlets);
        let ray_triangles = self.ray_triangles.store(device, queue, &rays.triangles);
        // Addresses in the shared buffers depend on where the nodes will be.
        let ray_nodes = self.ray_nodes.reserve(device, queue, rays.nodes.len() as u64);
        if let Some((nodes, triangles)) = ray_nodes.as_ref().zip(ray_triangles.as_ref()) {
            for node in &mut rays.nodes {
                let base = if node.count > 0 { triangles.start } else { nodes.start };
                node.first += base as u32;
            }
            self.ray_nodes.write(queue, nodes, &rays.nodes);
        }
        if before != sizes(self) {
            self.generation += 1;
        }
        match (vertices, indices, triangles, meshlets, ray_nodes, ray_triangles) {
            // Triangles are packed with 25 bits for the meshlet.
            (Some(v), Some(i), Some(t), Some(m), Some(rn), Some(rt)) if m.end < 1 << 25 => {
                let count = |meshlets: &[Meshlet]| {
                    let mut classes = [0; SIZE_CLASSES.len()];
                    for m in meshlets {
                        classes[((m.triangle_count - 1) / 32).min(3) as usize] += 1;
                    }
                    classes
                };
                let placed = Placed {
                    first: m.start as u32,
                    full_detail: count(&mesh.meshlets[..mesh.full_detail]),
                    all: count(&mesh.meshlets),
                    closed: mesh.closed,
                    bounds,
                    ray: (rn.start as u32, rays.error),
                    ray_triangles: [rt.start as u32, rt.end as u32],
                };
                Some(Ready { placed, ranges: [v, i, t, m, rn, rt], topology })
            }
            (v, i, t, m, rn, rt) => {
                v.into_iter().for_each(|r| self.vertices.release(r));
                i.into_iter().for_each(|r| self.vertex_indices.release(r));
                t.into_iter().for_each(|r| self.triangles.release(r));
                m.into_iter().for_each(|r| self.meshlets.release(r));
                rn.into_iter().for_each(|r| self.ray_nodes.release(r));
                rt.into_iter().for_each(|r| self.ray_triangles.release(r));
                None
            }
        }
    }
}

/// A meshlet with the bounds that it has after its points moved.
fn bent_meshlet<P: Iterator<Item = Vec3>>(
    rest: &Meshlet,
    whole: &Aabb,
    points: impl Fn() -> P,
) -> Meshlet {
    let around = Aabb::from_points(points());
    let center = around.center();
    let radius = points().map(|p| p.distance_squared(center)).fold(0.0, f32::max).sqrt();
    // The whole mesh changes its detail at once, because the regions that errors were measured
    // in have moved apart. So no cracks can appear.
    let region = whole.center().extend(whole.half_size().length()).to_array();
    Meshlet {
        sphere: center.extend(radius * 1.0001).to_array(),
        // Faces everywhere.
        cone: [0.0, 0.0, 0.0, 1.0],
        lod_sphere: region,
        parent_sphere: region,
        ..*rest
    }
}
