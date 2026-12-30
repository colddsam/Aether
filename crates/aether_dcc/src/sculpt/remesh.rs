//! Voxel remeshing: samples the signed distance to a closed surface on a grid and builds a
//! new, evenly spaced mesh of quads around it.
//!
//! The extraction is Surface Nets with one vertex per surface sheet in a cell instead of one
//! per cell (dual marching cubes), so thin features do not fuse into non-manifold edges.

use std::collections::HashMap;

use glam::{IVec3, Vec2, Vec3};

use crate::mesh::*;
use crate::ops::DccError;
use crate::render_mesh::RenderMesh;
use crate::sculpt::Bvh;

const MAX_NODES: usize = 16_000_000;

struct Grid {
    origin: Vec3,
    voxel: f32,
    size: [usize; 3],
}

impl Grid {
    fn index(&self, p: [usize; 3]) -> usize {
        p[0] + self.size[0] * (p[1] + self.size[1] * p[2])
    }
    fn position(&self, p: [usize; 3]) -> Vec3 {
        self.origin + Vec3::from_array(p.map(|x| x as f32)) * self.voxel
    }
    /// Nodes between two positions, clamped to the grid.
    fn nodes(&self, min: Vec3, max: Vec3) -> [std::ops::RangeInclusive<usize>; 3] {
        let low = ((min - self.origin) / self.voxel).ceil();
        let high = ((max - self.origin) / self.voxel).floor();
        [0, 1, 2]
            .map(|i| low[i].max(0.0) as usize..=(high[i].max(0.0) as usize).min(self.size[i] - 1))
    }
}

pub fn voxel_remesh(mesh: &BMesh, voxel: f32) -> Result<BMesh, DccError> {
    if mesh.edges.values().any(|e| e.radial.is_none_or(|l| mesh.loops[l].radial_next == l)) {
        return Err("voxel remesh needs a closed mesh: close its holes and remove loose \
                    edges first"
            .into());
    }
    let triangles = RenderMesh::new(mesh);
    let (min, max) = triangles
        .positions
        .iter()
        .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), &p| (a.min(p), b.max(p)));
    if triangles.indices.is_empty() {
        return Err("there are no faces to remesh".into());
    }
    let extent = max - min;
    let counts = (extent / voxel).ceil() + 4.0;
    if counts.x as f64 * counts.y as f64 * counts.z as f64 > MAX_NODES as f64 {
        let smallest = (extent.x as f64 * extent.y as f64 * extent.z as f64 / MAX_NODES as f64)
            .cbrt()
            .max(f64::from(extent.max_element()) / MAX_NODES as f64);
        return Err(DccError::Refused(format!(
            "the voxels are too small for this mesh; try {:.4}",
            smallest * 1.1
        )));
    }
    let grid = Grid {
        // The uneven shift keeps flat sides from lying exactly on grid nodes.
        origin: min - Vec3::new(1.53, 1.51, 1.57) * voxel,
        voxel,
        size: counts.to_array().map(|n| n as usize),
    };
    let inside = inside_nodes(&grid, &triangles);
    let distance = distances(&grid, &triangles);
    let smooth = mesh.faces.values().filter(|f| f.smooth).count() * 2 >= mesh.faces.len();
    let mut out = extract(&grid, &inside, &distance, smooth)?;
    out.mode = mesh.mode;
    if out.faces.is_empty() {
        return Err("the voxels are too large to capture this mesh".into());
    }
    if mesh.has_ties() {
        follow_surface(mesh, &triangles, &mut out, voxel);
    }
    Ok(out)
}

/// Which side of the line from `a` to `b` a point lies on, never 0 and exactly opposite for the
/// reversed line. So triangles that share an edge neither both cover a point nor both miss it.
fn side(a: Vec2, b: Vec2, p: Vec2) -> bool {
    let ordered = |a: Vec2, b: Vec2| {
        let (a, b, p) = (a.as_dvec2(), b.as_dvec2(), p.as_dvec2());
        (b - a).perp_dot(p - a) > 0.0
    };
    if (a.x, a.y) < (b.x, b.y) { ordered(a, b) } else { !ordered(b, a) }
}

