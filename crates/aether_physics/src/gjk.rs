//! Distance between convex shapes: GJK while they are apart, EPA once they overlap.

use glam::{Mat3, Vec3, Vec4};

/// A convex solid without its rounding.
#[derive(Clone, Copy, Debug)]
pub enum Core<'a> {
    Point,
    /// Half of a line along Y.
    Segment(f32),
    /// Half of a box's size.
    Cuboid(Vec3),
    /// Four points per entry; see [`Hull::blocks`](crate::Hull::blocks).
    Points(&'a [[Vec4; 3]]),
    Triangle([Vec3; 3]),
}

impl Core<'_> {
    pub fn support(&self, d: Vec3) -> Vec3 {
        match self {
            Self::Point => Vec3::ZERO,
            Self::Segment(half) => Vec3::new(0.0, half.copysign(d.y), 0.0),
            Self::Cuboid(half) => half.copysign(d),
            Self::Points(blocks) => farthest_of_blocks(blocks, d),
            Self::Triangle(points) => farthest(points, d),
        }
    }
}

/// Compares four points at once.
fn farthest_of_blocks(blocks: &[[Vec4; 3]], d: Vec3) -> Vec3 {
    let (dx, dy, dz) = (Vec4::splat(d.x), Vec4::splat(d.y), Vec4::splat(d.z));
    let mut most = Vec4::splat(f32::MIN);
    let mut best = [Vec4::ZERO; 3];
    for [x, y, z] in blocks {
        let along = *x * dx + *y * dy + *z * dz;
        let better = along.cmpgt(most);
        most = Vec4::select(better, along, most);
        best[0] = Vec4::select(better, *x, best[0]);
        best[1] = Vec4::select(better, *y, best[1]);
        best[2] = Vec4::select(better, *z, best[2]);
    }
    let i = most.max_position();
    Vec3::new(best[0][i], best[1][i], best[2][i])
}

fn farthest(points: &[Vec3], d: Vec3) -> Vec3 {
    let mut best = (f32::MIN, Vec3::ZERO);
    for &p in points {
        let along = p.dot(d);
        if along > best.0 {
            best = (along, p);
        }
    }
    best.1
}

/// A core at its place, with a radius that rounds it.
#[derive(Clone, Copy, Debug)]
pub struct Placed<'a> {
    pub core: Core<'a>,
    pub position: Vec3,
    pub rotation: Mat3,
    pub radius: f32,
}

impl Placed<'_> {
    pub fn support(&self, d: Vec3) -> Vec3 {
        self.position + self.rotation * self.core.support(self.rotation.transpose() * d)
    }
}

/// How two cores lie to each other. Their radii are not taken into account.
#[derive(Clone, Copy, Debug)]
pub struct Closest {
    /// Negative if they overlap.
    pub distance: f32,
    /// From the first to the second.
    pub normal: Vec3,
    pub on_a: Vec3,
    pub on_b: Vec3,
    /// False if an overlap could not be measured well: large, thin shapes strain the precision.
    pub certain: bool,
}

/// How far the shapes are apart along a direction, negative if they overlap.
pub fn gap_along(a: &Placed<'_>, b: &Placed<'_>, direction: Vec3) -> f32 {
    let (a, b) = (a.support(direction), b.support(-direction));
    (b - a).dot(direction)
}

/// A corner of the difference of both shapes, and the points it comes from.
#[derive(Clone, Copy, Debug, Default)]
struct Corner {
    w: Vec3,
    a: Vec3,
    b: Vec3,
}

fn corner(a: &Placed<'_>, b: &Placed<'_>, d: Vec3) -> Corner {
    let (a, b) = (a.support(d), b.support(-d));
    Corner { w: a - b, a, b }
}

#[derive(Clone, Copy, Default)]
struct Simplex {
    corners: [Corner; 4],
    weights: [f32; 4],
    len: usize,
}

impl Simplex {
    fn blend(&self, pick: impl Fn(&Corner) -> Vec3) -> Vec3 {
        self.corners.iter().zip(self.weights).take(self.len).map(|(c, w)| pick(c) * w).sum()
    }

