use aether_core::dcc::sculpt::{Brush, BrushKind, BrushPath};
use aether_core::dcc::{Combine, DccOp, DeleteWhat, SelectAction, SelectMode, Shape};
use aether_core::glam::{Quat, Vec3};
use aether_core::picking::{Ray, pick};
use std::sync::Arc;

use aether_core::dcc::ImageFile;
use aether_core::dcc::material_graph::*;
use aether_core::*;

const SRC: CommandSource = CommandSource::Editor;

fn run(bus: &mut CommandBus, command: EngineCommand) -> Vec<EntityId> {
    bus.dispatch(SRC, command).expect("command succeeds").created
}

fn spawn(bus: &mut CommandBus, parent: Option<EntityId>, at: Vec3) -> EntityId {
    let entity =
        EntityDesc::mesh(Primitive::Cube, Material::default()).at(Transform::from_translation(at));
    run(bus, EngineCommand::Spawn { id: None, parent, index: None, entity })[0]
}

fn doc(bus: &CommandBus) -> SceneDocument {
    SceneDocument::capture(bus.scene())
}

/// Small deterministic generator, so failures reproduce from the seed.
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
    fn unit(&mut self) -> f32 {
        self.below(10_001) as f32 / 10_000.0
    }
    fn vec(&mut self) -> Vec3 {
        Vec3::new(self.unit(), self.unit(), self.unit())
    }
}

fn random_command(rng: &mut Rng, scene: &Scene, depth: u32) -> EngineCommand {
    let ids: Vec<_> = scene.records().iter().map(|r| r.id).collect();
    if ids.is_empty() || rng.below(4) == 0 {
        let parent = (!ids.is_empty() && rng.below(2) == 0).then(|| ids[rng.below(ids.len())]);
        let entity = EntityDesc::mesh(Primitive::ALL[rng.below(7)], Material::default())
            .at(Transform::from_translation(rng.vec()));
        return EngineCommand::Spawn { id: None, parent, index: None, entity };
    }
    let id = ids[rng.below(ids.len())];
    match rng.below(if depth == 0 { 20 } else { 19 }) {
        0 => EngineCommand::Delete { id },
        1 => EngineCommand::Rename { id, name: format!("n{}", rng.below(100)) },
        2 | 3 => EngineCommand::Reparent {
            id,
            parent: (rng.below(3) > 0).then(|| ids[rng.below(ids.len())]),
            index: (rng.below(2) == 0).then(|| rng.below(3)),
            keep_world_transform: rng.below(2) == 0,
        },
        4 => EngineCommand::SetTransform {
            id,
            transform: Transform {
                translation: rng.vec() * 10.0,
                rotation: Quat::from_rotation_y(rng.unit() * 6.0),
                scale: rng.vec() + 0.1,
            },
        },
        5 => EngineCommand::SetVisible { id, visible: rng.below(2) == 0 },
        6 => EngineCommand::SetMaterial {
            id,
            material: (rng.below(3) > 0)
                .then(|| Material { base_color: rng.vec(), ..Material::default() }),
        },
        7 => EngineCommand::SetLight { id, light: (rng.below(3) > 0).then_some(Light::POINT) },
        8 => EngineCommand::SetCamera { id, camera: Some(Camera::default()) },
        9 => EngineCommand::SetEnvironment {
            environment: Environment { zenith: rng.vec(), ..Environment::default() },
        },
        10..=13 => random_edit(rng, id),
        14..=18 => random_material_edit(rng, scene, id),
        _ => EngineCommand::Batch {
            label: "batch".into(),
            commands: (0..1 + rng.below(5)).map(|_| random_command(rng, scene, 1)).collect(),
        },
    }
}

/// Changes graphs and images, sometimes in ways that must be refused.
fn random_material_edit(rng: &mut Rng, scene: &Scene, id: EntityId) -> EngineCommand {
    let graphs: Vec<_> = scene.graphs().map(|(id, _)| id).collect();
    let images: Vec<_> = scene.images().map(|(id, _)| id).collect();
    if graphs.is_empty() || rng.below(8) == 0 {
        let graph = Arc::default();
        return EngineCommand::CreateGraph { id: None, name: "graph".into(), graph };
    }
    let graph = graphs[rng.below(graphs.len())];
    let node = |rng: &mut Rng| NodeId(1 + rng.below(6) as u32);
    let edit = match rng.below(12) {
        0 => return EngineCommand::DeleteGraph { id: graph },
        1 | 2 => {
            return EngineCommand::AssignGraph { id, graph: (rng.below(3) > 0).then_some(graph) };
        }
        3 => {
            let file = ImageFile::from_rgba([1, 1], vec![rng.below(256) as u8; 4]).unwrap();
            return EngineCommand::AddImage { id: None, name: "image".into(), file };
        }
        4 if !images.is_empty() => return EngineCommand::RemoveImage { id: images[0] },
        5 if !images.is_empty() => {
            let image = Some(images[rng.below(images.len())]);
            let kind = NodeKind::ImageTexture { image, color_space: ColorSpace::Srgb };
            GraphEdit::AddNode { id: None, node: Node::new(kind) }
        }
        6 => GraphEdit::RemoveNode { id: node(rng) },
        7 | 8 => {
            let names = ["value", "color", "a", "factor", "roughness", "base_color"];
            GraphEdit::Connect {
                from: SocketId::new(node(rng), names[rng.below(2)]),
                to: SocketId::new(node(rng), names[2 + rng.below(4)]),
            }
        }
        9 => GraphEdit::SetValue {
            input: SocketId::new(node(rng), "roughness"),
            value: SocketValue::Float(rng.unit()),
        },
        _ => {
            let kinds = NodeKind::all();
            GraphEdit::AddNode { id: None, node: Node::new(kinds[rng.below(13)].clone()) }
        }
    };
    EngineCommand::EditGraph { id: graph, edits: vec![edit] }
}

fn random_edit(rng: &mut Rng, id: EntityId) -> EngineCommand {
    let combine = Combine::Replace;
    let modes = [SelectMode::Vertex, SelectMode::Edge, SelectMode::Face];
    let op = match rng.below(12) {
        0 => DccOp::Select(SelectAction::All),
        1 => DccOp::Select(SelectAction::Mode { mode: modes[rng.below(3)] }),
        2 | 3 => DccOp::Select(SelectAction::Normal {
            direction: rng.vec() + 0.01,
            max_angle_degrees: 50.0,
            combine,
        }),
        4 => DccOp::Transform {
            translation: rng.vec(),
            rotation: Quat::from_rotation_x(rng.unit()),
            scale: Vec3::ONE,
            pivot: None,
        },
        5 => DccOp::Inset { thickness: 0.05, depth: 0.0, individual: true },
        6 => DccOp::Delete { what: DeleteWhat::Faces },
        7 => DccOp::FlipNormals,
        8 => DccOp::VoxelRemesh { voxel_size: 0.2 },
        9 => {
            let kind = BrushKind::ALL[rng.below(6)];
            let brush = Brush { kind, radius: 0.6, symmetry: [true; 3], ..Brush::default() };
            DccOp::Sculpt(BrushPath { brush, points: vec![rng.vec() * 0.5, rng.vec() * 0.5] })
        }
        _ => DccOp::Extrude { distance: rng.unit(), offset: Vec3::ZERO, individual: false },
    };
    EngineCommand::Dcc(DccCommand { id, op })
}

