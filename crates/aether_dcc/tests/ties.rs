//! New vertices of a skinned mesh move like what they were made from.

use aether_asset::rig::{PointWeights, Shift, Ties};
use aether_dcc::glam::{Quat, Vec3};
use aether_dcc::*;

/// Positions of the points, in the order in which ties number them.
fn points(mesh: &BMesh) -> Vec<Vec3> {
    let shown = RenderMesh::new(mesh);
    let point_of = shown.point_of();
    let mut out = vec![Vec3::ZERO; point_of.iter().max().map_or(0, |&p| p as usize + 1)];
    point_of.iter().zip(&shown.positions).for_each(|(&p, &at)| out[p as usize] = at);
    out
}

/// A cube from 0 to 1 in height whose second bone and only shape grow stronger upwards.
fn tied() -> BMesh {
    let mut mesh = Shape::CUBE.build().unwrap();
    DccOp::Select(SelectAction::All).run(&mut mesh).unwrap();
    let up = DccOp::Transform {
        translation: Vec3::Y * 0.5,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
        pivot: None,
    };
    up.run(&mut mesh).unwrap();
    let points = points(&mesh);
    let weights = points.iter().map(|p| PointWeights::new(&mut [(0, 1.0 - p.y), (1, p.y)]));
    let upper = (0..).zip(&points).filter(|(_, p)| p.y > 0.5);
    let (numbers, by) = upper.map(|(i, _)| (i, Vec3::X)).unzip();
    let shifts = vec![Shift { morph: 3, points: numbers, by }];
    assert!(mesh.set_ties(&Ties { weights: weights.collect(), shifts }));
    mesh
}

/// Checks that each point is as strong as its height says.
#[track_caller]
fn assert_follows(mesh: &BMesh, allowed: f32) {
    mesh.validate_topology().unwrap();
    let (points, ties) = (points(mesh), mesh.ties().unwrap());
    assert!(ties.fits(points.len(), 2, 4));
    let shift = &ties.shifts[0];
    for (i, p) in points.iter().enumerate() {
        let w = &ties.weights[i];
        let second: u16 = (0..4).filter(|&k| w.bones[k] == 1).map(|k| w.weights[k]).sum();
        let second = f32::from(second) / 65535.0;
        let moved = shift.points.iter().position(|&n| n as usize == i).map(|k| shift.by[k].x);
        let wanted = p.y.clamp(0.0, 1.0);
        assert!((second - wanted).abs() <= allowed, "{p}: weight {second}");
        assert!((moved.unwrap_or(0.0) - wanted).abs() <= allowed, "{p}: shift {moved:?}");
    }
}

fn run(mesh: &mut BMesh, op: DccOp) {
    let before = mesh.vert_count();
    op.run(mesh).unwrap_or_else(|e| panic!("{op:?}: {e}"));
    assert_ne!(mesh.vert_count(), before, "{op:?}");
}

fn faces(mesh: &mut BMesh, direction: Vec3) {
    DccOp::Select(SelectAction::Mode { mode: SelectMode::Face }).run(mesh).unwrap();
    let combine = Combine::Replace;
    let action = SelectAction::Normal { direction, max_angle_degrees: 1.0, combine };
    DccOp::Select(action).run(mesh).unwrap();
}

