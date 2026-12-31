//! OpenUSD: one test for each way in which layers can be put together, and for keeping them.

mod common;

use std::collections::BTreeMap;

use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use aether_interchange::{Error, Exported, Format, Imported, Source, export, import, usd};
use common::*;

type Files<'a> = [(&'a str, &'a str)];

fn try_open(bus: &CommandBus, files: &Files<'_>) -> Result<Imported, Error> {
    let find = |path: &str| {
        files.iter().find(|(name, _)| *name == path).map(|(_, text)| text.as_bytes().to_vec())
    };
    let (name, text) = files[0];
    import(bus.scene(), Format::Usda, &Source { name, data: text.as_bytes(), files: &find })
}

/// Opens the first of the files.
fn open(files: &Files<'_>) -> (CommandBus, Vec<String>) {
    let mut bus = CommandBus::default();
    let read = try_open(&bus, files).unwrap();
    run(&mut bus, read.command);
    (bus, read.warnings)
}

fn quiet(files: &Files<'_>) -> CommandBus {
    let (bus, warnings) = open(files);
    assert!(warnings.is_empty(), "{warnings:?}");
    bus
}

fn id(bus: &CommandBus, name: &str) -> EntityId {
    let all = bus.scene().records();
    let names: Vec<&str> = all.iter().map(|r| r.entity.name.as_str()).collect();
    all.iter().find(|r| r.entity.name == name).unwrap_or_else(|| panic!("no {name}: {names:?}")).id
}

fn has(bus: &CommandBus, name: &str) -> bool {
    bus.scene().records().iter().any(|r| r.entity.name == name)
}

fn place(bus: &CommandBus, name: &str) -> Vec3 {
    bus.scene().world_transform(id(bus, name)).unwrap().translation.into()
}

fn near(a: Vec3, b: impl Into<Vec3>) {
    let b = b.into();
    assert!(a.abs_diff_eq(b, 1e-4), "{a} is not {b}");
}

fn color(bus: &CommandBus, name: &str) -> Vec3 {
    let model = model(bus);
    let node = node(&model, name).1;
    model.materials[node.materials[0].unwrap()].values.base_color
}

fn desc(bus: &CommandBus, name: &str) -> EntityDesc {
    bus.scene().describe(id(bus, name)).unwrap()
}

const HEAD: &str = "#usda 1.0\n(\ndefaultPrim = \"Root\"\nmetersPerUnit = 1\nupAxis = \"Y\"\n)\n";

fn layer(body: &str) -> String {
    format!("{HEAD}{body}")
}

/// A square of 1 by 1, which can have a colour.
const SQUARE: &str = "int[] faceVertexCounts = [4]\nint[] faceVertexIndices = [0, 1, 2, 3]\n\
    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]\n";

fn chair() -> String {
    layer(&format!(
        "def Xform \"Root\" {{\ndef Mesh \"Seat\" {{\n{SQUARE}color3f[] primvars:displayColor = \
         [(1, 0, 0)]\n}}\ndef Xform \"Leg\" {{\ndouble3 xformOp:translate = (0, -1, 0)\nuniform \
         token[] xformOpOrder = [\"xformOp:translate\"]\n}}\n}}\n"
    ))
}

const MOVE: &str = "uniform token[] xformOpOrder = [\"xformOp:translate\"]";

#[test]
fn references_and_payloads_are_followed() {
    let room = layer(&format!(
        "def Xform \"Root\" {{\ndef \"A\" (references = @./parts/chair.usda@) {{\ndouble3 \
         xformOp:translate = (5, 0, 0)\n{MOVE}\n}}\ndef \"B\" (payload = \
         @parts/chair.usda@</Root/Leg>) {{}}\n}}\n"
    ));
    let bus = quiet(&[("room.usda", &room), ("parts/chair.usda", &chair())]);
    near(place(&bus, "A"), [5.0, 0.0, 0.0]);
    near(place(&bus, "Leg"), [5.0, -1.0, 0.0]);
    near(place(&bus, "B"), [0.0, -1.0, 0.0]);
    near(color(&bus, "Seat"), [1.0, 0.0, 0.0]);
    let link = bus.scene().usd_prim(id(&bus, "Leg")).unwrap();
    assert_eq!(link.prim, "/Root/A/Leg");
    let kept = &bus.scene().layers_of(link.layers).unwrap().layers;
    assert_eq!(kept.root, "room.usda");
    assert_eq!(kept.files.keys().collect::<Vec<_>>(), ["parts/chair.usda", "room.usda"]);
}

