//! Colours of vertices, further sets of UVs, and materials that light passes through go through
//! files and come back the same.

mod common;

use std::collections::BTreeSet;

use aether_core::asset::SurfaceMode;
use aether_core::dcc::glb::{GlbMaterial, GlbTextures, SecondUvs};
use aether_core::dcc::{BMesh, ImageFile, ImageId, MeshDocument, Shape};
use aether_core::glam::Vec3;
use aether_core::*;
use aether_interchange::{Format, Source, export, import, no_files};
use common::*;

/// Every format that holds all of it.
const RICH: [Format; 6] =
    [Format::Glb, Format::Gltf, Format::Fbx, Format::Usda, Format::Usdc, Format::Usdz];

const SURFACES: [SurfaceMode; 3] =
    [SurfaceMode::Opaque, SurfaceMode::Mask { cutoff: 0.25 }, SurfaceMode::Blend];

/// A cube whose corners all differ, with a second and a third set of UVs.
fn painted() -> MeshDocument {
    let mut doc = MeshDocument::from(&Shape::CUBE.build().unwrap());
    let corners = doc.face_verts.len();
    doc.more_uvs = (0..corners * 4).map(|i| (i % 17) as f32 / 16.0 - 0.25).collect();
    doc.colors = (0..corners * 4).map(|i| (i * 7 % 11) as f32 / 10.0).collect();
    doc
}

fn with_material(doc: &MeshDocument, material: Material) -> CommandBus {
    let mut bus = CommandBus::default();
    let mesh = BMesh::try_from(doc).unwrap();
    spawn(&mut bus, None, EntityDesc::custom_mesh("Box", mesh, material));
    bus
}

/// Place, colour and all UVs of each corner.
fn corners(bus: &CommandBus, name: &str) -> BTreeSet<Vec<i32>> {
    let model = model(bus);
    let (i, node) = node(&model, name);
    let (mesh, place) = (node.mesh.as_ref().unwrap(), place_of(&model, i));
    let of = |c: usize| {
        let mut all =
            place.transform_point3(mesh.points[mesh.corners[c] as usize]).to_array().to_vec();
        all.extend(mesh.colors.get(c).iter().flat_map(|c| c.to_array()));
        all.extend(mesh.uvs.get(c).iter().flat_map(|uv| uv.to_array()));
        all.extend(mesh.more_uvs.iter().flat_map(|set| set[c].to_array()));
        // Files may store colours with 8 bits.
        all.iter().map(|v| (v * 250.0).round() as i32).collect()
    };
    (0..mesh.corners.len()).map(of).collect()
}

fn near(a: &BTreeSet<Vec<i32>>, b: &BTreeSet<Vec<i32>>) -> bool {
    let is_near = |a: &Vec<i32>, b: &Vec<i32>| {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 1)
    };
    a.iter().all(|a| b.iter().any(|b| is_near(a, b)))
        && b.iter().all(|b| a.iter().any(|a| is_near(a, b)))
}

fn material(bus: &CommandBus, name: &str) -> GlbMaterial {
    let model = model(bus);
    let slot = node(&model, name).1.materials[0].unwrap();
    model.materials[slot].values.clone()
}

#[test]
fn colors_and_further_uvs_survive() {
    let bus = with_material(&painted(), Material { vertex_colors: true, ..Material::default() });
    let before = corners(&bus, "Box");
    assert_eq!(before.iter().next().unwrap().len(), 3 + 4 + 6);
    for format in RICH {
        let after = corners(&through(&bus, format), "Box");
        assert!(near(&before, &after), "{format:?}\n{before:?}\n{after:?}");
    }
}

#[test]
fn meshes_without_such_values_get_none() {
    let bus = table();
    for format in RICH {
        let model = model(&through(&bus, format));
        for mesh in model.nodes.iter().filter_map(|n| n.mesh.as_ref()) {
            assert!(mesh.colors.is_empty() && mesh.more_uvs.is_empty(), "{format:?}");
        }
    }
}

#[test]
fn transparency_survives() {
    for surface in SURFACES {
        for vertex_colors in [false, true] {
            let opacity = if surface.is_opaque() { 1.0 } else { 0.4 };
            let values = Material { surface, vertex_colors, opacity, ..Material::default() };
            let bus = with_material(&painted(), values);
            for format in RICH {
                let back = material(&through(&bus, format), "Box");
                let what = format!("{format:?} {surface:?} {vertex_colors}");
                assert_eq!(back.vertex_colors, vertex_colors, "{what}");
                assert!((back.opacity - opacity).abs() < 1e-3, "{what} {}", back.opacity);
                match (back.surface, surface) {
                    (SurfaceMode::Mask { cutoff: a }, SurfaceMode::Mask { cutoff: b }) => {
                        assert!((a - b).abs() < 1e-3, "{what} {a}");
                    }
                    (a, b) => assert_eq!(a, b, "{what}"),
                }
            }
        }
    }
}

