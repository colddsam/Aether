//! Unwrapped meshes must cover the unit square without overlaps, folds or strong distortion.

use aether_dcc::glam::{Vec2, Vec3};
use aether_dcc::uv::{UnwrapMethod, UvReport, report};
use aether_dcc::*;

fn unwrap(mesh: &mut BMesh, method: UnwrapMethod) -> UvReport {
    DccOp::Unwrap { method, margin: 0.01, uv_set: 0 }.run(mesh).unwrap();
    mesh.validate_topology().unwrap();
    check_overlap(mesh);
    let r = report(mesh);
    assert_eq!(r.flipped, 0, "{r:?}");
    r
}

/// Rasterizes all triangles, shrunk a little so that neighbours do not count as overlapping.
fn check_overlap(mesh: &BMesh) {
    const SIZE: usize = 700;
    let triangles = RenderMesh::new(mesh);
    let mut covered = vec![false; SIZE * SIZE];
    let (mut doubled, mut filled) = (0, 0);
    for t in triangles.triangle_indices() {
        let [a, b, c] = t.map(|i| triangles.uvs[i]);
        for uv in [a, b, c] {
            assert!(uv.cmpge(Vec2::ZERO).all() && uv.cmple(Vec2::ONE).all(), "{uv}");
        }
        let (min, max) = (a.min(b).min(c) * SIZE as f32, a.max(b).max(c) * SIZE as f32);
        for y in min.y as usize..=(max.y as usize).min(SIZE - 1) {
            for x in min.x as usize..=(max.x as usize).min(SIZE - 1) {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / SIZE as f32;
                let inside = [(a, b), (b, c), (c, a)].iter().all(|&(a, b)| {
                    let edge = b - a;
                    edge.perp_dot(p - a) > edge.length() * 1e-5
                });
                if inside {
                    filled += 1;
                    doubled += usize::from(std::mem::replace(&mut covered[y * SIZE + x], true));
                }
            }
        }
    }
    assert!(doubled * 2000 <= filled, "{doubled} of {filled} pixels are covered twice");
}

fn mark_seams(mesh: &mut BMesh, wanted: impl Fn(Vec3, Vec3) -> bool) {
    let edges = mesh
        .edges()
        .filter(|(_, e)| {
            let [a, b] = e.verts().map(|v| mesh.position(v));
            wanted(a, b)
        })
        .map(|(id, _)| index_of(id))
        .collect();
    for action in [
        SelectAction::Mode { mode: SelectMode::Edge },
        SelectAction::pick(SelectMode::Edge, edges, Combine::Replace),
    ] {
        DccOp::Select(action).run(mesh).unwrap();
    }
    DccOp::SetSeam { seam: true }.run(mesh).unwrap();
}

#[test]
fn every_shape_unwraps_with_every_method() {
    for shape in Shape::ALL {
        for method in [UnwrapMethod::SmartBox, UnwrapMethod::Seams] {
            let mut mesh = shape.build().unwrap();
            let r = unwrap(&mut mesh, method);
            assert!(r.angle_distortion < 1.35, "{} {method:?}: {r:?}", shape.name());
            assert!(r.coverage > 0.35, "{} {method:?}: {r:?}", shape.name());
        }
    }
}

#[test]
fn a_cube_cut_open_becomes_one_undistorted_piece() {
    let mut mesh = Shape::CUBE.build().unwrap();
    // Leaves a cross: the bottom joined to four walls, and the top hanging on one of them.
    mark_seams(&mut mesh, |a, b| a.y != b.y || (a.y > 0.0 && !(a.x > 0.0 && b.x > 0.0)));
    let r = unwrap(&mut mesh, UnwrapMethod::Seams);
    assert_eq!(r.charts, 1);
    assert!((r.angle_distortion - 1.0).abs() < 1e-3, "{r:?}");
}

#[test]
fn a_cylinder_cut_along_its_side_unrolls_to_rectangles() {
    let mut mesh = Shape::Cylinder { radius: 0.5, height: 1.0, segments: 48 }.build().unwrap();
    let cut = std::cell::Cell::new(false);
    mark_seams(&mut mesh, |a, b| {
        let side = a.y != b.y;
        // The rims, and just one of the vertical edges.
        !side || !cut.replace(true)
    });
    let r = unwrap(&mut mesh, UnwrapMethod::Seams);
    assert_eq!(r.charts, 3, "two caps and the side");
    assert!(r.angle_distortion < 1.01, "{r:?}");
}

#[test]
fn a_large_curved_chart_converges() {
    let mut mesh = Shape::UvSphere { radius: 1.0, segments: 128, rings: 64 }.build().unwrap();
    // Two hemispheres.
    mark_seams(&mut mesh, |a, b| a.y.abs() < 1e-5 && b.y.abs() < 1e-5);
    let r = unwrap(&mut mesh, UnwrapMethod::Seams);
    assert_eq!(r.charts, 2);
    // The ideal conformal map of a hemisphere is a stereographic projection: no distortion.
    assert!(r.angle_distortion < 1.02, "{r:?}");
}

#[test]
fn unwrapping_is_reproducible_and_checks_its_input() {
    let mut a = Shape::TORUS.build().unwrap();
    DccOp::Subdivide { levels: 1 }.run(&mut a).unwrap();
    let mut b = a.clone();
    unwrap(&mut a, UnwrapMethod::SmartBox);
    unwrap(&mut b, UnwrapMethod::SmartBox);
    assert_eq!(MeshDocument::from(&a), MeshDocument::from(&b));

    let mut mesh = Shape::CUBE.build().unwrap();
    assert!(DccOp::SetSeam { seam: true }.run(&mut mesh.clone()).is_err(), "nothing selected");
    let method = UnwrapMethod::Seams;
    assert!(DccOp::Unwrap { method, margin: f32::NAN, uv_set: 0 }.run(&mut mesh.clone()).is_err());
    DccOp::Select(SelectAction::All).run(&mut mesh).unwrap();
    DccOp::Delete { what: DeleteWhat::Vertices }.run(&mut mesh).unwrap();
    assert!(
        DccOp::Unwrap { method, margin: 0.01, uv_set: 0 }.run(&mut mesh).is_err(),
        "nothing to unwrap"
    );
}
