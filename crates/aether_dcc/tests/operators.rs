//! Every operator must keep the topology valid and the Euler characteristic predictable.

use aether_dcc::glam::{Quat, Vec2, Vec3};
use aether_dcc::*;

fn run(mesh: &mut BMesh, op: DccOp) {
    try_run(mesh, op.clone()).unwrap_or_else(|e| panic!("{op:?}: {e}"));
}

/// Runs an operator as the command bus does: on a copy, keeping the original on failure.
fn try_run(mesh: &mut BMesh, op: DccOp) -> Result<(), DccError> {
    let mut copy = mesh.clone();
    op.run(&mut copy)?;
    copy.validate_topology().unwrap_or_else(|e| panic!("{op:?}: {e}"));
    *mesh = copy;
    Ok(())
}

fn select(mesh: &mut BMesh, action: SelectAction) {
    run(mesh, DccOp::Select(action));
}

fn mode(mesh: &mut BMesh, mode: SelectMode) {
    select(mesh, SelectAction::Mode { mode });
}

fn faces_towards(mesh: &mut BMesh, direction: Vec3) {
    mode(mesh, SelectMode::Face);
    select(
        mesh,
        SelectAction::Normal { direction, max_angle_degrees: 1.0, combine: Combine::Replace },
    );
}

fn shape(s: Shape) -> BMesh {
    let mesh = s.build().unwrap();
    mesh.validate_topology().unwrap();
    mesh
}

#[track_caller]
fn assert_closed(mesh: &BMesh, euler: i64) {
    assert!(mesh.is_closed_manifold(), "not a closed manifold");
    assert_eq!(mesh.euler_characteristic(), euler);
    assert!(volume(mesh) > 0.0, "inside out");
}

fn volume(mesh: &BMesh) -> f32 {
    RenderMesh::new(mesh).triangles().map(|[a, b, c]| a.dot(b.cross(c)) / 6.0).sum()
}

fn extrude(distance: f32) -> DccOp {
    DccOp::Extrude { distance, offset: Vec3::ZERO, individual: false }
}

fn bevel(width: f32, segments: u32) -> DccOp {
    DccOp::Bevel { width, segments, profile: 0.5, affect: BevelAffect::Edges }
}

/// Small deterministic generator, so failures reproduce from the seed.
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
    fn unit(&mut self) -> f32 {
        self.below(10_001) as f32 / 10_000.0
    }
}

#[test]
fn shapes_have_the_expected_topology() {
    for s in Shape::ALL {
        let mesh = shape(s);
        match s {
            Shape::Plane { .. } => assert_eq!(mesh.euler_characteristic(), 1),
            Shape::Torus { .. } => assert_closed(&mesh, 0),
            _ => assert_closed(&mesh, 2),
        }
        let render = RenderMesh::new(&mesh);
        for ([a, b, c], &f) in render.triangles().zip(&render.triangle_faces) {
            let n = (b - a).cross(c - a);
            assert!(n.dot(mesh.face_normal(f)) > 0.0, "{}: bad triangle", s.name());
        }
        assert!(render.normals.iter().all(|n| (n.length() - 1.0).abs() < 1e-4));
        assert!(render.uvs.iter().all(|uv| uv.is_finite()));
    }
    let cube = shape(Shape::CUBE);
    assert_eq!((cube.vert_count(), cube.edge_count(), cube.face_count()), (8, 12, 6));
    assert!(Shape::Cube { size: f32::NAN }.build().is_err());
    assert!(Shape::IcoSphere { radius: 1.0, subdivisions: 20 }.build().is_err());
}

