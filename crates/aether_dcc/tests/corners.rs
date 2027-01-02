//! Colours and further sets of UVs have to survive whatever happens to a mesh.

use aether_dcc::glam::{Vec2, Vec3, Vec4};
use aether_dcc::glb::{self, GlbFile, GlbMaterial, GlbNode, GlbTextures, SecondUvs, Triangles};
use aether_dcc::uv::UnwrapMethod;
use aether_dcc::*;

/// Values that change evenly over space, so that it is known what they are at any new point.
fn color_at(p: Vec3) -> Vec4 {
    Vec4::new(0.5 + p.x * 0.3, 0.5 + p.y * 0.2, 0.5 - p.z * 0.4, 0.6 + p.x * 0.1)
}
fn uv_at(p: Vec3) -> Vec2 {
    Vec2::new(p.x + 2.0 * p.y, p.z - p.y)
}

fn painted(shape: Shape) -> BMesh {
    let mut doc = MeshDocument::from(&shape.build().unwrap());
    let at = |v: u32| Vec3::from_slice(&doc.positions[3 * v as usize..]);
    doc.more_uvs = doc.face_verts.iter().flat_map(|&v| uv_at(at(v)).to_array()).collect();
    doc.colors = doc.face_verts.iter().flat_map(|&v| color_at(at(v)).to_array()).collect();
    BMesh::try_from(&doc).unwrap()
}

/// How far the values of the corners are from what they should be at most.
fn error(mesh: &BMesh) -> f32 {
    let doc = MeshDocument::from(mesh);
    assert_eq!(doc.colors.len(), 4 * doc.face_verts.len());
    assert_eq!(doc.more_uvs.len(), 2 * doc.face_verts.len());
    let mut worst = 0.0f32;
    for (i, &v) in doc.face_verts.iter().enumerate() {
        let p = Vec3::from_slice(&doc.positions[3 * v as usize..]);
        let corner = doc.corner(i);
        worst = worst.max((corner.color - color_at(p)).abs().max_element());
        worst = worst.max((corner.uvs[1] - uv_at(p)).abs().max_element());
    }
    worst
}

fn select_faces(mesh: &mut BMesh, faces: Vec<u32>) {
    for action in [
        SelectAction::Mode { mode: SelectMode::Face },
        SelectAction::pick(SelectMode::Face, faces, Combine::Replace),
    ] {
        DccOp::Select(action).run(mesh).unwrap();
    }
}

#[test]
fn documents_without_such_values_are_as_before() {
    let text = serde_json::to_string(&Shape::CUBE.build().unwrap()).unwrap();
    assert!(!text.contains("more_uvs") && !text.contains("colors"), "{text}");
    let mesh = Shape::CUBE.build().unwrap();
    assert_eq!(mesh.corner_layers(), CornerLayers::default());
}

#[test]
fn documents_keep_all_values_and_refuse_broken_ones() {
    let mesh = painted(Shape::CUBE);
    assert_eq!(mesh.corner_layers(), CornerLayers { uv_sets: 2, colors: true });
    let text = serde_json::to_string(&mesh).unwrap();
    let back: BMesh = serde_json::from_str(&text).unwrap();
    assert_eq!(MeshDocument::from(&back), MeshDocument::from(&mesh));
    assert_eq!(error(&back), 0.0);

    let good = MeshDocument::from(&mesh);
    let mut short = good.clone();
    short.colors.pop();
    let mut uneven = good.clone();
    uneven.more_uvs.truncate(10);
    let mut many = good.clone();
    many.more_uvs = good.more_uvs.repeat(4);
    let mut broken = good;
    broken.colors[3] = f32::NAN;
    for doc in [short, uneven, many, broken] {
        assert!(BMesh::try_from(&doc).is_err());
    }
}

#[test]
fn cuts_give_new_corners_the_values_between() {
    let cut = DccOp::LoopCut { edge: Some(1), cuts: 3, slide: 0.0 };
    let inset = DccOp::Inset { thickness: 0.1, depth: 0.0, individual: false };
    for (name, op) in [("loop cut", cut), ("inset", inset)] {
        let mut mesh = painted(Shape::CUBE);
        select_faces(&mut mesh, vec![1]);
        let before = mesh.face_count();
        op.run(&mut mesh).unwrap();
        mesh.validate_topology().unwrap();
        assert!(mesh.face_count() > before, "{name}");
        assert!(error(&mesh) < 1e-4, "{name}: {}", error(&mesh));
    }
}

