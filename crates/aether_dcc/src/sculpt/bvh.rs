//! A bounding volume hierarchy over triangles that can follow a deforming mesh.
//!
//! The tree does not own the geometry: every call takes the positions and indices it was
//! built from.

use glam::Vec3;

const LEAF_TRIANGLES: usize = 16;
/// Halving 2^32 triangles never goes deeper than this.
const MAX_DEPTH: usize = 40;

#[derive(Clone, Copy, Debug)]
struct Node {
    min: Vec3,
    /// First triangle of a leaf in `order`, or the left child, which the right one follows.
    first: u32,
    max: Vec3,
    /// Number of triangles, or 0 for an inner node.
    count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// Distance in units of the ray direction.
    pub t: f32,
    pub triangle: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Bvh {
    /// Children always come after their parent.
    nodes: Vec<Node>,
    order: Vec<u32>,
    /// The leaf of each triangle.
    leaf: Vec<u32>,
    dirty: Vec<bool>,
}

fn corners(positions: &[Vec3], indices: &[u32], triangle: u32) -> [Vec3; 3] {
    let i = triangle as usize * 3;
    [0, 1, 2].map(|k| positions[indices[i + k] as usize])
}

/// Entry distance of a ray into a box. `inverse` holds the reciprocals of the direction.
fn enter_box(node: &Node, origin: Vec3, inverse: Vec3, limit: f32) -> Option<f32> {
    let (a, b) = ((node.min - origin) * inverse, (node.max - origin) * inverse);
    let (mut near, mut far) = (0.0f32, limit);
    for i in 0..3 {
        // Rust's min and max ignore NaN, which arises for rays lying in a side of the box.
        near = near.max(a[i].min(b[i]));
        far = far.min(a[i].max(b[i]));
    }
    // The tolerance keeps flat boxes from being missed through rounding.
    (near <= far * 1.000_001 + 1e-12).then_some(near)
}

/// Moller-Trumbore, hitting both sides.
fn hit_triangle(origin: Vec3, direction: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = direction.cross(e2);
    let det = e1.dot(p);
    if det == 0.0 {
        return None;
    }
    let s = origin - a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = direction.dot(q) / det;
    let t = e2.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t >= 0.0).then_some(t)
}