#[test]
fn missing_files_are_named_and_nothing_outside_is_read() {
    let text = layer(
        "def \"Root\" {\ndef \"A\" (references = @gone.usda@) {}\ndef \"B\" (references = \
         @../../secret.usda@) {}\ndef \"C\" (references = @/etc/secret.usda@) {}\ndef Xform \"D\" \
         {}\n}\n",
    );
    let find = |path: &str| -> Option<Vec<u8>> {
        assert!(!path.contains("..") && !path.starts_with('/'), "asked for {path}");
        None
    };
    let bus = CommandBus::default();
    let source = Source { name: "a.usda", data: text.as_bytes(), files: &find };
    let warnings = import(bus.scene(), Format::Usda, &source).unwrap().warnings;
    for name in ["gone.usda", "secret.usda"] {
        assert!(warnings.iter().any(|w| w.contains(name)), "{warnings:?}");
    }
}

#[test]
fn stronger_sublayers_win() {
    let top = "#usda 1.0\n(\ndefaultPrim = \"Root\"\nmetersPerUnit = 1\nupAxis = \"Y\"\nsubLayers = \
               [@strong.usda@, @chair.usda@]\n)\n";
    let strong = "#usda 1.0\nover \"Root\" {\nover \"Leg\" {\ndouble3 xformOp:translate = (0, -7, \
                  0)\n}\nover \"Seat\" (active = false) {}\n}\n";
    let bus = quiet(&[("top.usda", top), ("strong.usda", strong), ("chair.usda", &chair())]);
    near(place(&bus, "Leg"), [0.0, -7.0, 0.0]);
    assert!(!has(&bus, "Seat"), "an override switched it off");
}

#[test]
fn inherits_and_specializes_are_followed() {
    let text = layer(&format!(
        "class \"_Base\" {{\ndouble3 xformOp:translate = (1, 2, 3)\n{MOVE}\n}}\ndef Xform \"Root\" \
         {{\ndef Xform \"A\" (inherits = </_Base>) {{}}\ndef Xform \"B\" (specializes = </_Base>) \
         {{\ndouble3 xformOp:translate = (9, 0, 0)\n}}\n}}\n"
    ));
    let bus = quiet(&[("a.usda", &text)]);
    near(place(&bus, "A"), [1.0, 2.0, 3.0]);
    near(place(&bus, "B"), [9.0, 0.0, 0.0]);
    assert!(!has(&bus, "_Base"));
}

#[test]
fn instances_share_their_meshes() {
    let room = layer(
        "def Xform \"Root\" {\ndef \"A\" (\ninstanceable = true\nreferences = @chair.usda@\n) \
         {}\ndef \"B\" (\ninstanceable = true\nreferences = @chair.usda@\n) {}\n}\n",
    );
    let bus = quiet(&[("room.usda", &room), ("chair.usda", &chair())]);
    let seats: Vec<MeshSource> = bus
        .scene()
        .records()
        .into_iter()
        .filter(|r| r.entity.name == "Seat")
        .filter_map(|r| r.entity.mesh)
        .collect();
    let [MeshSource::Custom(a), MeshSource::Custom(b)] = &*seats else { panic!("{seats:?}") };
    assert!(std::sync::Arc::ptr_eq(a, b), "both use one mesh");
    // They are still shared in files.
    let out = export(unlinked(&bus).scene(), None, Format::Usda, "out").unwrap();
    let text = String::from_utf8(out.files[0].1.clone()).unwrap();
    assert_eq!(text.matches("instanceable = true").count(), 2, "{text}");
    assert_eq!(text.matches("point3f[] points").count(), 1);
}

/// The scene without its ties to files.
fn unlinked(bus: &CommandBus) -> CommandBus {
    let mut new = CommandBus::default();
    run(&mut new, EngineCommand::LoadScene { scene: bus.document() });
    for r in bus.scene().records() {
        run(&mut new, EngineCommand::SetUsdPrim { id: r.id, usd: None });
    }
    let scene = new.document();
    assert!(scene.layers.is_empty(), "nothing needs them any more");
    let mut out = CommandBus::default();
    run(&mut out, EngineCommand::LoadScene { scene });
    out
}

