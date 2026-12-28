//! Points where two shapes touch.

use glam::Vec3;

use crate::gjk::{Core, Placed, closest, gap_along};
use crate::shape::{Feature, MAX_RING, Shape};
use crate::tri_mesh::Triangle;

pub const MAX_CONTACTS: usize = 4;

/// A pair of touching points on the cores, without their radii.
#[derive(Clone, Copy, Debug, Default)]
pub struct Point {
    pub on_a: Vec3,
    pub on_b: Vec3,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Contacts {
    /// From the first shape to the second.
    pub normal: Vec3,
    pub points: [Point; MAX_CONTACTS],
    pub count: usize,
}

/// How closely a face must look along the normal to become the plane of the contact.
const ALIGNED: f32 = 0.985;

/// One side of a pair: its core at its place, and its faces.
#[derive(Clone, Copy)]
pub enum Side<'a> {
    Shape(&'a Shape),
    Triangle(&'a Triangle),
}

impl Side<'_> {
    /// Visits the normals of all faces.
    fn for_each_normal(&self, mut visit: impl FnMut(Vec3)) {
        match self {
            Self::Shape(Shape::Cuboid { .. }) => {
                Vec3::AXES.into_iter().flat_map(|n| [n, -n]).for_each(visit);
            }
            Self::Shape(Shape::Hull(hull)) => hull.faces.iter().for_each(|f| visit(f.normal)),
            Self::Shape(_) => {}
            Self::Triangle(t) => visit(t.normal),
        }
    }

    fn feature(&self, placed: &Placed<'_>, d: Vec3) -> Feature {
        let mut out = match self {
            Self::Shape(shape) => shape.feature(placed.rotation.transpose() * d),
            Self::Triangle(t) => {
                let mut points = [Vec3::ZERO; MAX_RING];
                points[..3].copy_from_slice(&t.corners);
                Feature { points, count: 3, normal: t.normal }
            }
        };
        for p in &mut out.points[..out.count] {
            *p = placed.position + placed.rotation * *p;
        }
        out.normal = placed.rotation * out.normal;
        out
    }
}

/// Finds up to four points where two shapes touch or come closer than `reach`.
pub fn collide(
    (a, side_a): (&Placed<'_>, Side<'_>),
    (b, side_b): (&Placed<'_>, Side<'_>),
    hint: Vec3,
    reach: f32,
) -> Option<Contacts> {
    let rounding = a.radius + b.radius;
    let mut found = closest(a, b, hint, reach + rounding)?;
    if !found.certain {
        // Faces miss only overlaps from edge to edge, which are rare and matter less.
        let mut best = (gap_along(a, b, found.normal), found.normal);
        side_a.for_each_normal(|n| {
            let n = a.rotation * n;
            let gap = gap_along(a, b, n);
            if gap > best.0 {
                best = (gap, n);
            }
        });
        side_b.for_each_normal(|n| {
            let n = b.rotation * -n;
            let gap = gap_along(a, b, n);
            if gap > best.0 {
                best = (gap, n);
            }
        });
        (found.distance, found.normal) = best;
        if found.distance > reach + rounding {
            return None;
        }
        found.on_a = a.support(found.normal);
        found.on_b = found.on_a + found.normal * found.distance;
    }
    let mut normal = found.normal;
    if let Side::Triangle(t) = side_b {
        // Triangles have one side, and their inner edges do not stick out.
        let up = b.rotation * t.normal;
        let above = up.dot(a.position - (b.position + b.rotation * t.corners[0]));
        if above < -rounding.max(0.01) {
            return None;
        }
        if -normal.dot(up) < 0.9999 && !touches_open_edge(b, t, found.on_b) {
            normal = -up;
        }
        if normal.dot(up) > 0.0 {
            return None;
        }
    }
    let single = |normal: Vec3| {
        let mut out = Contacts { normal, count: 1, ..Contacts::default() };
        // The points of an overlap or of a corrected normal are not above each other.
        let gap = (found.on_b - found.on_a).dot(normal);
        let middle = (found.on_a + found.on_b) * 0.5;
        out.points[0] =
            Point { on_a: middle - normal * gap * 0.5, on_b: middle + normal * gap * 0.5 };
        (gap - rounding <= reach).then_some(out)
    };
    if matches!(a.core, Core::Point) || matches!(b.core, Core::Point) {
        return single(normal);
    }
    let (face_a, face_b) = (side_a.feature(a, normal), side_b.feature(b, -normal));
    let (toward_a, toward_b) = (face_a.normal.dot(normal), -face_b.normal.dot(normal));
    let contacts = if toward_a.max(toward_b) >= ALIGNED {
        // The first is preferred slightly, so that the choice does not flicker.
        if toward_a + 0.001 >= toward_b {
            clip(&face_a, &face_b, face_a.normal, rounding, reach, false)
        } else {
            clip(&face_b, &face_a, face_b.normal, rounding, reach, true)
        }
    } else if face_a.count == 2 && face_b.count == 2 {
        side_by_side(&face_a, &face_b, normal, rounding, reach)
    } else {
        None
    };
    contacts.or_else(|| single(normal))
}

/// Whether a point of a triangle lies on an edge or corner that things can touch.
fn touches_open_edge(placed: &Placed<'_>, t: &Triangle, point: Vec3) -> bool {
    let p = placed.rotation.transpose() * (point - placed.position);
    (0..3).any(|e| {
        let (a, b) = (t.corners[e], t.corners[(e + 1) % 3]);
        let along = b - a;
        let length = along.length();
        t.edges[e] && (p - a).cross(along).length() <= 1e-3 * length * length.max(1e-3)
    })
}

/// Cuts the feature `other` off at the sides of `face` and keeps what is close to it.
fn clip(
    face: &Feature,
    other: &Feature,
    normal: Vec3,
    rounding: f32,
    reach: f32,
    swapped: bool,
) -> Option<Contacts> {
    let mut ring = [Vec3::ZERO; 2 * MAX_RING];
    let mut count = other.count;
    ring[..count].copy_from_slice(&other.points[..count]);
    for i in 0..face.count {
        let (p, q) = (face.points[i], face.points[(i + 1) % face.count]);
        let inward = normal.cross(q - p).normalize_or_zero();
        let height = |v: Vec3| inward.dot(v - p);
        let mut next = [Vec3::ZERO; 2 * MAX_RING];
        let mut kept = 0;
        let mut push = |v: Vec3| {
            if kept < next.len() {
                next[kept] = v;
                kept += 1;
            }
        };
        // Lines are open, faces are closed.
        for j in 0..count {
            let (v, w) = (ring[j], ring[(j + 1) % count]);
            let (from, to) = (height(v), height(w));
            if from >= 0.0 {
                push(v);
            }
            if (from >= 0.0) != (to >= 0.0) && !(count == 2 && j == 1) {
                push(v + (w - v) * (from / (from - to)));
            }
        }
        (ring, count) = (next, kept);
        if count == 0 {
            return None;
        }
    }
    let origin = face.points[0];
    let mut points = [(Point::default(), 0.0); 2 * MAX_RING];
    let mut kept = 0;
    for &v in &ring[..count] {
        let gap = normal.dot(v - origin);
        if gap - rounding <= reach {
            let on_face = v - normal * gap;
            let (on_a, on_b) = if swapped { (v, on_face) } else { (on_face, v) };
            points[kept] = (Point { on_a, on_b }, gap);
            kept += 1;
        }
    }
    let normal = if swapped { -normal } else { normal };
    (kept > 0).then(|| spread(&points[..kept], normal))
}

/// Two parallel lines touch along their common stretch.
fn side_by_side(
    a: &Feature,
    b: &Feature,
    normal: Vec3,
    rounding: f32,
    reach: f32,
) -> Option<Contacts> {
    let [p, q] = [a.points[0], a.points[1]];
    let length = (q - p).length();
    let along = (q - p).try_normalize()?;
    let other = (b.points[1] - b.points[0]).try_normalize()?;
    if along.dot(other).abs() < 0.99 {
        return None;
    }
    let mut out = Contacts { normal, ..Contacts::default() };
    let range = [b.points[0], b.points[1]].map(|v| along.dot(v - p));
    let start = range[0].min(range[1]).max(0.0);
    let end = range[0].max(range[1]).min(length);
    if end - start <= 1e-4 * length {
        return None;
    }
    for t in [start, end] {
        let on_a = p + along * t;
        let on_b = b.points[0] + other * other.dot(on_a - b.points[0]);
        let gap = normal.dot(on_b - on_a);
        if gap - rounding <= reach {
            out.points[out.count] = Point { on_a, on_b: on_a + normal * gap };
            out.count += 1;
        }
    }
    (out.count > 0).then_some(out)
}

/// Keeps the deepest point and those that span the largest area with it.
fn spread(points: &[(Point, f32)], normal: Vec3) -> Contacts {
    let mut out = Contacts { normal, ..Contacts::default() };
    if points.len() <= MAX_CONTACTS {
        for (slot, (point, _)) in out.points.iter_mut().zip(points) {
            *slot = *point;
        }
        out.count = points.len();
        return out;
    }
    let pick = |score: &dyn Fn(&(Point, f32)) -> f32| {
        let mut best = (f32::MIN, points[0].0);
        for p in points {
            let value = score(p);
            if value > best.0 {
                best = (value, p.0);
            }
        }
        best.1
    };
    let a = pick(&|(_, gap)| -gap);
    let b = pick(&|(p, _)| p.on_a.distance_squared(a.on_a));
    let area = |p: Vec3, q: Vec3, r: Vec3| normal.dot((q - p).cross(r - p));
    let c = pick(&|(p, _)| area(a.on_a, b.on_a, p.on_a).abs());
    let side = area(a.on_a, b.on_a, c.on_a).signum();
    // Across the longest edge from the third.
    let d = pick(&|(p, _)| {
        let p = p.on_a;
        let outside = [
            -area(a.on_a, b.on_a, p) * side,
            -area(b.on_a, c.on_a, p) * side,
            -area(c.on_a, a.on_a, p) * side,
        ];
        outside.into_iter().fold(f32::MIN, f32::max)
    });
    out.points = [a, b, c, d];
    out.count = 4;
    out
}

#[cfg(test)]
mod tests {
    use glam::{Mat3, Quat};