    fn of(corners: &[(Corner, f32)]) -> Self {
        let mut out = Self::default();
        for &(corner, weight) in corners {
            if weight > 0.0 {
                (out.corners[out.len], out.weights[out.len]) = (corner, weight);
                out.len += 1;
            }
        }
        out
    }

    /// Keeps the part that is closest to the origin. False if the origin is inside.
    fn reduce(&mut self) -> bool {
        let [a, b, c, d] = self.corners;
        match self.len {
            0 => {}
            1 => self.weights[0] = 1.0,
            2 => {
                let [u, v] = on_segment(a.w, b.w);
                *self = Self::of(&[(a, u), (b, v)]);
            }
            3 => {
                let [u, v, w] = on_triangle(a.w, b.w, c.w);
                *self = Self::of(&[(a, u), (b, v), (c, w)]);
            }
            _ => {
                let mut best = f32::MAX;
                let mut closest = *self;
                let mut inside = true;
                for [p, q, r, opposite] in [[a, b, c, d], [a, c, d, b], [a, d, b, c], [b, d, c, a]]
                {
                    let normal = (q.w - p.w).cross(r.w - p.w);
                    let (origin, other) = (-p.w.dot(normal), (opposite.w - p.w).dot(normal));
                    let flat = other.abs()
                        <= 1e-6 * normal.length() * (opposite.w - p.w).length().max(1e-12);
                    if !flat && origin * other > 0.0 {
                        continue;
                    }
                    inside = false;
                    let [u, v, w] = on_triangle(p.w, q.w, r.w);
                    let distance = (p.w * u + q.w * v + r.w * w).length_squared();
                    if distance < best {
                        best = distance;
                        closest = Self::of(&[(p, u), (q, v), (r, w)]);
                    }
                }
                if inside {
                    return false;
                }
                *self = closest;
            }
        }
        true
    }
}

/// Weights of the point of a line that is closest to the origin.
fn on_segment(a: Vec3, b: Vec3) -> [f32; 2] {
    let ab = b - a;
    let length = ab.length_squared();
    let t = if length > 0.0 { (-a.dot(ab) / length).clamp(0.0, 1.0) } else { 0.0 };
    [1.0 - t, t]
}

/// Weights of the point of a triangle that is closest to the origin.
pub fn on_triangle(a: Vec3, b: Vec3, c: Vec3) -> [f32; 3] {
    let (ab, ac) = (b - a, c - a);
    let (d1, d2) = (-ab.dot(a), -ac.dot(a));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let (d3, d4) = (-ab.dot(b), -ac.dot(b));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let (d5, d6) = (-ab.dot(c), -ac.dot(c));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3).max(f32::MIN_POSITIVE);
        return [1.0 - v, v, 0.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6).max(f32::MIN_POSITIVE);
        return [1.0 - w, 0.0, w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(f32::MIN_POSITIVE);
        return [0.0, 1.0 - w, w];
    }
    let sum = va + vb + vc;
    if sum <= 0.0 {
        // The triangle is as thin as a line.
        let [u, v] = on_segment(a, b);
        return [u, v, 0.0];
    }
    let (v, w) = (vb / sum, vc / sum);
    [1.0 - v - w, v, w]
}

