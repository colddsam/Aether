//! Convex hulls.

use aether_core::Aabb;
use aether_core::asset::bytes::{Damaged, Decoder, Encoder};
use glam::{Vec3, Vec4};

/// Vertices that a hull has at most. Colliding with more costs much and shows little.
pub const MAX_VERTICES: usize = 48;

#[derive(Clone, Copy, Debug)]
pub struct Face {
    /// Points out of the hull.
    pub normal: Vec3,
    /// Points on the plane have `normal.dot(point) == offset`.
    pub offset: f32,
    /// Its corners in [`Hull::loops`], counterclockwise from outside.
    pub first: u32,
    pub count: u32,
}

/// A convex solid.
#[derive(Clone, Debug, Default)]
pub struct Hull {
    pub points: Vec<Vec3>,
    pub faces: Vec<Face>,
    pub loops: Vec<u32>,
    /// The points again: x, y and z of four at a time. The last is repeated to fill up.
    pub blocks: Vec<[Vec4; 3]>,
}

struct Triangle {
    corners: [u32; 3],
    normal: Vec3,
    offset: f32,
    /// Points outside of this plane that belong to no other face.
    outside: Vec<u32>,
}

impl Triangle {
    fn new(points: &[Vec3], corners: [u32; 3]) -> Option<Self> {
        let [a, b, c] = corners.map(|i| points[i as usize]);
        let normal = (b - a).cross(c - a).try_normalize()?;
        let offset = normal.dot((a + b + c) / 3.0);
        Some(Self { corners, normal, offset, outside: Vec::new() })
    }
    fn height(&self, p: Vec3) -> f32 {
        self.normal.dot(p) - self.offset
    }
}

fn farthest(points: &[Vec3], measure: impl Fn(Vec3) -> f32) -> (usize, f32) {
    let mut best = (0, f32::MIN);
    for (i, &p) in points.iter().enumerate() {
        let value = measure(p);
        if value > best.1 {
            best = (i, value);
        }
    }
    best
}

impl Hull {
    /// Wraps points. Uses at most [`MAX_VERTICES`] of them, the ones that stand out most, and
    /// gives flat sets a little thickness. `None` if there are fewer than three different points.
    pub fn new(points: &[Vec3]) -> Option<Self> {
        let bounds = Aabb::from_points(points.iter().copied());
        let size = bounds.half_size().length() * 2.0;
        if !size.is_finite() || size <= 1e-6 {
            return None;
        }
        let tolerance = size * 1e-4;
        let (a, _) = farthest(points, |p| -(p.x + p.y * 0.37 + p.z * 0.11));
        let (b, _) = farthest(points, |p| p.distance_squared(points[a]));
        let along = (points[b] - points[a]).normalize_or_zero();
        let from_line = |p: Vec3| (p - points[a]).reject_from_normalized(along).length_squared();
        let (c, area) = farthest(points, from_line);
        if area.sqrt() <= tolerance {
            return None;
        }
        let normal = along.cross(points[c] - points[a]).normalize();
        let (d, height) = farthest(points, |p| normal.dot(p - points[a]).abs());
        if height <= tolerance {
            let half = normal * (size * 0.005).max(5e-4);
            let thick: Vec<Vec3> = points.iter().flat_map(|&p| [p - half, p + half]).collect();
            return Self::new(&thick);
        }

        let mut corners = [a as u32, b as u32, c as u32, d as u32];
        if normal.dot(points[d] - points[a]) > 0.0 {
            corners.swap(1, 2);
        }
        let [a, b, c, d] = corners;
        let mut faces: Vec<Triangle> = [[a, b, c], [a, d, b], [b, d, c], [c, d, a]]
            .into_iter()
            .filter_map(|t| Triangle::new(points, t))
            .collect();
        let assign = |faces: &mut [Triangle], point: u32| {
            let mut best = (tolerance, None);
            for (i, f) in faces.iter().enumerate() {
                let height = f.height(points[point as usize]);
                if height > best.0 {
                    best = (height, Some(i));
                }
            }
            if let (_, Some(i)) = best {
                faces[i].outside.push(point);
            }
        };
        (0..points.len() as u32).for_each(|p| assign(&mut faces, p));

        let mut used = 4;
        let mut loose = Vec::new();
        let mut horizon: Vec<[u32; 2]> = Vec::new();
        while used < MAX_VERTICES {
            let mut best = (tolerance, None);
            for f in &faces {
                for &p in &f.outside {
                    let height = f.height(points[p as usize]);
                    if height > best.0 {
                        best = (height, Some(p));
                    }
                }
            }
            let (_, Some(point)) = best else { break };
            let position = points[point as usize];
            horizon.clear();
            let mut i = 0;
            while i < faces.len() {
                if faces[i].height(position) <= tolerance * 0.1 {
                    i += 1;
                    continue;
                }
                let face = faces.swap_remove(i);
                loose.extend(face.outside);
                let [a, b, c] = face.corners;
                for edge in [[a, b], [b, c], [c, a]] {
                    // An edge between two removed faces comes up once in each direction.
                    match horizon.iter().position(|e| *e == [edge[1], edge[0]]) {
                        Some(twin) => drop(horizon.swap_remove(twin)),
                        None => horizon.push(edge),
                    }
                }
            }
            faces.extend(horizon.iter().filter_map(|&[a, b]| Triangle::new(points, [a, b, point])));
            for p in loose.drain(..) {
                if p != point {
                    assign(&mut faces, p);
                }
            }
            used += 1;
        }
        Self::from_triangles(points, &faces, size)
    }

