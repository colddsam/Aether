//! Triangles of level geometry in a tree of boxes.

use aether_core::Aabb;
use glam::Vec3;

use crate::gjk::on_triangle;

const LEAF: u32 = 4;

#[derive(Clone, Copy, Debug)]
struct Node {
    bounds: Aabb,
    /// First triangle of a leaf, or the second child of an inner node; the first one follows it.
    first: u32,
    /// Triangles of a leaf. 0 for inner nodes.
    count: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Triangle {
    pub corners: [Vec3; 3],
    pub normal: Vec3,
    /// Whether things can touch the edge that starts at each corner. They cannot where the
    /// surface goes on flat or folds inwards, or they would trip over it.
    pub edges: [bool; 3],
}

#[derive(Clone, Debug, Default)]
pub struct TriMesh {
    pub triangles: Vec<Triangle>,
    nodes: Vec<Node>,
}

fn overlaps(a: &Aabb, b: &Aabb) -> bool {
    a.min.cmple(b.max).all() && b.min.cmple(a.max).all()
}

impl TriMesh {
    /// `None` if there is no triangle with an area.
    pub fn new(positions: &[Vec3], indices: &[u32]) -> Option<Self> {
        let mut triangles = Vec::with_capacity(indices.len() / 3);
        for t in indices.as_chunks::<3>().0 {
            let corners @ [a, b, c] = t.map(|i| positions[i as usize]);
            if let Some(normal) = (b - a).cross(c - a).try_normalize() {
                triangles.push(Triangle { corners, normal, edges: [true; 3] });
            }
        }
        if triangles.is_empty() {
            return None;
        }
        find_flat_edges(&mut triangles);
        let mut mesh = Self { triangles, nodes: Vec::new() };
        mesh.build(0, mesh.triangles.len());
        Some(mesh)
    }

    fn build(&mut self, start: usize, end: usize) {
        let part = &mut self.triangles[start..end];
        let bounds = Aabb::from_points(part.iter().flat_map(|t| t.corners));
        let index = self.nodes.len();
        let count = (end - start) as u32;
        self.nodes.push(Node { bounds, first: start as u32, count });
        if count <= LEAF {
            return;
        }
        let size = bounds.half_size();
        let axis = if size.x >= size.y.max(size.z) { 0 } else { 1 + usize::from(size.z > size.y) };
        let middle = part.len() / 2;
        let key = |t: &Triangle| t.corners.iter().map(|c| c[axis]).sum::<f32>();
        part.select_nth_unstable_by(middle, |a, b| key(a).total_cmp(&key(b)));
        self.build(start, start + middle);
        self.nodes[index] = Node { bounds, first: self.nodes.len() as u32, count: 0 };
        self.build(start + middle, end);
    }

    pub fn bounds(&self) -> Aabb {
        self.nodes[0].bounds
    }

