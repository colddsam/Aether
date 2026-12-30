//! The scene for rays on the GPU: a tree over all instances and one tree per mesh.
//! Mirrors `/shaders/ray_scene.wgsl`.

use aether_core::Aabb;
use aether_core::glam::Vec3;
use bytemuck::{Pod, Zeroable};
use wgpu::BufferUsages;

use crate::extract::{affine, largest_scale, rows};
use crate::meshlet::MeshletMesh;

/// Stored triangles are simplified until at most this many are left.
const MOST_TRIANGLES: u32 = 20_000;
/// Allowed error, relative to the size of the mesh, before that.
const ERROR: f32 = 0.002;
/// Points of a distance field that have to fit into the thinnest wall of a mesh.
const THICK: f32 = 2.0;
/// Two surfaces are the sides of a wall if the cosine between them is above this. Others meet in
/// an edge nearby, like the rim of a cone, where no light can pass between them.
const PARALLEL: f32 = 0.8;
const BINS: usize = 12;
/// Trees deeper than this are split in the middle, which bounds their depth.
const DEEP: u32 = 18;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Node {
    pub low: [f32; 3],
    /// The first of two children, or the first item of a leaf.
    pub first: u32,
    pub high: [f32; 3],
    /// Items in a leaf, 0 for inner nodes.
    pub count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct RayTriangle {
    pub corner: [f32; 4],
    pub e1: [f32; 4],
    pub e2: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct RayInstance {
    pub inverse: [[f32; 4]; 3],
    pub base_color: [f32; 3],
    pub root: u32,
    pub emissive: [f32; 3],
    pub error: f32,
    pub grid: u32,
    pub padding: [u32; 3],
}

/// The number of the distance field of meshes that have none.
const NO_GRID: u32 = u32::MAX;

/// Builds trees and keeps its working memory.
#[derive(Default)]
pub struct TreeBuilder {
    pub nodes: Vec<Node>,
    /// Which item is at each place that leaves refer to.
    pub order: Vec<u32>,
    todo: Vec<(usize, usize, usize, u32)>,
}

impl TreeBuilder {
    pub fn build(&mut self, boxes: &[Aabb], leaf: usize) {
        self.nodes.clear();
        self.order.clear();
        self.order.extend(0..boxes.len() as u32);
        self.nodes.push(Node::default());
        if boxes.is_empty() {
            return;
        }
        self.todo.push((0, 0, boxes.len(), 0));
        while let Some((node, start, end, depth)) = self.todo.pop() {
            let items = &mut self.order[start..end];
            let of = |i: &u32| &boxes[*i as usize];
            let bounds = items.iter().fold(Aabb::EMPTY, |b, i| b.union(of(i)));
            self.nodes[node] = Node {
                low: bounds.min.into(),
                first: start as u32,
                high: bounds.max.into(),
                count: items.len() as u32,
            };
            if items.len() <= leaf {
                continue;
            }
            let centers = Aabb::from_points(items.iter().map(|i| of(i).center()));
            let size = centers.max - centers.min;
            let axis = size.max_position();
            let middle = match best_split(items, boxes, &centers, axis) {
                Some(limit) if depth < DEEP => {
                    partition(items, |i| bin(of(i), &centers, axis) <= limit)
                }
                _ => {
                    let half = items.len() / 2;
                    items.select_nth_unstable_by(half, |a, b| {
                        of(a).center()[axis].total_cmp(&of(b).center()[axis]).then(a.cmp(b))
                    });
                    half
                }
            };
            let child = self.nodes.len();
            self.nodes.extend([Node::default(); 2]);
            (self.nodes[node].first, self.nodes[node].count) = (child as u32, 0);
            self.todo.push((child, start, start + middle, depth + 1));
            self.todo.push((child + 1, start + middle, end, depth + 1));
        }
    }
}

fn bin(b: &Aabb, centers: &Aabb, axis: usize) -> usize {
    let size = centers.max[axis] - centers.min[axis];
    let t = (b.center()[axis] - centers.min[axis]) / size;
    ((t * BINS as f32) as usize).min(BINS - 1)
}

fn area(b: &Aabb) -> f32 {
    let s = b.max - b.min;
    if b.is_empty() { 0.0 } else { s.x * s.y + s.y * s.z + s.z * s.x }
}

/// The last bin of the first half, for the split that rays are expected to pass fastest.
fn best_split(items: &[u32], boxes: &[Aabb], centers: &Aabb, axis: usize) -> Option<usize> {
    if centers.max[axis] - centers.min[axis] <= 0.0 {
        return None;
    }
    let mut bins = [(Aabb::EMPTY, 0u32); BINS];
    for i in items {
        let b = &boxes[*i as usize];
        let (bounds, count) = &mut bins[bin(b, centers, axis)];
        (*bounds, *count) = (bounds.union(b), *count + 1);
    }
    let mut after = [0.0; BINS];
    let mut sum = (Aabb::EMPTY, 0);
    for i in (1..BINS).rev() {
        sum = (sum.0.union(&bins[i].0), sum.1 + bins[i].1);
        after[i] = area(&sum.0) * sum.1 as f32;
    }
    let mut sum = (Aabb::EMPTY, 0);
    let mut best = None;
    for i in 0..BINS - 1 {
        sum = (sum.0.union(&bins[i].0), sum.1 + bins[i].1);
        let cost = area(&sum.0) * sum.1 as f32 + after[i + 1];
        let splits = sum.1 > 0 && (sum.1 as usize) < items.len();
        if splits && best.is_none_or(|(_, least)| cost < least) {
            best = Some((i, cost));
        }
    }
    best.map(|(i, _)| i)
}

/// Moves the items that pass to the front and returns their number.
fn partition(items: &mut [u32], test: impl Fn(&u32) -> bool) -> usize {
    let mut count = 0;
    for i in 0..items.len() {
        if test(&items[i]) {
            items.swap(i, count);
            count += 1;
        }
    }
    count
}

/// A simplified mesh for rays.
#[derive(Clone, Debug, Default)]
pub struct RayMesh {
    pub nodes: Vec<Node>,
    pub triangles: Vec<RayTriangle>,
    /// How far it may be off.
    pub error: f32,
    /// The vertices of the triangles.
    pub corners: Vec<[u32; 3]>,
    /// Whether a distance field can show all its walls.
    pub is_thick: bool,
}

impl RayTriangle {
    fn new([a, b, c]: [Vec3; 3]) -> Self {
        Self {
            corner: a.extend(0.0).into(),
            e1: (b - a).extend(0.0).into(),
            e2: (c - a).extend(0.0).into(),
        }
    }
}

impl RayMesh {
    pub fn new(mesh: &MeshletMesh) -> Self {
        let bounds = Aabb::from_points(mesh.vertices.iter().map(|v| v.position.into()));
        if bounds.is_empty() {
            return Self::default();
        }
        // The levels between two errors form a complete mesh.
        let chosen = |error: f32| {
            mesh.meshlets.iter().filter(move |m| m.error <= error && m.parent_error > error)
        };
        let mut error = 0.0;
        let size = bounds.half_size().length();
        let mut step = size * ERROR;
        while chosen(error).map(|m| m.triangle_count).sum::<u32>() > MOST_TRIANGLES && step < size {
            (error, step) = (step, step * 2.0);
        }
        let corners: Vec<_> = chosen(error).flat_map(|m| mesh.corners_of(m)).collect();
        let place = |v: u32| Vec3::from(mesh.vertices[v as usize].position);
        let boxes: Vec<_> = corners.iter().map(|c| Aabb::from_points(c.map(place))).collect();
        let mut tree = TreeBuilder::default();
        tree.build(&boxes, 4);
        let corners: Vec<_> = tree.order.iter().map(|&i| corners[i as usize]).collect();
        let triangles = corners.iter().map(|c| RayTriangle::new(c.map(place))).collect();
        let mut made = Self { triangles, nodes: tree.nodes, error, corners, is_thick: false };
        let voxel = (bounds.max - bounds.min).max_element() / (crate::sdf::POINTS - 3) as f32;
        made.is_thick = mesh.closed && made.is_thicker_than(THICK * voxel);
        made
    }

    /// Looks through the mesh from many places on its surface.
    fn is_thicker_than(&self, least: f32) -> bool {
        // The middle, and close to each corner.
        const PLACES: [[f32; 2]; 4] =
            [[1.0 / 3.0, 1.0 / 3.0], [0.05, 0.05], [0.9, 0.05], [0.05, 0.9]];
        self.triangles.iter().all(|t| {
            let [corner, e1, e2] = [t.corner, t.e1, t.e2].map(|[x, y, z, _]| Vec3::new(x, y, z));
            let Some(inwards) = (-e1.cross(e2)).try_normalize() else { return true };
            PLACES.iter().all(|[u, v]| {
                // Starts a little below the surface, or it would find that.
                let start = corner + e1 * *u + e2 * *v + inwards * (least * 0.01);
                !self.has_wall(start, inwards, least)
            })
        })
    }

    /// Whether the other side of a wall is less than `limit` away.
    fn has_wall(&self, origin: Vec3, direction: Vec3, limit: f32) -> bool {
        let inverse = direction.recip();
        let mut open = vec![0usize];
        while let Some(i) = open.pop() {
            let node = &self.nodes[i];
            let near = (Vec3::from(node.low) - origin) * inverse;
            let far = (Vec3::from(node.high) - origin) * inverse;
            let start = near.min(far).max_element().max(0.0);
            if start > near.max(far).min_element().min(limit) {
                continue;
            }
            let first = node.first as usize;
            if node.count == 0 {
                open.extend([first, first + 1]);
                continue;
            }
            let is_hit = |t: &RayTriangle| {
                let [corner, e1, e2] =
                    [t.corner, t.e1, t.e2].map(|[x, y, z, _]| Vec3::new(x, y, z));
                let p = direction.cross(e2);
                let scale = 1.0 / e1.dot(p);
                let offset = origin - corner;
                let q = offset.cross(e1);
                let (u, v) = (offset.dot(p) * scale, direction.dot(q) * scale);
                let distance = e2.dot(q) * scale;
                let is_near =
                    u >= 0.0 && v >= 0.0 && u + v <= 1.0 && distance > 0.0 && distance < limit;
                is_near && e1.cross(e2).normalize_or_zero().dot(direction) > PARALLEL
            };
            if self.triangles[first..first + node.count as usize].iter().any(is_hit) {
                return true;
            }
        }
        false
    }

    /// Moves the triangles, and fits the boxes of the tree around them again.
    pub fn bend(&mut self, positions: &[Vec3]) {
        for (triangle, corners) in self.triangles.iter_mut().zip(&self.corners) {
            *triangle = RayTriangle::new(corners.map(|v| positions[v as usize]));
        }
        // Children come after their parents.
        for i in (0..self.nodes.len()).rev() {
            let Node { first, count, .. } = self.nodes[i];
            let first = first as usize;
            let bounds = if count > 0 {
                let own = self.corners[first..first + count as usize].iter().flatten();
                Aabb::from_points(own.map(|&v| positions[v as usize]))
            } else if first > 0 {
                let of = |n: &Node| Aabb { min: n.low.into(), max: n.high.into() };
                of(&self.nodes[first]).union(&of(&self.nodes[first + 1]))
            } else {
                continue;
            };
            (self.nodes[i].low, self.nodes[i].high) = (bounds.min.into(), bounds.max.into());
        }
    }

    /// The nodes with addresses in buffers where they and the triangles start at these places.
    pub fn placed_nodes(&self, nodes: u32, triangles: u32) -> impl Iterator<Item = Node> {
        self.nodes.iter().map(move |node| Node {
            first: node.first + if node.count > 0 { triangles } else { nodes },
            ..*node
        })
    }
}

/// All instances that rays can hit.
#[derive(Default)]
pub struct RayScene {
    instances: Vec<RayInstance>,
    bounds: Vec<Aabb>,
    /// What the current tree was built from.
    built: (Vec<RayInstance>, Vec<Aabb>),
    sorted: Vec<RayInstance>,
    tree: TreeBuilder,
    buffers: Option<[wgpu::Buffer; 2]>,
}

impl RayScene {
    pub fn clear(&mut self) {
        self.instances.clear();
        self.bounds.clear();
    }

    pub fn add(
        &mut self,
        model: &[[f32; 4]; 3],
        bounds: &Aabb,
        (root, error): (u32, f32),
        grid: Option<u32>,
        base_color: [f32; 3],
        emissive: [f32; 3],
    ) {
        let world = affine(model);
        if world.matrix3.determinant().abs() < 1e-20 {
            return;
        }
        let inverse = world.inverse();
        self.instances.push(RayInstance {
            inverse: rows(&inverse),
            base_color,
            root,
            emissive,
            error: error * largest_scale(&world),
            grid: grid.unwrap_or(NO_GRID),
            padding: [0; 3],
        });
        self.bounds.push(bounds.transformed(&world));
    }

    /// Rebuilds the tree if anything changed. Returns whether the buffers were replaced.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        // Bent meshes can grow without a change of their instance.
        let (instances, bounds) = &mut self.built;
        if self.buffers.is_some() && self.instances == *instances && self.bounds == *bounds {
            return false;
        }
        instances.clone_from(&self.instances);
        bounds.clone_from(&self.bounds);
        self.tree.build(&self.bounds, 1);
        self.sorted.clear();
        self.sorted.extend(self.tree.order.iter().map(|&i| self.instances[i as usize]));
        let nodes: &[u8] = bytemuck::cast_slice(&self.tree.nodes);
        let instances: &[u8] = bytemuck::cast_slice(&self.sorted);
        let fits = self.buffers.as_ref().is_some_and(|[n, i]| {
            n.size() >= nodes.len() as u64 && i.size() >= instances.len() as u64
        });
        if !fits {
            let buffer = |label, bytes: &[u8]| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: (bytes.len() as u64).max(256).next_power_of_two(),
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            };
            self.buffers = Some([buffer("ray tree", nodes), buffer("ray instances", instances)]);
        }
        if let Some([n, i]) = &self.buffers {
            queue.write_buffer(n, 0, nodes);
            queue.write_buffer(i, 0, instances);
        }
        !fits
    }

    /// Nodes and instances.
    pub fn buffers(&self) -> Option<&[wgpu::Buffer; 2]> {
        self.buffers.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxes(count: u32) -> Vec<Aabb> {
        let at = |i: u32, step: u32| (i.wrapping_mul(step) % 1009) as f32 * 0.1;
        (0..count)
            .map(|i| {
                let low = Vec3::new(at(i, 7919), at(i, 104_729), at(i, 1_299_709));
                Aabb { min: low, max: low + 0.5 }
            })
            .collect()
    }

    #[test]
    fn every_item_is_in_one_leaf_inside_its_parents() {
        for count in [0, 1, 2, 3, 100, 5000] {
            let boxes = boxes(count);
            let mut tree = TreeBuilder::default();
            tree.build(&boxes, 2);
            let mut seen = vec![0; count as usize];
            let mut open = vec![(0usize, Aabb { min: Vec3::MIN, max: Vec3::MAX }, 0)];
            while let Some((i, parent, depth)) = open.pop() {
                let node = tree.nodes[i];
                let (low, high) = (Vec3::from(node.low), Vec3::from(node.high));
                assert!(low.cmpge(parent.min).all() && high.cmple(parent.max).all());
                let first = node.first as usize;
                if node.count == 0 && count > 0 {
                    let bounds = Aabb { min: low, max: high };
                    open.extend([(first, bounds, depth + 1), (first + 1, bounds, depth + 1)]);
                    continue;
                }
                for &item in &tree.order[first..first + node.count as usize] {
                    seen[item as usize] += 1;
                }
                assert!(depth < 32, "the shader's stack is limited");
            }
            assert!(seen.iter().all(|n| *n == 1), "{count}");
        }
    }

    #[test]
    fn thin_walls_are_noticed() {
        use aether_core::Primitive;
        for primitive in Primitive::ALL {
            let mesh = MeshletMesh::of_baked(aether_core::mesh::primitive_baked(primitive));
            let is_thick = RayMesh::new(&mesh).is_thick;
            println!("{primitive:?}: {is_thick}");
            match primitive {
                // The rim of a cone gets thin, but is no wall.
                Primitive::Cube | Primitive::Sphere | Primitive::Cone => {
                    assert!(is_thick, "{primitive:?}")
                }
                // It has no inside.
                Primitive::Plane => assert!(!is_thick),
                _ => {}
            }
        }
        // A board: its thickness counts, relative to its length.
        for (thickness, expected) in [(0.2, true), (0.03, false)] {
            let mut mesh = aether_core::mesh::primitive_mesh(Primitive::Cube).clone();
            mesh.positions.iter_mut().for_each(|p| p.y *= thickness);
            let rays = RayMesh::new(&crate::meshlet::build(&mesh));
            assert_eq!(rays.is_thick, expected, "{thickness}");
        }
    }

    #[test]
    fn trees_follow_bent_meshes() {
        let mesh = MeshletMesh::of_baked(aether_core::mesh::primitive_baked(
            aether_core::Primitive::Sphere,
        ));
        let mut rays = RayMesh::new(&mesh);
        let rest = rays.clone();
        let positions: Vec<Vec3> = mesh.vertices.iter().map(|v| v.position.into()).collect();
        rays.bend(&positions);
        assert_eq!((&rays.nodes, &rays.triangles), (&rest.nodes, &rest.triangles));
        // A twist and a push.
        let moved = |p: Vec3| {
            aether_core::glam::Quat::from_rotation_y(p.y * 3.0) * p * 2.0 + Vec3::new(5.0, p.x, 0.0)
        };
        let positions: Vec<Vec3> = positions.into_iter().map(moved).collect();
        rays.bend(&positions);
        let whole = Aabb::from_points(positions.iter().copied());
        assert_eq!((rays.nodes[0].low, rays.nodes[0].high), (whole.min.into(), whole.max.into()));
        for node in rays.nodes.iter().filter(|n| n.count > 0) {
            for corner in &rays.corners[node.first as usize..][..node.count as usize] {
                for p in corner.map(|v| positions[v as usize]) {
                    assert!(p.cmpge(node.low.into()).all() && p.cmple(node.high.into()).all());
                }
            }
        }
        let placed: Vec<_> = rays.placed_nodes(100, 1000).collect();
        assert_eq!(placed[0].first, rays.nodes[0].first + 100);
    }

    #[test]
    fn equal_boxes_do_not_recurse_forever() {
        let mut tree = TreeBuilder::default();
        tree.build(&[Aabb { min: Vec3::ZERO, max: Vec3::ONE }; 300], 2);
        assert!(tree.nodes.len() < 600);
    }
}