#[test]
fn euler_operators_keep_a_cube_valid() {
    let mut mesh = shape(Shape::CUBE);
    let (e, edge) = mesh.edges().next().map(|(k, e)| (k, *e)).unwrap();
    let f = mesh.edge_faces(e).next().unwrap();
    let (middle, _) = mesh.split_edge(e, 0.25).unwrap();
    mesh.validate_topology().unwrap();
    assert_closed(&mesh, 2);
    let far = mesh.face_verts(f).find(|&v| !edge.verts().contains(&v) && v != middle).unwrap();
    mesh.split_face(f, middle, far).unwrap();
    mesh.validate_topology().unwrap();
    assert_closed(&mesh, 2);
    assert_eq!(mesh.split_face(f, middle, far), Err(TopologyError::CannotSplitFace));

    let f = mesh.faces().next().unwrap().0;
    mesh.kill_face(f).unwrap();
    mesh.validate_topology().unwrap();
    assert_eq!(mesh.euler_characteristic(), 1);
    mesh.kill_vert(middle).unwrap();
    mesh.validate_topology().unwrap();
    assert_eq!(mesh.kill_vert(middle), Err(TopologyError::Missing));
}

#[test]
fn edges_can_have_any_number_of_faces() {
    let mut mesh = BMesh::default();
    let (a, b) = (mesh.make_vert(Vec3::ZERO), mesh.make_vert(Vec3::Y));
    for i in 0..5 {
        let angle = i as f32;
        let c = mesh.make_vert(Vec3::new(angle.cos(), 0.5, angle.sin()));
        mesh.make_face(&[a, b, c]).unwrap();
        mesh.validate_topology().unwrap();
    }
    let e = mesh.find_edge(a, b).unwrap();
    assert_eq!(mesh.edge_face_count(e), 5);
    assert_eq!(mesh.make_edge(b, a), Err(TopologyError::DuplicateEdge));
    // Operators that need a surface refuse; the mesh stays as it was.
    mode(&mut mesh, SelectMode::Edge);
    select(&mut mesh, SelectAction::pick(SelectMode::Edge, vec![index_of(e)], Combine::Replace));
    let before = mesh.clone();
    assert!(try_run(&mut mesh, bevel(0.1, 1)).is_err());
    assert!(try_run(&mut mesh, DccOp::LoopCut { edge: None, cuts: 1, slide: 0.0 }).is_err());
    assert_eq!(mesh, before);
    // Others cope with it.
    run(&mut mesh, DccOp::Subdivide { levels: 1 });
    let any = mesh.edges().next().unwrap().0;
    mesh.split_edge(any, 0.5).unwrap();
    mesh.validate_topology().unwrap();
}

#[test]
fn extrude_faces() {
    let mut cube = shape(Shape::CUBE);
    faces_towards(&mut cube, Vec3::Y);
    run(&mut cube, extrude(0.5));
    assert_closed(&cube, 2);
    assert!((volume(&cube) - 1.5).abs() < 1e-5);
    assert_eq!(cube.selected_faces().count(), 1);
    run(&mut cube, extrude(0.5));
    assert!((volume(&cube) - 2.0).abs() < 1e-5);

    // Two neighbouring faces move as one region along their average normal.
    let mut cube = shape(Shape::CUBE);
    faces_towards(&mut cube, Vec3::Y);
    let x =
        SelectAction::Normal { direction: Vec3::X, max_angle_degrees: 1.0, combine: Combine::Add };
    select(&mut cube, x);
    run(&mut cube, extrude(2f32.sqrt()));
    assert_closed(&cube, 2);
    assert_eq!((cube.vert_count(), cube.face_count()), (14, 12));
    assert!((volume(&cube) - 3.0).abs() < 1e-4);

    // A plane becomes a solid, a full sphere has no border.
    let mut plane = shape(Shape::Plane { size: 1.0, divisions: 3 });
    mode(&mut plane, SelectMode::Face);
    select(&mut plane, SelectAction::All);
    run(&mut plane, extrude(0.25));
    assert_closed(&plane, 2);
    assert!((volume(&plane) - 0.25).abs() < 1e-5);
    let mut sphere = shape(Shape::ICO_SPHERE);
    select(&mut sphere, SelectAction::All);
    assert!(try_run(&mut sphere, extrude(1.0)).is_err());

    let mut cube = shape(Shape::CUBE);
    select(&mut cube, SelectAction::All);
    run(&mut cube, DccOp::Extrude { distance: 0.2, offset: Vec3::ZERO, individual: true });
    assert_eq!(cube.selected_faces().count(), 6);
    assert_eq!(cube.face_count(), 30);
}