/// Finds the closest points of two cores, or how far they overlap. `None` if they are more than
/// `reach` apart. `hint` is about the direction from `a` to `b`.
pub fn closest(a: &Placed<'_>, b: &Placed<'_>, hint: Vec3, reach: f32) -> Option<Closest> {
    let mut simplex = Simplex::default();
    simplex.corners[0] = corner(a, b, if hint == Vec3::ZERO { Vec3::Y } else { hint });
    (simplex.weights[0], simplex.len) = (1.0, 1);
    let mut v = simplex.corners[0].w;
    // Differences of floats this large are not exact.
    let noise = {
        let extent = simplex.corners[0].a.abs().max(simplex.corners[0].b.abs()).max_element();
        (extent * 2e-6).max(1e-7)
    };
    for _ in 0..32 {
        let distance_squared = v.length_squared();
        if distance_squared <= noise * noise {
            return Some(overlap(a, b, &simplex, hint));
        }
        let next = corner(a, b, -v);
        // No point is closer than this.
        let bound = v.dot(next.w);
        if bound > 0.0 && bound * bound > reach * reach * distance_squared {
            return None;
        }
        let known = simplex.corners[..simplex.len].iter().any(|c| c.w == next.w);
        if known || distance_squared - bound <= 1e-5 * distance_squared {
            break;
        }
        let before = simplex;
        simplex.corners[simplex.len] = next;
        simplex.len += 1;
        if !simplex.reduce() {
            return Some(overlap(a, b, &simplex, hint));
        }
        let closer = simplex.blend(|c| c.w);
        if closer.length_squared() >= distance_squared {
            simplex = before;
            break;
        }
        v = closer;
    }
    let distance = v.length();
    if distance <= noise {
        return Some(overlap(a, b, &simplex, hint));
    }
    let normal = -v / distance;
    // No direction has a larger gap than the distance, so one as large is the right one.
    let certain = gap_along(a, b, normal) >= distance * 0.98 - 1e-4;
    if certain && distance > reach {
        return None;
    }
    let (on_a, on_b) = (simplex.blend(|c| c.a), simplex.blend(|c| c.b));
    Some(Closest { distance, normal, on_a, on_b, certain })
}

const MAX_CORNERS: usize = 48;
const MAX_FACES: usize = 2 * MAX_CORNERS;

#[derive(Clone, Copy, Default)]
struct EpaFace {
    corners: [u8; 3],
    normal: Vec3,
    distance: f32,
}

struct Polytope {
    corners: [Corner; MAX_CORNERS],
    corner_count: usize,
    faces: [EpaFace; MAX_FACES],
    face_count: usize,
    /// A face was too thin to have a normal, so the surface has a hole.
    torn: bool,
}

impl Polytope {
    /// False if there is no room left.
    fn add_face(&mut self, corners: [u8; 3]) -> bool {
        let [a, b, c] = corners.map(|i| self.corners[i as usize].w);
        let Some(normal) = (b - a).cross(c - a).try_normalize() else {
            self.torn = true;
            return true;
        };
        if self.face_count == MAX_FACES {
            return false;
        }
        let distance = normal.dot(a);
        self.faces[self.face_count] = EpaFace { corners, normal, distance };
        self.face_count += 1;
        true
    }
}