/// Winding number test along rows of the grid. Overlapping parts count as one solid.
fn inside_nodes(grid: &Grid, mesh: &RenderMesh) -> Vec<bool> {
    let mut winding = vec![0i16; grid.size.iter().product()];
    for [a, b, c] in mesh.triangles() {
        let flat = [a, b, c].map(|p| Vec2::new(p.y, p.z));
        let normal = (b - a).cross(c - a);
        let [_, ys, zs] = grid.nodes(a.min(b).min(c), a.max(b).max(c));
        for z in zs {
            for y in ys.clone() {
                let row = grid.position([0, y, z]);
                let p = Vec2::new(row.y, row.z);
                let first = side(flat[0], flat[1], p);
                if side(flat[1], flat[2], p) != first || side(flat[2], flat[0], p) != first {
                    continue;
                }
                let toward = p - flat[0];
                let x = a.x - (toward.x * normal.y + toward.y * normal.z) / normal.x;
                // A triangle seen edge-on covers a row only through rounding.
                let x = if x.is_finite() {
                    x.clamp(a.x.min(b.x).min(c.x), a.x.max(b.x).max(c.x))
                } else {
                    a.x
                };
                let node = (((x - grid.origin.x) / grid.voxel).ceil().max(0.0)) as usize;
                if node < grid.size[0] {
                    winding[grid.index([node, y, z])] += if first { -1 } else { 1 };
                }
            }
        }
    }
    let mut inside = Vec::with_capacity(winding.len());
    for row in winding.chunks_exact(grid.size[0]) {
        let mut sum = 0;
        inside.extend(row.iter().map(|w| {
            sum += w;
            sum != 0
        }));
    }
    inside
}

/// Unsigned distance to the surface at all nodes within one voxel of it.
fn distances(grid: &Grid, mesh: &RenderMesh) -> Vec<f32> {
    let mut squared = vec![f32::INFINITY; grid.size.iter().product()];
    let reach = Vec3::splat(grid.voxel * 1.001);
    for t in mesh.triangles() {
        let [a, b, c] = t;
        let [xs, ys, zs] = grid.nodes(a.min(b).min(c) - reach, a.max(b).max(c) + reach);
        for z in zs {
            for y in ys.clone() {
                for x in xs.clone() {
                    let d = triangle_distance_squared(grid.position([x, y, z]), t);
                    let nearest = &mut squared[grid.index([x, y, z])];
                    *nearest = nearest.min(d);
                }
            }
        }
    }
    squared.iter_mut().for_each(|d| *d = d.sqrt());
    squared
}

/// Lets each vertex of the new mesh move like the nearest place on the old one.
fn follow_surface(old: &BMesh, triangles: &RenderMesh, new: &mut BMesh, voxel: f32) {
    new.expect_ties_of(old);
    let bvh = Bvh::new(&triangles.positions, &triangles.indices);
    let whole = old.verts.values().map(|v| v.position.length()).fold(0.0, f32::max) * 2.0 + voxel;
    for v in new.verts.keys().collect::<Vec<_>>() {
        let p = new.position(v);
        let mut best = (f32::INFINITY, [0; 3], [0.0; 3]);
        let mut radius = voxel * 0.5;
        // Vertices lie within about a voxel of the old surface.
        while best.0 > radius * radius && radius < whole * 2.0 {
            radius *= 2.0;
            bvh.for_each_near(p, radius, |t| {
                let corners = triangles.indices.as_chunks::<3>().0[t as usize];
                let points = corners.map(|i| triangles.positions[i as usize]);
                let shares = closest_in_triangle(p, points);
                let distance = distance_squared(p, points, shares);
                // Equally near triangles must not depend on the order of the search.
                if (distance, corners) < (best.0, best.1) {
                    best = (distance, corners, shares);
                }
            });
        }
        let parts = [0, 1, 2].map(|i| (triangles.sources[best.1[i] as usize], best.2[i]));
        new.mix_ties_of(old, v, &parts);
    }
}

fn distance_squared(p: Vec3, corners: [Vec3; 3], shares: [f32; 3]) -> f32 {
    // Relative to the point, which keeps the result precise.
    corners.iter().zip(shares).map(|(&c, share)| (c - p) * share).sum::<Vec3>().length_squared()
}