#[test]
fn extrude_edges_and_vertices() {
    let mut plane = shape(Shape::PLANE);
    mode(&mut plane, SelectMode::Edge);
    let border = plane.edges().next().unwrap().0;
    select(
        &mut plane,
        SelectAction::pick(SelectMode::Edge, vec![index_of(border)], Combine::Replace),
    );
    let offset = Vec3::Y;
    run(&mut plane, DccOp::Extrude { distance: 0.0, offset, individual: false });
    assert_eq!((plane.vert_count(), plane.edge_count(), plane.face_count()), (6, 7, 2));
    assert_eq!(plane.selected_edges().count(), 1);
    // The new face continues the old one without a flip.
    let shared: Vec<_> = plane.edges().filter(|(e, _)| plane.edge_face_count(*e) == 2).collect();
    let loops: Vec<_> =
        plane.edge_loops(shared[0].0).map(|l| plane.corner(l).unwrap().vert).collect();
    assert_ne!(loops[0], loops[1]);

    let mut mesh = BMesh::default();
    mesh.make_vert(Vec3::ZERO);
    select(&mut mesh, SelectAction::All);
    run(&mut mesh, DccOp::Extrude { distance: 0.0, offset, individual: false });
    assert_eq!((mesh.vert_count(), mesh.edge_count()), (2, 1));
}

#[test]
fn inset_shrinks_inside_the_surface() {
    let mut cube = shape(Shape::CUBE);
    faces_towards(&mut cube, Vec3::Y);
    let inset = |thickness, depth, individual| DccOp::Inset { thickness, depth, individual };
    run(&mut cube, inset(0.1, 0.0, false));
    assert_closed(&cube, 2);
    let f = cube.selected_faces().next().unwrap();
    assert!((cube.face_area_normal(f).length() * 0.5 - 0.64).abs() < 1e-5);
    assert!((volume(&cube) - 1.0).abs() < 1e-5);
    run(&mut cube, inset(0.1, -0.5, false));
    assert_closed(&cube, 2);

    let mut plane = shape(Shape::Plane { size: 1.0, divisions: 4 });
    mode(&mut plane, SelectMode::Face);
    select(&mut plane, SelectAction::All);
    let mut region = plane.clone();
    run(&mut region, inset(0.05, 0.0, false));
    assert_eq!((region.face_count(), region.euler_characteristic()), (16 + 16, 1));
    let widest =
        region.selected_verts().map(|v| region.position(v).abs().max_element()).fold(0.0, f32::max);
    assert!((widest - 0.45).abs() < 1e-5);
    // The UVs move with the vertices, so the texture does not shift.
    for (f, _) in region.faces() {
        for l in region.face_loops(f) {
            let l = region.corner(l).unwrap();
            let p = region.position(l.vert);
            assert!(l.uv.abs_diff_eq(Vec2::new(p.x + 0.5, 0.5 - p.z), 1e-4), "{} {p}", l.uv);
        }
    }
    run(&mut plane, inset(0.05, 0.0, true));
    assert_eq!((plane.face_count(), plane.euler_characteristic()), (16 * 5, 1));
}

#[test]
fn bevel_every_kind_of_corner() {
    // Whole cube: rounded edges and spherical corners.
    for segments in 1..=6 {
        let mut cube = shape(Shape::CUBE);
        select(&mut cube, SelectAction::All);
        run(&mut cube, bevel(0.2, segments));
        assert_closed(&cube, 2);
        if segments >= 2 {
            // Every corner patch lies on the sphere that fits the rounding.
            for (v, vert) in cube.verts() {
                let outside = vert.position.abs() - Vec3::splat(0.3);
                if outside.min_element() > 1e-3 {
                    let r = outside.length();
                    assert!((r - 0.2).abs() < 0.006, "{segments} segments, {v:?}: {r}");
                }
            }
        }
    }
    // One edge, a path of two, and three edges around a corner.
    for count in 1..=3 {
        for segments in 1..=5 {
            let mut cube = shape(Shape::CUBE);
            mode(&mut cube, SelectMode::Edge);
            let v = cube.verts().next().unwrap().0;
            let edges = cube.vert_edges(v).take(count).map(index_of).collect();
            select(&mut cube, SelectAction::pick(SelectMode::Edge, edges, Combine::Replace));
            run(&mut cube, bevel(0.1, segments));
            assert_closed(&cube, 2);
            assert!(volume(&cube) < 1.0);
        }
    }
    // A single edge has the exact volume of a flat cut.
    let mut cube = shape(Shape::CUBE);
    mode(&mut cube, SelectMode::Edge);
    let index = index_of(cube.edges().next().unwrap().0);
    select(&mut cube, SelectAction::pick(SelectMode::Edge, vec![index], Combine::Replace));
    run(&mut cube, bevel(0.1, 1));
    assert!((volume(&cube) - 0.995).abs() < 1e-5);
}

