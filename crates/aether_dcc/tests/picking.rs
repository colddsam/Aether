//! Ray casts against a brute-force reference, and selection in screen space.

use aether_dcc::glam::{Mat4, Vec2, Vec3, Vec4};
use aether_dcc::sculpt::Bvh;
use aether_dcc::*;

struct Rng(u64);
impl Rng {
    fn signed(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % 20_001) as f32 / 10_000.0 - 1.0
    }
    fn vec(&mut self) -> Vec3 {
        Vec3::new(self.signed(), self.signed(), self.signed())
    }
}

/// Distance along the ray by testing every triangle.
fn reference(mesh: &RenderMesh, origin: Vec3, direction: Vec3) -> Option<f32> {
    mesh.triangles()
        .filter_map(|[a, b, c]| {
            let n = (b - a).cross(c - a);
            let t = (a - origin).dot(n) / direction.dot(n);
            let p = origin + direction * t;
            let inside =
                [(a, b), (b, c), (c, a)].iter().all(|&(a, b)| (b - a).cross(p - a).dot(n) >= 0.0);
            (t >= 0.0 && inside).then_some(t)
        })
        .min_by(f32::total_cmp)
}

#[test]
fn bvh_agrees_with_brute_force_also_after_deforming() {
    let mut rng = Rng(7);
    let mut mesh = RenderMesh::new(&Shape::TORUS.build().unwrap());
    let mut bvh = Bvh::new(&mesh.positions, &mesh.indices);
    for round in 0..4 {
        let (mut hits, mut mismatches) = (0, 0);
        for _ in 0..300 {
            let origin = rng.vec() * 3.0;
            let direction = rng.vec() * 0.4 - origin;
            let expected = reference(&mesh, origin, direction);
            let hit = bvh.raycast(&mesh.positions, &mesh.indices, origin, direction, f32::INFINITY);
            match (hit, expected) {
                (Some(h), Some(t)) => assert!((h.t - t).abs() < 1e-3, "{} {t}", h.t),
                (None, None) => {}
                // A ray through an edge may count differently for the two methods.
                _ => mismatches += 1,
            }
            hits += usize::from(hit.is_some());
        }
        assert!(hits > 50 && mismatches < 3, "round {round}: {hits} hits, {mismatches} differ");
        for _ in 0..50 {
            let (center, radius) = (rng.vec(), 0.3);
            let mut near = vec![false; mesh.indices.len() / 3];
            bvh.for_each_near(center, radius, |t| near[t as usize] = true);
            for (triangle, near) in mesh.triangle_indices().zip(near) {
                let any = triangle.iter().any(|&i| mesh.positions[i].distance(center) <= radius);
                assert!(near || !any, "a triangle in reach was missed");
            }
        }
        // Move everything in one region and refit only there.
        for (t, triangle) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            if triangle.iter().any(|&i| mesh.positions[i as usize].x > 0.2) {
                bvh.mark(t as u32);
            }
        }
        for p in mesh.positions.iter_mut().filter(|p| p.x > 0.2) {
            *p += Vec3::new(0.0, 0.3, 0.1);
        }
        bvh.refit(&mesh.positions, &mesh.indices);
    }
    let empty = Bvh::new(&[], &[]);
    assert!(empty.raycast(&[], &[], Vec3::ZERO, Vec3::X, 1.0).is_none());
    empty.for_each_near(Vec3::ZERO, 9.0, |_| panic!("there are no triangles"));
}

/// A cube seen from the front, 200 pixels wide.
fn front() -> ScreenView {
    let eye = Vec3::new(0.0, 0.0, 5.0);
    let lens = 1.0 / 0.25f32.tan();
    let projection = Mat4::from_cols(Vec4::X * lens, Vec4::Y * lens, Vec4::NEG_W, Vec4::Z * 0.1);
    let to_clip = projection * Mat4::from_translation(-eye);
    ScreenView { to_clip, eye, size: Vec2::splat(400.0) }
}

#[test]
fn clicks_and_boxes_find_visible_elements() {
    let view = front();
    let mut mesh = Shape::CUBE.build().unwrap();
    let triangles = RenderMesh::new(&mesh);
    let picker = Picker::new(&triangles);
    let everything = [Vec2::ZERO, view.size];
    for (mode, visible, all) in
        [(SelectMode::Vertex, 4, 8), (SelectMode::Edge, 4, 12), (SelectMode::Face, 1, 6)]
    {
        DccOp::Select(SelectAction::Mode { mode }).run(&mut mesh).unwrap();
        let count = |see_through| {
            picker.elements_in(&mesh, &triangles, &view, everything, see_through).len()
        };
        assert_eq!((count(false), count(true)), (visible, all), "{mode:?}");
    }
    assert!(picker.matches(&triangles));

    let at = |mesh: &BMesh, target: Vec3, off: Vec2| {
        let cursor = view.project(target).unwrap() + off;
        picker.element_at(mesh, &triangles, &view, cursor, 10.0, false)
    };
    let set =
        |mesh: &mut BMesh, mode| DccOp::Select(SelectAction::Mode { mode }).run(mesh).unwrap();
    let size = triangles.positions[0].abs().max_element();
    let corner = Vec3::splat(size);
    set(&mut mesh, SelectMode::Vertex);
    let picked = at(&mesh, corner, Vec2::new(-3.0, 4.0)).unwrap();
    let (id, _) = mesh.verts().find(|(id, _)| index_of(*id) == picked).unwrap();
    assert_eq!(mesh.position(id), corner);
    assert_eq!(at(&mesh, Vec3::Z * size, Vec2::ZERO), None, "nothing near the centre");
    set(&mut mesh, SelectMode::Edge);
    let picked = at(&mesh, Vec3::new(size, 0.1, size), Vec2::ZERO).unwrap();
    let (_, edge) = mesh.edges().find(|(id, _)| index_of(*id) == picked).unwrap();
    assert!(edge.verts().iter().all(|&v| mesh.position(v).x == size && mesh.position(v).z == size));
    set(&mut mesh, SelectMode::Face);
    let picked = at(&mesh, Vec3::Z * size, Vec2::ZERO).unwrap();
    let (id, _) = mesh.faces().find(|(id, _)| index_of(*id) == picked).unwrap();
    assert_eq!(mesh.face_normal(id), Vec3::Z);
}
