//! Files as Unreal Engine writes them: names that mean something, and a list of actors beside
//! them. The files are made here, so this says nothing about Unreal itself.

mod common;

use aether_core::asset::SurfaceMode;
use aether_core::dcc::{BMesh, MeshDocument, Shape};
use aether_core::glam::Vec3;
use aether_core::interchange::{SoftRecording, Stopped, WantedRecording};
use aether_core::*;
use aether_interchange::link::{Choices, FileInfo, from_file, receive};
use aether_interchange::{Error, Format, Imported, Source, export, import};
use aether_physics::record_soft_bodies;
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
    let data = written(&["StaticMeshActor_1", "PointLight_0", "StaticMeshActor_3"], Format::Glb);
    let (bus, warnings) = open(&data, Format::Glb, Some(&list)).unwrap();
    assert_eq!(names(&bus), ["Fass für Öl", "Lamp", "Door"]);
    assert_eq!(warnings, Vec::<String>::new());
    let [barrel, door] = [1, 3].map(|i| bus.document().entities[i].clone());
    let joint = door.entity.joint.unwrap();
    assert_eq!((joint.other, joint.anchor), (Some(barrel.id), Vec3::new(1.0, 3.0, 2.0)));
    let limits = Some([-10.0, 90.0]);
    assert_eq!(joint.kind, JointKind::Revolute { axis: Vec3::Y, limits });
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

/// Sends a level to a scene that is linked with it.
fn send(bus: &mut CommandBus, names: &[&str], list: &Value) -> Vec<String> {
    let (data, text) = (written(names, Format::Glb), list.to_string());
    let files = |_: &str| Some(text.as_bytes().to_vec());
    let source = Source { name: "level.glb", data: &data, files: &files };
    let info = FileInfo { id: "level".into(), name: "level".into(), path: String::new() };
    let package = from_file(Format::Glb, &source, info).unwrap();
    let new = receive(bus.scene(), &package, None, &Choices::new()).unwrap();
    new.command.into_iter().for_each(|c| drop(run(bus, c)));
    assert!(new.report.conflicts.is_empty(), "{:?}", new.report.conflicts);
    new.report.warnings
}

fn find(bus: &CommandBus, name: &str) -> Option<EntityId> {
    bus.document().entities.iter().find(|r| r.entity.name == name).map(|r| r.id)
}

#[test]
fn joints_follow_those_in_unreal() {
    let mut bus = CommandBus::default();
    let level = |format: u32, joint: Value| {
        let mut door = json!({"id": "D", "name": "Door", "label": "Door", "simulates": true});
        if !joint.is_null() {
            door["joint"] = joint;
        }
        json!({"format": format, "actors": [
            door,
            {"id": "F", "name": "Frame", "label": "Frame"},
            {"id": "C", "name": "Crate", "label": "Crate", "simulates": true},
        ]})
    };
    let all = ["Door", "Frame", "Crate"];
    let rope = json!({"kind": {"type": "distance", "length": 2.0, "rope": true}, "other": "F"});
    send(&mut bus, &all, &level(1, Value::Null));
    // A joint that somebody made in Aether is none of Unreal's business.
    let crate_id = find(&bus, "Crate").unwrap();
    let own = Some(Joint::new(JointKind::Spherical));
    run(&mut bus, EngineCommand::SetJoint { id: crate_id, joint: own });
    send(&mut bus, &all, &level(2, rope));
    let (door, frame) = (find(&bus, "Door").unwrap(), find(&bus, "Frame"));
    let joint = bus.scene().joint(door).unwrap();
    assert_eq!(joint.other, frame);
    assert_eq!(joint.kind, JointKind::Distance { length: Some(2.0), rope: true });
    send(&mut bus, &all, &level(2, json!({"kind": {"type": "fixed"}, "other": "F"})));
    assert_eq!(bus.scene().joint(door).unwrap().kind, JointKind::Fixed);
    send(&mut bus, &all, &level(2, Value::Null));
    assert_eq!(bus.scene().joint(door), None);
    assert_eq!(bus.scene().joint(crate_id), own);
    // Tied to something that is not in the file, and with impossible numbers.
    let lost = json!({"kind": {"type": "fixed"}, "other": "X"});
    let odd = json!({"kind": {"type": "revolute", "axis": [0, 0, 0]}});
    for bad in [lost, odd] {
        let warnings = send(&mut bus, &all, &level(2, bad));
        assert!(warnings.iter().any(|w| w.contains("the joint of Door")), "{warnings:?}");
        assert_eq!(bus.scene().joint(door), None);
    }
}