#[test]
fn random_sequences_undo_and_redo_exactly() {
    for seed in 1..=200u64 {
        let mut rng = Rng(seed * 0x9E37_79B9);
        let mut bus = CommandBus::default();
        let mut states = vec![doc(&bus)];
        for _ in 0..60 {
            let command = random_command(&mut rng, bus.scene(), 0);
            let before = doc(&bus);
            if bus.dispatch(SRC, command).is_ok() {
                states.push(doc(&bus));
            } else {
                // Failed commands, including half-applied batches, must change nothing.
                assert_eq!(doc(&bus), before, "seed {seed}");
            }
        }
        assert_eq!(bus.undo_depth(), states.len() - 1);
        for expected in states.iter().rev().skip(1) {
            run(&mut bus, EngineCommand::Undo);
            assert_eq!(&doc(&bus), expected, "undo, seed {seed}");
        }
        for expected in &states[1..] {
            run(&mut bus, EngineCommand::Redo);
            assert_eq!(&doc(&bus), expected, "redo, seed {seed}");
        }
    }
}

#[test]
fn random_scenes_survive_save_and_load() {
    for seed in 1..=50u64 {
        let mut rng = Rng(seed * 0x1234_5677);
        let mut bus = CommandBus::default();
        for _ in 0..60 {
            let command = random_command(&mut rng, bus.scene(), 0);
            let _ = bus.dispatch(SRC, command);
        }
        let saved = doc(&bus);
        let loaded = SceneDocument::from_json(&saved.to_json().unwrap()).unwrap();
        assert_eq!(saved, loaded);
        let mut other = CommandBus::default();
        run(&mut other, EngineCommand::LoadScene { scene: loaded });
        assert_eq!(doc(&other), saved);
        // New IDs must not collide with loaded ones.
        let id = spawn(&mut other, None, Vec3::ZERO);
        assert!(!saved.entities.iter().any(|e| e.id == id));
    }
}

#[test]
fn drags_merge_into_one_step_per_gesture() {
    let mut bus = CommandBus::default();
    let id = spawn(&mut bus, None, Vec3::ZERO);
    let drag = |bus: &mut CommandBus, x: f32, gesture| {
        let transform = Transform::from_translation(Vec3::X * x);
        bus.dispatch_gesture(SRC, EngineCommand::SetTransform { id, transform }, Some(gesture))
            .unwrap();
    };
    (1..=10).for_each(|x| drag(&mut bus, x as f32, 1));
    (11..=20).for_each(|x| drag(&mut bus, x as f32, 2));
    assert_eq!(bus.undo_depth(), 3);
    assert_eq!(bus.log().back().unwrap().count, 10);
    let x = |bus: &CommandBus| bus.scene().transform(id).unwrap().translation.x;
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(x(&bus), 10.0);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(x(&bus), 0.0);
    run(&mut bus, EngineCommand::Redo);
    assert_eq!(x(&bus), 10.0);
}

#[test]
fn world_transforms_and_visibility_follow_the_hierarchy() {
    let mut bus = CommandBus::default();
    let parent = spawn(&mut bus, None, Vec3::new(5.0, 0.0, 0.0));
    let child = spawn(&mut bus, Some(parent), Vec3::new(0.0, 0.0, 2.0));
    let transform = Transform::from_translation(Vec3::new(5.0, 0.0, 0.0))
        .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))
        .with_scale(Vec3::splat(2.0));
    run(&mut bus, EngineCommand::SetTransform { id: parent, transform });
    let position =
        |bus: &CommandBus| Vec3::from(bus.scene().world_transform(child).unwrap().translation);
    assert!(position(&bus).abs_diff_eq(Vec3::new(9.0, 0.0, 0.0), 1e-5));

    run(
        &mut bus,
        EngineCommand::Reparent {
            id: child,
            parent: None,
            index: Some(0),
            keep_world_transform: true,
        },
    );
    assert!(position(&bus).abs_diff_eq(Vec3::new(9.0, 0.0, 0.0), 1e-5));
    assert_eq!(bus.scene().roots(), [child, parent]);
    run(&mut bus, EngineCommand::Undo);

    run(&mut bus, EngineCommand::SetVisible { id: parent, visible: false });
    let mut visible = 0;
    bus.scene().for_each_mesh(|_| visible += 1);
    assert_eq!(visible, 0);
}

#[test]
fn invalid_edits_are_rejected() {
    let mut bus = CommandBus::default();
    let a = spawn(&mut bus, None, Vec3::ZERO);
    let b = spawn(&mut bus, Some(a), Vec3::ZERO);
    let before = doc(&bus);
    let bad = [
        EngineCommand::Reparent {
            id: a,
            parent: Some(b),
            index: None,
            keep_world_transform: false,
        },
        EngineCommand::Delete { id: EntityId(99) },
        EngineCommand::Rename { id: a, name: "  ".into() },
        EngineCommand::SetTransform { id: a, transform: Transform::from_translation(Vec3::NAN) },
        EngineCommand::SetMaterial {
            id: a,
            material: Some(Material { roughness: 2.0, ..Material::default() }),
        },
        EngineCommand::Spawn {
            id: Some(EntityId(u64::MAX)),
            parent: None,
            index: None,
            entity: EntityDesc::empty("x"),
        },
        EngineCommand::Batch { label: "x".into(), commands: vec![EngineCommand::Undo] },
    ];
    for command in bad {
        assert!(bus.dispatch(SRC, command.clone()).is_err(), "{command:?}");
        assert_eq!(doc(&bus), before);
        assert!(bus.log().back().unwrap().is_error);
    }
}

#[test]
fn dirty_flag_tracks_the_saved_state() {
    let mut bus = CommandBus::default().with_history_limit(2);
    assert!(!bus.is_dirty());
    spawn(&mut bus, None, Vec3::ZERO);
    assert!(bus.is_dirty());
    bus.mark_saved();
    spawn(&mut bus, None, Vec3::ZERO);
    assert!(bus.is_dirty());
    run(&mut bus, EngineCommand::Undo);
    assert!(!bus.is_dirty());
    // A different edit from the saved point is not the saved state.
    spawn(&mut bus, None, Vec3::ONE);
    assert!(bus.is_dirty());
    for _ in 0..5 {
        spawn(&mut bus, None, Vec3::ZERO);
    }
    assert_eq!(bus.undo_depth(), 2);
    run(&mut bus, EngineCommand::Undo);
    run(&mut bus, EngineCommand::Undo);
    assert!(bus.is_dirty());
}

#[test]
fn play_mode_restores_scene_and_history() {
    let mut bus = CommandBus::default();
    spawn(&mut bus, None, Vec3::ZERO);
    bus.mark_saved();
    let before = doc(&bus);
    bus.begin_play();
    spawn(&mut bus, None, Vec3::ONE);
    assert!(!bus.is_dirty());
    assert_eq!(bus.document(), before);
    assert!(
        bus.dispatch(SRC, EngineCommand::LoadScene { scene: SceneDocument::empty("x") }).is_err()
    );
    run(&mut bus, EngineCommand::Undo);
    assert!(bus.dispatch(SRC, EngineCommand::Undo).is_err(), "cannot undo past play start");
    spawn(&mut bus, None, Vec3::ONE);
    bus.end_play().unwrap();
    assert_eq!(doc(&bus), before);
    assert_eq!(bus.undo_depth(), 1);
    assert!(!bus.is_dirty());
}

