//! Models go through files and come back the same.

mod common;

use aether_core::glam::{Vec2, Vec3};
use aether_core::*;
use aether_interchange::{Error, Format, Source, export, import, no_files, read};
use common::*;

fn read_text(format: Format, text: &str) -> Result<aether_interchange::Model, Error> {
    read(format, &Source { name: "test.x", data: text.as_bytes(), files: &no_files })
}

fn material_of(bus: &CommandBus, name: &str) -> dcc::glb::GlbMaterial {
    let model = model(bus);
    let node = node(&model, name).1;
    model.materials[node.materials[0].unwrap()].values.clone()
}

#[test]
fn every_format_keeps_the_shape() {
    let bus = table();
    let before = model(&bus);
    for format in [Format::Glb, Format::Gltf, Format::Fbx, Format::Obj, Format::Usda, Format::Usdz]
    {
        let after = model(&through(&bus, format));
        for name in ["Lid", "Foot"] {
            assert_same_shape(&before, &after, name);
        }
    }
    for format in [Format::Stl, Format::Ply] {
        let after = model(&through(&bus, format));
        let all: Vec<Vec3> =
            ["Lid", "Foot"].iter().flat_map(|n| points_at(&before, n, None)).collect();
        assert_same_places(&all, &points_at(&after, "test", None), format.name());
        let (i, mesh) = node(&after, "test");
        let (_, volume) = measure(mesh.mesh.as_ref().unwrap(), place_of(&after, i));
        assert!(volume > 0.0, "{} turned the faces around", format.name());
    }
}

#[test]
fn polygons_and_texture_places_survive() {
    let bus = table();
    let quads = |bus: &CommandBus, name: &str| {
        let model = model(bus);
        let mesh = node(&model, name).1.mesh.clone().unwrap();
        let mut uvs: Vec<[i32; 2]> =
            mesh.uvs.iter().map(|uv| (*uv * 1000.0).round().as_ivec2().to_array()).collect();
        uvs.sort();
        uvs.dedup();
        (mesh.sizes.clone(), uvs)
    };
    let (sizes, uvs) = quads(&bus, "Lid");
    assert_eq!(sizes, [4; 6]);
    for format in [Format::Fbx, Format::Obj, Format::Usda, Format::Usdc] {
        assert_eq!(
            quads(&through(&bus, format), "Lid"),
            (sizes.clone(), uvs.clone()),
            "{format:?}"
        );
    }
    assert_eq!(quads(&through(&bus, Format::Ply), "test").0.iter().filter(|s| **s == 4).count(), 6);
}

#[test]
fn materials_and_images_survive() {
    let bus = table();
    for format in [Format::Glb, Format::Gltf, Format::Fbx, Format::Obj, Format::Usdc, Format::Usdz]
    {
        let new = through(&bus, format);
        let lid = material_of(&new, "Lid");
        assert!(lid.base_color.abs_diff_eq(Vec3::new(0.2, 0.4, 0.6), 1e-3), "{format:?} {lid:?}");
        assert!((lid.metallic - 0.75).abs() < 1e-3 && (lid.roughness - 0.3).abs() < 1e-3);
        let glow = lid.emissive * lid.emissive_strength;
        assert!(glow.abs_diff_eq(Vec3::new(0.0, 4.0, 2.0), 1e-2), "{format:?} {glow}");
        let foot = material_of(&new, "Foot");
        assert!(foot.base_color.abs_diff_eq(TINT, 1e-3), "{format:?} {foot:?}");
        let model = model(&new);
        let pixels = |i: Option<usize>| model.images[i.unwrap()].file.decode().unwrap();
        assert_eq!(pixels(foot.textures.base_color), image(0).decode().unwrap(), "{format:?}");
        assert_eq!(pixels(foot.textures.normal), image(100).decode().unwrap(), "{format:?}");
        // Roughness is green and metal is blue.
        let surface = pixels(foot.textures.metallic_roughness);
        for (a, b) in surface.chunks(4).zip(image(200).decode().unwrap().chunks(4)) {
            assert_eq!(a[1..3], b[1..3], "{format:?}");
        }
    }
}