#[test]
fn what_was_not_loaded_in_unreal_is_not_deleted() {
    let mut bus = CommandBus::default();
    let level = |whole: bool, names: &[&str]| {
        let all = names.iter().map(|n| json!({"id": n, "name": n, "label": n}));
        json!({"format": 2, "whole": whole, "actors": all.collect::<Vec<_>>()})
    };
    send(&mut bus, &["Near", "Far"], &level(true, &["Near", "Far"]));
    let warnings = send(&mut bus, &["Near"], &level(false, &["Near"]));
    assert!(warnings.iter().any(|w| w.contains("not loaded")), "{warnings:?}");
    assert!(find(&bus, "Far").is_some());
    send(&mut bus, &["Near"], &level(true, &["Near"]));
    assert!(find(&bus, "Far").is_none());
}

#[test]
fn damaged_lists_are_refused() {
    let data = written(&["A"], Format::Glb);
    let actor = |id: &str| json!({"id": id, "name": "A", "label": "A"});
    for bad in [
        json!([]),
        json!({"format": 3, "actors": []}),
        json!({"format": 2, "actors": [{"id": "x", "name": "A", "label": "A", "joint": {}}]}),
        list(&[json!({"id": 5})]),
        list(&[actor("")]),
        list(&[actor("x"), actor("x")]),
        list(&[actor(&"x".repeat(65))]),
    ] {
        assert!(open(&data, Format::Glb, Some(&bad)).is_err(), "{bad}");
    }
    assert!(open(&data, Format::Glb, Some(&list(&[]))).is_ok());
}

type Recorded = Result<Option<SoftRecording>, Stopped>;

fn record(scene: &Scene, wanted: &WantedRecording<'_>) -> Recorded {
    record_soft_bodies(scene, wanted, &|_| true)
}

/// A recording in which a cube gets lower. Computers can round a simulation differently, and files
/// that are kept have to be the same.
fn sinks(cube: EntityId) -> impl Fn(&Scene, &WantedRecording<'_>) -> Recorded {
    move |scene, _| {
        let scene = SceneDocument::capture(scene).build().unwrap();
        let (mesh, points) = scene.mesh(cube).unwrap().triangulate();
        let mut rest = [Vec3::ZERO; 8];
        points.iter().zip(&mesh.positions).for_each(|(p, at)| rest[*p as usize] = *at);
        let lower = |number: u8| {
            let share = 1.0 - f32::from(number) / 16.0;
            rest.iter().map(|p| Vec3::new(p.x, p.y * share, p.z)).collect::<Vec<_>>()
        };
        let shapes = [(cube, (1..=8).map(lower).collect())].into();
        let (rate, too_large) = (4.0, Vec::new());
        Ok(Some(SoftRecording { scene, rate, best_rate: rate, shapes, too_large }))
    }
}

fn all(bodies: &[EntityId]) -> WantedRecording<'_> {
    WantedRecording { bodies, places: usize::MAX }
}

/// A soft sheet that holds on to its corners, and how many vertices files have for it.
fn cloth(bus: &mut CommandBus, divisions: u32) -> (EntityId, usize) {
    let mesh = MeshSource::from(Shape::Plane { size: 4.0, divisions }.build().unwrap());
    let vertices = mesh.triangulate().1.len();
    let mut sheet = EntityDesc::mesh(Primitive::Plane, Material::default()).named("Cloth");
    sheet.mesh = Some(mesh);
    sheet.soft_body = Some(SoftBody { pins: Pins::Corners, ..SoftBody::default() });
    (spawn(bus, None, sheet.at(Transform::from_translation(Vec3::Y * 3.0))), vertices)
}