/// Images on both sets of UVs, and holes that an image makes.
fn leaf(surface: SurfaceMode, tint: Vec3, vertex_colors: bool) -> CommandBus {
    let mut bus = CommandBus::default();
    let mut images = Vec::new();
    for seed in [0u8, 100, 200] {
        let pixels = (0..8 * 4).flat_map(|i: u8| [i * 8, seed, 255 - i * 4, i * 8]).collect();
        let file = ImageFile::from_rgba([8, 4], pixels).unwrap();
        images.push(ImageId(bus.scene().next_asset_id()));
        run(&mut bus, EngineCommand::AddImage { id: None, name: format!("i{seed}"), file });
    }
    let values = GlbMaterial {
        base_color: tint,
        metallic: 1.0,
        roughness: 1.0,
        surface,
        opacity: if surface.is_opaque() { 1.0 } else { 0.5 },
        vertex_colors,
        textures: GlbTextures {
            base_color: Some(0),
            normal: Some(1),
            metallic_roughness: Some(2),
            on_second: SecondUvs { normal: true, metallic_roughness: true, ..Default::default() },
            ..Default::default()
        },
        ..Default::default()
    };
    let graph = dcc::graph_from_glb(&values, |i| images.get(i).copied()).into();
    let id = GraphId(bus.scene().next_asset_id());
    run(&mut bus, EngineCommand::CreateGraph { id: Some(id), name: "Leaf".into(), graph });
    let mesh = BMesh::try_from(&painted()).unwrap();
    let mut entity = EntityDesc::custom_mesh("Box", mesh, Material::default());
    entity.material_graph = Some(id);
    spawn(&mut bus, None, entity);
    bus
}

#[test]
fn images_keep_their_uvs_and_their_alpha() {
    for surface in SURFACES {
        for vertex_colors in [false, true] {
            let bus = leaf(surface, TINT, vertex_colors);
            let before = material(&bus, "Box");
            for format in RICH {
                let new = through(&bus, format);
                let back = material(&new, "Box");
                let what = format!("{format:?} {surface:?} {vertex_colors}: {back:?}");
                assert_eq!(back.textures.on_second, before.textures.on_second, "{what}");
                assert_eq!(back.vertex_colors, vertex_colors, "{what}");
                assert!(back.base_color.abs_diff_eq(TINT, 1e-3), "{what}");
                assert!((back.opacity - before.opacity).abs() < 1e-3, "{what}");
                assert_eq!(back.surface.is_opaque(), surface.is_opaque(), "{what}");
                let model = model(&new);
                let image = &model.images[back.textures.base_color.unwrap()].file;
                let alpha = image.decode().unwrap().iter().skip(3).step_by(4).copied().collect();
                let expected: Vec<u8> = (0..32).map(|i| i * 8).collect();
                let alpha: Vec<u8> = alpha;
                if !surface.is_opaque() {
                    assert_eq!(alpha, expected, "{what}");
                }
            }
        }
    }
}

#[test]
fn formats_with_less_say_what_they_left_out() {
    let values = Material { opacity: 0.4, surface: SurfaceMode::Blend, ..Material::default() };
    let bus = with_material(&painted(), values);
    for format in [Format::Obj, Format::Ply, Format::Stl] {
        let out = export(bus.scene(), None, format, "test").unwrap();
        let text = out.warnings.join("\n");
        assert!(text.contains("UV"), "{format:?}: {text}");
    }
    let back = material(&through(&bus, Format::Obj), "Box");
    assert_eq!((back.surface, back.opacity), (SurfaceMode::Blend, 0.4));
}

#[test]
fn ply_files_of_scanners_show_their_colors() {
    let text = "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\n\
                property float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\n\
                element face 1\nproperty list uchar int vertex_indices\nend_header\n\
                0 0 0 255 0 0\n1 0 0 0 255 0\n0 1 0 0 0 255\n3 0 1 2\n";
    let mut bus = CommandBus::default();
    let source = Source { name: "scan.ply", data: text.as_bytes(), files: &no_files };
    let command = import(bus.scene(), Format::Ply, &source).unwrap().command;
    run(&mut bus, command);
    assert!(material(&bus, "scan").vertex_colors);
    let model = model(&bus);
    let mesh = node(&model, "scan").1.mesh.clone().unwrap();
    let mut colors: Vec<[f32; 4]> = mesh.colors.iter().map(|c| c.to_array()).collect();
    colors.sort_by(|a, b| b.partial_cmp(a).unwrap());
    assert_eq!(colors, [[1., 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 1.]]);
}

#[test]
fn old_scenes_stay_old_and_new_values_ask_for_a_new_version() {
    let old = table().document();
    assert!(old.version < 12, "{}", old.version);
    for bus in [
        with_material(&painted(), Material::default()),
        with_material(
            &MeshDocument::from(&Shape::CUBE.build().unwrap()),
            Material { surface: SurfaceMode::Blend, ..Material::default() },
        ),
        leaf(SurfaceMode::Opaque, Vec3::ONE, false),
    ] {
        let document = bus.document();
        assert_eq!(document.version, 12);
        let text = document.to_json().unwrap();
        assert_eq!(SceneDocument::from_json(&text).unwrap(), document);
    }
}