fn triangle_distance_squared(p: Vec3, corners: [Vec3; 3]) -> f32 {
    distance_squared(p, corners, closest_in_triangle(p, corners))
}

/// Shares of the corners in the closest point, by Voronoi regions, after Ericson's "Real-Time
/// Collision Detection".
fn closest_in_triangle(p: Vec3, [a, b, c]: [Vec3; 3]) -> [f32; 3] {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return [1.0 - v, v, 0.0];
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [1.0 - w, 0.0, w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0.0, 1.0 - w, w];
    }
    let sum = va + vb + vc;
    if sum == 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let (v, w) = (vb / sum, vc / sum);
    [1.0 - v - w, v, w]
}

// ---- cell topology ---------------------------------------------------------------------
//
// Corner `i` of a cell lies at offset `(i & 1, i >> 1 & 1, i >> 2)`. Edge `4 * axis + u + 2 * v`
// runs along `axis`, at offset `u` on the next axis and `v` on the one after. Face
// `2 * axis + side` is perpendicular to `axis`.

const NO_PATCH: u8 = 255;
/// The surface sheet that crosses each edge of a cell.
type Patches = [u8; 12];

fn edge_corners(edge: usize) -> [usize; 2] {
    let axis = edge / 4;
    let first = (edge & 1) << ((axis + 1) % 3) | (edge >> 1 & 1) << ((axis + 2) % 3);
    [first, first | 1 << axis]
}

/// The four corners around a face, and the edges from each to the next.
fn face_ring(face: usize) -> ([usize; 4], [usize; 4]) {
    let (axis, side) = (face / 2, face & 1);
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let corners = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(a, b)| side << axis | a << u | b << v);
    let edges = [0, 1, 2, 3].map(|i| {
        let pair = [corners[i], corners[(i + 1) % 4]];
        (0..12)
            .find(|&e| {
                let [a, b] = edge_corners(e);
                pair == [a, b] || pair == [b, a]
            })
            .unwrap_or_default()
    });
    (corners, edges)
}

struct Cells {
    faces: [([usize; 4], [usize; 4]); 6],
    /// Sheets for every combination of inside corners.
    patches: Vec<Patches>,
}

impl Cells {
    fn new() -> Self {
        let mut cells = Self { faces: std::array::from_fn(face_ring), patches: Vec::new() };
        cells.patches = (0..256).map(|signs| cells.join(signs, 0)).collect();
        cells
    }

    fn is_ambiguous(&self, signs: usize, face: usize) -> bool {
        let inside = self.faces[face].0.map(|c| signs >> c & 1);
        inside[0] == inside[2] && inside[1] == inside[3] && inside[0] != inside[1]
    }

    /// Joins crossed edges that the surface connects across the cell's faces. On ambiguous
    /// faces it separates the inside corners, or the outside ones if the face is in `flipped`.
    fn join(&self, signs: usize, flipped: u8) -> Patches {
        let crossed = |e: usize| {
            let [a, b] = edge_corners(e);
            (signs >> a ^ signs >> b) & 1 == 1
        };
        let mut patch: Patches =
            std::array::from_fn(|e| if crossed(e) { e as u8 } else { NO_PATCH });
        let mut unite = |a: usize, b: usize| {
            let (keep, drop) = (patch[a].min(patch[b]), patch[a].max(patch[b]));
            patch.iter_mut().filter(|p| **p == drop).for_each(|p| *p = keep);
        };
        for (face, (corners, edges)) in self.faces.iter().enumerate() {
            if self.is_ambiguous(signs, face) {
                let separate = usize::from(flipped >> face & 1 == 0);
                for i in (0..4).filter(|&i| signs >> corners[i] & 1 == separate) {
                    unite(edges[i], edges[(i + 3) % 4]);
                }
            } else {
                let mut cut = edges.iter().copied().filter(|&e| crossed(e));
                if let (Some(a), Some(b)) = (cut.next(), cut.next()) {
                    unite(a, b);
                }
            }
        }
        patch
    }

