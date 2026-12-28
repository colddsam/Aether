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
}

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
        let corners: Vec<[Vec3; 3]> = chosen(error).flat_map(|m| mesh.triangles_of(m)).collect();
        let boxes: Vec<Aabb> = corners.iter().map(|c| Aabb::from_points(*c)).collect();
        let mut tree = TreeBuilder::default();
        tree.build(&boxes, 4);
        let triangles = tree.order.iter().map(|&i| {
            let [a, b, c] = corners[i as usize];
            RayTriangle {
                corner: a.extend(0.0).into(),
                e1: (b - a).extend(0.0).into(),
                e2: (c - a).extend(0.0).into(),
            }
        });
        Self { triangles: triangles.collect(), nodes: tree.nodes, error }
    }
}

/// All instances that rays can hit.
#[derive(Default)]
pub struct RayScene {
    instances: Vec<RayInstance>,
    bounds: Vec<Aabb>,
    /// What the current tree was built from.
    built: Vec<RayInstance>,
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
        });
        self.bounds.push(bounds.transformed(&world));
    }

    /// Rebuilds the tree if anything changed. Returns whether the buffers were replaced.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        if self.buffers.is_some() && self.instances == self.built {
            return false;
        }
        self.built.clone_from(&self.instances);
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
    fn equal_boxes_do_not_recurse_forever() {
        let mut tree = TreeBuilder::default();
        tree.build(&[Aabb { min: Vec3::ZERO, max: Vec3::ONE }; 300], 2);
        assert!(tree.nodes.len() < 600);
    }
}