/// Finds the shortest way out of an overlap by growing a polytope inside the difference of both
/// shapes until it reaches the surface.
fn overlap(a: &Placed<'_>, b: &Placed<'_>, start: &Simplex, hint: Vec3) -> Closest {
    let mut corners = [Corner::default(); 4];
    corners[..start.len].copy_from_slice(&start.corners[..start.len]);
    let mut len = start.len;
    let far = |c: &Corner, from: Vec3| (c.w - from).length_squared() > 1e-10;
    if len == 1 {
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let found = axes
            .into_iter()
            .flat_map(|d| [d, -d])
            .map(|d| corner(a, b, d))
            .find(|c| far(c, corners[0].w));
        if let Some(c) = found {
            corners[1] = c;
            len = 2;
        }
    }
    if len == 2 {
        let along = (corners[1].w - corners[0].w).normalize_or(Vec3::X);
        let (x, y) = along.any_orthonormal_pair();
        let found = [x, y, -x, -y, x + y, x - y, -x + y, -x - y]
            .into_iter()
            .map(|d| corner(a, b, d))
            .find(|c| (c.w - corners[0].w).reject_from_normalized(along).length_squared() > 1e-10);
        if let Some(c) = found {
            corners[2] = c;
            len = 3;
        }
    }
    let mut normal = Vec3::ZERO;
    if len >= 3 {
        let [p, q, r] = [corners[0].w, corners[1].w, corners[2].w];
        normal = (q - p).cross(r - p).normalize_or_zero();
        if len == 3 && normal != Vec3::ZERO {
            let height = |c: &Corner| normal.dot(c.w - p).abs();
            let (up, down) = (corner(a, b, normal), corner(a, b, -normal));
            let best = if height(&up) >= height(&down) { up } else { down };
            if height(&best) > 1e-5 {
                corners[3] = best;
                len = 4;
            }
        }
    }
    let toward = if hint == Vec3::ZERO { Vec3::Y } else { hint.normalize_or(Vec3::Y) };
    if len < 4 || normal == Vec3::ZERO {
        // Both together are flat, so they only just touch.
        let normal = if normal == Vec3::ZERO { toward } else { normal };
        let normal = if normal.dot(toward) < 0.0 { -normal } else { normal };
        let (on_a, on_b) = (start.blend(|c| c.a), start.blend(|c| c.b));
        return Closest { distance: 0.0, normal, on_a, on_b, certain: false };
    }

    let mut hull = Polytope {
        corners: [Corner::default(); MAX_CORNERS],
        corner_count: 4,
        faces: [EpaFace::default(); MAX_FACES],
        face_count: 0,
        torn: false,
    };
    if normal.dot(corners[3].w - corners[0].w) > 0.0 {
        corners.swap(1, 2);
    }
    hull.corners[..4].copy_from_slice(&corners);
    for face in [[0, 1, 2], [0, 3, 1], [1, 3, 2], [2, 3, 0]] {
        hull.add_face(face);
    }
    let mut best = hull.faces[0];
    for _ in 0..MAX_CORNERS {
        let faces = &hull.faces[..hull.face_count];
        let Some(nearest) = faces.iter().min_by(|a, b| a.distance.total_cmp(&b.distance)) else {
            break;
        };
        best = *nearest;
        let next = corner(a, b, best.normal);
        let gain = next.w.dot(best.normal) - best.distance;
        if gain <= 1e-5 + best.distance.abs() * 1e-4 || hull.corner_count == MAX_CORNERS {
            break;
        }
        let added = hull.corner_count as u8;
        hull.corners[added as usize] = next;
        hull.corner_count += 1;
        let mut horizon = [[0u8; 2]; MAX_FACES];
        let mut edges = 0;
        let mut i = 0;
        while i < hull.face_count {
            let face = hull.faces[i];
            if face.normal.dot(next.w) - face.distance <= 1e-7 {
                i += 1;
                continue;
            }
            hull.face_count -= 1;
            hull.faces[i] = hull.faces[hull.face_count];
            let [x, y, z] = face.corners;
            for edge in [[x, y], [y, z], [z, x]] {
                let twin = horizon[..edges].iter().position(|e| *e == [edge[1], edge[0]]);
                if let Some(twin) = twin {
                    edges -= 1;
                    horizon[twin] = horizon[edges];
                } else if edges < MAX_FACES {
                    horizon[edges] = edge;
                    edges += 1;
                }
            }
        }
        if !horizon[..edges].iter().all(|&[x, y]| hull.add_face([x, y, added])) {
            break;
        }
    }
    let [p, q, r] = best.corners.map(|i| hull.corners[i as usize]);
    let foot = best.normal * best.distance;
    let [u, v, w] = on_triangle(p.w - foot, q.w - foot, r.w - foot);
    // The shapes overlap at most this much, and at least as much as the polytope says.
    let gap = gap_along(a, b, best.normal);
    let certain = !hull.torn && gap >= -best.distance.max(0.0) * 1.02 - 2e-4;
    Closest {
        certain,
        distance: -best.distance.max(0.0),
        normal: best.normal,
        on_a: p.a * u + q.a * v + r.a * w,
        on_b: p.b * u + q.b * v + r.b * w,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(core: Core<'_>, position: Vec3, turn: Vec3) -> Placed<'_> {
        let rotation = Mat3::from_quat(glam::Quat::from_scaled_axis(turn));
        Placed { core, position, rotation, radius: 0.0 }
    }

    #[test]
    fn distances_between_boxes_and_segments() {
        let cube = Core::Cuboid(Vec3::splat(0.5));
        let a = placed(cube, Vec3::ZERO, Vec3::ZERO);
        let find = |b: &Placed<'_>| closest(&a, b, b.position, 10.0).unwrap();
        let c = find(&placed(cube, Vec3::new(2.0, 0.2, 0.1), Vec3::ZERO));
        assert!((c.distance - 1.0).abs() < 1e-4 && c.normal.abs_diff_eq(Vec3::X, 1e-4), "{c:?}");
        // Its edge points at the first box.
        let turned = placed(cube, Vec3::new(2.0, 0.0, 0.0), Vec3::Z * std::f32::consts::FRAC_PI_4);
        let c = find(&turned);
        assert!((c.distance - (1.5 - 0.5f32.sqrt())).abs() < 1e-4, "{c:?}");
        let c = find(&placed(Core::Segment(1.0), Vec3::new(0.0, 1.8, 0.0), Vec3::ZERO));
        assert!((c.distance - 0.3).abs() < 1e-4 && c.normal.abs_diff_eq(Vec3::Y, 1e-3), "{c:?}");
        assert!(closest(&a, &placed(cube, Vec3::X * 5.0, Vec3::ZERO), Vec3::X, 1.0).is_none());
    }

    #[test]
    fn overlaps_push_the_shortest_way_out() {
        let cube = Core::Cuboid(Vec3::splat(0.5));
        let a = placed(cube, Vec3::ZERO, Vec3::ZERO);
        for (at, depth, normal) in [
            (Vec3::new(0.0, 0.9, 0.2), 0.1, Vec3::Y),
            (Vec3::new(-0.7, 0.3, 0.0), 0.3, Vec3::NEG_X),
            // Just touching, as bodies at rest do.
            (Vec3::new(0.1, 1.0, 0.0), 0.0, Vec3::Y),
            (Vec3::new(0.0, 0.0, 0.999_99), 0.00001, Vec3::Z),
        ] {
            let c = closest(&a, &placed(cube, at, Vec3::ZERO), at, 1.0).unwrap();
            assert!((c.distance + depth).abs() < 2e-4, "{at}: {c:?}");
            assert!(c.normal.abs_diff_eq(normal, 1e-3), "{at}: {c:?}");
        }
        let c =
            closest(&a, &placed(Core::Point, Vec3::new(0.1, 0.45, 0.0), Vec3::ZERO), Vec3::Y, 1.0);
        let c = c.unwrap();
        assert!((c.distance + 0.05).abs() < 1e-4 && c.normal.abs_diff_eq(Vec3::Y, 1e-3), "{c:?}");
    }

    #[test]
    fn results_agree_with_separating_axes() {
        // Random boxes: compare with an exact test over all 15 axes.
        let mut seed = 1u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0
        };
        for i in 0..4000 {
            let mut vector = || Vec3::new(random(), random(), random());
            let halves = [vector().abs() + 0.05, vector().abs() + 0.05];
            let a = placed(Core::Cuboid(halves[0]), Vec3::ZERO, vector() * 3.0);
            let b = placed(Core::Cuboid(halves[1]), vector() * 1.5, vector() * 3.0);
            let mut axes = vec![];
            for k in 0..3 {
                axes.extend([a.rotation.col(k), b.rotation.col(k)]);
                axes.extend((0..3).map(|l| a.rotation.col(k).cross(b.rotation.col(l))));
            }
            let mut best = f32::MIN;
            for axis in axes.into_iter().filter_map(Vec3::try_normalize) {
                let axis = if axis.dot(b.position) < 0.0 { -axis } else { axis };
                best = best.max(b.support(-axis).dot(axis) - a.support(axis).dot(axis));
            }
            let found = closest(&a, &b, b.position, 10.0).unwrap();
            if best > 1e-3 {
                // Between corners, the distance is larger than along any of the axes.
                assert!(found.distance >= best - 1e-3, "{i}: {found:?} but {best}");
                let gap = (found.on_b - found.on_a).length();
                assert!((gap - found.distance).abs() < 1e-3, "{i}: {found:?}");
                let along = b.support(-found.normal).dot(found.normal)
                    - a.support(found.normal).dot(found.normal);
                assert!((along - found.distance).abs() < 2e-3, "{i}: {along} {found:?}");
            } else if best < -1e-3 {
                assert!((found.distance - best).abs() < 5e-3, "{i}: {found:?} but {best}");
            }
        }
    }
}
