//! Cuts polygons into triangles.

use glam::{DVec2, Vec3};

fn cross(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    (b - a).perp_dot(c - a)
}

/// Cuts a flat polygon in space. Gives `n - 2` triangles with the direction of the polygon, even
/// if it crosses itself.
pub fn triangulate(polygon: &[Vec3]) -> Vec<[usize; 3]> {
    match polygon.len() {
        0..=2 => return Vec::new(),
        3 => return vec![[0, 1, 2]],
        _ => {}
    }
    let normal = (0..polygon.len()).fold(Vec3::ZERO, |sum, i| {
        let origin = polygon[0];
        sum + (polygon[i] - origin).cross(polygon[(i + 1) % polygon.len()] - origin)
    });
    let (x, y) = normal.normalize_or(Vec3::Z).any_orthonormal_pair();
    let flat: Vec<DVec2> = polygon
        .iter()
        .map(|p| (*p - polygon[0]).as_dvec3())
        .map(|p| DVec2::new(p.dot(x.as_dvec3()), p.dot(y.as_dvec3())))
        .collect();
    // The two axes may be left-handed around the normal.
    let area: f64 = (0..flat.len()).map(|i| flat[i].perp_dot(flat[(i + 1) % flat.len()])).sum();
    let flat = if area < 0.0 { flat.iter().map(|p| DVec2::new(p.y, p.x)).collect() } else { flat };
    cut(&flat, (0..flat.len()).collect())
}

/// Cuts a polygon in the plane that goes counter-clockwise, given as numbers of points.
pub fn cut(points: &[DVec2], mut ring: Vec<usize>) -> Vec<[usize; 3]> {
    let mut out = Vec::with_capacity(ring.len().saturating_sub(2));
    let mut start = 0;
    while ring.len() > 3 {
        let n = ring.len();
        let ear = (0..n).map(|k| (start + k) % n).find(|&i| {
            let [a, b, c] = [ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]];
            let [pa, pb, pc] = [a, b, c].map(|p| points[p]);
            cross(pa, pb, pc) > 0.0
                && ring.iter().all(|&p| {
                    let q = points[p];
                    // Points of bridges to holes appear twice, at the same place.
                    q == pa
                        || q == pb
                        || q == pc
                        || cross(pa, pb, q) < 0.0
                        || cross(pb, pc, q) < 0.0
                        || cross(pc, pa, q) < 0.0
                })
        });
        // Without an ear, the polygon crosses itself or has no area here; any corner will do.
        let i = ear.unwrap_or_else(|| {
            let flat = (0..n).find(|&i| {
                cross(points[ring[(i + n - 1) % n]], points[ring[i]], points[ring[(i + 1) % n]])
                    == 0.0
            });
            flat.unwrap_or(start % n)
        });
        out.push([ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]]);
        ring.remove(i);
        // Going on elsewhere avoids long fans.
        start = if i >= ring.len() { 0 } else { i + 1 };
    }
    if ring.len() == 3 {
        out.push([ring[0], ring[1], ring[2]]);
    }
    out
}

/// Joins holes to the outline, so that one ring is left. The outline goes counter-clockwise and
/// holes clockwise.
pub fn bridge(points: &[DVec2], mut outline: Vec<usize>, mut holes: Vec<Vec<usize>>) -> Vec<usize> {
    let right =
        |hole: &Vec<usize>| hole.iter().map(|&p| points[p].x).fold(f64::NEG_INFINITY, f64::max);
    holes.sort_by(|a, b| right(b).total_cmp(&right(a)));
    let crosses = |a: DVec2, b: DVec2, c: DVec2, d: DVec2| {
        cross(a, b, c) * cross(a, b, d) < 0.0 && cross(c, d, a) * cross(c, d, b) < 0.0
    };
    for i in 0..holes.len() {
        let hole = holes[i].clone();
        let Some(from) =
            (0..hole.len()).max_by(|&a, &b| points[hole[a]].x.total_cmp(&points[hole[b]].x))
        else {
            continue;
        };
        let p = points[hole[from]];
        let mut order: Vec<usize> = (0..outline.len()).collect();
        order.sort_by(|&a, &b| {
            let far = |i: usize| points[outline[i]].distance_squared(p);
            far(a).total_cmp(&far(b))
        });
        let is_free = |&to: &usize| {
            let q = points[outline[to]];
            let ring = |ring: &[usize]| {
                (0..ring.len()).any(|k| {
                    let (c, d) = (points[ring[k]], points[ring[(k + 1) % ring.len()]]);
                    crosses(p, q, c, d)
                })
            };
            // The way must start inside the corner of the outline.
            let n = outline.len();
            let (before, after) =
                (points[outline[(to + n - 1) % n]], points[outline[(to + 1) % n]]);
            let is_inside = if cross(before, q, after) >= 0.0 {
                cross(before, q, p) >= 0.0 && cross(q, after, p) >= 0.0
            } else {
                cross(before, q, p) >= 0.0 || cross(q, after, p) >= 0.0
            };
            is_inside && !ring(&outline) && !holes[i..].iter().any(|h| ring(h))
        };
        let to = order.iter().copied().find(is_free).or(order.first().copied());
        let Some(to) = to else { continue };
        let way = hole[from..].iter().chain(&hole[..=from]).copied();
        let way: Vec<usize> = way.chain([outline[to]]).collect();
        outline.splice(to + 1..to + 1, way);
    }
    outline
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(points: &[DVec2], triangles: &[[usize; 3]]) -> f64 {
        let each = triangles.iter().map(|t| cross(points[t[0]], points[t[1]], points[t[2]]));
        each.inspect(|a| assert!(*a >= 0.0, "a triangle is turned around")).sum::<f64>() / 2.0
    }

    #[test]
    fn hollow_and_dented_polygons_keep_their_area() {
        let arrow = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (2.0, 1.0), (0.0, 4.0)];
        let arrow: Vec<DVec2> = arrow.map(DVec2::from).to_vec();
        assert_eq!(area(&arrow, &cut(&arrow, (0..5).collect())), 10.0);
        let mut points: Vec<DVec2> =
            [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].map(DVec2::from).to_vec();
        let mut holes = Vec::new();
        for (x, y) in [(1.0, 1.0), (6.0, 1.0), (1.0, 6.0), (6.0, 6.0)] {
            holes.push((points.len()..points.len() + 4).collect());
            for (dx, dy) in [(0.0, 0.0), (0.0, 2.0), (2.0, 2.0), (2.0, 0.0)] {
                points.push(DVec2::new(x + dx, y + dy));
            }
        }
        let ring = bridge(&points, vec![0, 1, 2, 3], holes);
        assert_eq!(area(&points, &cut(&points, ring)), 100.0 - 16.0);
        let square = [Vec3::ZERO, Vec3::Z, Vec3::new(1.0, 0.0, 1.0), Vec3::X];
        for t in triangulate(&square) {
            let [a, b, c] = t.map(|i| square[i]);
            assert!((b - a).cross(c - a).y > 0.0);
        }
    }
}