impl Bvh {
    pub fn new(positions: &[Vec3], indices: &[u32]) -> Self {
        let count = indices.len() / 3;
        let mut order: Vec<u32> = (0..count as u32).collect();
        let centers: Vec<Vec3> =
            order.iter().map(|&t| corners(positions, indices, t).iter().sum::<Vec3>()).collect();
        let empty = Node { min: Vec3::INFINITY, max: Vec3::NEG_INFINITY, first: 0, count: 0 };
        let mut nodes = Vec::with_capacity(count / LEAF_TRIANGLES * 4 + 1);
        let mut leaf = vec![0; count];
        nodes.push(empty);
        let mut open = vec![(0usize, 0..count)];
        while let Some((node, range)) = open.pop() {
            if range.len() <= LEAF_TRIANGLES {
                order[range.clone()].iter().for_each(|&t| leaf[t as usize] = node as u32);
                nodes[node].first = range.start as u32;
                nodes[node].count = range.len() as u32;
                continue;
            }
            // Splitting at the median keeps the depth, and so the traversal stack, bounded.
            let slice = &mut order[range.clone()];
            let (min, max) = slice.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |b, &t| {
                (b.0.min(centers[t as usize]), b.1.max(centers[t as usize]))
            });
            let axis = (max - min).max_position();
            let half = slice.len() / 2;
            slice.select_nth_unstable_by(half, |&a, &b| {
                centers[a as usize][axis].total_cmp(&centers[b as usize][axis])
            });
            let left = nodes.len();
            nodes[node].first = left as u32;
            nodes.extend([empty; 2]);
            open.push((left, range.start..range.start + half));
            open.push((left + 1, range.start + half..range.end));
        }
        let mut bvh = Self { dirty: vec![true; nodes.len()], nodes, order, leaf };
        bvh.refit(positions, indices);
        bvh
    }

    /// Notes that a corner of the triangle moved.
    pub fn mark(&mut self, triangle: u32) {
        self.dirty[self.leaf[triangle as usize] as usize] = true;
    }

    pub fn mark_all(&mut self) {
        self.dirty.fill(true);
    }

    /// Updates the boxes around marked triangles. Does not allocate.
    pub fn refit(&mut self, positions: &[Vec3], indices: &[u32]) {
        for i in (0..self.nodes.len()).rev() {
            let node = self.nodes[i];
            let first = node.first as usize;
            let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
            if node.count > 0 {
                if !self.dirty[i] {
                    continue;
                }
                for &t in &self.order[first..first + node.count as usize] {
                    for p in corners(positions, indices, t) {
                        (min, max) = (min.min(p), max.max(p));
                    }
                }
            } else if first > 0 {
                if !(self.dirty[first] || self.dirty[first + 1]) {
                    continue;
                }
                self.dirty[i] = true;
                let (a, b) = (&self.nodes[first], &self.nodes[first + 1]);
                (min, max) = (a.min.min(b.min), a.max.max(b.max));
            }
            (self.nodes[i].min, self.nodes[i].max) = (min, max);
        }
        self.dirty.fill(false);
    }

    /// The nearest triangle hit by the ray before `limit`. Does not allocate.
    pub fn raycast(
        &self,
        positions: &[Vec3],
        indices: &[u32],
        origin: Vec3,
        direction: Vec3,
        limit: f32,
    ) -> Option<Hit> {
        let inverse = direction.recip();
        let mut best: Option<Hit> = None;
        let mut limit = limit;
        let mut stack = [(0u32, 0.0f32); MAX_DEPTH];
        let mut top = 0;
        if let Some(root) = self.nodes.first()
            && let Some(t) = enter_box(root, origin, inverse, limit)
        {
            stack[0] = (0, t);
            top = 1;
        }
        while top > 0 {
            top -= 1;
            let (index, entered) = stack[top];
            if entered > limit {
                continue;
            }
            let node = &self.nodes[index as usize];
            let first = node.first as usize;
            if node.count > 0 {
                for &triangle in &self.order[first..first + node.count as usize] {
                    let points = corners(positions, indices, triangle);
                    if let Some(t) = hit_triangle(origin, direction, points)
                        && t < limit
                    {
                        limit = t;
                        best = Some(Hit { t, triangle });
                    }
                }
                continue;
            }
            if first == 0 {
                continue;
            }
            let enter = |i: usize| enter_box(&self.nodes[i], origin, inverse, limit);
            let (left, right) = (enter(first), enter(first + 1));
            let (l, r) = (first as u32, first as u32 + 1);
            // The nearer child is pushed last, so it is searched first.
            let children = match (left, right) {
                (Some(a), Some(b)) if a <= b => [Some((r, b)), Some((l, a))],
                (a, b) => [a.map(|t| (l, t)), b.map(|t| (r, t))],
            };
            for child in children.into_iter().flatten() {
                stack[top] = child;
                top += 1;
            }
        }
        best
    }

    /// Visits the triangles of every leaf that touches a sphere: all triangles within the
    /// sphere, and some near it. Does not allocate.
    pub fn for_each_near(&self, center: Vec3, radius: f32, mut visit: impl FnMut(u32)) {
        let touches = |n: &Node| {
            center.clamp(n.min.min(n.max), n.max.max(n.min)).distance_squared(center)
                <= radius * radius
        };
        let mut stack = [0u32; MAX_DEPTH];
        let mut top = usize::from(self.nodes.first().is_some_and(touches));
        while top > 0 {
            top -= 1;
            let node = &self.nodes[stack[top] as usize];
            let first = node.first as usize;
            if node.count > 0 {
                self.order[first..first + node.count as usize].iter().for_each(|&t| visit(t));
            } else if first > 0 {
                for child in [first, first + 1] {
                    if touches(&self.nodes[child]) {
                        stack[top] = child as u32;
                        top += 1;
                    }
                }
            }
        }
    }
}