#[test]
fn large_soft_bodies_move_in_unreal_too() {
    let mut bus = CommandBus::default();
    let (id, vertices) = cloth(&mut bus, 76);
    assert!(vertices > 20_000, "{vertices}");
    let (notes, json, warnings) = for_unreal(&bus);
    assert_eq!(notes["things"][0]["recording"], format!("Cloth_{}_Soft", id.0));
    assert!(!warnings.iter().any(|w| w.contains("stiff")), "{warnings:?}");
    let targets = json["meshes"][0]["primitives"][0]["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 80);
    // Nearly every vertex moves, so numbers for them would only take room.
    let size = json["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
    assert!(size < vertices * (12 * 80 + 100), "{size}");

    // What does not fit is known, and said, without its pictures.
    let render = |_: &Patch, _: bool| None;
    let write = |record: aether_interchange::RecordSoft<'_>| {
        aether_interchange::export_for_unreal(bus.scene(), None, "level", &render, record)
    };
    let with_room = |pictures: usize| {
        let record = move |scene: &Scene, wanted: &WantedRecording<'_>| {
            assert_eq!(wanted.bodies, [id]);
            record_soft_bodies(
                scene,
                &WantedRecording { places: vertices * pictures, ..*wanted },
                &|_| true,
            )
        };
        write(&record).unwrap().warnings
    };
    let slower = with_room(40);
    assert!(slower.iter().any(|w| w.contains("10 pictures per second instead of 20: Cloth")));
    let none = with_room(19);
    assert!(none.iter().any(|w| w.contains(&format!("{vertices} vertices"))), "{none:?}");
    assert!(none.iter().any(|w| w.contains("stiff") && w.contains("Cloth")), "{none:?}");
    assert!(matches!(write(&|_, _| Err(Stopped)), Err(aether_interchange::Error::Stopped)));
}

#[test]
fn soft_bodies_go_to_unreal_as_recordings() {
    let mut bus = CommandBus::default();
    let soft = |pins| Some(SoftBody { pins, ..SoftBody::default() });
    let mut sheet = EntityDesc::mesh(Primitive::Plane, Material::default()).named("Sheet");
    sheet.soft_body = soft(Pins::Corners);
    let sheet = spawn(&mut bus, None, sheet.at(Transform::from_translation(Vec3::Y * 3.0)));
    spawn(&mut bus, None, block("Floor"));
    let render = |_: &Patch, _: bool| None;
    let record = &record;
    let write = |bus: &CommandBus| {
        aether_interchange::export_for_unreal(bus.scene(), None, "level", &render, record).unwrap()
    };
    let out = write(&bus);
    let warnings = &out.warnings;
    assert!(
        warnings.iter().any(|w| w.contains("recording") && w.contains("Sheet")),
        "{warnings:?}"
    );
    assert!(!warnings.iter().any(|w| w.contains("stiff")), "{warnings:?}");
    assert_eq!(out.files, write(&bus).files, "the same each time");
    let notes: Value = serde_json::from_slice(&out.files[1].1).unwrap();
    let things = notes["things"].as_array().unwrap();
    let clip = format!("Sheet_{}_Soft", sheet.0);
    assert_eq!(things[0]["recording"], *clip);
    assert!(things[1]["recording"].is_null());

    // The clip of the file moves the sheet as the simulation does.
    let (played, _) = open(&out.files[0].1, Format::Glb, None).unwrap();
    let (_, asset) = played.scene().rigs().next().unwrap();
    let rig = &asset.rig;
    assert_eq!(rig.clips.iter().map(|c| &c.name).collect::<Vec<_>>(), [&clip]);
    assert_eq!(rig.morphs.len(), 80);
    let recording = record(bus.scene(), &all(&[sheet])).unwrap().unwrap();
    let pictures = &recording.shapes[&sheet];
    let (mesh, points) = recording.scene.mesh(sheet).unwrap().triangulate();
    let records = played.document().entities;
    let found = records.iter().find(|r| r.entity.name.starts_with("Sheet")).unwrap();
    let (new, new_points) = found.entity.mesh.as_ref().unwrap().triangulate();
    // The importer may number them in another way.
    let point_at = |at: &Vec3| {
        let i = mesh.positions.iter().position(|p| p.abs_diff_eq(*at, 1e-5)).unwrap();
        points[i] as usize
    };
    let ties = &rig.skins[0].ties;
    let mut lowest = 0.0f32;
    for picture in [0, 39, 79] {
        let shift = &ties.shifts[picture];
        for (i, at) in new.positions.iter().enumerate() {
            let by = shift.points.iter().position(|p| *p == new_points[i]);
            let moved = *at + by.map_or(Vec3::ZERO, |k| shift.by[k]);
            let wanted = pictures[picture][point_at(at)];
            assert!(moved.abs_diff_eq(wanted, 1e-4), "{picture} {i}: {moved} {wanted}");
            lowest = lowest.min(moved.y);
        }
    }
    assert!(lowest < -0.05, "it hangs through: {lowest}");
    let clip = &rig.clips[0];
    for (time, shape) in [(0.05, 0), (2.0, 39), (4.0, 79)] {
        for (i, channel) in clip.channels().iter().enumerate() {
            let wanted = if i == shape { 1.0 } else { 0.0 };
            assert!((channel.value(time)[0] - wanted).abs() < 1e-3, "{time} {i}");
        }
    }
}

