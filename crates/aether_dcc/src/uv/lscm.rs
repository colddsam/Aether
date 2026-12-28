//! Least squares conformal maps (Levy et al. 2002): the flat layout whose triangles keep their
//! angles as well as possible, found with a preconditioned conjugate gradient solver.

use glam::{DVec2, DVec3};

use super::chart::Chart;

/// One complex equation per triangle: the weighted sum of its corners' positions is 0.
struct Row {
    corners: [u32; 3],
    weights: [DVec2; 3],
}

/// Complex product.
fn mul(a: DVec2, b: DVec2) -> DVec2 {
    DVec2::new(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x)
}
fn conj(a: DVec2) -> DVec2 {
    DVec2::new(a.x, -a.y)
}
fn dot(a: &[DVec2], b: &[DVec2]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a.dot(*b)).sum()
}

/// Lays the chart flat. Returns false if the result is unusable: folded or badly stretched.
pub fn flatten(chart: &mut Chart) -> bool {
    let positions: Vec<DVec3> = chart.positions.iter().map(|p| p.as_dvec3()).collect();
    let mut normal = DVec3::ZERO;
    let rows: Vec<Row> = chart
        .triangles
        .iter()
        .filter_map(|&corners| {
            let [a, b, c] = corners.map(|i| positions[i as usize]);
            let cross = (b - a).cross(c - a);
            normal += cross;
            let x = (b - a).try_normalize()?;
            let y = cross.try_normalize()?.cross(x);
            let flat = [a, b, c].map(|p| DVec2::new((p - a).dot(x), (p - a).dot(y)));
            let scale = cross.length().sqrt().recip();
            let weights = [flat[2] - flat[1], flat[0] - flat[2], flat[1] - flat[0]];
            Some(Row { corners, weights: weights.map(|w| w * scale) })
        })
        .collect();
    if rows.is_empty() {
        return false;
    }

    // Projecting along the average normal is a good first guess.
    let (u, v) = normal.try_normalize().unwrap_or(DVec3::Y).any_orthonormal_pair();
    let mut x: Vec<DVec2> = positions.iter().map(|p| DVec2::new(p.dot(u), p.dot(v))).collect();

    // Two fixed points settle position, turn and size: far apart, so errors stay small.
    let farthest = |from: usize| {
        let distance = |&i: &u32| positions[i as usize].distance_squared(positions[from]);
        chart.border.iter().copied().max_by(|a, b| distance(a).total_cmp(&distance(b)))
    };
    let Some(first) = chart.border.first().and_then(|&i| farthest(i as usize)) else {
        return false;
    };
    let Some(second) = farthest(first as usize).filter(|&i| i != first) else { return false };
    let pins = [first as usize, second as usize];
    if x[pins[0]].distance_squared(x[pins[1]])
        < 1e-12 * positions[pins[0]].distance_squared(positions[pins[1]])
    {
        x[pins[1]] = x[pins[0]] + DVec2::X * positions[pins[0]].distance(positions[pins[1]]);
    }

    solve(&rows, &mut x, pins);

    let flat = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| x[i as usize]);
        (b - a).perp_dot(c - a)
    };
    let total: f64 = chart.triangles.iter().map(flat).sum();
    let surface: f64 = normal_lengths(chart).sum();
    if !total.is_finite() || total <= 0.0 {
        return false;
    }
    // Compare each triangle's share of the area in the layout and on the surface.
    let usable = chart.triangles.iter().zip(normal_lengths(chart)).all(|(t, area)| {
        let share = flat(t) / total;
        let real = area / surface;
        real < 1e-9 || (share > 0.0 && (0.02..50.0).contains(&(share / real)))
    });
    if usable {
        for (uv, x) in chart.uvs.iter_mut().zip(&x) {
            *uv = x.as_vec2();
        }
    }
    usable
}

fn normal_lengths(chart: &Chart) -> impl Iterator<Item = f64> + '_ {
    chart.triangles.iter().map(|t| {
        let [a, b, c] = t.map(|i| chart.positions[i as usize].as_dvec3());
        (b - a).cross(c - a).length()
    })
}

/// Conjugate gradients on the normal equations, never touching the pinned points.
fn solve(rows: &[Row], x: &mut [DVec2], pins: [usize; 2]) {
    let n = x.len();
    let mut diagonal = vec![0.0; n];
    for row in rows {
        for (&i, w) in row.corners.iter().zip(row.weights) {
            diagonal[i as usize] += w.length_squared();
        }
    }
    let inverse: Vec<f64> =
        diagonal.iter().map(|&d| if d > 0.0 { d.recip() } else { 0.0 }).collect();
    let apply = |x: &[DVec2], out: &mut Vec<DVec2>| {
        out.fill(DVec2::ZERO);
        for row in rows {
            let sum: DVec2 =
                row.corners.iter().zip(row.weights).map(|(&i, w)| mul(w, x[i as usize])).sum();
            for (&i, w) in row.corners.iter().zip(row.weights) {
                out[i as usize] += mul(conj(w), sum);
            }
        }
        pins.iter().for_each(|&p| out[p] = DVec2::ZERO);
    };

    let mut image = vec![DVec2::ZERO; n];
    apply(x, &mut image);
    let mut residual: Vec<DVec2> = image.iter().map(|&a| -a).collect();
    let mut step: Vec<DVec2> = residual.iter().zip(&inverse).map(|(r, d)| *r * *d).collect();
    let mut energy = dot(&residual, &step);
    let goal = energy * 1e-16 + 1e-300;
    // Large charts need many steps to carry information from one end to the other.
    let limit = (40.0 * (n as f64).sqrt()) as usize + 100;
    for _ in 0..limit {
        if energy <= goal {
            break;
        }
        apply(&step, &mut image);
        let curvature = dot(&step, &image);
        if curvature <= 0.0 || !curvature.is_finite() {
            break;
        }
        let length = energy / curvature;
        let mut next = 0.0;
        for i in 0..n {
            x[i] += step[i] * length;
            residual[i] -= image[i] * length;
            next += residual[i].length_squared() * inverse[i];
        }
        let keep = next / energy;
        for i in 0..n {
            step[i] = residual[i] * inverse[i] + step[i] * keep;
        }
        energy = next;
    }
}