    /// True if both crossings of an ambiguous face belong to the same sheet.
    fn pinches(&self, signs: usize, face: usize) -> bool {
        let patches = &self.patches[signs];
        let sheets = self.faces[face].1.map(|e| patches[e]);
        self.is_ambiguous(signs, face) && sheets.iter().all(|&s| s == sheets[0])
    }
}

fn extract(
    grid: &Grid,
    inside: &[bool],
    distance: &[f32],
    smooth: bool,
) -> Result<BMesh, DccError> {
    let cells = Cells::new();
    let [nx, ny, nz] = grid.size;
    let corner = |cell: [usize; 3], c: usize| {
        grid.index([cell[0] + (c & 1), cell[1] + (c >> 1 & 1), cell[2] + (c >> 2)])
    };
    let mut active: Vec<([usize; 3], usize)> = Vec::new();
    let mut signs_of: HashMap<usize, usize> = HashMap::new();
    for z in 0..nz - 1 {
        for y in 0..ny - 1 {
            for x in 0..nx - 1 {
                let cell = [x, y, z];
                let signs =
                    (0..8).fold(0, |bits, c| bits | usize::from(inside[corner(cell, c)]) << c);
                if signs != 0 && signs != 255 {
                    active.push((cell, signs));
                    signs_of.insert(grid.index(cell), signs);
                }
            }
        }
    }

    let mut mesh = BMesh::default();
    let mut verts: HashMap<usize, [Option<VertId>; 12]> = HashMap::with_capacity(active.len());
    for &(cell, signs) in &active {
        // Two cells that both pinch at their common face would share an edge between four
        // faces. Connecting the face the other way in both of them separates the sheets.
        let mut flipped = 0u8;
        for face in (0..6).filter(|&f| cells.pinches(signs, f)) {
            let mut other = IVec3::from_array(cell.map(|x| x as i32));
            other[face / 2] += if face & 1 == 1 { 1 } else { -1 };
            if other.min_element() < 0 {
                continue;
            }
            let other = grid.index(other.to_array().map(|x| x as usize));
            if signs_of.get(&other).is_some_and(|&s| cells.pinches(s, face ^ 1)) {
                flipped |= 1 << face;
            }
        }
        let patches = if flipped == 0 { cells.patches[signs] } else { cells.join(signs, flipped) };
        let mut of_edge = [None; 12];
        for patch in 0..12u8 {
            let (mut sum, mut count) = (Vec3::ZERO, 0.0);
            for e in (0..12).filter(|&e| patches[e] == patch) {
                let ends = edge_corners(e);
                let [a, b] = ends.map(|c| {
                    grid.position([cell[0] + (c & 1), cell[1] + (c >> 1 & 1), cell[2] + (c >> 2)])
                });
                let [da, db] = ends.map(|c| distance[corner(cell, c)]);
                let t = da / (da + db);
                sum += a.lerp(b, if t.is_finite() { t } else { 0.5 });
                count += 1.0;
            }
            if count > 0.0 {
                let v = mesh.make_vert(sum / count);
                for e in (0..12).filter(|&e| patches[e] == patch) {
                    of_edge[e] = Some(v);
                }
            }
        }
        verts.insert(grid.index(cell), of_edge);
    }

    // Every crossed grid edge becomes a quad between the four cells around it. Each cell
    // adds those of its edges that start at its first corner.
    for &(cell, signs) in &active {
        for axis in 0..3 {
            let (starts_inside, ends_inside) = (signs & 1 == 1, signs >> (1 << axis) & 1 == 1);
            if starts_inside == ends_inside {
                continue;
            }
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let quad = [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(a, b)| {
                let mut around = cell;
                around[u] = around[u].wrapping_sub(a);
                around[v] = around[v].wrapping_sub(b);
                if around[u] == usize::MAX || around[v] == usize::MAX {
                    return None;
                }
                verts.get(&grid.index(around))?[4 * axis + a + 2 * b]
            });
            let [Some(a), Some(b), Some(c), Some(d)] = quad else {
                return Err("the surface reaches the border of the voxel grid".into());
            };
            let f = mesh.make_face(&if starts_inside { [a, b, c, d] } else { [d, c, b, a] })?;
            mesh.faces[f].smooth = smooth;
        }
    }
    Ok(mesh)
}