#[test]
fn other_operators_keep_values_in_their_range() {
    let ops = [
        DccOp::Extrude { distance: 0.5, offset: Vec3::ZERO, individual: false },
        DccOp::Bevel { width: 0.1, segments: 2, profile: 0.5, affect: BevelAffect::default() },
        DccOp::Subdivide { levels: 2 },
    ];
    for op in ops {
        let mut mesh = painted(Shape::CUBE);
        select_faces(&mut mesh, vec![1]);
        op.run(&mut mesh).unwrap();
        let doc = MeshDocument::from(&mesh);
        assert_eq!(mesh.corner_layers(), CornerLayers { uv_sets: 2, colors: true }, "{op:?}");
        let (low, high) = (Vec4::new(0.35, 0.4, 0.3, 0.55), Vec4::new(0.65, 0.6, 0.7, 0.65));
        for c in doc.colors.as_chunks::<4>().0 {
            let c = Vec4::from(*c);
            let is_inside = c.cmpge(low - 1e-4).all() && c.cmple(high + 1e-4).all();
            assert!(is_inside, "{op:?}: {c}");
        }
    }
}

#[test]
fn undo_brings_back_the_exact_values() {
    let mesh = painted(Shape::CUBE);
    let before = MeshDocument::from(&mesh);
    let mut changed = mesh.clone();
    select_faces(&mut changed, vec![1, 4]);
    DccOp::Delete { what: DeleteWhat::Faces }.run(&mut changed).unwrap();
    assert_eq!(MeshDocument::from(&changed).colors.len(), 4 * 16);
    assert_eq!(MeshDocument::from(&mesh), before);
}

#[test]
fn unwrapping_one_set_leaves_the_others_alone() {
    let mut mesh = painted(Shape::CUBE);
    let before = MeshDocument::from(&mesh);
    let unwrap = |uv_set| DccOp::Unwrap { method: UnwrapMethod::SmartBox, margin: 0.01, uv_set };
    unwrap(1).run(&mut mesh).unwrap();
    let second = MeshDocument::from(&mesh);
    assert_eq!((&second.uvs, &second.colors), (&before.uvs, &before.colors));
    assert_ne!(second.more_uvs, before.more_uvs);
    let report = uv::report(&mesh.with_uv_set(1));
    assert!(report.flipped == 0 && report.coverage > 0.3, "{report:?}");

    // One more than there are makes a new one; a gap is refused.
    assert!(unwrap(3).run(&mut mesh.clone()).is_err());
    unwrap(2).run(&mut mesh).unwrap();
    assert_eq!(mesh.corner_layers().uv_sets, 3);
    let third = MeshDocument::from(&mesh);
    assert_eq!(third.more_uvs[..second.more_uvs.len()], second.more_uvs);
    unwrap(3).run(&mut mesh).unwrap();
    assert!(unwrap(4).run(&mut mesh).is_err());
}

#[test]
fn corners_with_other_values_are_vertices_of_their_own() {
    let mut doc = MeshDocument::from(&Shape::PLANE.build().unwrap());
    let plain = RenderMesh::new(&BMesh::try_from(&doc).unwrap());
    assert!(plain.colors.is_empty() && plain.more_uvs.is_empty());
    doc.colors = vec![1.0; 4 * doc.face_verts.len()];
    let colored = RenderMesh::new(&BMesh::try_from(&doc).unwrap());
    assert_eq!(colored.colors.len(), colored.positions.len());
    assert_eq!(colored.positions.len(), plain.positions.len());

    let cube = painted(Shape::CUBE);
    let mesh = RenderMesh::new(&cube);
    for (i, p) in mesh.positions.iter().enumerate() {
        assert!((mesh.colors[i] - color_at(*p)).abs().max_element() < 1e-6);
        assert!((mesh.more_uvs[0][i] - uv_at(*p)).abs().max_element() < 1e-6);
    }
}