#[test]
fn point_instancers_become_entities() {
    let text = layer(&format!(
        "def Xform \"Root\" {{\ndef PointInstancer \"Many\" {{\nrel prototypes = \
         [</Root/Many/P>]\nint[] protoIndices = [0, 0, 0]\npoint3f[] positions = [(1, 0, 0), (2, 0, \
         0), (3, 0, 0)]\nint64[] invisibleIds = [1]\ndef Mesh \"P\" {{\n{SQUARE}}}\n}}\n}}\n"
    ));
    let bus = quiet(&[("a.usda", &text)]);
    let all = bus.scene().records();
    let places: Vec<f32> = all
        .iter()
        .filter(|r| r.entity.mesh.is_some())
        .map(|r| bus.scene().world_transform(r.id).unwrap().translation.x)
        .collect();
    assert_eq!(places, [1.0, 3.0]);
}

#[test]
fn units_and_axes_are_converted() {
    let body = "def Xform \"Root\" {\ndouble3 xformOp:translate = (100, 200, 300)\nuniform token[] \
                xformOpOrder = [\"xformOp:translate\"]\n}\n";
    // Without anything written, a unit is a centimetre and Y is up.
    let bus = quiet(&[("a.usda", &format!("#usda 1.0\n{body}"))]);
    near(place(&bus, "Root"), [1.0, 2.0, 3.0]);
    let z_up = format!("#usda 1.0\n(\nupAxis = \"Z\"\nmetersPerUnit = 0.1\n)\n{body}");
    let bus = quiet(&[("a.usda", &z_up)]);
    near(place(&bus, "Root"), [10.0, 30.0, -20.0]);
}

#[test]
fn transforms_follow_their_order() {
    let text = layer(
        "def Xform \"Root\" {\ndouble3 xformOp:translate = (1, 0, 0)\nfloat3 xformOp:rotateXYZ = \
         (90, 0, 90)\nfloat3 xformOp:translate:pivot = (0, 0, 2)\nuniform token[] xformOpOrder = \
         [\"xformOp:translate\", \"xformOp:translate:pivot\", \"xformOp:rotateXYZ\", \
         \"!invert!xformOp:translate:pivot\"]\n}\n",
    );
    let bus = quiet(&[("a.usda", &text)]);
    let m = bus.scene().world_transform(id(&bus, "Root")).unwrap();
    // First X and then Z turns by 90 degrees: Y goes to Z, and X to Y.
    near(m.transform_vector3(Vec3::Y), Vec3::Z);
    near(m.transform_vector3(Vec3::X), Vec3::Y);
    near(m.transform_point3(Vec3::Z * 2.0), [1.0, 0.0, 2.0]);
}

/// A lamp with two sets of variants: its colour, and what stands below it.
fn lamp() -> String {
    layer(&format!(
        "def Xform \"Root\" (\nvariants = {{\nstring paint = \"red\"\nstring foot = \
         \"round\"\n}}\nprepend variantSets = [\"paint\", \"foot\"]\n) {{\ndef Mesh \"Shade\" \
         {{\n{SQUARE}}}\ndef Xform \"Cord\" {{}}\nvariantSet \"paint\" = {{\n\"red\" {{\nover \
         \"Shade\" {{\ncolor3f[] primvars:displayColor = [(1, 0, 0)]\n}}\n}}\n\"blue\" {{\nover \
         \"Shade\" {{\ncolor3f[] primvars:displayColor = [(0, 0, 1)]\n}}\n}}\n}}\nvariantSet \
         \"foot\" = {{\n\"round\" {{\ndef Xform \"Round\" {{}}\n}}\n\"square\" {{\ndef Mesh \
         \"Square\" {{\n{SQUARE}}}\n}}\n}}\n}}\n"
    ))
}

fn choose(bus: &mut CommandBus, set: &str, variant: &str) -> Vec<String> {
    let file = usd::file_of(bus.scene(), id(bus, "Shade")).unwrap();
    let new = usd::set_variant(bus.scene(), file, "/Root", set, variant).unwrap();
    run(bus, new.command);
    new.warnings
}