    /// Joins triangles in the same plane, so that contacts see whole faces.
    fn from_triangles(source: &[Vec3], triangles: &[Triangle], size: f32) -> Option<Self> {
        let mut corners: Vec<u32> = triangles.iter().flat_map(|t| t.corners).collect();
        corners.sort_unstable();
        corners.dedup();
        let mut hull = Self::default();
        hull.points.extend(corners.iter().map(|&i| source[i as usize]));
        let near = size * 1e-3;
        for t in triangles {
            let known = hull
                .faces
                .iter()
                .any(|f| f.normal.dot(t.normal) > 0.9995 && (f.offset - t.offset).abs() < near);
            if known {
                continue;
            }
            let offset = hull.points.iter().map(|p| p.dot(t.normal)).fold(f32::MIN, f32::max);
            let on_plane = |p: &Vec3| offset - p.dot(t.normal) < near;
            let mut ring: Vec<u32> = (0..hull.points.len() as u32)
                .filter(|&i| on_plane(&hull.points[i as usize]))
                .collect();
            let middle =
                ring.iter().map(|&i| hull.points[i as usize]).sum::<Vec3>() / ring.len() as f32;
            let (x, y) = t.normal.any_orthonormal_pair();
            let angle = |i: u32| {
                let p = hull.points[i as usize] - middle;
                p.dot(y).atan2(p.dot(x))
            };
            ring.sort_by(|&a, &b| angle(a).total_cmp(&angle(b)));
            if ring.len() < 3 {
                continue;
            }
            hull.faces.push(Face {
                normal: t.normal,
                offset,
                first: hull.loops.len() as u32,
                count: ring.len() as u32,
            });
            hull.loops.extend(ring);
        }
        hull.fill_blocks();
        (hull.faces.len() >= 4).then_some(hull)
    }

    /// The form in which exported games store the pieces of a mesh.
    pub fn list_to_bytes(hulls: &[Self]) -> Vec<u8> {
        let mut out = Encoder::default();
        out.number(hulls.len() as u32);
        for hull in hulls {
            out.list(&hull.points).list(&hull.loops).number(hull.faces.len() as u32);
            for f in &hull.faces {
                out.list(&[f.normal.x, f.normal.y, f.normal.z, f.offset]);
                out.number(f.first).number(f.count);
            }
        }
        out.finish()
    }

    pub fn list_from_bytes(bytes: &[u8]) -> Result<Vec<Self>, Damaged> {
        let mut from = Decoder::new(bytes);
        let mut hulls = Vec::new();
        for _ in 0..from.number()? {
            let (points, loops): (Vec<Vec3>, Vec<u32>) = (from.list()?, from.list()?);
            let mut faces = Vec::new();
            for _ in 0..from.number()? {
                let [x, y, z, offset] = from.list()?.try_into().map_err(|_| Damaged)?;
                let normal = Vec3::new(x, y, z);
                faces.push(Face { normal, offset, first: from.number()?, count: from.number()? });
            }
            let mut hull = Self { points, faces, loops, blocks: Vec::new() };
            let is_valid = !hull.points.is_empty()
                && hull.points.len() <= MAX_VERTICES
                && hull.loops.iter().all(|&i| (i as usize) < hull.points.len())
                && hull.faces.iter().all(|f| {
                    f.count >= 3 && f.first as usize + f.count as usize <= hull.loops.len()
                });
            if !is_valid {
                return Err(Damaged);
            }
            hull.fill_blocks();
            hulls.push(hull);
        }
        from.finish()?;
        Ok(hulls)
    }

    fn fill_blocks(&mut self) {
        let points = &self.points;
        self.blocks.clear();
        self.blocks.extend(points.chunks(4).map(|four| {
            let at = |i: usize| four[i.min(four.len() - 1)];
            let p = [at(0), at(1), at(2), at(3)];
            [p.map(|p| p.x), p.map(|p| p.y), p.map(|p| p.z)].map(Vec4::from_array)
        }));
    }