#[test]
fn lights_and_cameras_survive() {
    let bus = table();
    let before = model(&bus);
    let all = [Format::Fbx, Format::Usda, Format::Usdc];
    for (format, name) in all.iter().flat_map(|f| ["Lamp", "Sun", "Eye"].map(|n| (*f, n))) {
        let (a, b) = (&before, &model(&through(&bus, format)));
        let ((i, before), (j, after)) = (node(a, name), node(b, name));
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{name}: {a} {b}");
        if let (Some(a), Some(b)) = (before.light, after.light) {
            assert_eq!(a.kind, b.kind);
            near(a.intensity, b.intensity);
            near(a.color.distance(b.color), 0.0);
        } else {
            near(before.camera.unwrap().fov_y_degrees, after.camera.unwrap().fov_y_degrees);
        }
        // They look along -Z.
        let ahead = |m, i| place_of(m, i).transform_vector3(Vec3::NEG_Z);
        near(ahead(a, i).distance(ahead(b, j)), 0.0);
    }
}

#[test]
fn movement_survives() {
    let moments = [0.0, 0.2, 0.5, 0.75, 1.0];
    let (arm, face) = (animated(&models::arm()), animated(&models::face()));
    let before = (model(&arm), model(&face));
    for format in [Format::Glb, Format::Gltf, Format::Fbx, Format::Usda, Format::Usdc] {
        let after = (model(&through(&arm, format)), model(&through(&face, format)));
        for t in moments {
            for (part, clip) in
                [("Body", "Bend"), ("Body", "Hop"), ("Body", "Slide"), ("Sword", "Bend")]
            {
                let of = |m| points_at(m, part, Some((clip, t)));
                // The curve is stored as straight lines between 30 keys per second.
                assert_same_places(
                    &of(&before.0),
                    &of(&after.0),
                    &format!("{format:?} {clip} {t}"),
                );
            }
            for clip in ["Talk", "Grow"] {
                let of = |m| points_at(m, "Face", Some((clip, t)));
                assert_same_places(
                    &of(&before.1),
                    &of(&after.1),
                    &format!("{format:?} {clip} {t}"),
                );
            }
        }
        assert_same_places(
            &points_at(&before.1, "Face", None),
            &points_at(&after.1, "Face", None),
            "at rest",
        );
    }
}

#[test]
fn imports_are_one_step_to_undo() {
    let bus = table();
    for format in [
        Format::Gltf,
        Format::Fbx,
        Format::Obj,
        Format::Stl,
        Format::Ply,
        Format::Usda,
        Format::Usdz,
    ] {
        let out = export(bus.scene(), None, format, "test").unwrap();
        let mut new = CommandBus::default();
        let empty = new.document();
        load(&mut new, format, &out);
        let full = new.document();
        let version = if format.is_usd() { 8 } else { 6 };
        assert_eq!(full.version, version, "files say the oldest Aether that can read them");
        assert_ne!(empty, full);
        run(&mut new, EngineCommand::Undo);
        assert_eq!(new.document(), empty);
        run(&mut new, EngineCommand::Redo);
        assert_eq!(new.document(), full);
        // Commands can be recorded and sent by agents.
        let files = |p: &str| out.files.iter().find(|f| f.0 == p).map(|f| f.1.clone());
        let source = Source { name: "test", data: &out.files[0].1, files: &files };
        let command = import(CommandBus::default().scene(), format, &source).unwrap().command;
        let json = serde_json::to_string(&command).unwrap();
        assert_eq!(serde_json::from_str::<EngineCommand>(&json).unwrap(), command);
    }
}

#[test]
fn obj_files_of_other_programs() {
    let text = "
        mtllib missing.mtl
        v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0 # a comment
        vt 0 0\nvt 1 0\nvt 1 1\nvt 0 1
        o Left\nusemtl red\nf 1/1 2/2 3/3 4/4
        o Right\nusemtl blue\ns 1\nf -4//  \\\n -3 -2\nusemtl red\nf 1 3 4\nl 1 2";
    let model = read_text(Format::Obj, text).unwrap();
    let names: Vec<&str> = model.nodes.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["Left", "Right"]);
    let (left, right) = (model.nodes[0].mesh.as_ref(), model.nodes[1].mesh.as_ref());
    assert_eq!(left.unwrap().uvs[2], Vec2::ONE);
    assert_eq!((&*right.unwrap().sizes, &*right.unwrap().slots), (&[3, 3][..], &[0, 1][..]));
    assert_eq!(model.nodes[1].materials, [Some(1), Some(0)]);
    assert_eq!(model.warnings.len(), 2, "{:?}", model.warnings);
    // Two materials become two meshes.
    let mut bus = CommandBus::default();
    let source = Source { name: "a.obj", data: text.as_bytes(), files: &no_files };
    let command = import(bus.scene(), Format::Obj, &source).unwrap().command;
    run(&mut bus, command);
    let meshes = bus.document().entities.iter().filter(|e| e.entity.mesh.is_some()).count();
    assert_eq!(meshes, 3);
    for broken in ["v 0 0", "v 0 0 0\nf 1 2 3", "v 0 0 0\nf 1 0 1", "f a b c", ""] {
        assert!(read_text(Format::Obj, broken).is_err(), "{broken}");
    }
}

