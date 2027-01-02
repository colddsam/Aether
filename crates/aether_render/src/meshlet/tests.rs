use std::collections::{HashMap, HashSet};

use aether_core::Primitive;
use aether_core::asset::TriangleMesh;
use aether_core::dcc::{RenderMesh, Shape};
use aether_core::glam::Vec3Swizzles;
use aether_core::mesh::primitive_mesh;

use super::*;

fn tessellated(shape: Shape) -> RenderMesh {
    RenderMesh::new(&shape.build().unwrap())
}

fn triangles(mesh: &MeshletMesh, meshlet: &Meshlet) -> Vec<[u32; 3]> {
    let first = meshlet.triangle_offset as usize;
    mesh.triangles[first..first + meshlet.triangle_count as usize]
        .iter()
        .map(|t| {
            [0, 8, 16].map(|shift| {
                let corner = t >> shift & 0xff;
                assert!(corner < meshlet.vertex_count);
                mesh.vertex_indices[(meshlet.vertex_offset + corner) as usize]
            })
        })
        .collect()
}

fn place(mesh: &MeshletMesh, v: u32) -> [u32; 3] {
    mesh.vertices[v as usize].position.map(|x| (x + 0.0).to_bits())
}

#[test]
fn full_detail_is_exactly_the_mesh() {
    for primitive in Primitive::ALL {
        let source = primitive_mesh(primitive);
        let mesh = build(source);
        let mut expected: Vec<[u32; 3]> = source
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .copied()
            .filter(|t| {
                let [a, b, c] = t.map(|v| place(&mesh, v));
                a != b && b != c && a != c
            })
            .collect();
        let mut found: Vec<[u32; 3]> =
            mesh.meshlets[..mesh.full_detail].iter().flat_map(|m| triangles(&mesh, m)).collect();
        expected.sort_unstable();
        found.sort_unstable();
        assert_eq!(found, expected, "{primitive:?}");
        assert_eq!(mesh.closed, primitive != Primitive::Plane, "{primitive:?}");
    }
}

#[test]
fn meshlets_respect_their_limits_and_bounds() {
    let mesh = build(&tessellated(Shape::UvSphere { radius: 2.0, segments: 96, rings: 48 }));
    for m in &mesh.meshlets {
        assert!(m.vertex_count as usize <= MAX_VERTICES);
        assert!((1..=MAX_TRIANGLES).contains(&(m.triangle_count as usize)));
        let sphere = Vec4::from(m.sphere);
        let cone = Vec4::from(m.cone);
        for t in triangles(&mesh, m) {
            let [a, b, c] = t.map(|v| Vec3::from(mesh.vertices[v as usize].position));
            for p in [a, b, c] {
                assert!(p.distance(sphere.truncate()) <= sphere.w * 1.0001);
            }
            let normal = (b - a).cross(c - a).normalize();
            let sine = normal.cross(cone.truncate()).length();
            assert!(cone.w == 1.0 || (sine <= cone.w + 1e-3 && normal.dot(cone.truncate()) > 0.0));
        }
    }
    let full = &mesh.meshlets[..mesh.full_detail];
    let average = full.iter().map(|m| m.triangle_count).sum::<u32>() / full.len() as u32;
    assert!(average > 70, "meshlets are well filled: {average} triangles on average");
}

/// The meshlets that would be drawn if errors up to `limit(sphere)` were invisible.
fn cut<'a>(mesh: &'a MeshletMesh, limit: &dyn Fn(Vec4) -> f32) -> Vec<&'a Meshlet> {
    mesh.meshlets
        .iter()
        .filter(|m| {
            m.error <= limit(m.lod_sphere.into()) && m.parent_error > limit(m.parent_sphere.into())
        })
        .collect()
}

#[test]
fn every_mix_of_detail_is_free_of_cracks() {
    let mesh = build(&tessellated(Shape::UvSphere { radius: 1.0, segments: 128, rings: 64 }));
    let full: u32 = mesh.meshlets[..mesh.full_detail].iter().map(|m| m.triangle_count).sum();
    let view = Vec3::new(0.0, 0.3, 2.0);
    let limits: [Box<dyn Fn(Vec4) -> f32>; 5] = [
        Box::new(|_| 0.0),
        Box::new(|_| 0.002),
        Box::new(|_| 0.02),
        Box::new(|_| f32::MAX),
        // Detail that falls off with the distance from a viewer, as on the GPU.
        Box::new(move |s: Vec4| (s.truncate().distance(view) - s.w).max(0.01) * 0.004),
    ];
    let mut counts = Vec::new();
    for limit in &limits {
        let mut edges: HashMap<_, i32> = HashMap::new();
        let mut count = 0;
        for m in cut(&mesh, limit.as_ref()) {
            for t in triangles(&mesh, m) {
                count += 1;
                let [a, b, c] = t.map(|v| place(&mesh, v));
                for (from, to) in [(a, b), (b, c), (c, a)] {
                    *edges.entry((from, to)).or_default() += 1;
                }
            }
        }
        for ((from, to), n) in &edges {
            assert_eq!(edges.get(&(*to, *from)), Some(n), "an open edge");
        }
        counts.push(count);
    }
    assert_eq!(counts[0], full);
    assert!(counts.windows(2).take(3).all(|c| c[1] < c[0]), "{counts:?}");
    assert!(counts[3] * 20 < full, "{counts:?}");
}