    pub fn corners(&self, face: &Face) -> impl ExactSizeIterator<Item = Vec3> + '_ {
        let range = face.first as usize..(face.first + face.count) as usize;
        self.loops[range].iter().map(|&i| self.points[i as usize])
    }

    /// The same solid stretched along the axes. `None` if that makes it flat.
    pub fn scaled(&self, scale: Vec3) -> Option<Self> {
        let points: Vec<Vec3> = self.points.iter().map(|&p| p * scale).collect();
        if scale.to_array().iter().any(|s| s.abs() < 1e-6) {
            return Self::new(&points);
        }
        let mirrored = scale.x * scale.y * scale.z < 0.0;
        let mut out = Self { points, blocks: Vec::new(), ..self.clone() };
        out.fill_blocks();
        for f in &mut out.faces {
            f.normal = (f.normal / scale).normalize();
            let ring = f.first as usize..(f.first + f.count) as usize;
            if mirrored {
                out.loops[ring.clone()].reverse();
            }
            let on = out.loops[ring].iter().map(|&i| out.points[i as usize].dot(f.normal));
            f.offset = on.fold(f32::MIN, f32::max);
        }
        Some(out)
    }

    pub fn bounds(&self) -> Aabb {
        Aabb::from_points(self.points.iter().copied())
    }

    /// Height above the plane that the point is farthest outside of, or least inside.
    pub fn height(&self, point: Vec3) -> (f32, Vec3) {
        let mut best = (f32::MIN, Vec3::Y);
        for f in &self.faces {
            let height = f.normal.dot(point) - f.offset;
            if height > best.0 {
                best = (height, f.normal);
            }
        }
        best
    }

    /// Triangles that cover the surface.
    pub fn triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        self.faces.iter().flat_map(move |f| {
            let ring = &self.loops[f.first as usize..(f.first + f.count) as usize];
            (1..ring.len() - 1)
                .map(move |i| [ring[0], ring[i], ring[i + 1]].map(|v| self.points[v as usize]))
        })
    }

    pub fn volume(&self) -> f32 {
        let Some(&origin) = self.points.first() else { return 0.0 };
        let six: f32 = self
            .triangles()
            .map(|[a, b, c]| (a - origin).dot((b - origin).cross(c - origin)))
            .sum();
        six / 6.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube() -> Vec<Vec3> {
        let corner = |i: usize| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32);
        let mut points: Vec<Vec3> = (0..8).map(corner).collect();
        // Inside, on a face and on an edge.
        points.extend([Vec3::splat(0.5), Vec3::new(0.3, 0.6, 1.0), Vec3::new(0.5, 0.0, 0.0)]);
        points
    }

    #[test]
    fn a_cube_has_six_square_faces() {
        let hull = Hull::new(&cube()).unwrap();
        assert_eq!((hull.points.len(), hull.faces.len()), (8, 6));
        assert!(hull.faces.iter().all(|f| f.count == 4));
        assert!((hull.volume() - 1.0).abs() < 1e-4);
        for f in &hull.faces {
            let p: Vec<Vec3> = hull.corners(f).collect();
            assert!((p[1] - p[0]).cross(p[2] - p[0]).dot(f.normal) > 0.0, "counterclockwise");
        }
        let mirrored = hull.scaled(Vec3::new(-2.0, 1.0, 1.0)).unwrap();
        assert!((mirrored.volume() - 2.0).abs() < 1e-4, "{}", mirrored.volume());
    }

    #[test]
    fn hulls_of_round_and_flat_sets() {
        let sphere: Vec<Vec3> = (0..5000)
            .map(|i| {
                let y = 1.0 - 2.0 * (i as f32 + 0.5) / 5000.0;
                let (s, c) = (i as f32 * 2.399_963).sin_cos();
                let r = (1.0 - y * y).sqrt();
                Vec3::new(r * c, y, r * s)
            })
            .collect();
        let hull = Hull::new(&sphere).unwrap();
        assert!(hull.points.len() <= MAX_VERTICES);
        assert!((3.5..4.19).contains(&hull.volume()), "{}", hull.volume());
        for &p in &sphere {
            assert!(hull.height(p).0 < 0.12);
        }
        let square = [Vec3::ZERO, Vec3::X, Vec3::Z, Vec3::X + Vec3::Z];
        assert_eq!(Hull::new(&square).unwrap().faces.len(), 6);
        assert!(Hull::new(&[Vec3::ZERO, Vec3::X, Vec3::X * 2.0]).is_none());
    }
}