#[test]
fn text_forms_of_stl_and_ply() {
    let stl = "solid x\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0
        endloop\nendfacet\nendsolid x";
    let model = read_text(Format::Stl, stl).unwrap();
    // Z is up in such files.
    let mesh = model.nodes[0].mesh.as_ref().unwrap();
    assert!(model.places()[0].transform_point3(mesh.points[2]).abs_diff_eq(Vec3::NEG_Z, 1e-6));
    let ply = "ply\nformat ascii 1.0\nelement vertex 4\nproperty float x\nproperty float y
property float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue
element face 1\nproperty list uchar int vertex_indices\nend_header
0 0 0 255 0 0\n1 0 0 255 0 0\n1 1 0 255 0 0\n0 1 0 255 0 0\n4 0 1 2 3\n";
    let mesh = read_text(Format::Ply, ply).unwrap().nodes[0].mesh.clone().unwrap();
    assert_eq!((&*mesh.sizes, mesh.points.len()), (&[4][..], 4));
    let big: Vec<u8> = {
        let head = ply.split("end_header\n").next().unwrap().replace("ascii", "binary_big_endian");
        let mut out = format!("{head}end_header\n").into_bytes();
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]] {
            p.iter().for_each(|v| out.extend(v.to_be_bytes()));
            out.extend([255, 0, 0]);
        }
        out.push(4);
        [0i32, 1, 2, 3].iter().for_each(|i| out.extend(i.to_be_bytes()));
        out
    };
    let source = Source { name: "a.ply", data: &big, files: &no_files };
    assert_eq!(*read(Format::Ply, &source).unwrap().nodes[0].mesh.clone().unwrap(), *mesh);
}

#[test]
fn gltf_may_not_read_outside_its_folder() {
    let bus = table();
    let out = export(bus.scene(), None, Format::Gltf, "test").unwrap();
    let text = String::from_utf8(out.files[0].1.clone()).unwrap();
    for path in ["../test.bin", "/etc/passwd", "C:/test.bin", "a/../../test.bin", "%2e%2e/test.bin"]
    {
        let data = text.replace("\"test.bin\"", &format!("\"{path}\""));
        assert_ne!(data, text);
        let files = |path: &str| -> Option<Vec<u8>> { panic!("asked for {path}") };
        let source = Source { name: "a.gltf", data: data.as_bytes(), files: &files };
        let error = import(bus.scene(), Format::Gltf, &source).err().unwrap().to_string();
        assert!(error.contains("outside"), "{error}");
    }
}

/// Damaged files must give errors, not panics or endless memory.
#[test]
fn damaged_files_are_refused_without_a_panic() {
    let bus = table();
    let arm = animated(&models::arm());
    for (bus, format) in [
        (&arm, Format::Fbx),
        (&arm, Format::Gltf),
        (&arm, Format::Bvh),
        (&arm, Format::Usda),
        (&arm, Format::Usdc),
        (&bus, Format::Usdz),
        (&bus, Format::Obj),
        (&bus, Format::Stl),
        (&bus, Format::Ply),
        (&bus, Format::MaterialX),
    ] {
        let data = export(bus.scene(), None, format, "test").unwrap().files.remove(0).1;
        let scene = CommandBus::default();
        let step = (data.len() / 150).max(1);
        for at in (0..data.len()).step_by(step) {
            let mut flipped = data.clone();
            flipped[at] ^= 0x55;
            let mut large = data.clone();
            let end = (at + 4).min(data.len());
            large[at..end].fill(0xff);
            for data in [&data[..at], &flipped, &large] {
                let source = Source { name: "a", data, files: &no_files };
                let _ = import(scene.scene(), format, &source);
            }
        }
    }
}