#[test]
fn documents_reject_bad_input() {
    assert!(matches!(
        SceneDocument::from_json(r#"{"version":99,"future":true}"#),
        Err(DocumentError::Version { found: 99, .. })
    ));
    assert!(SceneDocument::from_json("not json").is_err());
    let mut document = SceneDocument::empty("x");
    document.entities.push(EntityRecord {
        id: EntityId(1),
        parent: Some(EntityId(7)),
        index: 0,
        entity: EntityDesc::empty("orphan"),
    });
    assert!(document.build().is_err());
}

#[test]
fn commands_have_a_friendly_json_form() {
    let json = r#"{"type":"spawn","entity":{"name":"Lamp","transform":{"translation":[1,2,3]},
        "light":{"kind":{"type":"point","range":5},"color":[1,1,1],"intensity":10}}}"#;
    let command: EngineCommand = serde_json::from_str(json).unwrap();
    let mut bus = CommandBus::default();
    let id = run(&mut bus, command)[0];
    assert_eq!(bus.scene().transform(id).unwrap().translation, Vec3::new(1.0, 2.0, 3.0));
    assert!(bus.scene().is_visible(id));
    assert!(serde_json::from_str::<EngineCommand>(r#"{"type":"delete","id":1,"x":2}"#).is_err());
}

#[test]
fn meshes_are_closed_and_wind_outwards() {
    for primitive in Primitive::ALL {
        let mesh = aether_core::mesh::primitive_mesh(primitive);
        for [a, b, c] in mesh.triangle_indices() {
            let p = &mesh.positions;
            let face = (p[b] - p[a]).cross(p[c] - p[a]);
            assert!(face.length() > 1e-9, "{primitive:?} has a degenerate triangle");
            for v in [a, b, c] {
                assert!(face.dot(mesh.normals[v]) > 0.0, "{primitive:?} winds inwards");
            }
        }
        let bounds = aether_core::mesh::primitive_bounds(primitive);
        assert!(bounds.max.max_element() <= 0.5001 && bounds.min.min_element() >= -0.5001);
    }
}

#[test]
fn picking_returns_the_nearest_visible_mesh() {
    let mut bus = CommandBus::default();
    let near = spawn(&mut bus, None, Vec3::new(0.0, 0.0, 0.0));
    let far = spawn(&mut bus, None, Vec3::new(0.0, 0.0, -5.0));
    let transform = Transform::from_translation(Vec3::ZERO).with_scale(Vec3::splat(3.0));
    run(&mut bus, EngineCommand::SetTransform { id: near, transform });
    let ray = Ray { origin: Vec3::new(0.0, 0.0, 10.0), direction: Vec3::NEG_Z };
    let (hit, t) = pick(bus.scene(), &ray).unwrap();
    assert_eq!(hit, near);
    assert!((t - 8.5).abs() < 1e-4);
    run(&mut bus, EngineCommand::SetVisible { id: near, visible: false });
    assert_eq!(pick(bus.scene(), &ray).unwrap().0, far);
    let miss = Ray { origin: Vec3::new(9.0, 0.0, 10.0), direction: Vec3::NEG_Z };
    assert!(pick(bus.scene(), &miss).is_none());
}

#[test]
fn duplicate_copies_the_subtree_beside_the_original() {
    let mut bus = CommandBus::default();
    let root = spawn(&mut bus, None, Vec3::ZERO);
    let a = spawn(&mut bus, Some(root), Vec3::X);
    let b = spawn(&mut bus, Some(root), Vec3::Y);
    let leaf = spawn(&mut bus, Some(a), Vec3::Z);
    let before = doc(&bus);
    let command = EngineCommand::duplicate(bus.scene(), a).unwrap();
    let created = run(&mut bus, command);
    assert_eq!(created.len(), 2);
    assert_eq!(*bus.scene().children(root).unwrap(), [a, created[0], b]);
    assert_eq!(*bus.scene().children(created[0]).unwrap(), [created[1]]);
    assert_eq!(bus.scene().transform(created[1]), bus.scene().transform(leaf));
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(doc(&bus), before);
}

#[test]
fn edits_during_a_save_stay_unsaved() {
    let mut bus = CommandBus::default();
    spawn(&mut bus, None, Vec3::ZERO);
    let point = bus.save_point();
    spawn(&mut bus, None, Vec3::ZERO);
    bus.mark_saved_at(point);
    assert!(bus.is_dirty());
    run(&mut bus, EngineCommand::Undo);
    assert!(!bus.is_dirty());
}

fn edit(bus: &mut CommandBus, id: EntityId, op: DccOp) {
    run(bus, EngineCommand::Dcc(DccCommand { id, op }));
}

fn create(bus: &mut CommandBus, shape: Shape) -> EntityId {
    let command = CreateMesh {
        id: None,
        parent: None,
        name: None,
        shape,
        transform: Transform::IDENTITY,
        material: Material::default(),
    };
    run(bus, EngineCommand::CreateMesh(command))[0]
}

fn select_top(bus: &mut CommandBus, id: EntityId) {
    edit(bus, id, DccOp::Select(SelectAction::Mode { mode: SelectMode::Face }));
    let direction = Vec3::Y;
    let action =
        SelectAction::Normal { direction, max_angle_degrees: 1.0, combine: Combine::Replace };
    edit(bus, id, DccOp::Select(action));
}

#[test]
fn modeling_turns_a_primitive_into_its_own_mesh() {
    let mut bus = CommandBus::default();
    let id = spawn(&mut bus, None, Vec3::ZERO);
    let before = doc(&bus);
    select_top(&mut bus, id);
    edit(&mut bus, id, DccOp::Extrude { distance: 1.0, offset: Vec3::ZERO, individual: false });
    assert_eq!(bus.scene().editable_mesh(id).unwrap().face_count(), 10);
    assert_eq!(bus.scene().mesh_bounds(id).unwrap().max.y, 1.5);
    // Picking sees the new shape.
    let ray = Ray { origin: Vec3::new(0.0, 1.2, 10.0), direction: Vec3::NEG_Z };
    assert_eq!(pick(bus.scene(), &ray).unwrap().0, id);
    for _ in 0..3 {
        run(&mut bus, EngineCommand::Undo);
    }
    assert_eq!(doc(&bus), before);
    assert!(pick(bus.scene(), &ray).is_none());

    let light = run(&mut bus, EngineCommand::spawn(EntityDesc::light("l", Light::POINT)))[0];
    for id in [light, EntityId(99)] {
        let command = DccCommand { id, op: DccOp::FlipNormals };
        assert!(bus.dispatch(SRC, EngineCommand::Dcc(command)).is_err());
    }
}

#[test]
fn dragging_an_operator_reruns_it() {
    let mut bus = CommandBus::default();
    let id = create(&mut bus, Shape::CUBE);
    select_top(&mut bus, id);
    let (before, depth) = (doc(&bus), bus.undo_depth());
    let drag = |bus: &mut CommandBus, distance, gesture| {
        let op = DccOp::Extrude { distance, offset: Vec3::ZERO, individual: false };
        bus.dispatch_gesture(SRC, EngineCommand::Dcc(DccCommand { id, op }), Some(gesture))
    };
    for i in 1..=10 {
        drag(&mut bus, i as f32 * 0.1, 1).unwrap();
    }
    // One extrusion of the last distance, not ten on top of each other.
    assert_eq!(bus.undo_depth(), depth + 1);
    assert_eq!(bus.scene().editable_mesh(id).unwrap().face_count(), 10);
    assert_eq!(bus.scene().mesh_bounds(id).unwrap().max.y, 1.5);
    let dragged = doc(&bus);
    assert!(drag(&mut bus, f32::NAN, 1).is_err());
    assert_eq!(doc(&bus), dragged, "a failed step keeps the last good one");
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(doc(&bus), before);
    run(&mut bus, EngineCommand::Redo);
    assert_eq!(doc(&bus), dragged);

    drag(&mut bus, 0.5, 2).unwrap();
    bus.cancel_gesture(2).unwrap();
    assert_eq!(doc(&bus), dragged);
    assert!(bus.redo_label().is_none());
    bus.cancel_gesture(2).unwrap();
    assert_eq!(doc(&bus), dragged);
}

#[test]
fn undo_history_stays_within_its_memory_budget() {
    let mut bus = CommandBus::default().with_history_bytes(20 << 20);
    let id = create(&mut bus, Shape::UvSphere { radius: 1.0, segments: 128, rings: 64 });
    for _ in 0..40 {
        edit(&mut bus, id, DccOp::FlipNormals);
    }
    let kept = bus.undo_depth();
    assert!((2..20).contains(&kept), "{kept} steps");
    for _ in 0..kept {
        run(&mut bus, EngineCommand::Undo);
    }
    assert!(bus.dispatch(SRC, EngineCommand::Undo).is_err());
    // Selecting is cheap: it stores indices, not copies of the mesh.
    let mut bus = CommandBus::default().with_history_bytes(20 << 20);
    let id = create(&mut bus, Shape::UvSphere { radius: 1.0, segments: 128, rings: 64 });
    for _ in 0..40 {
        edit(&mut bus, id, DccOp::Select(SelectAction::Invert));
    }
    assert_eq!(bus.undo_depth(), 41);
}

#[test]
fn redo_survives_play_mode_and_duplicates_are_independent() {
    let mut bus = CommandBus::default();
    let id = create(&mut bus, Shape::CUBE);
    select_top(&mut bus, id);
    edit(&mut bus, id, DccOp::Extrude { distance: 1.0, offset: Vec3::ZERO, individual: false });
    let index = bus.scene().editable_mesh(id).unwrap().selection_state().faces;
    edit(&mut bus, id, DccOp::Select(SelectAction::pick(SelectMode::Face, index, Combine::Remove)));
    let after = doc(&bus);
    run(&mut bus, EngineCommand::Undo);
    run(&mut bus, EngineCommand::Undo);
    bus.begin_play();
    edit(&mut bus, id, DccOp::Subdivide { levels: 1 });
    bus.end_play().unwrap();
    // The redone selection refers to elements that the redone extrusion creates.
    run(&mut bus, EngineCommand::Redo);
    run(&mut bus, EngineCommand::Redo);
    assert_eq!(doc(&bus), after);

    let copy = EngineCommand::duplicate(bus.scene(), id).unwrap();
    let copy = run(&mut bus, copy)[0];
    edit(&mut bus, copy, DccOp::Subdivide { levels: 1 });
    assert_eq!(bus.scene().editable_mesh(id).unwrap().face_count(), 10);
    assert_eq!(bus.scene().editable_mesh(copy).unwrap().face_count(), 40);
}

#[test]
fn version_1_files_still_open() {
    let json = r#"{"version":1,"name":"Old","entities":[
        {"id":3,"index":0,"name":"Box","mesh":"cube","material":{"roughness":0.2}}]}"#;
    let document = SceneDocument::from_json(json).unwrap();
    // Nothing in it is newer than what Aether 0.3.0 reads.
    assert_eq!(document.version, 6);
    let scene = document.build().unwrap();
    assert_eq!(scene.mesh(EntityId(3)), Some(Primitive::Cube.into()));
}