fn node<M>(mesh: M, material: GlbMaterial) -> GlbNode<M> {
    let pose = aether_asset::rig::BonePose::IDENTITY;
    GlbNode { mesh: Some((mesh, material)), ..GlbNode::at("Thing".into(), None, pose) }
}

fn through_glb(mesh: &BMesh, material: GlbMaterial) -> (BMesh, GlbMaterial) {
    let triangles = RenderMesh::new(mesh);
    let borrowed = Triangles {
        positions: &triangles.positions,
        normals: &triangles.normals,
        uvs: &triangles.uvs,
        more_uvs: &triangles.more_uvs,
        colors: &triangles.colors,
        indices: &triangles.indices,
    };
    let file = GlbFile {
        nodes: vec![node(borrowed, material)],
        images: vec![],
        rig: None,
        warnings: vec![],
    };
    let back = glb::import(&glb::export(&file).unwrap()).unwrap();
    assert_eq!(back.warnings, Vec::<String>::new());
    back.nodes.into_iter().find_map(|n| n.mesh).unwrap()
}

#[test]
fn glb_files_keep_all_values() {
    let mesh = painted(Shape::CUBE);
    for surface in [SurfaceMode::Opaque, SurfaceMode::Mask { cutoff: 0.25 }, SurfaceMode::Blend] {
        for vertex_colors in [false, true] {
            let opacity = if surface.is_opaque() { 1.0 } else { 0.5 };
            let material =
                GlbMaterial { surface, opacity, vertex_colors, ..GlbMaterial::default() };
            let (back, values) = through_glb(&mesh, material.clone());
            assert_eq!(values, material);
            assert!(error(&back) < 1e-5, "{}", error(&back));
        }
    }
}

#[test]
fn materials_with_everything_become_graphs_and_back() {
    let images = GlbTextures {
        base_color: Some(0),
        metallic_roughness: Some(1),
        normal: Some(2),
        emissive: Some(3),
        occlusion: Some(4),
        on_second: SecondUvs { normal: true, emissive: true, ..SecondUvs::default() },
    };
    let no_images = GlbTextures::default();
    for textures in [images, no_images] {
        for surface in [SurfaceMode::Opaque, SurfaceMode::Mask { cutoff: 0.25 }, SurfaceMode::Blend]
        {
            for opacity in [1.0, 0.5] {
                for (vertex_colors, base_color) in
                    [(false, Vec3::ONE), (true, Vec3::ONE), (true, Vec3::new(0.5, 0.25, 1.0))]
                {
                    let material = GlbMaterial {
                        base_color,
                        emissive: Vec3::splat(0.5),
                        metallic: 0.5,
                        roughness: 0.25,
                        textures,
                        opacity: if surface.is_opaque() { 1.0 } else { opacity },
                        surface,
                        vertex_colors,
                        ..GlbMaterial::default()
                    };
                    let graph = graph_from_glb(&material, |i| Some(ImageId(10 + i as u64)));
                    let compiled = graph.compile().unwrap();
                    assert_eq!(compiled.surface, surface);
                    let (back, lost) = graph_to_glb(&graph, |image| image.0 as usize - 10);
                    assert_eq!((back, lost), (material, vec![]));
                }
            }
        }
    }
}

#[test]
fn opaque_graphs_have_no_extra_parameter() {
    let graph = graph_from_glb(&GlbMaterial::default(), |_| None);
    let text = serde_json::to_string(&graph).unwrap();
    assert!(!text.contains("surface") && !text.contains("opacity"), "{text}");
    assert!(!graph.has_opacity_or_more_corners());
    let (opaque, mut clear) = (graph.compile().unwrap(), graph);
    clear.apply(&GraphEdit::SetSurface { surface: SurfaceMode::Blend }).unwrap();
    assert!(clear.has_opacity_or_more_corners());
    let clear = clear.compile().unwrap();
    assert_eq!(clear.parameters.len(), opaque.parameters.len() + 1);
    let broken = SurfaceMode::Mask { cutoff: 2.0 };
    assert!(MaterialGraph::default().apply(&GraphEdit::SetSurface { surface: broken }).is_err());
}