    /// Visits triangles near a box.
    pub fn near(&self, bounds: &Aabb, mut visit: impl FnMut(u32, &Triangle)) {
        let mut stack = [0u32; 48];
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth];
            let node = &self.nodes[index as usize];
            if !overlaps(&node.bounds, bounds) {
                continue;
            }
            if node.count == 0 {
                stack[depth] = node.first;
                stack[depth + 1] = index + 1;
                depth += 2;
                continue;
            }
            for i in node.first..node.first + node.count {
                let t = &self.triangles[i as usize];
                let min = t.corners[0].min(t.corners[1]).min(t.corners[2]);
                let max = t.corners[0].max(t.corners[1]).max(t.corners[2]);
                if overlaps(&Aabb { min, max }, bounds) {
                    visit(i, t);
                }
            }
        }
    }

    /// Distance and normal of the first hit of a ray, on either side of a triangle.
    pub fn ray(&self, origin: Vec3, direction: Vec3, reach: f32) -> Option<(f32, Vec3)> {
        let inverse = direction.recip();
        let mut best = (reach, None);
        let mut stack = [0u32; 48];
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth];
            let node = &self.nodes[index as usize];
            if !ray_hits_box(&node.bounds, origin, inverse, best.0) {
                continue;
            }
            if node.count == 0 {
                stack[depth] = node.first;
                stack[depth + 1] = index + 1;
                depth += 2;
                continue;
            }
            for t in &self.triangles[node.first as usize..(node.first + node.count) as usize] {
                if let Some(distance) = ray_triangle(&t.corners, origin, direction)
                    && distance <= best.0
                {
                    let normal = if t.normal.dot(direction) > 0.0 { -t.normal } else { t.normal };
                    best = (distance, Some(normal));
                }
            }
        }
        best.1.map(|normal| (best.0, normal))
    }

    /// The closest triangle to a point within `reach`: height above its plane, or distance where
    /// it is beside it, and the direction away from it.
    pub fn project(&self, point: Vec3, reach: f32) -> Option<(f32, Vec3)> {
        let bounds = Aabb { min: point - reach, max: point + reach };
        let mut best = (reach * reach, None);
        self.near(&bounds, |_, t| {
            let [a, b, c] = t.corners.map(|p| p - point);
            let [u, v, w] = on_triangle(a, b, c);
            let to = a * u + b * v + c * w;
            let distance = to.length_squared();
            if distance < best.0 {
                let height = -to.dot(t.normal);
                let away = (-to).try_normalize().unwrap_or(t.normal);
                let normal = if away.dot(t.normal) > 0.2 { away } else { t.normal };
                let height = if height >= 0.0 { distance.sqrt() } else { -distance.sqrt() };
                best = (distance, Some((height, normal)));
            }
        });
        best.1
    }
}

pub fn ray_hits_box(bounds: &Aabb, origin: Vec3, inverse: Vec3, reach: f32) -> bool {
    let (a, b) = ((bounds.min - origin) * inverse, (bounds.max - origin) * inverse);
    let near = a.min(b).max_element().max(0.0);
    near <= a.max(b).min_element().min(reach)
}

fn ray_triangle([a, b, c]: &[Vec3; 3], origin: Vec3, direction: Vec3) -> Option<f32> {
    let (ab, ac) = (*b - *a, *c - *a);
    let p = direction.cross(ac);
    let determinant = ab.dot(p);
    if determinant.abs() < 1e-12 {
        return None;
    }
    let to = origin - *a;
    let u = to.dot(p) / determinant;
    let q = to.cross(ab);
    let v = direction.dot(q) / determinant;
    let distance = ac.dot(q) / determinant;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && distance >= 0.0).then_some(distance)
}

/// Marks edges between triangles that are flat or folded inwards.
fn find_flat_edges(triangles: &mut [Triangle]) {
    // Corners are split where shading differs, so edges are matched by their positions.
    let key = |p: Vec3| p.to_array().map(|v| (v + 0.0).to_bits());
    let mut edges: Vec<([[u32; 3]; 2], u32, u8)> = Vec::with_capacity(triangles.len() * 3);
    for (i, t) in triangles.iter().enumerate() {
        for e in 0..3 {
            let (a, b) = (key(t.corners[e]), key(t.corners[(e + 1) % 3]));
            edges.push(([a.min(b), a.max(b)], i as u32, e as u8));
        }
    }
    edges.sort_unstable();
    for pair in edges.chunk_by(|a, b| a.0 == b.0) {
        let &[(_, t, e), (_, u, f)] = pair else { continue };
        let (first, second) = (&triangles[t as usize], &triangles[u as usize]);
        let far = second.corners[(f as usize + 2) % 3];
        let above = first.normal.dot(far - first.corners[e as usize]);
        let reach = (far - first.corners[e as usize]).length();
        // Consistent triangles run along a shared edge in opposite directions.
        let consistent = first.corners[e as usize] != second.corners[f as usize];
        if consistent && above > -0.01 * reach {
            triangles[t as usize].edges[e as usize] = false;
            triangles[u as usize].edges[f as usize] = false;
        }
    }
}