#[test]
fn glb_round_trip_keeps_the_scene() {
    use aether_core::interchange::{export_glb, import_glb};
    let mut bus = CommandBus::default();
    let parent = spawn(&mut bus, None, Vec3::new(1.0, 2.0, 3.0));
    let child = create(&mut bus, Shape::CYLINDER);
    let material = Material {
        base_color: Vec3::new(0.1, 0.5, 0.9),
        metallic: 0.25,
        roughness: 0.75,
        emissive: Vec3::new(4.0, 2.0, 1.0),
        emissive_strength: 3.0,
    };
    run(&mut bus, EngineCommand::SetMaterial { id: child, material: Some(material) });
    run(
        &mut bus,
        EngineCommand::Reparent {
            id: child,
            parent: Some(parent),
            index: None,
            keep_world_transform: true,
        },
    );
    let (data, warnings) = export_glb(bus.scene(), None).unwrap();
    assert!(warnings.is_empty());
    let before = bus.scene().records();
    let command = import_glb(bus.scene(), &data, "copy").unwrap();
    let created = run(&mut bus, command);
    let scene = bus.scene();
    assert_eq!(&*scene.name(created[0]).unwrap(), "copy");
    for (old, &new) in before.iter().zip(&created[1..]) {
        let (a, b) = (scene.world_transform(old.id).unwrap(), scene.world_transform(new).unwrap());
        assert!(a.abs_diff_eq(b, 1e-6));
        let (a, b) = (scene.mesh_bounds(old.id).unwrap(), scene.mesh_bounds(new).unwrap());
        assert!(a.min.abs_diff_eq(b.min, 1e-6) && a.max.abs_diff_eq(b.max, 1e-6));
        let mesh = scene.editable_mesh(new).unwrap();
        assert!(mesh.is_closed_manifold(), "vertices were welded back together");
        assert_eq!(mesh.euler_characteristic(), 2);
    }
    let imported = scene.material(created[2]).unwrap();
    assert!(imported.base_color.abs_diff_eq(material.base_color, 1e-6));
    assert_eq!((imported.metallic, imported.roughness), (0.25, 0.75));
    let glow = |m: Material| m.emissive * m.emissive_strength;
    assert!(glow(imported).abs_diff_eq(glow(material), 1e-4));
    // Shading survives: the caps stay flat and the side smooth.
    let corners_up = [created[2], child].map(|id| {
        let mesh = scene.render_mesh(id).unwrap();
        mesh.indices.iter().filter(|&&i| mesh.normals[i as usize].y > 0.999).count()
    });
    assert_eq!(corners_up[0], corners_up[1]);
    assert!(corners_up[0] > 0);

    assert!(import_glb(scene, b"glTF nonsense", "x").is_err());
    for cut in (0..data.len()).step_by(97) {
        let _ = import_glb(scene, &data[..cut], "x");
    }
}

#[test]
fn modeling_commands_have_a_friendly_json_form() {
    let mut bus = CommandBus::default();
    let script = r#"{"type":"batch","label":"Tower","commands":[
        {"type":"create_mesh","id":7,"shape":{"shape":"cube"}},
        {"type":"dcc","id":7,"edit":{"op":"select","action":"mode","mode":"face"}},
        {"type":"dcc","id":7,"edit":{"op":"select","action":"normal","direction":[0,1,0]}},
        {"type":"dcc","id":7,"edit":{"op":"inset","thickness":0.1}},
        {"type":"dcc","id":7,"edit":{"op":"extrude","distance":2}}]}"#;
    run(&mut bus, serde_json::from_str(script).unwrap());
    assert_eq!(bus.undo_depth(), 1);
    assert_eq!(bus.scene().editable_mesh(EntityId(7)).unwrap().face_count(), 14);
    let typo = r#"{"type":"dcc","id":7,"edit":{"op":"extrude","distanc":2}}"#;
    assert!(serde_json::from_str::<EngineCommand>(typo).is_err());
}