#[test]
fn bevel_curved_and_open_surfaces() {
    for s in [Shape::CYLINDER, Shape::CONE, Shape::TORUS, Shape::ICO_SPHERE] {
        for segments in [1, 2, 3] {
            let mut mesh = shape(s);
            let euler = mesh.euler_characteristic();
            select(&mut mesh, SelectAction::All);
            run(&mut mesh, bevel(0.01, segments));
            assert_closed(&mesh, euler);
        }
    }
    // Far too wide: limited so that no face turns inside out.
    let mut cube = shape(Shape::CUBE);
    select(&mut cube, SelectAction::All);
    run(&mut cube, bevel(50.0, 3));
    assert_closed(&cube, 2);
    assert!(cube.verts().all(|(_, v)| v.position.abs().max_element() <= 0.5001));

    // An edge that runs into the border of an open surface, and a loop in the middle of one.
    let mut plane = shape(Shape::Plane { size: 1.0, divisions: 4 });
    mode(&mut plane, SelectMode::Edge);
    let inner = plane.edges().find(|(e, _)| plane.edge_face_count(*e) == 2).unwrap().0;
    let mut single = plane.clone();
    let pick = SelectAction::pick(SelectMode::Edge, vec![index_of(inner)], Combine::Replace);
    select(&mut single, pick);
    run(&mut single, bevel(0.05, 3));
    assert_eq!(single.euler_characteristic(), 1);
    select(&mut plane, SelectAction::EdgeLoop { edge: index_of(inner), combine: Combine::Replace });
    assert_eq!(plane.selected_edges().count(), 4);
    run(&mut plane, bevel(0.05, 2));
    assert_eq!(plane.euler_characteristic(), 1);

    for segments in 1..=4 {
        let mut cube = shape(Shape::CUBE);
        select(&mut cube, SelectAction::All);
        let affect = BevelAffect::Vertices;
        run(&mut cube, DccOp::Bevel { width: 0.2, segments, profile: 0.5, affect });
        assert_closed(&cube, 2);
    }
}

#[test]
fn loop_cut_follows_the_ring() {
    let mut cube = shape(Shape::CUBE);
    let vertical = cube
        .edges()
        .find(|(_, e)| {
            let [a, b] = e.verts().map(|v| cube.position(v));
            (a - b).y.abs() > 0.5
        })
        .unwrap()
        .0;
    let cut = |cuts, slide| DccOp::LoopCut { edge: Some(index_of(vertical)), cuts, slide };
    let mut one = cube.clone();
    run(&mut one, cut(1, 0.5));
    assert_closed(&one, 2);
    assert_eq!((one.vert_count(), one.face_count(), one.selected_edges().count()), (12, 10, 4));
    let ys: Vec<f32> = one.selected_verts().map(|v| one.position(v).y).collect();
    assert!(ys.iter().all(|y| (y.abs() - 0.245).abs() < 1e-5 && *y == ys[0]), "{ys:?}");
    run(&mut cube, cut(3, 0.0));
    assert_closed(&cube, 2);
    assert_eq!(cube.face_count(), 6 + 12);

    // Rings that end at triangles or borders.
    let mut sphere = shape(Shape::UV_SPHERE);
    let e = sphere
        .edges()
        .find(|(e, _)| sphere.edge_faces(*e).all(|f| sphere.face(f).unwrap().len() == 4));
    let edge = Some(index_of(e.unwrap().0));
    run(&mut sphere, DccOp::LoopCut { edge, cuts: 2, slide: -1.0 });
    assert_closed(&sphere, 2);
    let mut torus = shape(Shape::TORUS);
    let edge = Some(index_of(torus.edges().next().unwrap().0));
    run(&mut torus, DccOp::LoopCut { edge, cuts: 2, slide: 0.0 });
    assert_closed(&torus, 0);
    let mut ico = shape(Shape::ICO_SPHERE);
    let edge = Some(index_of(ico.edges().next().unwrap().0));
    assert!(try_run(&mut ico, DccOp::LoopCut { edge, cuts: 1, slide: 0.0 }).is_err());
}