#[test]
fn spots_areas_and_flat_cameras_survive() {
    let mut bus = CommandBus::default();
    let light = |kind| Light {
        kind,
        color: Vec3::new(1.0, 0.5, 0.25),
        intensity: 7.0,
        casts_shadow: false,
        radius: 0.25,
    };
    let area = |round| LightKind::Area { range: 6.0, width: 1.5, height: 0.25, round };
    let lights = [
        ("Spot", LightKind::Spot { range: 4.0, angle_degrees: 70.0, blend: 0.25 }),
        ("Wide", LightKind::Spot { range: 4.0, angle_degrees: 180.0, blend: 1.0 }),
        ("Area", area(false)),
        ("Disc", area(true)),
    ];
    for (name, kind) in lights {
        run(&mut bus, EngineCommand::spawn(EntityDesc::light(name, light(kind))));
    }
    let cameras = [
        ("Ends", Camera { far: Some(80.0), ..Camera::default() }),
        ("Flat", Camera { far: Some(30.0), ortho_height: Some(3.5), ..Camera::default() }),
        ("Endless", Camera::default()),
    ];
    for (name, camera) in cameras {
        let desc = EntityDesc { camera: Some(camera), ..EntityDesc::empty(name) };
        run(&mut bus, EngineCommand::spawn(desc));
    }
    for format in [Format::Fbx, Format::Usda, Format::Usdc] {
        let after = model(&through(&bus, format));
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{format:?}: {a} {b}");
        for (name, kind) in lights {
            let new = node(&after, name).1.light.unwrap();
            near(new.intensity, 7.0);
            near(new.radius, 0.25);
            assert!(!new.casts_shadow, "{format:?} {name}");
            match (kind, new.kind) {
                (
                    LightKind::Spot { range: a, angle_degrees: b, blend: c },
                    LightKind::Spot { range, angle_degrees, blend },
                ) => {
                    near(a, range);
                    near(b, angle_degrees);
                    near(c, blend);
                }
                (a, b) => assert_eq!(a, b, "{format:?} {name}"),
            }
        }
        for (name, camera) in cameras {
            let new = node(&after, name).1.camera.unwrap();
            assert_eq!((new.far, new.ortho_height.is_some()), (camera.far, name == "Flat"));
            near(new.ortho_height.unwrap_or(0.0), camera.ortho_height.unwrap_or(0.0));
        }
    }
}

/// Objects leave out what equals the values that the file declares for all of their kind.
#[test]
fn usual_values_of_fbx_files_count() {
    let file = |reflection: &str, own: &str| {
        format!(
            r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {{
    FBXVersion: 7400
}}
Definitions:  {{
    ObjectType: "Material" {{
        PropertyTemplate: "FbxSurfacePhong" {{
            Properties70:  {{
                P: "DiffuseColor", "Color", "", "A",0.2,0.4,0.6
                P: "ReflectionColor", "Color", "", "A",{reflection}
                P: "ReflectionFactor", "Number", "", "A",1
            }}
        }}
    }}
}}
Objects:  {{
    Geometry: 1, "Geometry::", "Mesh" {{
        Vertices: *9 {{
            a: 0,0,0,1,0,0,0,1,0
        }}
        PolygonVertexIndex: *3 {{
            a: 0,1,-3
        }}
    }}
    Model: 2, "Model::Sheet", "Mesh" {{
    }}
    Material: 3, "Material::Steel", "" {{
        Properties70:  {{
            {own}
        }}
    }}
}}
Connections:  {{
    C: "OO",2,0
    C: "OO",1,2
    C: "OO",3,2
}}
"#
        )
    };
    let read = |reflection: &str, own: &str| {
        let model = read_text(Format::Fbx, &file(reflection, own)).unwrap();
        model.materials[0].values.clone()
    };
    // As Blender writes a metal.
    let steel = read("0,0,0", r#"P: "ReflectionColor", "Color", "", "A",0.2,0.4,0.6"#);
    assert_eq!(steel.base_color, Vec3::new(0.2, 0.4, 0.6));
    assert_eq!(steel.metallic, 1.0);
    // As Autodesk's own library writes everything that reflects nothing.
    assert_eq!(read("0,0,0", "").metallic, 0.0);
    // What an object says itself is stronger.
    let own = r#"P: "ReflectionFactor", "Number", "", "A",0.25"#;
    assert_eq!(read("0,0,0", own).metallic, 0.25);
}