#[test]
fn node_values_merge_while_dragging() {
    let mut bus = CommandBus::default();
    let create = EngineCommand::CreateGraph { id: None, name: "g".into(), graph: Arc::default() };
    let id = bus.dispatch(SRC, create).unwrap().graphs[0];
    for i in 0..=10 {
        let value = SocketValue::Float(i as f32 / 10.0);
        let edit = GraphEdit::SetValue { input: SocketId::new(NodeId(1), "metallic"), value };
        let command = EngineCommand::EditGraph { id, edits: vec![edit] };
        bus.dispatch_gesture(SRC, command, Some(1)).unwrap();
    }
    assert_eq!(bus.undo_depth(), 2);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(*bus.scene().graph(id).unwrap().graph, MaterialGraph::default());
}

#[test]
fn glb_files_carry_images() {
    use aether_core::interchange::{export_glb, import_glb};
    let mut bus = CommandBus::default();
    let script = r#"{"type":"batch","label":"x","commands":[
        {"type":"create_graph","id":5,"name":"Painted"},
        {"type":"create_mesh","id":9,"shape":{"shape":"cube"}},
        {"type":"assign_graph","id":9,"graph":5}]}"#;
    run(&mut bus, serde_json::from_str(script).unwrap());
    let file = ImageFile::from_rgba([2, 1], vec![9, 8, 7, 255, 1, 2, 3, 255]).unwrap();
    let add = EngineCommand::AddImage { id: None, name: "paint".into(), file: file.clone() };
    let image = bus.dispatch(SRC, add).unwrap().images[0];
    let edits = format!(
        r#"{{"type":"edit_graph","id":5,"edits":[
            {{"edit":"add_node","id":2,"node":{{"kind":{{"type":"image_texture","image":{}}}}}}},
            {{"edit":"add_node","id":3,"node":{{"kind":{{"type":"noise_3d"}}}}}},
            {{"edit":"connect","from":{{"node":2,"socket":"color"}},"to":{{"node":1,"socket":"base_color"}}}},
            {{"edit":"connect","from":{{"node":3,"socket":"value"}},"to":{{"node":1,"socket":"roughness"}}}}
        ]}}"#,
        image.0
    );
    run(&mut bus, serde_json::from_str(&edits).unwrap());
    let (data, warnings) = export_glb(bus.scene(), None).unwrap();
    assert!(warnings.len() == 1 && warnings[0].contains("roughness"), "{warnings:?}");

    // Importing twice must not mix up the assets.
    for copies in 2..=3 {
        let command = import_glb(bus.scene(), &data, "copy").unwrap();
        run(&mut bus, command);
        let scene = bus.scene();
        assert_eq!((scene.graphs().count(), scene.images().count()), (copies, copies));
        assert!(scene.images().all(|(_, i)| i.file == file && i.name == "paint"));
        let (last, asset) = scene.graphs().last().unwrap();
        assert_eq!(scene.graph_users(last).len(), 1);
        assert_eq!(asset.graph.images().first().copied(), scene.images().last().map(|(id, _)| id));
    }
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.scene().images().count(), 2);
}

