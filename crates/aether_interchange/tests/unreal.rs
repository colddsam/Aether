//! Files as Unreal Engine writes them: names that mean something, and a list of actors beside
//! them. The files are made here, so this says nothing about Unreal itself.

mod common;

use aether_core::asset::SurfaceMode;
use aether_core::dcc::{BMesh, MeshDocument, Shape};
use aether_core::glam::Vec3;
use aether_core::*;
use aether_interchange::link::{Choices, FileInfo, from_file, receive};
use aether_interchange::{Error, Format, Imported, Source, export, import};
use common::*;
use serde_json::{Value, json};

fn block(name: &str) -> EntityDesc {
    EntityDesc::mesh(Primitive::Cube, Material::default()).named(name)
}

/// The names of what a file adds, without the entity for the file itself.
fn names(bus: &CommandBus) -> Vec<String> {
    let all = bus.document().entities;
    all.iter().skip(1).map(|r| r.entity.name.clone()).collect()
}

fn written(names: &[&str], format: Format) -> Vec<u8> {
    let mut bus = CommandBus::default();
    for (i, name) in names.iter().enumerate() {
        let at = Transform::from_translation(Vec3::X * i as f32);
        spawn(&mut bus, None, block(name).at(at));
    }
    export(bus.scene(), None, format, "level").unwrap().files.remove(0).1
}

fn open(
    data: &[u8],
    format: Format,
    list: Option<&Value>,
) -> Result<(CommandBus, Vec<String>), Error> {
    let list = list.map(Value::to_string);
    let files = |name: &str| {
        list.as_ref().filter(|_| name == "level.actors.json").map(|l| l.as_bytes().to_vec())
    };
    let name = format!("level.{}", format.extensions()[0]);
    let mut bus = CommandBus::default();
    let source = Source { name: &name, data, files: &files };
    let Imported { command, warnings } = import(bus.scene(), format, &source)?;
    run(&mut bus, command);
    Ok((bus, warnings))
}

#[test]
fn shapes_that_nobody_sees_are_left_out() {
    let all = [
        "Rock",
        "UCX_Rock",
        "UCX_Rock_01",
        "Rock_LOD1",
        "Rock_LOD2",
        "Tree_LOD0",
        "Tree_LOD1",
        // These only look similar.
        "UCX_Nothing",
        "House_LOD1",
        "Rock_LOD",
        "Rock_Old",
    ];
    for format in [Format::Glb, Format::Fbx] {
        let (bus, warnings) = open(&written(&all, format), format, None).unwrap();
        let mut left = names(&bus);
        left.sort();
        assert_eq!(
            left,
            ["House_LOD1", "Rock", "Rock_LOD", "Rock_Old", "Tree_LOD0", "UCX_Nothing"]
        );
        assert!(warnings.contains(&"2 shapes for collisions were left out".into()), "{warnings:?}");
        assert!(
            warnings.contains(&"3 shapes for the distance were left out".into()),
            "{warnings:?}"
        );
    }
    // OpenUSD files say themselves what a shape is for.
    let (bus, _) = open(&written(&all, Format::Usdc), Format::Usdc, None).unwrap();
    assert!(names(&bus).len() > 6);
}

fn list(actors: &[Value]) -> Value {
    json!({"format": 1, "actors": actors})
}

#[test]
fn the_list_of_actors_gives_names_and_physics() {
    let data = written(&["StaticMeshActor_1", "StaticMeshActor_2", "Third"], Format::Glb);
    let list = list(&[
        json!({"id": "A", "name": "StaticMeshActor_1", "label": "Barrel", "simulates": true, "mass": 20.0}),
        json!({"id": "B", "name": "StaticMeshActor_2", "label": "Barrel"}),
        json!({"id": "C", "name": "StaticMeshActor_3", "label": "Third", "simulates": true, "mass": -1.0}),
        json!({"id": "D", "name": "WorldSettings", "label": "WorldSettings"}),
    ]);
    let (bus, warnings) = open(&data, Format::Glb, Some(&list)).unwrap();
    assert_eq!(names(&bus), ["Barrel", "StaticMeshActor_2", "Third"]);
    let body = |name: &str| {
        let all = bus.document().entities;
        all.iter().find(|r| r.entity.name == name).unwrap().entity.body
    };
    assert_eq!(body("Barrel").unwrap().mass, Some(20.0));
    assert!(body("StaticMeshActor_2").is_none() && body("Third").is_none());
    assert!(warnings.iter().any(|w| w.contains("the body of Third")), "{warnings:?}");
}