#[test]
fn variants_can_be_chosen_later() {
    let mut bus = quiet(&[("lamp.usda", &lamp())]);
    let file = id(&bus, "lamp");
    let sets = usd::variants(bus.scene(), file).unwrap();
    assert_eq!(sets.len(), 2);
    assert_eq!(
        (sets[0].name.as_str(), &*sets[0].options),
        ("paint", &["blue", "red"].map(String::from)[..])
    );
    assert_eq!(sets[0].selected.as_deref(), Some("red"));
    near(color(&bus, "Shade"), Vec3::X);
    let before = bus.document();
    let shade = id(&bus, "Shade");
    assert!(choose(&mut bus, "paint", "blue").is_empty());
    near(color(&bus, "Shade"), Vec3::Z);
    assert_eq!(id(&bus, "Shade"), shade, "entities keep their numbers");
    choose(&mut bus, "foot", "square");
    assert!(has(&bus, "Square") && !has(&bus, "Round"));
    near(color(&bus, "Shade"), Vec3::Z);
    let sets = usd::variants(bus.scene(), file).unwrap();
    assert_eq!(sets[0].selected.as_deref(), Some("blue"));
    run(&mut bus, EngineCommand::Undo);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document().entities, before.entities);
    let error = usd::set_variant(bus.scene(), file, "/Root", "paint", "pink").err().unwrap();
    assert!(error.to_string().contains("blue, red"), "{error}");
}

/// Edits of every kind: a moved, a renamed, a new, a painted and a deleted entity.
fn edit(bus: &mut CommandBus) {
    let shade = id(bus, "Shade");
    let moved = Transform::from_translation(Vec3::new(1.0, 2.0, 3.0))
        .with_rotation(Quat::from_rotation_y(0.5))
        .with_scale(Vec3::new(1.0, 2.0, 1.0));
    run(bus, EngineCommand::SetTransform { id: shade, transform: moved });
    let bulb = EntityDesc { light: Some(Light::POINT), ..EntityDesc::empty("Bulb") };
    spawn(bus, Some(shade), bulb.at(Transform::from_translation(Vec3::Y)));
    let id = id(bus, "Cord");
    run(bus, EngineCommand::Delete { id });
}

#[test]
fn variants_keep_what_was_edited() {
    let mut bus = quiet(&[("lamp.usda", &lamp())]);
    edit(&mut bus);
    let body = Body::default();
    let shade = id(&bus, "Shade");
    run(&mut bus, EngineCommand::SetBody { id: shade, body: Some(body) });
    let (moved, bulb) = (desc(&bus, "Shade").transform, id(&bus, "Bulb"));
    choose(&mut bus, "paint", "blue");
    choose(&mut bus, "foot", "square");
    near(color(&bus, "Shade"), Vec3::Z);
    let shade = desc(&bus, "Shade");
    assert_eq!((shade.transform, shade.body), (moved, Some(body)));
    assert_eq!(id(&bus, "Bulb"), bulb);
    assert_eq!(bus.scene().parent(bulb), Some(id(&bus, "Shade")));
    assert!(!has(&bus, "Cord"), "it was deleted");
    // A colour that somebody chose stays, whatever the variant says.
    let paint = Material { base_color: Vec3::Y, ..Material::default() };
    let id = id(&bus, "Shade");
    run(&mut bus, EngineCommand::SetMaterial { id, material: Some(paint) });
    choose(&mut bus, "paint", "red");
    near(color(&bus, "Shade"), Vec3::Y);
}

fn reopen(out: &Exported, format: Format) -> CommandBus {
    let mut new = CommandBus::default();
    let warnings = load(&mut new, format, out);
    assert!(warnings.is_empty(), "{warnings:?}");
    new
}

#[test]
fn edits_are_written_as_a_layer_over_the_old_ones() {
    let mut bus = quiet(&[("lamp.usda", &lamp())]);
    edit(&mut bus);
    let id = id(&bus, "Round");
    run(&mut bus, EngineCommand::Rename { id, name: "Big foot".into() });
    choose(&mut bus, "paint", "blue");
    for format in [Format::Usda, Format::Usdc, Format::Usdz] {
        let out = export(bus.scene(), None, format, "new").unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        if format == Format::Usda {
            let old = out.files.iter().find(|f| f.0 == "new_layers/lamp.usda").unwrap();
            assert_eq!(old.1, lamp().into_bytes(), "the old layer is as it was");
            let text = String::from_utf8(out.files[0].1.clone()).unwrap();
            assert!(!text.contains("points ="), "only edits are written: {text}");
        } else if format == Format::Usdz {
            assert_eq!(out.files.len(), 1);
        }
        let new = reopen(&out, format);
        assert_eq!(new.document().layers.len(), 1);
        near(color(&new, "Shade"), Vec3::Z);
        assert!(has(&new, "Big foot") && !has(&new, "Cord"));
        let (a, b) = (desc(&bus, "Shade").transform, desc(&new, "Shade").transform);
        near(a.translation, b.translation);
        near(a.scale, b.scale);
        assert!(a.rotation.angle_between(b.rotation) < 1e-3);
        near(place(&new, "Bulb"), place(&bus, "Bulb"));
        assert_eq!(desc(&new, "Bulb").light, desc(&bus, "Bulb").light);
        // The variants are still there.
        let sets = usd::variants(new.scene(), new.scene().roots()[0]).unwrap();
        assert_eq!(sets[0].options, ["blue", "red"]);
        assert_eq!(sets[0].selected.as_deref(), Some("blue"));
        let mut new = new;
        choose(&mut new, "paint", "red");
        near(color(&new, "Shade"), Vec3::X);
    }
}