#[test]
fn loop_cut_crosses_a_moebius_band() {
    let (n, mut mesh) = (9, BMesh::default());
    let rows: Vec<[VertId; 2]> = (0..n)
        .map(|i| {
            let around = i as f32 / n as f32 * std::f32::consts::TAU;
            let out = Vec3::new(around.cos(), 0.0, around.sin());
            let side = (out * (around * 0.5).cos() + Vec3::Y * (around * 0.5).sin()) * 0.3;
            [mesh.make_vert(out - side), mesh.make_vert(out + side)]
        })
        .collect();
    for i in 0..n {
        let (a, b) = (rows[i], rows[(i + 1) % n]);
        let b = if i + 1 == n { [b[1], b[0]] } else { b };
        mesh.make_face(&[a[0], a[1], b[1], b[0]]).unwrap();
    }
    let euler = mesh.euler_characteristic();
    let edge = Some(index_of(mesh.find_edge(rows[0][0], rows[0][1]).unwrap()));
    run(&mut mesh, DccOp::LoopCut { edge, cuts: 2, slide: 0.0 });
    assert_eq!((mesh.face_count(), mesh.euler_characteristic()), (27, euler));
}

#[test]
fn merge_by_distance_welds_and_cleans_up() {
    // Two separate cubes that touch in a face: welding joins them along it.
    let mut doc = MeshDocument::from(&shape(Shape::CUBE));
    let count = doc.positions.len() as u32 / 3;
    let moved: Vec<f32> =
        doc.positions.iter().enumerate().map(|(i, x)| x + f32::from(i % 3 == 0)).collect();
    doc.positions.extend(moved);
    doc.face_sizes.extend(doc.face_sizes.clone());
    doc.face_verts.extend(doc.face_verts.clone().iter().map(|i| i + count));
    doc.uvs.clear();
    let mut mesh = BMesh::try_from(&doc).unwrap();
    assert_eq!(mesh.vert_count(), 16);
    run(&mut mesh, DccOp::MergeByDistance { distance: 0.001 });
    assert_eq!((mesh.vert_count(), mesh.face_count()), (12, 11));

    // Collapsing a short edge of a closed surface keeps it closed.
    let mut sphere = shape(Shape::ICO_SPHERE);
    let (a, b) = sphere.edges().next().map(|(_, e)| (e.verts()[0], e.verts()[1])).unwrap();
    let pick = vec![index_of(a), index_of(b)];
    select(&mut sphere, SelectAction::pick(SelectMode::Vertex, pick, Combine::Replace));
    run(&mut sphere, DccOp::MergeByDistance { distance: 1.0 });
    assert_closed(&sphere, 2);
    // Everything into one point.
    select(&mut sphere, SelectAction::All);
    run(&mut sphere, DccOp::MergeByDistance { distance: 100.0 });
    assert_eq!((sphere.vert_count(), sphere.edge_count(), sphere.face_count()), (1, 0, 0));
}

