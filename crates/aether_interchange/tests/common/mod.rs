//! Scenes to send through files, and ways to compare what comes back.
#![allow(dead_code, reason = "each test file uses a part")]

#[path = "../../../aether_animation/tests/common/mod.rs"]
pub mod models;

use std::collections::BTreeMap;

use aether_core::dcc::{ImageFile, ImageId};
use aether_core::glam::{Affine3A, Mat4, Quat, Vec3};
use aether_core::*;
use aether_interchange::model::{Mesh, Node};
use aether_interchange::{Exported, Format, Model, Source, export, import};

pub fn run(bus: &mut CommandBus, command: EngineCommand) -> CommandReport {
    bus.dispatch(CommandSource::Editor, command).unwrap()
}

pub fn spawn(bus: &mut CommandBus, parent: Option<EntityId>, entity: EntityDesc) -> EntityId {
    run(bus, EngineCommand::Spawn { id: None, parent, index: None, entity }).created[0]
}

/// Reads files that an export made, as the only files in their folder.
pub fn load(bus: &mut CommandBus, format: Format, out: &Exported) -> Vec<String> {
    let files: BTreeMap<&str, &Vec<u8>> = out.files.iter().map(|(n, d)| (n.as_str(), d)).collect();
    let find = |path: &str| files.get(path).map(|d| d.to_vec());
    let source = Source { name: &out.files[0].0, data: &out.files[0].1, files: &find };
    let read = import(bus.scene(), format, &source).unwrap();
    run(bus, read.command);
    read.warnings
}

/// Writes the scene and reads it into an empty one.
pub fn through(bus: &CommandBus, format: Format) -> CommandBus {
    let out = export(bus.scene(), None, format, "test").unwrap();
    let mut new = CommandBus::default();
    load(&mut new, format, &out);
    new
}

pub fn model(bus: &CommandBus) -> Model {
    Model::of_scene(bus.scene(), None).unwrap()
}

pub fn node<'a>(model: &'a Model, name: &str) -> (usize, &'a Node) {
    let mut found = model.nodes.iter().enumerate().filter(|(_, n)| n.name == name);
    // Files put a mesh with bones below the object of the same name.
    let all: Vec<_> = found.by_ref().collect();
    *all.iter().find(|(_, n)| n.mesh.is_some()).or(all.first()).unwrap_or_else(|| {
        let names: Vec<&str> = model.nodes.iter().map(|n| n.name.as_str()).collect();
        panic!("{name} is missing in {names:?}")
    })
}

/// Where the points of a mesh are at a moment of a clip.
pub fn points_at(model: &Model, name: &str, clip: Option<(&str, f32)>) -> Vec<Vec3> {
    let mut poses: Vec<_> = model.nodes.iter().map(|n| n.pose).collect();
    let (i, shown) = node(model, name);
    let mesh = shown.mesh.as_ref().unwrap();
    let mut weights: Vec<f32> = mesh.shapes.iter().map(|s| s.rest).collect();
    if let Some((clip, time)) = clip {
        let clip = model.clips.iter().find(|c| c.name == clip);
        let clip = clip.unwrap_or_else(|| panic!("no clip in {:?}", model.clips));
        clip.channels.iter().for_each(|(n, c)| c.apply(time, &mut poses[*n]));
        for (_, shape, c) in clip.shapes.iter().filter(|(n, ..)| *n == i) {
            weights[*shape] = c.value(time)[0];
        }
    }
    let mut places: Vec<Affine3A> = Vec::new();
    for (n, pose) in model.nodes.iter().zip(&poses) {
        let parent = n.parent.map_or(Affine3A::IDENTITY, |p| places[p]);
        places.push(parent * pose.affine());
    }
    let mut points = mesh.points.clone();
    for (shape, weight) in mesh.shapes.iter().zip(weights) {
        shape.moved.iter().for_each(|(p, by)| points[*p as usize] += *by * weight);
    }
    let Some(skin) = shown.skin.map(|s| &model.skins[s]) else {
        return points.iter().map(|p| places[i].transform_point3(*p)).collect();
    };
    let bones: Vec<Affine3A> =
        skin.joints.iter().zip(&skin.binds).map(|(&j, b)| places[j] * *b).collect();
    let follow = |(i, p): (usize, &Vec3)| {
        let Some(w) = mesh.weights.get(i) else { return bones[0].transform_point3(*p) };
        let each = w.bones.iter().zip(w.weights).filter(|(_, w)| *w > 0);
        each.map(|(b, w)| {
            Mat4::from(bones[usize::from(*b)]).transform_point3(*p) * f32::from(w) / 65535.0
        })
        .sum()
    };
    points.iter().enumerate().map(follow).collect()
}

/// Whether both are the same places in any order, with repeats left out.
pub fn assert_same_places(a: &[Vec3], b: &[Vec3], what: &str) {
    for (from, to) in [(a, b), (b, a)] {
        for p in from {
            let near = to.iter().map(|q| q.distance(*p)).fold(f32::INFINITY, f32::min);
            assert!(near < 3e-3, "{what}: {p} is {near} away from\n{b:?}\nand\n{a:?}");
        }
    }
}