#[test]
fn errors_are_honest_and_grow_with_each_level() {
    let mesh = build(&tessellated(Shape::UvSphere { radius: 1.0, segments: 128, rings: 64 }));
    for m in &mesh.meshlets {
        assert!(m.parent_error > m.error || (m.level == 0 && m.parent_error >= 0.0));
        // The group's sphere contains this one's, so nearer parts never look coarser.
        let (own, parent) = (Vec4::from(m.lod_sphere), Vec4::from(m.parent_sphere));
        if m.parent_error.is_finite() {
            assert!(own.truncate().distance(parent.truncate()) + own.w <= parent.w * 1.001);
        }
        for t in triangles(&mesh, m) {
            let middle = t.map(|v| Vec3::from(mesh.vertices[v as usize].position));
            let distance = 1.0 - (middle[0] + middle[1] + middle[2]).length() / 3.0;
            // Quadrics measure the mean distance; the middle of a triangle is the worst spot.
            assert!(distance <= m.error * 4.0 + 0.002, "level {}: {distance} {}", m.level, m.error);
        }
    }
}

#[test]
fn hard_edges_and_open_borders_survive() {
    // A finely divided flat plane needs only a few triangles, but keeps its outline.
    let grid = tessellated(Shape::Plane { size: 2.0, divisions: 63 });
    let mesh = build(&grid);
    assert!(!mesh.closed);
    let coarsest = cut(&mesh, &|_| 0.01);
    let count: u32 = coarsest.iter().map(|m| m.triangle_count).sum();
    assert!(count < 64 * 64 * 2 / 8, "{count}");
    let mut area = 0.0;
    for t in coarsest.iter().flat_map(|m| triangles(&mesh, m)) {
        let [a, b, c] = t.map(|v| Vec3::from(mesh.vertices[v as usize].position));
        area += (b - a).cross(c - a).length() * 0.5;
    }
    assert!((area - 4.0).abs() < 0.04, "area {area}");
}

#[test]
fn the_result_is_always_the_same() {
    let source = tessellated(Shape::Torus {
        major_radius: 1.0,
        minor_radius: 0.3,
        major_segments: 96,
        minor_segments: 32,
    });
    let (a, b) = (build(&source), build(&source));
    assert_eq!((a.meshlets, a.triangles), (b.meshlets, b.triangles));
}

#[test]
fn odd_input_is_harmless() {
    let empty = build(&TriangleMesh::default());
    assert!(empty.meshlets.is_empty() && !empty.closed);
    let levels: HashSet<u32> =
        build(primitive_mesh(Primitive::Cube)).meshlets.iter().map(|m| m.level).collect();
    assert_eq!(levels, HashSet::from([0]));
}

/// Prints timings: `cargo test --release -p aether_render --lib speed -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn speed() {
    let source = tessellated(Shape::UvSphere { radius: 1.0, segments: 720, rings: 350 });
    let start = std::time::Instant::now();
    let mesh = build(&source);
    let full = &mesh.meshlets[..mesh.full_detail];
    let filled = full.iter().map(|m| m.triangle_count).sum::<u32>() / full.len() as u32;
    let levels = mesh.meshlets.iter().map(|m| m.level).max().unwrap() + 1;
    let top: u32 = mesh
        .meshlets
        .iter()
        .filter(|m| m.parent_error.is_infinite())
        .map(|m| m.triangle_count)
        .sum();
    println!(
        "{} triangles: {:?}, {} + {} meshlets of {filled}, {levels} levels, {top} at the top",
        source.indices.len() / 3,
        start.elapsed(),
        full.len(),
        mesh.meshlets.len() - full.len(),
    );
}

/// How many vertices are left at some error.
fn left(mesh: &MeshletMesh, error: f32) -> HashSet<u32> {
    let chosen = mesh.meshlets.iter().filter(|m| m.error <= error && m.parent_error > error);
    chosen.flat_map(|m| triangles(mesh, m)).flatten().collect()
}