#[test]
fn rendering_settings_are_checked_and_not_undone() {
    let mut bus = CommandBus::default();
    let send = |bus: &mut CommandBus, json: &str| {
        bus.dispatch(CommandSource::Agent, serde_json::from_str(json).unwrap())
    };
    let error = send(&mut bus, r#"{"type":"set_render_tier","tier":"tier1"}"#).unwrap_err();
    assert!(error.to_string().contains("Tier 1"), "{error}");
    bus.set_render_support(RenderSupport {
        automatic: RenderTier::Tier1,
        best: RenderTier::Tier1,
        missing: "it is too old".into(),
    });
    assert_eq!(bus.render_tier(), RenderTier::Tier1);
    let error = send(&mut bus, r#"{"type":"set_render_tier","tier":"tier2"}"#).unwrap_err();
    assert!(error.to_string().contains("too old"), "{error}");
    send(&mut bus, r#"{"type":"set_render_tier","tier":"tier0"}"#).unwrap();
    send(&mut bus, r#"{"type":"set_render_options","options":{"taa":false}}"#).unwrap();
    assert_eq!((bus.render_tier(), bus.render_settings().taa), (RenderTier::Tier0, false));
    let meshlets = r#"{"type":"set_render_options","options":{"debug_view":"meshlets"}}"#;
    let error = send(&mut bus, meshlets).unwrap_err();
    assert!(error.to_string().contains("needs Tier 1"), "{error}");
    // They are saved, so changing them leaves something to save.
    assert!(bus.is_dirty() && bus.undo_depth() == 0);
    send(&mut bus, r#"{"type":"set_render_options","options":{"taa":true}}"#).unwrap();
    send(&mut bus, r#"{"type":"set_render_tier","tier":null}"#).unwrap();
    assert_eq!(bus.render_tier(), RenderTier::Tier1);
    assert!(!bus.is_dirty(), "all is as it was");
    send(&mut bus, meshlets).unwrap();
    assert!(!bus.is_dirty(), "debug views belong to the session");
    assert_eq!(bus.debug_view(), DebugView::Meshlets);
    send(&mut bus, r#"{"type":"set_render_tier","tier":"tier0"}"#).unwrap();
    assert_eq!(bus.debug_view(), DebugView::Lit, "Tier 0 has no meshlets to show");
    send(&mut bus, r#"{"type":"set_render_tier","tier":null}"#).unwrap();
    let batch =
        r#"{"type":"batch","label":"b","commands":[{"type":"set_render_tier","tier":null}]}"#;
    assert!(send(&mut bus, batch).is_err());
}

#[test]
fn rendering_settings_are_saved_with_the_scene() {
    let support = |best| RenderSupport { automatic: RenderTier::Tier0, best, missing: "".into() };
    let mut bus = CommandBus::default();
    bus.set_render_support(support(RenderTier::Tier2));
    assert_eq!(bus.document().rendering, None, "usual settings leave files as they were");
    let options = RenderOptions { gi: Some(GiMode::Sdf), taa: Some(false), ..Default::default() };
    run(&mut bus, EngineCommand::SetRenderTier { tier: Some(RenderTier::Tier1) });
    run(&mut bus, EngineCommand::SetRenderOptions { options });
    let point = bus.save_point();
    let json = bus.document().to_json().unwrap();
    assert!(json.contains(r#""gi": "sdf""#), "{json}");
    bus.mark_saved_at(point);
    assert!(!bus.is_dirty());
    bus.begin_play();
    assert_eq!(bus.document().to_json().unwrap(), json);
    bus.end_play().unwrap();

    let load = |bus: &mut CommandBus, json: &str| {
        run(bus, EngineCommand::LoadScene { scene: SceneDocument::from_json(json).unwrap() });
        assert!(!bus.is_dirty());
    };
    // A game reads the scene before it knows the device.
    let mut game = CommandBus::default();
    load(&mut game, &json);
    game.set_render_support(support(RenderTier::Tier2));
    assert_eq!((game.render_tier(), game.gi_mode()), (RenderTier::Tier1, GiMode::Sdf));
    assert!(!game.render_settings().taa);
    // A weaker device shows what it can, and loses nothing when it saves.
    let mut weak = CommandBus::default();
    weak.set_render_support(support(RenderTier::Tier0));
    load(&mut weak, &json);
    assert_eq!((weak.render_tier(), weak.gi_mode()), (RenderTier::Tier0, GiMode::Off));
    assert_eq!(weak.document().to_json().unwrap(), json);
    // Files without settings have the usual ones, whatever was open before.
    load(&mut game, r#"{"version":6,"name":"old","entities":[]}"#);
    assert_eq!(game.render_settings(), RenderSettings::default());
}

#[test]
fn files_say_which_version_they_need() {
    let mut bus = CommandBus::default();
    let read = |json: &str| SceneDocument::from_json(json);
    let json = bus.document().to_json().unwrap();
    assert!(json.contains(r#""version": 6"#), "Aether 0.3.0 can show it: {json}");
    let options = RenderOptions { taa: Some(false), ..Default::default() };
    run(&mut bus, EngineCommand::SetRenderOptions { options });
    let json = bus.document().to_json().unwrap();
    assert!(json.contains(r#""version": 7"#), "Aether 0.3.0 would lose the settings: {json}");
    assert_eq!(read(&json).unwrap(), bus.document());
    // Builds between 0.3.0 and version 7 saved settings in files of version 6.
    let file = |version: u32, rendering: &str| {
        format!(r#"{{"version":{version},"name":"x","rendering":{rendering},"entities":[]}}"#)
    };
    let migrated = read(&file(6, r#"{"taa":true,"gi":"sdf"}"#)).unwrap();
    let rendering = SceneRendering { gi: GiMode::Sdf, ..SceneRendering::default() };
    assert_eq!((migrated.version, migrated.rendering), (7, Some(rendering)));
    assert!(rendering.adapt_to_device);
    // Later versions may have more choices. Such files are refused, not opened without them.
    let error = read(&file(9, r#"{"gi":"path_traced"}"#)).unwrap_err().to_string();
    assert!(error.contains("version 9") && error.contains("newer Aether"), "{error}");
    for broken in [r#"{"gi":"path_traced"}"#, r#"{"tier":"tier9"}"#, r#"{"upscaling":2}"#] {
        let error = read(&file(7, broken)).unwrap_err().to_string();
        assert!(error.contains("unknown"), "{error}");
    }
}

/// Scenes keep the files of OpenUSD that entities come from, and only then need version 8.
#[test]
fn layers_belong_to_the_entities_that_come_from_them() {
    use aether_core::{FileData, Layers, LayersId, UsdPrim};
    let layers = |root: &str, path: &str| {
        let files = [(path.to_owned(), FileData(b"#usda 1.0".as_slice().into()))].into();
        std::sync::Arc::new(Layers { root: root.into(), files })
    };
    let add = |root: &str, path: &str| EngineCommand::AddLayers {
        id: Some(LayersId(70)),
        name: "Car".into(),
        layers: layers(root, path),
    };
    let mut bus = CommandBus::default();
    for (root, path) in [("a.usda", "b.usda"), ("../a.usda", "../a.usda"), ("C:/a", "C:/a")] {
        assert!(bus.dispatch(CommandSource::Editor, add(root, path)).is_err(), "{path}");
    }
    let usd = UsdPrim { layers: LayersId(70), prim: "/".into(), variants: Default::default() };
    let car = EntityDesc { usd: Some(usd.clone()), ..EntityDesc::empty("Car") };
    let spawn = EngineCommand::Spawn { id: None, parent: None, index: None, entity: car };
    assert!(bus.dispatch(CommandSource::Editor, spawn.clone()).is_err(), "no such layers");
    let empty = bus.document();
    run(&mut bus, add("a.usda", "a.usda"));
    assert_eq!(bus.document().version, 6, "no entity comes from them");
    let id = run(&mut bus, spawn)[0];
    let with = bus.document();
    assert_eq!(with.version, 8);
    let json = with.to_json().unwrap();
    assert_eq!(SceneDocument::from_json(&json).unwrap(), with);
    let opened = with.build().unwrap();
    assert_eq!(opened.usd_prim(id), Some(usd.clone()));
    assert!(opened.uses_layers(LayersId(70)));
    let remove = EngineCommand::RemoveLayers { id: LayersId(70) };
    assert!(bus.dispatch(CommandSource::Editor, remove.clone()).is_err(), "they are in use");
    // Without the entity, the file is as small as before.
    run(&mut bus, EngineCommand::SetUsdPrim { id, usd: None });
    assert_eq!(bus.document().version, 6);
    run(&mut bus, remove);
    assert!(bus.scene().layers_of(LayersId(70)).is_none());
    run(&mut bus, EngineCommand::Undo);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), with);
    run(&mut bus, EngineCommand::Undo);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), empty);
    run(&mut bus, EngineCommand::Redo);
    run(&mut bus, EngineCommand::Redo);
    assert_eq!(bus.document(), with);
}

/// So nothing that a later version adds is left out in silence.
#[test]
fn commands_refuse_what_they_do_not_know() {
    for (json, unknown) in [
        (r#"{"type":"rename","id":1,"name":"A","color":2}"#, "color"),
        (r#"{"type":"set_render_options","options":{"upscaling":2}}"#, "upscaling"),
        (
            r#"{"type":"edit_clips","id":1,"edits":[{"edit":"set_keys","clip":0,"time":0,"easing":[]}]}"#,
            "easing",
        ),
        (r#"{"type":"fold_space"}"#, "fold_space"),
    ] {
        let error = serde_json::from_str::<EngineCommand>(json).unwrap_err().to_string();
        assert!(error.contains(unknown), "{error}");
    }
}

/// The editor shows what was chosen; games do what the device can.
#[test]
fn games_adapt_to_weak_devices() {
    let of = |automatic, best| RenderSupport { automatic, best, missing: "".into() };
    let (tier0, tier1, tier2) = (RenderTier::Tier0, RenderTier::Tier1, RenderTier::Tier2);
    let integrated = of(tier0, tier2);
    let (unknown, card) = (of(tier1, tier2), of(tier2, tier2));
    let browser = of(tier0, tier0);
    let shown = |device: &RenderSupport, tier, gi, is_game: bool, adapt: bool| {
        let mut bus = CommandBus::default();
        bus.set_render_support(of(tier2, tier2));
        run(&mut bus, EngineCommand::SetRenderTier { tier });
        let options =
            RenderOptions { gi: Some(gi), adapt_to_device: Some(adapt), ..Default::default() };
        run(&mut bus, EngineCommand::SetRenderOptions { options });
        bus.adapt_to_device(is_game);
        bus.set_render_support(device.clone());
        (bus.render_tier(), bus.gi_mode())
    };
    use GiMode::*;
    for (device, tier, gi, game, everywhere) in [
        (&integrated, Some(tier2), Restir, (tier0, Off), (tier2, Restir)),
        (&integrated, Some(tier1), Sdf, (tier0, Off), (tier1, Sdf)),
        (&unknown, Some(tier1), Sdf, (tier1, Ssgi), (tier1, Sdf)),
        (&unknown, Some(tier2), Auto, (tier1, Ssgi), (tier2, Restir)),
        (&card, Some(tier1), Auto, (tier1, Sdf), (tier1, Sdf)),
        (&card, None, Sdf, (tier2, Sdf), (tier2, Sdf)),
        (&browser, Some(tier2), Sdf, (tier0, Off), (tier0, Off)),
    ] {
        let name = format!("{device:?} {tier:?} {gi:?}");
        assert_eq!(shown(device, tier, gi, true, true), game, "{name}");
        assert_eq!(shown(device, tier, gi, false, true), everywhere, "{name} in the editor");
        assert_eq!(shown(device, tier, gi, true, false), everywhere, "{name}, not adapting");
    }
    // Automatic choices are the same in games and in the editor.
    for device in [&integrated, &unknown, &card, &browser] {
        let [game, editor] = [true, false].map(|game| shown(device, None, Auto, game, true));
        assert_eq!(game, editor);
        assert_eq!(game.0, device.automatic);
    }
}

#[test]
fn fog_is_part_of_the_scene_and_older_files_have_none() {
    let mut bus = CommandBus::default();
    let fog = Fog { density: 0.05, anisotropy: 0.7, ..Fog::default() };
    let environment = Environment { fog, ..Environment::default() };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    let json = SceneDocument::capture(bus.scene()).to_json().unwrap();
    let loaded = SceneDocument::from_json(&json).unwrap().build().unwrap();
    assert_eq!(loaded.environment().fog, fog);
    bus.dispatch(CommandSource::Editor, EngineCommand::Undo).unwrap();
    assert_eq!(bus.scene().environment().fog.density, 0.0);

    let old = r#"{"version":2,"name":"old","environment":{"ambient":0.5},"entities":[]}"#;
    let environment = *SceneDocument::from_json(old).unwrap().build().unwrap().environment();
    assert_eq!((environment.ambient, environment.fog), (0.5, Fog::default()));

    let fog = Fog { density: -1.0, ..Fog::default() };
    let environment = Environment { fog, ..Environment::default() };
    let command = EngineCommand::SetEnvironment { environment };
    assert!(bus.dispatch(CommandSource::Editor, command).is_err());
}

#[test]
fn illumination_follows_the_tier() {
    use RenderTier::*;
    let modes = |tier| GiMode::ALL.map(|mode| mode.resolve(tier));
    assert_eq!(modes(Tier0), [GiMode::Off; 5]);
    use GiMode::{Off, Restir, Sdf, Ssgi};
    assert_eq!(modes(Tier1), [Ssgi, Off, Ssgi, Sdf, Ssgi]);
    assert_eq!(modes(Tier2), [Restir, Off, Ssgi, Sdf, Restir]);
    let mut bus = CommandBus::default();
    let json = r#"{"type":"set_render_options","options":{"gi":"restir"}}"#;
    let error = bus
        .dispatch(CommandSource::Agent, serde_json::from_str(json).unwrap())
        .unwrap_err()
        .to_string();
    assert!(error.contains("ReSTIR") && error.contains("Tier 2"), "{error}");
}

#[test]
fn physics_components_undo_save_and_copy() {
    let mut bus = CommandBus::default();
    let post = spawn(&mut bus, None, Vec3::ZERO);
    let door = spawn(&mut bus, None, Vec3::X);
    let before = doc(&bus);
    let hinge = JointKind::Revolute { axis: Vec3::Y, limits: Some([-90.0, 0.0]) };
    let joint = Joint { other: Some(post), compliance: 0.001, ..Joint::new(hinge) };
    let body = Body { collider: Collider::DECOMPOSED, mass: Some(3.0), ..Body::default() };
    let soft_body = SoftBody { pins: Pins::Side { direction: Vec3::Y }, ..SoftBody::default() };
    let physics = PhysicsSettings { gravity: Vec3::X, substeps: 4 };
    let environment = Environment { physics, ..Environment::default() };
    for command in [
        EngineCommand::SetBody { id: post, body: Some(Body::fixed()) },
        EngineCommand::SetBody { id: door, body: Some(body) },
        EngineCommand::SetJoint { id: door, joint: Some(joint) },
        EngineCommand::SetSoftBody { id: post, soft_body: Some(soft_body) },
        EngineCommand::SetCharacter { id: post, character: Some(Character::default()) },
        EngineCommand::SetEnvironment { environment },
    ] {
        run(&mut bus, command);
    }
    let after = doc(&bus);
    let loaded = SceneDocument::from_json(&after.to_json().unwrap()).unwrap();
    assert_eq!(loaded, after);
    let scene = loaded.build().unwrap();
    assert_eq!((scene.body(door), scene.joint(door)), (Some(body), Some(joint)));
    assert_eq!((scene.soft_body(post), scene.environment().physics), (Some(soft_body), physics));
    for _ in 0..6 {
        run(&mut bus, EngineCommand::Undo);
    }
    assert_eq!(doc(&bus), before);
    for _ in 0..6 {
        run(&mut bus, EngineCommand::Redo);
    }
    assert_eq!(doc(&bus), after);

    // A copied pair is tied to itself, a single copy to the same post.
    run(
        &mut bus,
        EngineCommand::Reparent {
            id: door,
            parent: Some(post),
            index: None,
            keep_world_transform: true,
        },
    );
    let copy = EngineCommand::duplicate(bus.scene(), door).unwrap();
    let copied = run(&mut bus, copy)[0];
    assert_eq!(bus.scene().joint(copied).unwrap().other, Some(post));
    let copy = EngineCommand::duplicate(bus.scene(), post).unwrap();
    let copied = run(&mut bus, copy);
    let new_door = copied.iter().find(|&&id| bus.scene().joint(id).is_some()).unwrap();
    assert_eq!(bus.scene().joint(*new_door).unwrap().other, Some(copied[0]));
}

#[test]
fn physics_commands_have_a_friendly_json_form_and_are_checked() {
    let mut bus = CommandBus::default();
    let id = spawn(&mut bus, None, Vec3::ZERO);
    let mut send = |json: &str| {
        let command = serde_json::from_str(json).map_err(|e| e.to_string())?;
        bus.dispatch(CommandSource::Agent, command).map_err(|e| e.to_string())
    };
    send(r#"{"type":"set_body","id":1,"body":{}}"#).unwrap();
    send(r#"{"type":"set_body","id":1,"body":{"kind":"static","collider":{"type":"mesh"}}}"#)
        .unwrap();
    send(r#"{"type":"set_joint","id":1,"joint":{"kind":{"type":"distance","rope":true}}}"#)
        .unwrap();
    for (json, reason) in [
        (r#"{"type":"set_body","id":1,"body":{"collider":{"type":"mesh"}}}"#, "decomposed"),
        (r#"{"type":"set_body","id":1,"body":{"mass":-1}}"#, "mass"),
        (r#"{"type":"set_body","id":1,"body":{"weight":1}}"#, "weight"),
        (r#"{"type":"set_character","id":1,"character":{"height":0.1}}"#, "height"),
        (r#"{"type":"set_soft_body","id":1,"soft_body":{"thickness":0}}"#, "thickness"),
    ] {
        let error = send(json).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    assert_eq!(bus.scene().body(id).unwrap().kind, BodyKind::Static);
}

#[test]
fn only_play_mode_simulates_and_stopping_takes_it_back() {
    let mut bus = CommandBus::default();
    let parent = spawn(&mut bus, None, Vec3::X);
    let child = spawn(&mut bus, Some(parent), Vec3::X);
    assert!(bus.simulate(|_| {}).is_err());
    let before = doc(&bus);
    bus.begin_play();
    let (edits, log) = (bus.edits(), bus.log().len());
    let turn = Quat::from_rotation_y(1.0);
    bus.simulate(|s| s.place(child, Vec3::new(5.0, 6.0, 7.0), turn)).unwrap();
    let world = bus.scene().world_transform(child).unwrap();
    assert!(Vec3::from(world.translation).abs_diff_eq(Vec3::new(5.0, 6.0, 7.0), 1e-5));
    assert!(Quat::from_mat3a(&world.matrix3).abs_diff_eq(turn, 1e-5));
    assert_eq!((bus.edits(), bus.log().len(), bus.undo_depth()), (edits, log, 0));
    bus.end_play().unwrap();
    assert_eq!(doc(&bus), before);
}

#[test]
fn sounds_are_part_of_the_scene() {
    let mut bus = CommandBus::default();
    let id = spawn(&mut bus, None, Vec3::ZERO);
    let file = SoundFile::new(b"RIFF1234WAVEfmt ".as_slice()).unwrap();
    assert!(SoundFile::new(b"ID3 not a wave".as_slice()).is_err());
    let command = EngineCommand::AddSound { id: None, name: "Bell".into(), file };
    let clip = bus.dispatch(SRC, command).unwrap().sounds[0];
    let source = AudioSource { sound: Sound::Clip { clip }, looped: true, ..Default::default() };
    run(&mut bus, EngineCommand::SetAudioSource { id, audio_source: Some(source) });
    let audio_listener = Some(AudioListener { volume: 0.5 });
    run(&mut bus, EngineCommand::SetAudioListener { id, audio_listener });
    let saved = doc(&bus);
    let loaded = SceneDocument::from_json(&saved.to_json().unwrap()).unwrap();
    assert_eq!(loaded, saved);
    assert_eq!(loaded.build().unwrap().audio_source(id), Some(source));

    // What is in use stays, and only existing sounds can be used.
    assert!(bus.dispatch(SRC, EngineCommand::RemoveSound { id: clip }).is_err());
    let missing = AudioSource { sound: Sound::Clip { clip: SoundId(99) }, ..source };
    let command = EngineCommand::SetAudioSource { id, audio_source: Some(missing) };
    assert!(bus.dispatch(SRC, command).is_err());
    let json = r#"{"type":"set_audio_source","id":1,
        "audio_source":{"sound":{"type":"synth","preset":"laser"},"volume":0.5}}"#;
    run(&mut bus, serde_json::from_str(json).unwrap());
    run(&mut bus, EngineCommand::RemoveSound { id: clip });
    for _ in 0..5 {
        run(&mut bus, EngineCommand::Undo);
    }
    assert_eq!(bus.scene().sounds().count(), 0);
}

#[test]
fn scripts_survive_the_end_of_play_mode() {
    let mut bus = CommandBus::default();
    let id = spawn(&mut bus, None, Vec3::ZERO);
    let add = |bus: &mut CommandBus, name: &str| {
        let source = ScriptSource::code("fn on_start() {}");
        bus.dispatch(SRC, EngineCommand::AddScript { id: None, name: name.into(), source })
    };
    let script = add(&mut bus, "Player").unwrap().scripts[0];
    run(&mut bus, EngineCommand::SetScript { id, script: Some(script) });
    for name in ["player", "con", "a/b", "", " x"] {
        assert!(add(&mut bus, name).is_err(), "{name:?}");
    }
    assert!(bus.dispatch(SRC, EngineCommand::RemoveScript { id: script }).is_err());
    let saved = doc(&bus);
    assert_eq!(SceneDocument::from_json(&saved.to_json().unwrap()).unwrap(), saved);
    bus.mark_saved();

    bus.begin_play();
    let source = ScriptSource::code("fn on_start() { 1 }");
    run(&mut bus, EngineCommand::SetScriptSource { id: script, source: source.clone() });
    let added = add(&mut bus, "New").unwrap().scripts[0];
    run(&mut bus, EngineCommand::Delete { id });
    assert_eq!(bus.document().scripts[0].source, source, "saving while playing keeps them, too");
    assert_eq!(bus.document().entities.len(), 1);
    bus.end_play().unwrap();
    assert_eq!(bus.scene().script(id), Some(script));
    assert_eq!(bus.scene().script_asset(script).unwrap().source, source);
    assert!(bus.scene().script_asset(added).is_some());
    assert!(bus.is_dirty());
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(doc(&bus), saved);

    // Without a changed script there is nothing to undo.
    let depth = bus.undo_depth();
    bus.begin_play();
    bus.end_play().unwrap();
    assert_eq!(bus.undo_depth(), depth);
}

#[test]
fn logic_graphs_are_edited_in_steps() {
    use aether_core::dcc::NodeId;
    use aether_core::dcc::material_graph::SocketId;
    let mut bus = CommandBus::default();
    let source = ScriptSource::graph(LogicGraph::default());
    let command = EngineCommand::AddScript { id: None, name: "Logic".into(), source };
    let id = bus.dispatch(SRC, command).unwrap().scripts[0];
    let before = doc(&bus);
    let json = r#"{"type":"edit_script_graph","id":1,"edits":[
        {"edit":"add_node","node":{"kind":{"type":"on_start"}}},
        {"edit":"add_node","node":{"kind":{"type":"for_loop"},"values":{"last":5}}},
        {"edit":"add_node","node":{"kind":{"type":"log"},"values":{"message":"Hi"}}},
        {"edit":"connect","from":{"node":1,"socket":"next"},"to":{"node":2,"socket":"flow"}},
        {"edit":"connect","from":{"node":2,"socket":"body"},"to":{"node":3,"socket":"flow"}},
        {"edit":"connect","from":{"node":2,"socket":"index"},"to":{"node":3,"socket":"message"}}]}"#;
    let report = bus.dispatch(SRC, serde_json::from_str(json).unwrap()).unwrap();
    assert_eq!(report.nodes, [NodeId(1), NodeId(2), NodeId(3)]);
    let after = doc(&bus);
    assert_eq!(SceneDocument::from_json(&after.to_json().unwrap()).unwrap(), after);

    let socket = |node, name: &str| SocketId::new(NodeId(node), name);
    let mut edit = |edit: LogicEdit| {
        let command = EngineCommand::EditScriptGraph { id, edits: vec![edit] };
        bus.dispatch(SRC, command).map(|_| ()).map_err(|e| e.to_string())
    };
    // Loops, wrong types and unknown sockets are refused.
    for (from, to, reason) in [
        (socket(3, "next"), socket(2, "flow"), "depend on itself"),
        (socket(1, "next"), socket(2, "first"), "cannot feed"),
        (socket(1, "nope"), socket(2, "flow"), "its outputs are: next"),
    ] {
        let error = edit(LogicEdit::Connect { from, to }).unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
    // A flow output leads to one node only, so this takes it from the loop.
    edit(LogicEdit::Connect { from: socket(1, "next"), to: socket(3, "flow") }).unwrap();
    let ScriptSource::Graph { graph } = &bus.scene().script_asset(id).unwrap().source else {
        panic!()
    };
    assert_eq!((graph.next(NodeId(1), "next"), graph.links().count()), (Some(NodeId(3)), 3));
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(doc(&bus), after);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(doc(&bus), before);
    run(&mut bus, EngineCommand::Redo);
    assert_eq!(doc(&bus), after);
}