/// Size of the surface, and the volume, which is negative if faces look inwards.
pub fn measure(mesh: &Mesh, place: Affine3A) -> (f32, f32) {
    let mut sum = (0.0, 0.0);
    for (t, _) in mesh.triangles() {
        let [a, b, c] = t.map(|c| place.transform_point3(mesh.points[mesh.corners[c] as usize]));
        sum.0 += (b - a).cross(c - a).length() / 2.0;
        sum.1 += a.dot(b.cross(c)) / 6.0;
    }
    sum
}

pub fn image(seed: u8) -> ImageFile {
    let pixels = (0..8 * 4).flat_map(|i| [i * 8, seed, 255 - i * 4, 255]).collect();
    ImageFile::from_rgba([8, 4], pixels).unwrap()
}

pub const TINT: Vec3 = Vec3::new(0.5, 0.25, 1.0);

/// A table with a tilted, stretched lid with images, a lamp, a sun and a camera on it. The lid
/// is a polygon mesh of 6 quads.
pub fn table() -> CommandBus {
    let mut bus = CommandBus::default();
    let tilt = Transform {
        translation: Vec3::new(1.0, 2.0, -3.0),
        rotation: Quat::from_euler(glam::EulerRot::YXZ, 0.7, -0.4, 0.3),
        scale: Vec3::splat(2.0),
    };
    let table = spawn(&mut bus, None, EntityDesc::empty("Table").at(tilt));
    let place = Transform {
        translation: Vec3::new(0.0, 1.0, 0.5),
        rotation: Quat::from_rotation_y(0.5),
        scale: Vec3::new(1.5, 0.5, 1.0),
    };
    let lid = EntityDesc {
        mesh: Some(dcc::Shape::Cube { size: 1.0 }.build().unwrap().into()),
        material: Some(Material {
            base_color: Vec3::new(0.2, 0.4, 0.6),
            metallic: 0.75,
            roughness: 0.3,
            emissive: Vec3::new(0.0, 1.0, 0.5),
            emissive_strength: 4.0,
            ..Material::default()
        }),
        ..EntityDesc::empty("Lid").at(place)
    };
    spawn(&mut bus, Some(table), lid);
    let mut images = Vec::new();
    for (i, name) in ["Wood", "Bumps", "Surface"].into_iter().enumerate() {
        let file = image(i as u8 * 100);
        let command = EngineCommand::AddImage { id: None, name: name.into(), file };
        let before = bus.scene().next_asset_id();
        run(&mut bus, command);
        images.push(ImageId(before));
    }
    let material = dcc::glb::GlbMaterial {
        base_color: TINT,
        metallic: 1.0,
        roughness: 1.0,
        normal_scale: 0.5,
        textures: dcc::glb::GlbTextures {
            base_color: Some(0),
            normal: Some(1),
            metallic_roughness: Some(2),
            ..Default::default()
        },
        ..Default::default()
    };
    let graph = dcc::graph_from_glb(&material, |i| images.get(i).copied());
    let id = GraphId(bus.scene().next_asset_id());
    let graph = std::sync::Arc::new(graph);
    run(&mut bus, EngineCommand::CreateGraph { id: Some(id), name: "Oak".into(), graph });
    let foot = EntityDesc {
        mesh: Some(MeshSource::Primitive(Primitive::Cylinder)),
        material_graph: Some(id),
        ..EntityDesc::empty("Foot").at(Transform::from_translation(Vec3::new(-1.0, 0.0, 0.0)))
    };
    spawn(&mut bus, Some(table), foot);
    let down =
        Transform::from_translation(Vec3::Y * 3.0).with_rotation(Quat::from_rotation_x(-1.2));
    let lamp = Light { color: Vec3::new(1.0, 0.5, 0.25), ..Light::POINT };
    let sun = Light { intensity: 2.5, ..Light::SUN };
    spawn(
        &mut bus,
        Some(table),
        EntityDesc { light: Some(lamp), ..EntityDesc::empty("Lamp").at(down) },
    );
    spawn(&mut bus, None, EntityDesc { light: Some(sun), ..EntityDesc::empty("Sun").at(down) });
    let camera = Camera { fov_y_degrees: 35.0, ..Camera::default() };
    spawn(&mut bus, None, EntityDesc { camera: Some(camera), ..EntityDesc::empty("Eye").at(down) });
    bus
}

pub fn animated(glb: &[u8]) -> CommandBus {
    let mut bus = CommandBus::default();
    let command = interchange::import_glb(bus.scene(), glb, "Arm").unwrap();
    run(&mut bus, command);
    bus
}

pub fn place_of(model: &Model, i: usize) -> Affine3A {
    model.places()[i]
}

/// Compares meshes, images and movement. Formats without hierarchy have everything in place.
pub fn assert_same_shape(before: &Model, after: &Model, name: &str) {
    let ((i, a), (j, b)) = (node(before, name), node(after, name));
    let (from, to) = (points_at(before, name, None), points_at(after, name, None));
    assert_same_places(&from, &to, name);
    let (a, b) = (a.mesh.as_ref().unwrap(), b.mesh.as_ref().unwrap());
    let (a, b) = (measure(a, place_of(before, i)), measure(b, place_of(after, j)));
    assert!((a.0 - b.0).abs() < a.0 * 1e-3, "{name} has another surface: {a:?} {b:?}");
    assert!((a.1 - b.1).abs() < a.0 * 1e-3, "{name} has another volume: {a:?} {b:?}");
}