#[test]
fn new_shapes_and_materials_are_written_over_instances() {
    let room = layer(
        "def Xform \"Root\" {\ndef \"A\" (\ninstanceable = true\nreferences = @chair.usda@\n) \
         {}\ndef \"B\" (\ninstanceable = true\nreferences = @chair.usda@\n) {}\n}\n",
    );
    let mut bus = quiet(&[("room.usda", &room), ("chair.usda", &chair())]);
    let seat = bus.scene().children(id(&bus, "B")).unwrap()[0];
    let cube = dcc::Shape::Cube { size: 1.0 }.build().unwrap();
    run(&mut bus, EngineCommand::SetMesh { id: seat, mesh: Some(cube.into()) });
    let paint = Material { base_color: Vec3::Y, ..Material::default() };
    run(&mut bus, EngineCommand::SetMaterial { id: seat, material: Some(paint) });
    let out = export(bus.scene(), None, Format::Usda, "new").unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let new = model(&reopen(&out, Format::Usda));
    let seats: Vec<_> = new.nodes.iter().filter(|n| n.mesh.is_some()).collect();
    let look = |i: usize| {
        let color = new.materials[seats[i].materials[0].unwrap()].values.base_color;
        (seats[i].mesh.as_ref().unwrap().sizes.len(), color)
    };
    assert_eq!((look(0), look(1)), ((1, Vec3::X), (6, Vec3::Y)));
}

#[test]
fn unchanged_files_need_no_edits_after_saving() {
    let bus = quiet(&[("lamp.usda", &lamp())]);
    let text = serde_json::to_string(&bus.document()).unwrap();
    let mut new = CommandBus::default();
    run(&mut new, EngineCommand::LoadScene { scene: serde_json::from_str(&text).unwrap() });
    let out = export(new.scene(), None, Format::Usda, "new").unwrap();
    let text = String::from_utf8(out.files[0].1.clone()).unwrap();
    assert!(!text.contains("over"), "{text}");
}

#[test]
fn skeletons_of_other_programs_move_meshes() {
    let one = "( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 0, 0, 1) )";
    let up = "( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 1, 0, 1) )";
    let text = format!(
        "#usda 1.0\n(\nmetersPerUnit = 1\ntimeCodesPerSecond = 10\nstartTimeCode = 5\nendTimeCode = \
         15\n)\ndef SkelRoot \"Root\" (prepend apiSchemas = [\"SkelBindingAPI\"]) {{\nrel \
         skel:skeleton = </Root/Skel>\nrel skel:animationSource = </Root/Wave>\ndef Skeleton \
         \"Skel\" {{\nuniform token[] joints = [\"Hip\", \"Hip/Knee\"]\nuniform matrix4d[] \
         bindTransforms = [{one}, {up}]\nuniform matrix4d[] restTransforms = [{one}, {up}]\n}}\ndef \
         SkelAnimation \"Wave\" {{\nuniform token[] joints = [\"Hip/Knee\"]\nfloat3[] translations = \
         [(0, 1, 0)]\nquatf[] rotations.timeSamples = {{\n5: [(1, 0, 0, 0)],\n15: [(0.70710678, 0, 0, \
         0.70710678)]\n}}\nhalf3[] scales = [(1, 1, 1)]\nuniform token[] blendShapes = \
         [\"wide\"]\nfloat[] blendShapeWeights.timeSamples = {{ 5: [0], 15: [1] }}\n}}\ndef Mesh \
         \"Body\" (prepend apiSchemas = [\"SkelBindingAPI\"]) {{\nint[] faceVertexCounts = \
         [4]\nint[] faceVertexIndices = [0, 1, 2, 3]\npoint3f[] points = [(0, 0, 0), (1, 0, 0), (1, \
         2, 0), (0, 2, 0)]\nint[] primvars:skel:jointIndices = [0, 0, 1, 1] (elementSize = \
         1\ninterpolation = \"vertex\")\nfloat[] primvars:skel:jointWeights = [1, 1, 1, 1] \
         (elementSize = 1\ninterpolation = \"vertex\")\nuniform token[] skel:blendShapes = \
         [\"wide\"]\nrel skel:blendShapeTargets = [</Root/Body/Wide>]\ndef BlendShape \"Wide\" \
         {{\nuniform vector3f[] offsets = [(3, 0, 0)]\nuniform int[] pointIndices = [1]\n}}\n}}\n}}\n"
    );
    let bus = quiet(&[("a.usda", &text)]);
    let check = |bus: &CommandBus| {
        let model = model(bus);
        assert_same_places(
            &points_at(&model, "Body", None),
            &[Vec3::ZERO, Vec3::X, Vec3::new(1.0, 2.0, 0.0), Vec3::Y * 2.0],
            "at rest",
        );
        // After a second, the upper half has turned by 90 degrees around the knee.
        assert_same_places(
            &points_at(&model, "Body", Some(("Wave", 1.0))),
            &[Vec3::ZERO, Vec3::X * 4.0, Vec3::new(-1.0, 2.0, 0.0), Vec3::new(-1.0, 1.0, 0.0)],
            "at the end",
        );
    };
    check(&bus);
    for format in [Format::Usda, Format::Usdc] {
        // Once over the old layers, and once as a new file.
        check(&reopen(&export(bus.scene(), None, format, "new").unwrap(), format));
        check(&reopen(&export(unlinked(&bus).scene(), None, format, "new").unwrap(), format));
    }
}