#[test]
fn subdivision_smooths_towards_a_sphere() {
    let mut cube = shape(Shape::CUBE);
    run(&mut cube, DccOp::Subdivide { levels: 3 });
    assert_closed(&cube, 2);
    assert_eq!(cube.face_count(), 6 * 64);
    let radii: Vec<f32> = cube.verts().map(|(_, v)| v.position.length()).collect();
    let (min, max) = radii.iter().fold((9.0f32, 0.0f32), |(a, b), &r| (a.min(r), b.max(r)));
    assert!(max / min < 1.2 && max < 0.5, "{min} {max}");
    let mut torus = shape(Shape::TORUS);
    run(&mut torus, DccOp::Subdivide { levels: 1 });
    assert_closed(&torus, 0);
    // Straight borders stay straight and corners stay in place.
    let mut plane = shape(Shape::PLANE);
    run(&mut plane, DccOp::Subdivide { levels: 2 });
    assert_eq!((plane.face_count(), plane.euler_characteristic()), (16, 1));
    assert!(plane.verts().all(|(_, v)| v.position.y == 0.0));
}

#[test]
fn selection_tools() {
    let mut mesh = shape(Shape::Plane { size: 1.0, divisions: 6 });
    mode(&mut mesh, SelectMode::Face);
    let (min, max) = (Vec3::new(-0.2, -1.0, -0.2), Vec3::new(0.2, 1.0, 0.2));
    select(&mut mesh, SelectAction::Bounds { min, max, combine: Combine::Replace });
    assert_eq!(mesh.selected_faces().count(), 4);
    select(&mut mesh, SelectAction::Grow);
    assert_eq!(mesh.selected_faces().count(), 16);
    select(&mut mesh, SelectAction::Shrink);
    assert_eq!(mesh.selected_faces().count(), 4);
    select(&mut mesh, SelectAction::Invert);
    assert_eq!(mesh.selected_faces().count(), 32);
    mode(&mut mesh, SelectMode::Vertex);
    select(&mut mesh, SelectAction::Invert);
    assert_eq!(mesh.selected_verts().count(), 1);

    mode(&mut mesh, SelectMode::Edge);
    let inner = mesh.edges().find(|(e, _)| mesh.edge_face_count(*e) == 2).unwrap().0;
    let edge = index_of(inner);
    select(&mut mesh, SelectAction::EdgeLoop { edge, combine: Combine::Replace });
    assert_eq!(mesh.selected_edges().count(), 6);
    select(&mut mesh, SelectAction::EdgeRing { edge, combine: Combine::Replace });
    assert_eq!(mesh.selected_edges().count(), 7);
    let border = mesh.edges().find(|(e, _)| mesh.edge_face_count(*e) == 1).unwrap().0;
    select(&mut mesh, SelectAction::EdgeLoop { edge: index_of(border), combine: Combine::Replace });
    assert_eq!(mesh.selected_edges().count(), 24);
    let before = mesh.clone();
    let missing = SelectAction::pick(SelectMode::Edge, vec![9999], Combine::Replace);
    assert!(try_run(&mut mesh, DccOp::Select(missing)).is_err());
    assert_eq!(mesh, before);
}

#[test]
fn normals_and_shading() {
    let mut cube = shape(Shape::CUBE);
    assert_eq!(RenderMesh::new(&cube).positions.len(), 24);
    run(&mut cube, DccOp::SetShading { smooth: true, sharp_angle_degrees: None });
    let smooth = RenderMesh::new(&cube);
    assert!(
        smooth.normals.iter().zip(&smooth.positions).all(|(n, p)| n.dot(p.normalize()) > 0.999)
    );
    run(&mut cube, DccOp::SetShading { smooth: true, sharp_angle_degrees: Some(30.0) });
    assert!(RenderMesh::new(&cube).normals.iter().all(|n| n.abs().max_element() > 0.999));

    for s in [Shape::CUBE, Shape::TORUS, Shape::CONE] {
        let mut mesh = shape(s);
        let expected = volume(&mesh);
        run(&mut mesh, DccOp::FlipNormals);
        assert!((volume(&mesh) + expected).abs() < 1e-5);
        // Mix the orientations, then repair them.
        mode(&mut mesh, SelectMode::Face);
        let some = mesh.faces().map(|(f, _)| index_of(f)).step_by(3).collect();
        select(&mut mesh, SelectAction::pick(SelectMode::Face, some, Combine::Replace));
        run(&mut mesh, DccOp::FlipNormals);
        run(&mut mesh, DccOp::RecalculateNormals);
        assert!(mesh.is_closed_manifold());
        assert!((volume(&mesh) - expected).abs() < 1e-5);
    }
}