/// The plugin's own tests write this list.
#[test]
fn the_list_of_the_plugin_is_understood() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../integrations/unreal/");
    let read = |name: &str| std::fs::read_to_string(format!("{folder}{name}")).unwrap();
    let list: Value = serde_json::from_str(&read("tests/level.actors.json")).unwrap();
    let data = written(&["StaticMeshActor_1", "PointLight_0"], Format::Glb);
    let (bus, warnings) = open(&data, Format::Glb, Some(&list)).unwrap();
    assert_eq!(names(&bus), ["Fass für Öl", "Lamp"]);
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(bus.document().entities[1].entity.body.unwrap().mass, Some(20.0));
    let plugin: Value =
        serde_json::from_str(&read("AetherConnector/AetherConnector.uplugin")).unwrap();
    assert_eq!(plugin["VersionName"], env!("CARGO_PKG_VERSION"), "both are released together");
}

#[test]
fn a_renamed_actor_stays_the_same_one() {
    let mut bus = CommandBus::default();
    let send = |bus: &mut CommandBus, names: &[&str], list: &Value| {
        let data = written(names, Format::Glb);
        let text = list.to_string();
        let files = |_: &str| Some(text.as_bytes().to_vec());
        let source = Source { name: "level.glb", data: &data, files: &files };
        let info = FileInfo { id: "level".into(), name: "level".into(), path: String::new() };
        let package = from_file(Format::Glb, &source, info).unwrap();
        let new = receive(bus.scene(), &package, None, &Choices::new()).unwrap();
        new.command.into_iter().for_each(|c| drop(run(bus, c)));
        new.report
    };
    let old = list(&[json!({"id": "A", "name": "Actor_1", "label": "Crate", "simulates": true})]);
    send(&mut bus, &["Actor_1"], &old);
    let find = |bus: &CommandBus, name: &str| {
        bus.document().entities.iter().find(|r| r.entity.name == name).map(|r| r.id)
    };
    let id = find(&bus, "Crate").unwrap();
    assert!(bus.scene().body(id).is_some());
    let report = send(&mut bus, &["Actor_1"], &old);
    assert_eq!((report.added, report.changed, report.removed), (0, 0, 0), "{report:?}");

    let new = list(&[json!({"id": "A", "name": "Actor_1", "label": "Box"})]);
    let report = send(&mut bus, &["Actor_1"], &new);
    assert_eq!((report.added, report.removed), (0, 0), "{report:?}");
    assert_eq!(find(&bus, "Box"), Some(id));
    assert!(bus.scene().body(id).is_none(), "the list says that it no longer falls");
}

#[test]
fn damaged_lists_are_refused() {
    let data = written(&["A"], Format::Glb);
    let actor = |id: &str| json!({"id": id, "name": "A", "label": "A"});
    for bad in [
        json!([]),
        json!({"format": 2, "actors": []}),
        list(&[json!({"id": 5})]),
        list(&[actor("")]),
        list(&[actor("x"), actor("x")]),
        list(&[actor(&"x".repeat(65))]),
    ] {
        assert!(open(&data, Format::Glb, Some(&bad)).is_err(), "{bad}");
    }
    assert!(open(&data, Format::Glb, Some(&list(&[]))).is_ok());
}

/// The notes for the connector in Unreal, and the JSON part of the file.
fn for_unreal(bus: &CommandBus) -> (Value, Value, Vec<String>) {
    let render = |_: &Patch, _: bool| None;
    let out = aether_interchange::export_for_unreal(bus.scene(), None, "level", &render).unwrap();
    let names: Vec<_> = out.files.iter().map(|(name, _)| &**name).collect();
    assert_eq!(names, ["level.glb", "level.aether.json"]);
    let glb = &out.files[0].1;
    let size = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let json = serde_json::from_slice(&glb[20..20 + size]).unwrap();
    (serde_json::from_slice(&out.files[1].1).unwrap(), json, out.warnings)
}