#[test]
fn moving_transforms_become_a_clip() {
    let text = format!(
        "#usda 1.0\n(\nmetersPerUnit = 1\ntimeCodesPerSecond = 24\n)\ndef Xform \"Root\" {{\ndouble3 \
         xformOp:translate.timeSamples = {{ 0: (0, 0, 0), 24: (4, 0, 0) }}\nfloat \
         xformOp:rotateZ.timeSamples = {{ 0: 0, 24: 360 }}\nuniform token[] xformOpOrder = \
         [\"xformOp:translate\", \"xformOp:rotateZ\"]\ndef Mesh \"Door\" {{\n{SQUARE}}}\n}}\n"
    );
    let bus = quiet(&[("a.usda", &text)]);
    let model = model(&bus);
    let half = points_at(&model, "Door", Some(("Timeline", 0.5)));
    let turned =
        [Vec3::new(2.0, 0.0, 0.0), Vec3::X, Vec3::new(1.0, -1.0, 0.0), Vec3::new(2.0, -1.0, 0.0)];
    assert_same_places(&half, &turned, "a full turn is not lost");
}

const MATERIALX: &str = r#"<?xml version="1.0"?>
<materialx version="1.38">
  <standard_surface name="SR_gold" type="surfaceshader">
    <input name="base" type="float" value="1" />
    <input name="base_color" type="color3" value="0.9, 0.6, 0.1" />
    <input name="metalness" type="float" value="1" />
    <input name="specular_roughness" type="float" value="0.25" />
  </standard_surface>
  <surfacematerial name="Gold" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_gold" />
  </surfacematerial>
</materialx>"#;

#[test]
fn materialx_documents_can_be_referenced() {
    let text = layer(&format!(
        "def Xform \"Root\" {{\ndef \"Looks\" (references = \
         @gold.mtlx@</MaterialX/Materials>) {{}}\ndef Mesh \"Ring\" (prepend apiSchemas = \
         [\"MaterialBindingAPI\"]) {{\n{SQUARE}rel material:binding = </Root/Looks/Gold>\n}}\n}}\n"
    ));
    let bus = quiet(&[("a.usda", &text), ("gold.mtlx", MATERIALX)]);
    let check = |bus: &CommandBus| {
        let m = desc(bus, "Ring").material.unwrap();
        near(m.base_color, [0.9, 0.6, 0.1]);
        assert_eq!((m.metallic, m.roughness), (1.0, 0.25));
    };
    check(&bus);
    check(&reopen(&export(bus.scene(), None, Format::Usdz, "new").unwrap(), Format::Usdz));
}