#[test]
fn concave_faces_tessellate_exactly() {
    // A star and a comb: ear clipping must cover the area without overlap.
    let star: Vec<Vec3> = (0..10)
        .map(|i| {
            let (sin, cos) = (i as f32 * std::f32::consts::PI / 5.0).sin_cos();
            Vec3::new(cos, sin, 0.0) * if i % 2 == 0 { 1.0 } else { 0.3 }
        })
        .collect();
    let mut comb: Vec<Vec3> = vec![Vec3::new(8.0, -1.0, 0.0)];
    comb.extend((0..9).rev().map(|i| Vec3::new(i as f32, if i % 2 == 0 { 0.0 } else { 5.0 }, 0.0)));
    comb.push(Vec3::new(0.0, -1.0, 0.0));
    for points in [star, comb] {
        let mut mesh = BMesh::default();
        let verts: Vec<VertId> = points.iter().map(|&p| mesh.make_vert(p)).collect();
        let f = mesh.make_face(&verts).unwrap();
        let area = mesh.face_area_normal(f);
        let render = RenderMesh::new(&mesh);
        assert_eq!(render.triangle_faces.len(), points.len() - 2);
        let total: f32 = render
            .triangles()
            .map(|[a, b, c]| {
                let n = (b - a).cross(c - a);
                assert!(n.dot(area) > 0.0);
                n.length()
            })
            .sum();
        assert!((total - area.length()).abs() < 1e-3);
    }
}

#[test]
fn documents_round_trip_and_reject_nonsense() {
    let mut mesh = shape(Shape::CUBE);
    faces_towards(&mut mesh, Vec3::Y);
    run(&mut mesh, extrude(0.3));
    run(&mut mesh, bevel(0.05, 2));
    let json = serde_json::to_string(&mesh).unwrap();
    let back: BMesh = serde_json::from_str(&json).unwrap();
    back.validate_topology().unwrap();
    assert_eq!(back, mesh);
    assert_eq!(serde_json::to_string(&back).unwrap(), json);

    let triangle = r#"{"positions":[0,0,0,1,0,0,0,1,0],"face_sizes":[3],"face_verts":[0,1,2]}"#;
    assert_eq!(serde_json::from_str::<BMesh>(triangle).unwrap().face_count(), 1);
    for bad in [
        r#"{"positions":[0,0,0],"face_sizes":[3],"face_verts":[0,1,2]}"#,
        r#"{"positions":[0,0],"face_sizes":[],"face_verts":[]}"#,
        r#"{"positions":[0,0,0,1,0,0,0,1,0],"face_sizes":[4],"face_verts":[0,1,2]}"#,
        r#"{"positions":[0,0,0,1,0,0,0,1,0],"face_sizes":[3],"face_verts":[0,1,1]}"#,
        r#"{"positions":"AAA=","face_sizes":[],"face_verts":[]}"#,
    ] {
        assert!(serde_json::from_str::<BMesh>(bad).is_err(), "{bad}");
    }
}