#[test]
fn notes_for_unreal_name_everything_once() {
    let mut bus = CommandBus::default();
    let wall = spawn(&mut bus, None, block("W\u{e4}nde"));
    let second = spawn(&mut bus, Some(wall), block("W\u{e4}nde"));
    let odd = spawn(&mut bus, None, block("UCX_Rock"));
    let graph = GraphId(bus.scene().next_asset_id());
    let (id, name) = (Some(graph), "Wood".to_owned());
    run(&mut bus, EngineCommand::CreateGraph { id, name, graph: Default::default() });
    for id in [wall, second] {
        run(&mut bus, EngineCommand::AssignGraph { id, graph: Some(graph) });
    }
    let (notes, file, _) = for_unreal(&bus);
    let nodes: Vec<_> = file["nodes"].as_array().unwrap().iter().map(|n| &n["name"]).collect();
    let things = notes["things"].as_array().unwrap();
    assert_eq!(things.len(), 3);
    for thing in things {
        assert_eq!(nodes.iter().filter(|n| **n == &thing["node"]).count(), 1, "{thing}");
    }
    assert_eq!(things[0]["label"], "W\u{e4}nde");
    // A shared material is there once, and no mesh has the name of a material.
    let wood = format!("M_Wood_g{}", graph.0);
    let materials: Vec<_> = file["materials"].as_array().unwrap().iter().collect();
    assert_eq!(materials.len(), 2);
    assert_eq!(materials[0]["name"], *wood);
    let assets = notes["assets"].as_object().unwrap();
    assert_eq!(assets.len(), 3 + 2);
    assert!(assets.contains_key(&format!("A_UCX_Rock_{}", odd.0)));
    // The file is still one that Aether reads.
    let render = |_: &Patch, _: bool| None;
    let out = aether_interchange::export_for_unreal(bus.scene(), None, "level", &render).unwrap();
    assert_eq!(names(&open(&out.files[0].1, Format::Glb, None).unwrap().0).len(), 3);
}

#[test]
fn checksums_for_unreal_change_with_their_thing_only() {
    let mut bus = CommandBus::default();
    let [a, b] = ["A", "B"].map(|name| spawn(&mut bus, None, block(name)));
    let before = for_unreal(&bus).0;
    assert_eq!(before, for_unreal(&bus).0, "nothing changed");
    // A place is no part of an asset, and a new thing disturbs no other.
    let transform = Transform::from_translation(Vec3::Y);
    run(&mut bus, EngineCommand::SetTransform { id: a, transform });
    spawn(&mut bus, None, block("C"));
    let material = Material { roughness: 0.123, ..Material::default() };
    run(&mut bus, EngineCommand::SetMaterial { id: b, material: Some(material) });
    let after = for_unreal(&bus).0;
    let old = before["assets"].as_object().unwrap();
    let changed: Vec<_> =
        old.iter().filter(|(k, v)| after["assets"][k.as_str()] != **v).map(|(k, _)| k).collect();
    assert_eq!(changed, [&format!("M_B_{}", b.0)]);
}

#[test]
fn parts_of_a_game_go_to_unreal_as_notes() {
    let mut bus = CommandBus::default();
    let frame = spawn(&mut bus, None, block("Frame"));
    let mut door = block("Door");
    door.body = Some(Body::default());
    door.joint = Some(Joint { other: Some(frame), ..Joint::new(JointKind::Fixed) });
    door.visible = false;
    spawn(&mut bus, None, door);
    let mut walker = block("Walker");
    walker.character = Some(Character::default());
    walker.audio_listener = Some(AudioListener::default());
    spawn(&mut bus, None, walker);
    let mut jelly = block("Jelly");
    jelly.soft_body = Some(SoftBody::default());
    spawn(&mut bus, None, jelly);
    let (notes, _, warnings) = for_unreal(&bus);
    let thing = |label: &str| {
        let all = notes["things"].as_array().unwrap();
        all.iter().find(|t| t["label"] == label).unwrap().clone()
    };
    assert_eq!(thing("Door")["joint"]["other"], thing("Frame")["id"]);
    assert_eq!(
        (&thing("Door")["visible"], &thing("Frame")["visible"]),
        (&json!(false), &json!(true))
    );
    assert!(thing("Door")["body"]["mass"].is_null() && thing("Door")["body"].is_object());
    assert!(thing("Walker")["character"]["radius"].is_number());
    assert!(warnings.iter().any(|w| w.contains("Jelly") && w.contains("stiff")), "{warnings:?}");
}

#[test]
fn a_new_name_does_not_make_a_new_asset_in_unreal() {
    let mut bus = CommandBus::default();
    let id = spawn(&mut bus, None, block("Barrel"));
    let assets = |bus: &CommandBus| -> Vec<Value> {
        for_unreal(bus).0["assets"].as_object().unwrap().values().cloned().collect()
    };
    let before = assets(&bus);
    run(&mut bus, EngineCommand::Rename { id, name: "Drum".into() });
    assert_eq!(assets(&bus), before);
}

fn creak() -> SoundFile {
    let mut wave =
        b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0"
            .to_vec();
    wave.extend(b"data\x08\0\0\0\0\0\0\x10\0\0\0\xf0");
    SoundFile::new(wave).unwrap()
}