#[test]
fn materialx_networks_in_layers_are_translated() {
    let text = layer(&format!(
        "def Xform \"Root\" {{\ndef Mesh \"Ring\" {{\n{SQUARE}rel material:binding = \
         </Root/Looks/M>\n}}\ndef Scope \"Looks\" {{\ndef Material \"M\" {{\nfloat inputs:rough = \
         0.75\ntoken outputs:mtlx:surface.connect = </Root/Looks/M/S.outputs:out>\ndef Shader \"S\" \
         {{\nuniform token info:id = \"ND_open_pbr_surface_surfaceshader\"\ncolor3f \
         inputs:base_color.connect = </Root/Looks/M/G.outputs:color>\nfloat \
         inputs:specular_roughness.connect = </Root/Looks/M.inputs:rough>\nfloat \
         inputs:base_metalness = 0.5\ntoken outputs:out\n}}\ndef NodeGraph \"G\" {{\ncolor3f \
         outputs:color.connect = </Root/Looks/M/G/Mul.outputs:out>\ndef Shader \"Mul\" {{\nuniform \
         token info:id = \"ND_multiply_color3FA\"\ncolor3f inputs:in1 = (0.5, 1, 0.2)\nfloat \
         inputs:in2 = 0.5\ncolor3f outputs:out\n}}\n}}\n}}\n}}\n}}\n"
    ));
    let bus = quiet(&[("a.usda", &text)]);
    let m = desc(&bus, "Ring").material.unwrap();
    near(m.base_color, [0.25, 0.5, 0.1]);
    assert_eq!((m.metallic, m.roughness), (0.5, 0.75));
    // Our own files have both kinds of materials.
    let out = export(unlinked(&bus).scene(), None, Format::Usda, "new").unwrap();
    let text = String::from_utf8(out.files[0].1.clone()).unwrap();
    for part in ["UsdPreviewSurface", "ND_open_pbr_surface_surfaceshader", "outputs:mtlx:surface"] {
        assert!(text.contains(part), "{part} is missing in {text}");
    }
    // Without the preview, the MaterialX part says the same.
    let only = text.replace("token outputs:surface.connect", "token outputs:other.connect");
    let new = quiet(&[("a.usda", &only)]);
    let n = desc(&new, "Ring").material.unwrap();
    near(n.base_color, m.base_color);
    assert!((n.metallic - 0.5).abs() + (n.roughness - 0.75).abs() < 1e-5);
}

#[test]
fn parts_of_meshes_have_their_own_materials() {
    let text = layer(
        "def Xform \"Root\" {\ndef Mesh \"Two\" {\nint[] faceVertexCounts = [3, 3]\nint[] \
         faceVertexIndices = [0, 1, 2, 0, 2, 3]\npoint3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, \
         0), (0, 1, 0)]\nrel material:binding = </Root/M/Red>\ndef GeomSubset \"Corner\" {\nuniform \
         token elementType = \"face\"\nuniform token familyName = \"materialBind\"\nint[] indices = \
         [1]\nrel material:binding = </Root/M/Blue>\n}\n}\ndef Scope \"M\" {\ndef Material \"Red\" \
         {\ntoken outputs:surface.connect = </Root/M/Red/S.outputs:surface>\ndef Shader \"S\" \
         {\nuniform token info:id = \"UsdPreviewSurface\"\ncolor3f inputs:diffuseColor = (1, 0, \
         0)\ntoken outputs:surface\n}\n}\ndef Material \"Blue\" {\ntoken outputs:surface.connect = \
         </Root/M/Blue/S.outputs:surface>\ndef Shader \"S\" {\nuniform token info:id = \
         \"UsdPreviewSurface\"\ncolor3f inputs:diffuseColor = (0, 0, 1)\ntoken \
         outputs:surface\n}\n}\n}\n}\n",
    );
    let mut bus = quiet(&[("a.usda", &text)]);
    near(color(&bus, "Two part 1"), Vec3::X);
    near(color(&bus, "Two part 2"), Vec3::Z);
    let part = id(&bus, "Two part 2");
    let paint = Material { base_color: Vec3::Y, ..Material::default() };
    run(&mut bus, EngineCommand::SetMaterial { id: part, material: Some(paint) });
    let new = reopen(&export(bus.scene(), None, Format::Usda, "new").unwrap(), Format::Usda);
    near(color(&new, "Two part 1"), Vec3::X);
    near(color(&new, "Two part 2"), Vec3::Y);
}