fn random_op(rng: &mut Rng, mesh: &BMesh) -> DccOp {
    let mode = [SelectMode::Vertex, SelectMode::Edge, SelectMode::Face][rng.below(3)];
    let one = |rng: &mut Rng, ids: Vec<u32>| ids.get(rng.below(ids.len().max(1))).copied();
    let edge = one(rng, mesh.edges().map(|(e, _)| index_of(e)).collect()).unwrap_or(0);
    let combine = [Combine::Replace, Combine::Add, Combine::Toggle][rng.below(3)];
    let individual = rng.below(2) == 0;
    match rng.below(16) {
        0 => DccOp::Select(SelectAction::Mode { mode }),
        1 | 2 => {
            let ids: Vec<u32> = match mesh.mode() {
                SelectMode::Vertex => mesh.verts().map(|(k, _)| index_of(k)).collect(),
                SelectMode::Edge => mesh.edges().map(|(k, _)| index_of(k)).collect(),
                SelectMode::Face => mesh.faces().map(|(k, _)| index_of(k)).collect(),
            };
            let mut picked: Vec<u32> =
                (0..1 + rng.below(4)).filter_map(|_| one(rng, ids.clone())).collect();
            picked.sort_unstable();
            picked.dedup();
            DccOp::Select(SelectAction::pick(mesh.mode(), picked, combine))
        }
        3 => DccOp::Select(SelectAction::EdgeLoop { edge, combine }),
        4 => DccOp::Select(
            [SelectAction::Grow, SelectAction::Shrink, SelectAction::Invert][rng.below(3)].clone(),
        ),
        5 | 6 => {
            DccOp::Extrude { distance: 0.1 + rng.unit() * 0.2, offset: Vec3::ZERO, individual }
        }
        7 => DccOp::Inset { thickness: rng.unit() * 0.05, depth: rng.unit() * 0.1, individual },
        8 | 9 => DccOp::Bevel {
            width: 0.01 + rng.unit() * 0.1,
            segments: 1 + rng.below(4) as u32,
            profile: rng.unit(),
            affect: if rng.below(3) == 0 { BevelAffect::Vertices } else { BevelAffect::Edges },
        },
        10 => DccOp::LoopCut {
            edge: Some(edge),
            cuts: 1 + rng.below(3) as u32,
            slide: rng.unit() * 2.0 - 1.0,
        },
        11 => DccOp::MergeByDistance { distance: rng.unit() * 0.05 },
        12 if mesh.face_count() < 400 => DccOp::Subdivide { levels: 1 },
        13 => DccOp::Transform {
            translation: Vec3::new(rng.unit(), rng.unit(), rng.unit()) * 0.1,
            rotation: Quat::from_rotation_y(rng.unit()),
            scale: Vec3::splat(0.5 + rng.unit()),
            pivot: None,
        },
        14 => DccOp::Delete { what: DeleteWhat::Faces },
        15 => [DccOp::RecalculateNormals, DccOp::FlipNormals][rng.below(2)].clone(),
        _ => DccOp::SetShading { smooth: individual, sharp_angle_degrees: Some(40.0) },
    }
}

#[test]
fn random_edits_stay_valid_and_replay_identically() {
    let mut applied = 0;
    for seed in 1..=120u64 {
        let mut rng = Rng(seed * 0x9E37_79B9);
        let start = Shape::ALL[rng.below(Shape::ALL.len())];
        // Coarse versions, so that random picks meet each other.
        let mut mesh = shape(match start {
            Shape::UvSphere { radius, .. } => Shape::UvSphere { radius, segments: 8, rings: 4 },
            Shape::IcoSphere { radius, .. } => Shape::IcoSphere { radius, subdivisions: 1 },
            Shape::Cylinder { radius, height, .. } => {
                Shape::Cylinder { radius, height, segments: 8 }
            }
            Shape::Torus { major_radius, minor_radius, .. } => {
                Shape::Torus { major_radius, minor_radius, major_segments: 8, minor_segments: 6 }
            }
            Shape::Plane { size, .. } => Shape::Plane { size, divisions: 4 },
            other => other,
        });
        for _ in 0..25 {
            let op = random_op(&mut rng, &mesh);
            let mut again = mesh.clone();
            let before = mesh.clone();
            if try_run(&mut mesh, op.clone()).is_err() {
                assert_eq!(mesh, before);
                continue;
            }
            applied += 1;
            // Redo replays operators, so equal input must give equal output, keys included.
            op.run(&mut again).unwrap();
            assert_eq!(again.selection_state(), mesh.selection_state(), "seed {seed} {op:?}");
            assert_eq!(MeshDocument::from(&again), MeshDocument::from(&mesh), "seed {seed} {op:?}");
            if mesh.loop_count() > 30_000 {
                break;
            }
        }
        RenderMesh::new(&mesh);
    }
    assert!(applied > 1500, "only {applied} edits succeeded");
}
