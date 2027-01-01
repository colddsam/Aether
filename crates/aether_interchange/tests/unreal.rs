//! Files as Unreal Engine writes them: names that mean something, and a list of actors beside
//! them. The files are made here, so this says nothing about Unreal itself.

mod common;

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