#[test]
fn files_that_are_no_layers_are_refused() {
    let bus = CommandBus::default();
    for text in ["", "#usda 1.0", "PK\x03\x04", "PXR-USDC", "#usda 1.0\ndef {", "hello"] {
        assert!(try_open(&bus, &[("a.usda", text)]).is_err(), "{text:?}");
    }
    // Layers that need each other do not go on for ever.
    let a = layer("def Xform \"Root\" {\ndef \"A\" (references = @b.usda@) {}\n}\n");
    let b = layer("def Xform \"Root\" {\ndef \"B\" (references = @a.usda@) {}\n}\n");
    let _ = try_open(&bus, &[("a.usda", &a), ("b.usda", &b)]);
}

#[test]
fn scenes_keep_layers_only_while_they_are_used() {
    let mut bus = quiet(&[("lamp.usda", &lamp())]);
    let document = bus.document();
    assert_eq!((document.version, document.layers.len()), (8, 1));
    let root = bus.scene().roots()[0];
    run(&mut bus, EngineCommand::Delete { id: root });
    let document = bus.document();
    assert!(document.layers.is_empty() && document.version < 8);
    run(&mut bus, EngineCommand::Undo);
    let files: BTreeMap<_, _> = bus.document().layers[0].layers.files.clone();
    assert_eq!(&*files["lamp.usda"].0, lamp().as_bytes());
}

/// Files that the reference library, OpenUSD 26.11, wrote: instances, a payload, variants, many
/// copies of one mesh, basic shapes, a material, a lamp and a camera, in centimetres with Z up.
#[test]
fn files_of_the_reference_library_open() {
    let files =
        |path: &str| (path == "part.usdc").then(|| include_bytes!("data/part.usdc").to_vec());
    let all: [(&str, &[u8]); 2] = [
        ("all.usdc", include_bytes!("data/all.usdc")),
        ("all.usdz", include_bytes!("data/all.usdz")),
    ];
    for (name, data) in all {
        let mut bus = CommandBus::default();
        let source = Source { name, data, files: &files };
        let new = import(bus.scene(), Format::of_path(name).unwrap(), &source).unwrap();
        assert!(new.warnings.is_empty(), "{name}: {:?}", new.warnings);
        run(&mut bus, new.command);
        let bounds = bus.scene().bounds();
        // What the library itself measures, turned upright and in metres.
        let (low, high) = (Vec3::new(-0.2, -0.4, -15.2), Vec3::new(9.55, 0.4, 5.05));
        assert!(bounds.min.abs_diff_eq(low, 0.01), "{name}: {}", bounds.min);
        assert!(bounds.max.abs_diff_eq(high, 0.01), "{name}: {}", bounds.max);
        let model = model(&bus);
        let meshes = model.nodes.iter().filter(|n| n.mesh.is_some()).count();
        assert_eq!(meshes, 3 + 1 + 20 + 5, "{name}");
        assert!(model.materials.iter().any(|m| m.values.roughness == 0.25));
        assert!(model.nodes.iter().any(|n| n.light.is_some()));
        assert!(model.nodes.iter().any(|n| n.camera.is_some()));
    }
    let mut bus = CommandBus::default();
    let data = include_bytes!("data/skel.usdc");
    let source = Source { name: "skel.usdc", data, files: &aether_interchange::no_files };
    let new = import(bus.scene(), Format::Usdc, &source).unwrap();
    run(&mut bus, new.command);
    let model = model(&bus);
    assert_eq!(model.clips.len(), 1);
    // The leg hangs on the knee, which turns by 90 degrees within a second.
    let clip = model.clips[0].name.clone();
    let end = points_at(&model, "Leg", Some((&clip, 1.0)));
    let center = end.iter().sum::<Vec3>() / end.len() as f32;
    assert!(center.abs_diff_eq(Vec3::new(-0.5, 1.0, 0.0), 1e-3), "{center}");
}

/// Ten references to a prim with ten references, and so on.
#[test]
fn layers_that_grow_without_end_are_refused() {
    let mut text = String::from("#usda 1.0\n(\n    defaultPrim = \"L0\"\n)\n");
    for level in 0..12 {
        let kind = if level == 0 { "def" } else { "class" };
        text += &format!("{kind} Xform \"L{level}\"\n{{\n");
        for i in 0..10 {
            let next = level + 1;
            text += &format!(
                "    def \"C{i}\" (\n        references = </L{next}>\n    )\n    {{\n    }}\n"
            );
        }
        text += "}\n";
    }
    text += "class Cube \"L12\"\n{\n}\n";
    let start = std::time::Instant::now();
    let source =
        Source { name: "a.usda", data: text.as_bytes(), files: &aether_interchange::no_files };
    let read = import(CommandBus::default().scene(), Format::Usda, &source);
    assert!(read.is_err());
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}