#[test]
fn detail_stays_where_bones_and_shapes_pull_apart() {
    use aether_core::asset::Ties;
    use aether_core::asset::rig::{PointWeights, Shift};
    let source: Shape =
        serde_json::from_str(r#"{"shape":"plane","size":4.0,"divisions":40}"#).unwrap();
    let source = tessellated(source);
    let point_of = source.point_of();
    let count = point_of.iter().max().unwrap() + 1;
    let mut points = vec![Vec3::ZERO; count as usize];
    for (&p, &at) in point_of.iter().zip(&source.positions) {
        points[p as usize] = at;
    }
    // One bone on each side.
    let weight = |p: &Vec3| PointWeights {
        bones: [u16::from(p.x > 0.05), 0, 0, 0, 0, 0, 0, 0],
        ..PointWeights::FIRST
    };
    let bones = Ties { weights: points.iter().map(weight).collect(), shifts: vec![] };
    // A bump in the middle.
    let lifted: Vec<u32> = (0..count).filter(|&p| points[p as usize].length() < 0.35).collect();
    let by = vec![Vec3::Y; lifted.len()];
    let shape = Ties { weights: vec![], shifts: vec![Shift { morph: 0, points: lifted, by }] };

    // How wide triangles between the two bones are, at some error.
    let width = |mesh: &MeshletMesh, error: f32| {
        let chosen = mesh.meshlets.iter().filter(|m| m.error <= error && m.parent_error > error);
        let across = chosen.flat_map(|m| triangles(mesh, m)).filter_map(|t| {
            let x = t.map(|v| mesh.vertices[v as usize].position[0]);
            let (low, high) = (x[0].min(x[1]).min(x[2]), x[0].max(x[1]).max(x[2]));
            (low < 0.05 && high > 0.05).then_some(high - low)
        });
        across.fold(0.0, f32::max)
    };
    let plain = build(&source);
    let few = left(&plain, 0.01).len();
    assert!(few < 700, "a plane needs few vertices: {few}");
    assert!(width(&plain, 0.01) > 0.25);
    let moving = build_moving(&source, &bones, &point_of);
    assert!(width(&moving, 0.01) < 0.11, "{}", width(&moving, 0.01));
    let kept = left(&moving, 0.01).len();
    assert!(kept < 900, "the rest is still simplified: {kept}");

    // How far simplified triangles are from where the shape puts each point.
    let lift = |v: u32| f32::from(points[point_of[v as usize] as usize].length() < 0.35);
    let off = |mesh: &MeshletMesh| {
        let chosen = mesh.meshlets.iter().filter(|m| m.error <= 0.01 && m.parent_error > 0.01);
        let left: Vec<[u32; 3]> = chosen.flat_map(|m| triangles(mesh, m)).collect();
        let at = |v: u32| source.positions[v as usize].xz();
        let mut most = 0.0f32;
        for v in 0..point_of.len() as u32 {
            let p = at(v);
            let heights = left.iter().filter_map(|t| {
                let [a, b, c] = t.map(at);
                let area = (b - a).perp_dot(c - a);
                let y = (p - a).perp_dot(c - a) / area;
                let z = (b - a).perp_dot(p - a) / area;
                let is_inside = y >= -1e-4 && z >= -1e-4 && y + z <= 1.0 + 1e-4;
                let height = lift(t[0]) * (1.0 - y - z) + lift(t[1]) * y + lift(t[2]) * z;
                is_inside.then_some((height - lift(v)).abs())
            });
            most = most.max(heights.fold(f32::INFINITY, f32::min));
        }
        most
    };
    let moving = build_moving(&source, &shape, &point_of);
    assert!(left(&moving, 0.01).len() < 900);
    assert!(off(&moving) < 0.02, "{}", off(&moving));
    assert!(off(&plain) > 0.3, "{}", off(&plain));
    // Ties of another mesh count as none.
    let wrong = Ties { weights: vec![PointWeights::FIRST; 3], shifts: vec![] };
    let same = build_moving(&source, &wrong, &point_of);
    assert_eq!(same.to_bytes(), plain.to_bytes());
}

#[test]
fn detail_stays_where_colors_change() {
    let source: Shape =
        serde_json::from_str(r#"{"shape":"plane","size":4.0,"divisions":40}"#).unwrap();
    let plain = tessellated(source);
    let mut painted = TriangleMesh::clone(&plain);
    // A red half and a white half.
    let color = |p: &Vec3| if p.x > 0.05 { Vec4::new(1.0, 0.0, 0.0, 1.0) } else { Vec4::ONE };
    painted.colors = painted.positions.iter().map(color).collect();
    painted.more_uvs = vec![painted.positions.iter().map(|p| p.xz()).collect()];
    let mesh = build(&painted);
    assert_eq!(mesh.more.len(), mesh.vertices.len());
    for (vertex, more) in mesh.vertices.iter().zip(&mesh.more) {
        let p = Vec3::from(vertex.position);
        assert_eq!((Vec4::from(more.color), more.uv), (color(&p), p.xz().to_array()));
    }
    let count = left(&mesh, 0.01).len();
    assert!(count < 900, "the rest is still simplified: {count}");
    assert!(count > left(&build(&plain), 0.01).len());
    let read = MeshletMesh::from_bytes(&mesh.to_bytes()).unwrap();
    assert_eq!(read.to_bytes(), mesh.to_bytes());
    assert_eq!(read.more.len(), mesh.more.len());
    assert!(build(&plain).more.is_empty());
}