#[test]
fn operators_mix_what_moves_vertices() {
    let extrude = DccOp::Extrude { distance: 0.0, offset: Vec3::X, individual: false };
    for (op, allowed) in
        [(DccOp::Inset { thickness: 0.2, depth: 0.0, individual: false }, 1e-3), (extrude, 1e-3)]
    {
        let mut mesh = tied();
        faces(&mut mesh, Vec3::X);
        run(&mut mesh, op);
        assert_follows(&mesh, allowed);
    }
    let bevel = |segments, affect| DccOp::Bevel { width: 0.2, segments, profile: 0.5, affect };
    // Rounded corners lie a little outside of the straight line between their ends.
    for (op, allowed) in [
        (bevel(1, BevelAffect::Edges), 2e-3),
        (bevel(4, BevelAffect::Edges), 0.1),
        (bevel(5, BevelAffect::Edges), 0.1),
        (bevel(3, BevelAffect::Vertices), 0.1),
        (DccOp::LoopCut { edge: None, cuts: 3, slide: 0.3 }, 1e-3),
    ] {
        let mut mesh = tied();
        DccOp::Select(SelectAction::Mode { mode: SelectMode::Edge }).run(&mut mesh).unwrap();
        DccOp::Select(SelectAction::All).run(&mut mesh).unwrap();
        run(&mut mesh, op);
        assert_follows(&mesh, allowed);
    }
    // Every new vertex is within a voxel of the surface that it follows.
    let mut mesh = tied();
    run(&mut mesh, DccOp::VoxelRemesh { voxel_size: 0.1 });
    assert_follows(&mesh, 0.1);
}

#[test]
fn subdividing_mixes_and_removing_keeps() {
    let mut mesh = tied();
    run(&mut mesh, DccOp::Subdivide { levels: 1 });
    let ties = mesh.ties().unwrap();
    // Before it is smoothed, a cube has 8 points at its ends, 4 edges and 4 sides in the middle.
    let strength = |w: &PointWeights| (0..4).find(|&k| w.bones[k] == 1).map(|k| w.weights[k]);
    let count = |wanted: u16| {
        ties.weights
            .iter()
            .filter(|w| strength(w).filter(|&s| s > 0).unwrap_or(0).abs_diff(wanted) < 2)
            .count()
    };
    assert_eq!([count(0), count(32768), count(65535)], [9, 8, 9]);

    let mut mesh = tied();
    faces(&mut mesh, Vec3::Y);
    run(&mut mesh, DccOp::Inset { thickness: 0.2, depth: 0.0, individual: false });
    DccOp::Select(SelectAction::All).run(&mut mesh).unwrap();
    let bigger = mesh.ties().unwrap().weights.len();
    run(&mut mesh, DccOp::MergeByDistance { distance: 0.3 });
    assert!(mesh.ties().unwrap().weights.len() < bigger);
    assert_follows(&mesh, 1e-3);
}

#[test]
fn ties_are_saved_with_the_mesh() {
    let mut mesh = tied();
    run(&mut mesh, DccOp::Subdivide { levels: 1 });
    let text = serde_json::to_string(&mesh).unwrap();
    let read: BMesh = serde_json::from_str(&text).unwrap();
    assert_eq!(read, mesh);
    assert_eq!(read.ties(), mesh.ties());
    // Meshes without bones are stored as before.
    let plain = Shape::CUBE.build().unwrap();
    assert!(!plain.has_ties() && !serde_json::to_string(&plain).unwrap().contains("ties"));

    let refuse = |change: fn(&mut MeshDocument)| {
        let mut document = MeshDocument::from(&tied());
        change(&mut document);
        assert!(BMesh::try_from(&document).is_err());
    };
    refuse(|d| d.ties.as_mut().unwrap().weights[0] = 1);
    refuse(|d| d.ties.as_mut().unwrap().weights[0] = 70_000);
    refuse(|d| d.ties.as_mut().unwrap().bones.truncate(4));
    refuse(|d| d.ties.as_mut().unwrap().shapes[0].verts[0] = 99);
    refuse(|d| d.ties.as_mut().unwrap().shapes[0].shifts[0] = f32::NAN);
    refuse(|d| d.ties.as_mut().unwrap().shapes[0].shifts.truncate(4));
}

#[test]
fn ties_need_one_entry_for_each_point() {
    let mut mesh = Shape::CUBE.build().unwrap();
    let ties = |count| Ties { weights: vec![PointWeights::FIRST; count], shifts: vec![] };
    assert!(!mesh.set_ties(&ties(7)) && !mesh.has_ties());
    assert!(mesh.set_ties(&ties(8)));
}