/// The tests of the connector read the same file. With `AETHER_NEW_NOTES=1` it is written anew.
#[test]
fn the_connector_reads_what_is_written_here() {
    let file = creak();
    let mut bus = CommandBus::default();
    let sound = SoundId(bus.scene().next_asset_id());
    run(&mut bus, EngineCommand::AddSound { id: Some(sound), name: "Creak".into(), file });
    let script = ScriptId(bus.scene().next_asset_id());
    let source = ScriptSource::Code { code: "fn start() {}".into() };
    run(&mut bus, EngineCommand::AddScript { id: Some(script), name: "Open".into(), source });
    let frame = spawn(&mut bus, None, block("Frame"));
    let mut door = block("Door");
    door.body = Some(Body { mass: Some(20.0), ..Body::default() });
    let kind = JointKind::Revolute { axis: Vec3::Y, limits: Some([-90.0, 90.0]) };
    door.joint = Some(Joint { other: Some(frame), anchor: Vec3::X, ..Joint::new(kind) });
    door.audio_source =
        Some(AudioSource { sound: Sound::Clip { clip: sound }, ..AudioSource::default() });
    door.script = Some(script);
    spawn(&mut bus, Some(frame), door);
    let mut walker = block("Walker");
    walker.character = Some(Character::default());
    spawn(&mut bus, None, walker);
    let mut hidden = block("Hidden");
    (hidden.visible, hidden.soft_body) = (false, Some(SoftBody::default()));
    spawn(&mut bus, None, hidden);
    let (notes, ..) = for_unreal(&bus);
    let path =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../integrations/unreal/tests/game.aether.json");
    if std::env::var_os("AETHER_NEW_NOTES").is_some() {
        std::fs::write(path, serde_json::to_string_pretty(&notes).unwrap() + "\n").unwrap();
    }
    let known: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(known, notes);
}

/// The scene that `integrations/unreal/check.py` brings into Unreal, in two versions.
#[test]
fn the_scene_for_the_checks_inside_unreal() {
    let mut bus = CommandBus::default();
    let sound = SoundId(bus.scene().next_asset_id());
    let file = creak();
    run(&mut bus, EngineCommand::AddSound { id: Some(sound), name: "Creak".into(), file });
    let at = |x: f32, y: f32, z: f32| Transform::from_translation(Vec3::new(x, y, z));
    let parent = spawn(&mut bus, None, block("Crate").at(at(1.0, 2.0, 3.0)));
    let lid = spawn(&mut bus, Some(parent), block("Lid").at(at(0.0, 1.0, 0.0)));
    let mut shape = MeshDocument::from(&Shape::CUBE.build().unwrap());
    let corners = shape.face_verts.len();
    shape.more_uvs = (0..corners * 2).map(|i| (i % 5) as f32 / 4.0).collect();
    shape.colors = (0..corners * 4).map(|i| (i % 3) as f32 / 2.0).collect();
    let glass = Material {
        surface: SurfaceMode::Blend,
        opacity: 0.25,
        vertex_colors: true,
        ..Material::default()
    };
    let shape = BMesh::try_from(&shape).unwrap();
    spawn(&mut bus, None, EntityDesc::custom_mesh("Glass", shape, glass).at(at(4.0, 0.0, 0.0)));
    let mut door = block("Door").at(at(-3.0, 0.0, 0.0));
    door.body = Some(Body { mass: Some(20.0), ..Body::default() });
    let kind = JointKind::Revolute { axis: Vec3::Y, limits: Some([-90.0, 90.0]) };
    door.joint = Some(Joint { anchor: Vec3::X * 0.5, ..Joint::new(kind) });
    door.audio_source =
        Some(AudioSource { sound: Sound::Clip { clip: sound }, ..AudioSource::default() });
    spawn(&mut bus, None, door);
    let mut walker = block("Walker").at(at(-6.0, 0.0, 0.0));
    walker.character = Some(Character::default());
    spawn(&mut bus, None, walker);
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../integrations/unreal/tests/check");
    for version in ["first", "second"] {
        if version == "second" {
            let transform = at(5.0, 2.0, 3.0);
            run(&mut bus, EngineCommand::SetTransform { id: parent, transform });
            run(&mut bus, EngineCommand::SetTransform { id: lid, transform: at(0.0, 2.0, 0.0) });
        }
        let none = |_: &Patch, _: bool| None;
        let out = aether_interchange::export_for_unreal(bus.scene(), None, "level", &none).unwrap();
        for ((_, data), end) in out.files.iter().zip([".glb", ".aether.json"]) {
            let path = format!("{folder}/{version}{end}");
            if std::env::var_os("AETHER_NEW_NOTES").is_some() {
                std::fs::create_dir_all(folder).unwrap();
                std::fs::write(&path, data).unwrap();
            }
            let mut known = std::fs::read(&path).unwrap();
            if end != ".glb" {
                // Git may give texts other ends of lines.
                known.retain(|b| *b != b'\r');
            }
            assert!(known == *data, "{path} is out of date");
        }
    }
}