/// The notes for the connector in Unreal, and the JSON part of the file.
fn for_unreal(bus: &CommandBus) -> (Value, Value, Vec<String>) {
    for_unreal_with(bus, &record)
}

fn for_unreal_with(
    bus: &CommandBus,
    record: aether_interchange::RecordSoft<'_>,
) -> (Value, Value, Vec<String>) {
    let render = |_: &Patch, _: bool| None;
    let out =
        aether_interchange::export_for_unreal(bus.scene(), None, "level", &render, record).unwrap();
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
    let out = aether_interchange::export_for_unreal(bus.scene(), None, "level", &render, &record)
        .unwrap();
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
    assert!(
        warnings.iter().any(|w| w.contains("Jelly") && w.contains("recording")),
        "{warnings:?}"
    );
    assert!(thing("Jelly")["recording"].is_string());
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
    let hidden = spawn(&mut bus, None, hidden);
    let (notes, ..) = for_unreal_with(&bus, &sinks(hidden));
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
    let kind = JointKind::Revolute { axis: Vec3::Y, limits: Some([-30.0, 90.0]) };
    door.joint = Some(Joint { anchor: Vec3::X * 0.5, ..Joint::new(kind) });
    door.audio_source =
        Some(AudioSource { sound: Sound::Clip { clip: sound }, ..AudioSource::default() });
    spawn(&mut bus, None, door);
    let mut walker = block("Walker").at(at(-6.0, 0.0, 0.0));
    walker.character = Some(Character::default());
    spawn(&mut bus, None, walker);
    let small = |name: &str, at: Transform, joint: Joint| {
        let mut entity = block(name).at(at.with_scale(Vec3::splat(0.2)));
        entity.body = Some(Body { mass: Some(2.0), ..Body::default() });
        entity.joint = Some(joint);
        entity
    };
    // A rope of 3 m that starts half folded, and a spring that gives way 1 cm for each newton.
    let above = |x: f32, kind| Joint { other_anchor: Vec3::new(x, 9.0, 0.0), ..Joint::new(kind) };
    let rope = above(8.0, JointKind::Distance { length: Some(3.0), rope: true });
    spawn(&mut bus, None, small("Bucket", at(9.5, 9.0, 0.0), rope));
    let spring = above(12.0, JointKind::Distance { length: None, rope: false });
    let spring = Joint { compliance: 0.01, damping: 2.0, ..spring };
    spawn(&mut bus, None, small("Weight", at(12.0, 8.0, 0.0), spring));
    let mut jelly = block("Jelly").at(at(15.0, 0.0, 0.0));
    jelly.soft_body = Some(SoftBody::default());
    let jelly = spawn(&mut bus, None, jelly);
    let record = sinks(jelly);
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../integrations/unreal/tests/check");
    for version in ["first", "second"] {
        if version == "second" {
            let transform = at(5.0, 2.0, 3.0);
            run(&mut bus, EngineCommand::SetTransform { id: parent, transform });
            run(&mut bus, EngineCommand::SetTransform { id: lid, transform: at(0.0, 2.0, 0.0) });
        }
        let none = |_: &Patch, _: bool| None;
        let out = aether_interchange::export_for_unreal(bus.scene(), None, "level", &none, &record)
            .unwrap();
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