    use super::*;
    use crate::shape::place;

    #[test]
    fn boxes_at_rest_always_touch_in_four_points() {
        let mut seed = 3u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0
        };
        let cube = Shape::Cuboid { half: Vec3::splat(0.5) };
        let ground = Shape::Cuboid { half: Vec3::new(50.0, 0.1, 50.0) };
        let mut failures = Vec::new();
        for i in 0..20_000 {
            // Nearly touching, nearly level, and any heading.
            let noise = 10f32.powf(random() * 3.0 - 5.0);
            let lean = Vec3::new(random(), 0.0, random()) * noise;
            let turn = if i % 2 == 0 { random() * 3.0 } else { random() * noise };
            let q = Quat::from_scaled_axis(lean) * Quat::from_rotation_y(turn);
            let gap = random() * noise;
            let (under, y) = if i % 4 < 2 { (&ground, 0.1) } else { (&cube, 0.5) };
            let at = Vec3::new(random() * 0.1, y + 0.5 + gap, random() * 0.1);
            let a = place(under, Vec3::ZERO, Mat3::IDENTITY).unwrap();
            let b = place(&cube, at, Mat3::from_quat(q)).unwrap();
            let sides = (Side::Shape(under), Side::Shape(&cube));
            let found = collide((&a, sides.0), (&b, sides.1), at, 0.02);
            let ok = found.is_some_and(|c| {
                let near = |p: &Point| (p.on_b - p.on_a).dot(c.normal).abs() < 2.0 * noise + 1e-4;
                c.normal.y > 0.9998 && c.count == 4 && c.points[..4].iter().all(near)
            });
            if !ok {
                failures.push((i, noise, gap, found));
            }
        }
        assert!(
            failures.is_empty(),
            "{} {:#?}",
            failures.len(),
            &failures[..failures.len().min(4)]
        );
    }
}
