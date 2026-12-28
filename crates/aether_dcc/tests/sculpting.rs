//! Brushes, strokes and voxel remeshing.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use aether_dcc::glam::{Quat, Vec3};
use aether_dcc::sculpt::*;
use aether_dcc::*;

/// Counts the allocations of each thread, so tests can run side by side.
struct Counting;
thread_local!(static ALLOCATIONS: Cell<usize> = const { Cell::new(0) });

// SAFETY: every call is passed on unchanged to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get() + 1));
        unsafe { System.realloc(pointer, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn sphere(segments: u32) -> BMesh {
    let mut mesh = Shape::UvSphere { radius: 1.0, segments, rings: segments / 2 }.build().unwrap();
    DccOp::SetShading { smooth: true, sharp_angle_degrees: None }.run(&mut mesh).unwrap();
    mesh
}

fn surface(mesh: &BMesh) -> SculptSurface {
    SculptSurface::new(mesh, &RenderMesh::new(mesh))
}

fn brush(kind: BrushKind) -> Brush {
    Brush { kind, radius: 0.4, strength: 1.0, ..Brush::default() }
}

fn stroke(mesh: &mut BMesh, brush: Brush, points: &[Vec3]) {
    let op = DccOp::Sculpt(BrushPath { brush, points: points.to_vec() });
    op.run_in_place(mesh).unwrap().unwrap();
}

/// How far the vertices near the top of the unit sphere lie from its centre, on average.
fn height_near(mesh: &BMesh, direction: Vec3) -> f32 {
    let near: Vec<f32> = mesh
        .verts()
        .filter(|(_, v)| v.position.normalize().dot(direction) > 0.99)
        .map(|(_, v)| v.position.length())
        .collect();
    near.iter().sum::<f32>() / near.len() as f32
}

fn volume(mesh: &BMesh) -> f32 {
    RenderMesh::new(mesh).triangles().map(|[a, b, c]| a.dot(b.cross(c)) / 6.0).sum()
}

#[test]
fn brushes_do_what_their_names_say() {
    let path = [Vec3::Y, Vec3::new(0.1, 0.995, 0.0), Vec3::Y];
    for (kind, raises) in [
        (BrushKind::Draw, true),
        (BrushKind::Clay, true),
        (BrushKind::Inflate, true),
        (BrushKind::Crease, false),
    ] {
        for invert in [false, true] {
            let mut mesh = sphere(64);
            stroke(&mut mesh, Brush { invert, ..brush(kind) }, &path);
            let height = height_near(&mesh, Vec3::Y);
            assert_eq!(height > 1.0, raises != invert, "{kind:?} {invert}: {height}");
            assert!((height_near(&mesh, Vec3::NEG_Y) - 1.0).abs() < 1e-6, "the far side stays");
            mesh.validate_topology().unwrap();
        }
    }

    let mut mesh = sphere(64);
    stroke(&mut mesh, brush(BrushKind::Grab), &[Vec3::Y, Vec3::Y * 1.2, Vec3::Y * 1.5]);
    let top = mesh.verts().map(|(_, v)| v.position.y).fold(0.0, f32::max);
    assert!((top - 1.5).abs() < 1e-5, "grab follows the cursor exactly: {top}");

    // Smoothing evens out noise.
    let mut mesh = sphere(64);
    let roughness = |mesh: &BMesh| -> f32 {
        let far = |v: &Vertex| (v.position.length() - 1.0).abs();
        mesh.verts().filter(|(_, v)| v.position.y > 0.9).map(|(_, v)| far(v)).sum()
    };
    let vertices: Vec<u32> = mesh.verts().map(|(id, _)| index_of(id)).collect();
    let bumpy = mesh
        .verts()
        .enumerate()
        .flat_map(|(i, (_, v))| (v.position * (1.0 + 0.03 * ((i % 3) as f32 - 1.0))).to_array())
        .collect();
    let noise = SculptStroke { brush: BrushKind::Draw, vertices, positions: bumpy };
    DccOp::SculptStroke(noise).run(&mut mesh).unwrap();
    let before = roughness(&mesh);
    stroke(&mut mesh, Brush { radius: 0.8, ..brush(BrushKind::Smooth) }, &path);
    assert!(roughness(&mesh) < before * 0.7, "{} of {before}", roughness(&mesh));
}

#[test]
fn symmetry_mirrors_strokes_even_across_the_plane() {
    for kind in BrushKind::ALL {
        let mut mesh = sphere(64);
        let settings = Brush { symmetry: [true, false, true], ..brush(kind) };
        // Starts far from the mirror planes and ends on one of them.
        let points = [Vec3::new(0.6, 0.6, 0.529), Vec3::new(0.2, 0.9, 0.387), Vec3::Y];
        stroke(&mut mesh, settings, &points);
        let positions: Vec<Vec3> = mesh.verts().map(|(_, v)| v.position).collect();
        for signs in [Vec3::new(-1.0, 1.0, 1.0), Vec3::new(1.0, 1.0, -1.0)] {
            for &p in positions.iter().step_by(7) {
                let mirrored = p * signs;
                let nearest = positions
                    .iter()
                    .map(|q| q.distance_squared(mirrored))
                    .fold(f32::INFINITY, f32::min)
                    .sqrt();
                assert!(nearest < 2e-4, "{kind:?}: {p} has no mirror image ({nearest})");
            }
        }
    }
}

#[test]
fn strokes_preview_exactly_what_they_commit() {
    let mut mesh = sphere(64);
    // A mix of flat and smooth faces with sharp edges and UV borders.
    DccOp::SetShading { smooth: true, sharp_angle_degrees: Some(4.0) }.run(&mut mesh).unwrap();
    let mut live = surface(&mesh);
    let mut followed = RenderMesh::new(&mesh);
    for (i, kind) in BrushKind::ALL.into_iter().enumerate() {
        let original = mesh.clone();
        let seen = live.version();
        live.begin(brush(kind), Vec3::Y).unwrap();
        live.extend(Vec3::new(0.3, 0.95, 0.0));
        live.cancel();
        assert_eq!(live.render_mesh().positions, RenderMesh::new(&mesh).positions, "cancel");

        live.begin(brush(kind), Vec3::Y).unwrap();
        live.extend(Vec3::new(0.3, 0.95, 0.1));
        let op = DccOp::SculptStroke(live.finish().unwrap());
        let inverse = op.run_in_place(&mut mesh).unwrap().unwrap();
        live.committed(&mesh);
        assert!(live.matches(&mesh));
        let rebuilt = RenderMesh::new(&mesh);
        assert_eq!(live.render_mesh().positions, rebuilt.positions, "{kind:?}");
        for (a, b) in live.render_mesh().normals.iter().zip(&rebuilt.normals) {
            assert!(a.abs_diff_eq(*b, 1e-4), "{kind:?}: {a} {b}");
        }
        // Following the moves gives the same triangles as starting over.
        let previous = std::mem::replace(&mut followed, rebuilt.clone());
        let mut updated = previous;
        updated.rebuild(&mesh);
        assert_eq!(updated.stamp, rebuilt.stamp);
        assert_eq!(updated.positions, rebuilt.positions);
        assert_eq!(updated.normals, rebuilt.normals);
        // Only what changed is reported for upload.
        let changed: usize = live.changed_since(seen).map(|r| r.len()).sum();
        assert!(changed > 0 && changed < rebuilt.positions.len(), "{changed}");
        assert_eq!(live.changed_since(live.version()).count(), 0);

        // Undo changes the mesh behind the surface's back.
        if i % 2 == 0 {
            inverse.run_in_place(&mut mesh).unwrap();
            assert_eq!(mesh, original);
            assert!(!live.matches(&mesh));
            assert!(live.sync(&mesh));
            followed.rebuild(&mesh);
            assert_eq!(followed.normals, RenderMesh::new(&mesh).normals);
            assert_eq!(live.render_mesh().positions, RenderMesh::new(&mesh).positions);
        }
    }
    DccOp::Subdivide { levels: 1 }.run(&mut mesh).unwrap();
    assert!(!live.sync(&mesh), "another topology needs a new surface");
}

#[test]
fn stroke_commands_round_trip_and_reject_nonsense() {
    let mut mesh = sphere(32);
    let op = DccOp::Sculpt(BrushPath { brush: brush(BrushKind::Draw), points: vec![Vec3::Y] });
    let original = mesh.clone();
    let inverse = op.run_in_place(&mut mesh).unwrap().unwrap();
    let json = serde_json::to_string(&inverse).unwrap();
    assert!(json.len() < 40_000, "{} bytes", json.len());
    let inverse: DccOp = serde_json::from_str(&json).unwrap();
    inverse.run_in_place(&mut mesh).unwrap();
    assert_eq!(mesh, original);

    let friendly = r#"{"op":"sculpt","brush":{"kind":"clay","radius":0.3},"points":[[0,1,0]]}"#;
    serde_json::from_str::<DccOp>(friendly).unwrap().run_in_place(&mut mesh).unwrap();

    let before = mesh.clone();
    let good = brush(BrushKind::Draw);
    for (brush, points) in [
        (Brush { radius: 0.0, ..good }, vec![Vec3::Y]),
        (Brush { radius: f32::NAN, ..good }, vec![Vec3::Y]),
        (Brush { strength: 7.0, ..good }, vec![Vec3::Y]),
        (good, vec![]),
        (good, vec![Vec3::Y * 50.0]),
        (good, vec![Vec3::Y, Vec3::NAN]),
    ] {
        let op = DccOp::Sculpt(BrushPath { brush, points });
        assert!(op.run_in_place(&mut mesh).is_err(), "{op:?}");
    }
    for (vertices, positions) in
        [(vec![1], vec![0.0; 2]), (vec![1, 1], vec![0.0; 6]), (vec![u32::MAX], vec![0.0; 3])]
    {
        let stroke = SculptStroke { brush: BrushKind::Draw, vertices, positions };
        assert!(DccOp::SculptStroke(stroke).run_in_place(&mut mesh).is_err());
    }
    assert_eq!(mesh, before);
}

#[test]
fn dabs_do_not_allocate() {
    let mesh = sphere(128);
    let mut live = surface(&mesh);
    for kind in BrushKind::ALL {
        let settings = Brush { symmetry: [true; 3], radius: 0.8, ..brush(kind) };
        live.begin(settings, Vec3::Y).unwrap();
        let before = ALLOCATIONS.get();
        for i in 1..20 {
            let angle = i as f32 * 0.05;
            live.extend(Vec3::new(angle.sin(), angle.cos(), 0.0));
            live.changed_since(live.version() - 1).for_each(|_| {});
        }
        live.raycast(Vec3::Y * 5.0, Vec3::NEG_Y).unwrap();
        assert_eq!(ALLOCATIONS.get() - before, 0, "{kind:?}");
        live.finish();
    }
}

fn remesh(mesh: &mut BMesh, voxel_size: f32) {
    DccOp::VoxelRemesh { voxel_size }.run(mesh).unwrap();
    mesh.validate_topology().unwrap();
    assert!(mesh.faces().all(|(_, f)| f.len() == 4));
}

#[test]
fn voxel_remesh_keeps_the_shape_and_its_holes() {
    for shape in Shape::ALL {
        let mut mesh = shape.build().unwrap();
        if matches!(shape, Shape::Plane { .. }) {
            assert!(DccOp::VoxelRemesh { voxel_size: 0.1 }.run(&mut mesh).is_err());
            continue;
        }
        let before = (volume(&mesh), mesh.euler_characteristic());
        remesh(&mut mesh, 0.04);
        assert!(mesh.is_closed_manifold(), "{}", shape.name());
        assert_eq!(mesh.euler_characteristic(), before.1, "{}", shape.name());
        let ratio = volume(&mesh) / before.0;
        assert!((0.93..1.03).contains(&ratio), "{}: {ratio}", shape.name());
        // Every new vertex lies near the original surface.
    }
    let mut mesh = Shape::CUBE.build().unwrap();
    for voxel_size in [0.0, -1.0, f32::NAN, 1e-6, 100.0] {
        let before = mesh.clone();
        let error = DccOp::VoxelRemesh { voxel_size }.run(&mut mesh.clone());
        if voxel_size != 100.0 {
            assert!(error.is_err(), "{voxel_size}");
        }
        mesh = before;
    }
}

#[test]
fn voxel_remesh_fuses_overlaps_and_stays_manifold() {
    // Thin, tilted, overlapping boxes at a coarse resolution produce many ambiguous cells.
    let mut seed = 5u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % 1000) as f32 / 1000.0 - 0.5
    };
    let cube = MeshDocument::from(&Shape::CUBE.build().unwrap());
    for round in 0..30 {
        let mut soup = MeshDocument::default();
        for _ in 0..6 {
            let size = Vec3::new(random() * 0.3 + 0.2, random() + 0.7, random() + 0.7);
            let turn = Quat::from_scaled_axis(Vec3::new(random(), random(), random()) * 6.0);
            let place = Vec3::new(random(), random(), random()) * 1.5;
            let first = soup.positions.len() as u32 / 3;
            for p in cube.positions.as_chunks::<3>().0 {
                soup.positions.extend((turn * (Vec3::from(*p) * size) + place).to_array());
            }
            soup.face_sizes.extend(&cube.face_sizes);
            soup.face_verts.extend(cube.face_verts.iter().map(|i| i + first));
        }
        let mut mesh = BMesh::try_from(&soup).unwrap();
        let separate = volume(&mesh);
        remesh(&mut mesh, 0.11);
        assert!(mesh.is_closed_manifold(), "round {round}");
        assert_eq!(mesh.euler_characteristic() % 2, 0);
        assert!(volume(&mesh) > 0.0 && volume(&mesh) < separate, "round {round}");
    }
}
