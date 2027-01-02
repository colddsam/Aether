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
        ..Material::default()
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

/// A `.glb` file made of nothing but JSON.
fn glb_of(json: serde_json::Value) -> Vec<u8> {
    let mut text = json.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut out = b"glTF\x02\0\0\0".to_vec();
    out.extend((20 + text.len() as u32).to_le_bytes());
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(text);
    out
}

#[test]
fn glb_files_carry_lights_and_cameras() {
    use aether_core::interchange::{export_glb, import_glb};
    let mut bus = CommandBus::default();
    let lamp = Light {
        kind: LightKind::Point { range: 7.5 },
        color: Vec3::new(1.0, 0.5, 0.25),
        intensity: 12.0,
        casts_shadow: false,
        radius: 0.25,
    };
    let camera = Camera { fov_y_degrees: 35.0, near: 0.25, ..Camera::default() };
    let spot = LightKind::Spot { range: 4.0, angle_degrees: 70.0, blend: 0.25 };
    let sharp = LightKind::Spot { range: 4.0, angle_degrees: 180.0, blend: 0.0 };
    let area = |round| LightKind::Area { range: 6.0, width: 1.5, height: 0.25, round };
    let turned = Transform {
        translation: Vec3::new(1.0, 2.0, 3.0),
        rotation: Quat::from_rotation_x(-0.7),
        scale: Vec3::ONE,
    };
    for entity in [
        EntityDesc { light: Some(Light::SUN), ..EntityDesc::empty("Sun").at(turned) },
        EntityDesc { light: Some(lamp), ..EntityDesc::empty("Lamp") },
        EntityDesc::light("Spot", Light { kind: spot, ..lamp }),
        EntityDesc::light("Sharp", Light { kind: sharp, ..lamp }),
        EntityDesc::light("Area", Light { kind: area(false), ..lamp }),
        EntityDesc::light("Disc", Light { kind: area(true), ..lamp }),
        EntityDesc {
            camera: Some(Camera { far: Some(80.0), ..camera }),
            ..EntityDesc::empty("Ends")
        },
        EntityDesc {
            camera: Some(Camera { far: Some(30.0), ortho_height: Some(3.5), ..Camera::default() }),
            ..EntityDesc::empty("Flat")
        },
        EntityDesc { camera: Some(camera), ..EntityDesc::empty("Eye").at(turned) },
        EntityDesc::empty("Nothing"),
    ] {
        run(&mut bus, EngineCommand::spawn(entity));
    }
    let before = bus.scene().records();
    let (data, warnings) = export_glb(bus.scene(), None).unwrap();
    // Other programs see something else than an area light, and the person is told so.
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings.iter().all(|w| w.contains("no area lights")), "{warnings:?}");
    let command = import_glb(bus.scene(), &data, "copy").unwrap();
    let created = run(&mut bus, command);
    for (old, new) in before.iter().zip(&created[1..]) {
        let new = bus.scene().describe(*new).unwrap();
        assert!(new.transform.rotation.abs_diff_eq(old.entity.transform.rotation, 1e-6));
        match (old.entity.light, new.light) {
            (Some(a), Some(b)) => {
                let numbers = |kind| match kind {
                    LightKind::Directional => [0.0; 4],
                    LightKind::Point { range } => [1.0, range, 0.0, 0.0],
                    LightKind::Spot { range, angle_degrees, blend } => {
                        [2.0, range, angle_degrees, blend]
                    }
                    LightKind::Area { range, width, height, round } => {
                        [if round { 4.0 } else { 3.0 }, range, width, height]
                    }
                };
                for (x, y) in numbers(a.kind).into_iter().zip(numbers(b.kind)) {
                    assert!((x - y).abs() < 1e-4, "{a:?} {b:?}");
                }
                assert!(a.color.abs_diff_eq(b.color, 1e-6));
                assert!((a.intensity - b.intensity).abs() < 1e-4, "{b:?}");
            }
            (a, b) => assert_eq!(a, b, "{}", new.name),
        }
        match (old.entity.camera, new.camera) {
            (Some(a), Some(b)) => {
                assert!((a.fov_y_degrees - b.fov_y_degrees).abs() < 1e-4);
                assert_eq!((a.near, a.far), (b.near, b.far));
                assert_eq!(a.ortho_height, b.ortho_height);
            }
            (a, b) => assert_eq!(a, b, "{}", new.name),
        }
    }
}

#[test]
fn lights_and_cameras_of_other_programs_fit_the_scene() {
    use aether_core::interchange::import_glb;
    let file = |lights: serde_json::Value, camera: serde_json::Value| {
        glb_of(serde_json::json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0, 1]}],
            "extensionsUsed": ["KHR_lights_punctual"],
            "extensionsRequired": ["KHR_lights_punctual"],
            "extensions": {"KHR_lights_punctual": {"lights": lights}},
            "cameras": [camera],
            "nodes": [
                {"name": "Lamp", "extensions": {"KHR_lights_punctual": {"light": 0}}},
                {"name": "Eye", "camera": 0}]}))
    };
    let eye =
        serde_json::json!({"type": "perspective", "perspective": {"yfov": 9.0, "znear": 0.0}});
    let spot =
        serde_json::json!([{"type": "spot", "color": [2, 1, 0], "intensity": 683, "spot": {}}]);
    let mut bus = CommandBus::default();
    let command = import_glb(bus.scene(), &file(spot, eye.clone()), "x").unwrap();
    let made = run(&mut bus, command);
    let light = bus.scene().describe(made[1]).unwrap().light.unwrap();
    // The colour stays within its limits and the light as bright.
    assert_eq!((light.color, light.intensity), (Vec3::new(1.0, 0.5, 0.0), 2.0));
    let LightKind::Spot { range, angle_degrees, blend } = light.kind else { panic!("{light:?}") };
    // What the format says about spots without angles.
    assert!((angle_degrees - 90.0).abs() < 1e-3 && blend == 1.0, "{light:?}");
    assert!((range - 200f32.sqrt()).abs() < 1e-3, "{range}");
    let camera = bus.scene().describe(made[2]).unwrap().camera.unwrap();
    assert_eq!(camera, Camera { fov_y_degrees: 170.0, near: 0.001, ..Camera::default() });

    // Orthographic cameras whose planes make no sense still work.
    let flat = serde_json::json!({"type": "orthographic",
        "orthographic": {"xmag": 4.0, "ymag": -2.0, "znear": 0.5, "zfar": 0.25}});
    let none = serde_json::json!([{"type": "point"}]);
    let command = import_glb(bus.scene(), &file(none, flat), "x").unwrap();
    let made = run(&mut bus, command);
    let camera = bus.scene().describe(made[2]).unwrap().camera.unwrap();
    assert_eq!((camera.ortho_height, camera.far), (Some(4.0), Some(1000.5)));

    // Lights that nobody understands are left out, and the rest of the file is still read.
    for bad in [serde_json::json!([]), serde_json::json!([{"type": "glow"}])] {
        let command = import_glb(bus.scene(), &file(bad, eye.clone()), "x").unwrap();
        let made = run(&mut bus, command);
        assert_eq!(bus.scene().describe(made[1]).unwrap().light, None);
    }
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
    let later = SceneDocument::VERSION + 1;
    let error = read(&file(later, r#"{"gi":"path_traced"}"#)).unwrap_err().to_string();
    assert!(
        error.contains(&format!("version {later}")) && error.contains("newer Aether"),
        "{error}"
    );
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

/// Links to other programs are remembered, undone, and only then need version 9.
#[test]
fn links_are_remembered_and_keep_their_numbers() {
    use aether_core::{Agreed, Link, LinkId, LinkSource, LinkedItem, LinkedKind};
    use std::sync::Arc;
    let mut bus = CommandBus::default();
    let id = run(&mut bus, EngineCommand::spawn(EntityDesc::empty("Chair")))[0];
    let before = bus.document();
    assert_eq!(before.version, 6);
    let mut item = LinkedItem { entity: Some(id), ..LinkedItem::new(LinkedKind::Object) };
    item.agreed.insert("name".into(), Agreed { ours: "a".into(), theirs: "b".into() });
    let source = LinkSource { path: "../models/room.blend".into(), ..LinkSource::default() };
    let link =
        Link { source: Some(source), items: [("u1".into(), item)].into(), ..Link::default() };
    let add = |link: &Link| EngineCommand::AddLink {
        id: Some(LinkId(80)),
        name: "Room".into(),
        link: Arc::new(link.clone()),
    };
    let mut bad = link.clone();
    bad.items.insert(String::new(), LinkedItem::new(LinkedKind::Material));
    assert!(bus.dispatch(CommandSource::Editor, add(&bad)).is_err(), "an item without ID");
    bad = link.clone();
    bad.root = Some(EntityId(u64::MAX));
    assert!(bus.dispatch(CommandSource::Editor, add(&bad)).is_err(), "impossible entity");
    assert_eq!(bus.document(), before);

    run(&mut bus, add(&link));
    let with = bus.document();
    assert_eq!(with.version, 9);
    let json = with.to_json().unwrap();
    assert_eq!(SceneDocument::from_json(&json).unwrap(), with);
    assert_eq!(bus.scene().link(LinkId(80)).unwrap().link.item_of(id).unwrap().0, "u1");

    let set = EngineCommand::SetLink { id: LinkId(80), link: Arc::default() };
    run(&mut bus, set.clone());
    assert!(bus.scene().link(LinkId(80)).unwrap().link.items.is_empty());
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), with);
    // A copy is not the same object as the original.
    let duplicate = EngineCommand::duplicate(bus.scene(), id).unwrap();
    run(&mut bus, duplicate);
    let copy = *bus.scene().roots().last().unwrap();
    assert!(bus.scene().link(LinkId(80)).unwrap().link.item_of(copy).is_none());
    run(&mut bus, EngineCommand::Undo);

    // After the entity is gone and the scene was saved and opened, nothing else gets its number.
    run(&mut bus, EngineCommand::Delete { id });
    let opened = bus.document().build().unwrap();
    assert!(opened.next_id() > id);
    run(&mut bus, EngineCommand::Undo);

    run(&mut bus, EngineCommand::RemoveLink { id: LinkId(80) });
    assert_eq!(bus.document(), before);
    assert!(bus.dispatch(CommandSource::Editor, set).is_err(), "it is gone");
    run(&mut bus, EngineCommand::Undo);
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

#[test]
fn new_kinds_of_lights_and_cameras_are_checked_and_saved() {
    let mut bus = CommandBus::default();
    let id = spawn(&mut bus, None, Vec3::ZERO);
    let plain = bus.document();
    let light = |kind| EngineCommand::SetLight { id, light: Some(Light { kind, ..Light::POINT }) };
    let camera = |camera| EngineCommand::SetCamera { id, camera: Some(camera) };
    let spot = |angle_degrees, blend| light(LightKind::Spot { range: 5.0, angle_degrees, blend });
    let area = |width, height| light(LightKind::Area { range: 5.0, width, height, round: false });
    let usual = Camera::default();
    let bad = [
        spot(0.5, 0.5),
        spot(181.0, 0.5),
        spot(f32::NAN, 0.5),
        spot(45.0, -0.1),
        spot(45.0, 1.5),
        area(0.0, 1.0),
        area(1.0, f32::INFINITY),
        light(LightKind::Area { range: 0.0, width: 1.0, height: 1.0, round: true }),
        EngineCommand::SetLight { id, light: Some(Light { radius: -0.1, ..Light::POINT }) },
        EngineCommand::SetLight { id, light: Some(Light { radius: f32::NAN, ..Light::SPOT }) },
        camera(Camera { far: Some(0.05), ..usual }),
        camera(Camera { far: Some(f32::INFINITY), ..usual }),
        camera(Camera { ortho_height: Some(0.0), ..usual }),
        // Ends before it begins.
        camera(Camera { ortho_height: Some(2.0), near: 2000.0, ..usual }),
    ];
    for command in bad {
        let text = format!("{command:?}");
        assert!(bus.dispatch(CommandSource::Agent, command).is_err(), "{text}");
    }
    assert_eq!(bus.document(), plain, "nothing was changed");

    // Only scenes with something new need the new version, so older builds open all others.
    run(&mut bus, EngineCommand::SetLight { id, light: Some(Light::POINT) });
    run(&mut bus, camera(usual));
    let old = bus.document();
    assert_eq!(old.version, 6);
    let text = old.to_json().unwrap();
    assert!(!text.contains("far") && !text.contains("ortho_height"), "{text}");
    assert!(!text.contains("casts_shadow") && !text.contains("radius"), "{text}");
    let lit = |light| EngineCommand::SetLight { id, light: Some(light) };
    for (command, version) in [
        (spot(45.0, 0.5), 10),
        (area(1.0, 2.0), 10),
        (camera(Camera { far: Some(50.0), ..usual }), 10),
        (camera(Camera { ortho_height: Some(3.0), ..usual }), 10),
        (lit(Light { casts_shadow: false, ..Light::POINT }), 11),
        (lit(Light { radius: 0.5, ..Light::SPOT }), 11),
    ] {
        run(&mut bus, command);
        let new = bus.document();
        assert_eq!(new.version, version);
        let read = SceneDocument::from_json(&new.to_json().unwrap()).unwrap();
        assert_eq!(read, new);
        assert_eq!(doc(&CommandBus::new(read.build().unwrap())).entities, new.entities);
        run(&mut bus, EngineCommand::Undo);
        assert_eq!(bus.document(), old);
    }
}

#[cfg(feature = "editing")]
mod keys {
    use super::*;
    use aether_core::asset::rig::Property;
    use aether_core::dcc::rigging::{BoneKey, BoneSetting, ClipEdit, Keyed, SettingKey};
    use aether_core::glam::Affine3A;

    fn run(bus: &mut CommandBus, command: EngineCommand) -> CommandReport {
        bus.dispatch(CommandSource::Editor, command).unwrap()
    }

    fn animate(id: EntityId) -> EngineCommand {
        EngineCommand::AnimateLamp { id, holder: None, rig: None, clip: None }
    }

    fn set(time: f32, setting: Keyed, value: Vec<f32>) -> ClipEdit {
        let settings = vec![SettingKey { bone: 0, setting, value }];
        ClipEdit::SetKeys { clip: 0, time, bones: vec![], shapes: vec![], settings }
    }

    fn lit() -> (CommandBus, EntityId, Affine3A) {
        let mut bus = CommandBus::default();
        let at = |x| {
            Transform::from_translation(Vec3::new(x, 2.0, -1.0))
                .with_rotation(Quat::from_rotation_y(0.4))
                .with_scale(Vec3::new(1.0, 2.0, 1.0))
        };
        let parent = EntityDesc::empty("Crane").at(at(3.0));
        let parent = run(&mut bus, EngineCommand::spawn(parent)).created[0];
        for name in ["Before", "Lamp", "After"] {
            let entity = EntityDesc::light(name, Light::SPOT).at(at(1.0));
            let parent = Some(parent);
            run(&mut bus, EngineCommand::Spawn { id: None, parent, index: None, entity });
        }
        let id = bus.scene().children(parent).unwrap()[1];
        let world = bus.scene().world_transform(id).unwrap();
        (bus, id, world)
    }

    #[test]
    fn lamps_begin_to_move_in_one_step() {
        let (mut bus, id, world) = lit();
        let before = bus.document();
        let steps = bus.undo_depth();
        let report = run(&mut bus, animate(id));
        let (holder, rig) = (report.created[0], report.rigs[0]);
        assert_eq!(bus.undo_depth(), steps + 1);
        let scene = bus.scene();
        assert!(scene.world_transform(id).unwrap().abs_diff_eq(world, 1e-5), "nothing moves yet");
        assert_eq!(mover_of(scene, id), Some((holder, Attachment { rig, bone: 0 })));
        assert_eq!(scene.animator(holder).unwrap().clip, Some(0));
        assert_eq!(scene.rig(rig).unwrap().rig.clips[0].name, "Lamp");
        let parent = scene.parent(holder).unwrap();
        assert_eq!(scene.children(parent).unwrap()[1], holder, "it takes the place of the lamp");
        let after = bus.document();

        run(&mut bus, EngineCommand::Undo);
        assert_eq!(bus.document(), before);
        run(&mut bus, EngineCommand::Redo);
        assert_eq!(bus.document(), after, "the same IDs come back");
        let again = bus.dispatch(CommandSource::Editor, animate(id));
        assert!(again.unwrap_err().to_string().contains("bone already"));
        let parent = animate(parent);
        assert!(bus.dispatch(CommandSource::Editor, parent).is_err(), "only lights and cameras");
        let json = serde_json::to_string(&bus.document()).unwrap();
        let copy: SceneDocument = serde_json::from_str(&json).unwrap();
        assert_eq!(SceneDocument::capture(&copy.build().unwrap()), bus.document());
    }

    #[test]
    fn settings_get_keys_which_move_and_go() {
        let (mut bus, id, _) = lit();
        let rig = run(&mut bus, animate(id)).rigs[0];
        let edit = |edits| EngineCommand::EditClips { id: rig, edits };
        let times = |bus: &CommandBus, property| {
            let rig = &bus.scene().rig(rig).unwrap().rig;
            let mut all = rig.clips[0].channels().iter();
            all.find(|c| c.property == property).map(|c| c.times.clone()).unwrap_or_default()
        };
        let place = BoneKey { bone: 0, translation: Some(Vec3::X), rotation: None, scale: None };
        let (bones, shapes, settings) = (vec![place], vec![], vec![]);
        let place = ClipEdit::SetKeys { clip: 0, time: 1.0, bones, shapes, settings };
        let edits = vec![
            set(0.0, Keyed::LightIntensity, vec![5.0]),
            set(1.0, Keyed::LightIntensity, vec![9.0]),
            set(1.0, Keyed::LightColor, vec![1.0, 0.5, 0.0]),
            place,
        ];
        run(&mut bus, edit(edits));
        assert_eq!(times(&bus, Property::LightIntensity), [0.0, 1.0]);
        let keyed = bus.document();

        // One setting alone moves, and then goes.
        let only = || vec![BoneSetting { bone: 0, setting: Keyed::LightIntensity }];
        let (bones, shapes) = (vec![], vec![]);
        let (from, to, settings) = (1.0, 2.0, only());
        run(
            &mut bus,
            edit(vec![ClipEdit::MoveKeys { clip: 0, from, to, bones, shapes, settings }]),
        );
        assert_eq!(times(&bus, Property::LightIntensity), [0.0, 2.0]);
        assert_eq!(times(&bus, Property::LightColor), [1.0]);
        let remove = |time, bones, settings| ClipEdit::RemoveKeys {
            clip: 0,
            time,
            bones,
            shapes: vec![],
            settings,
        };
        run(&mut bus, edit(vec![remove(2.0, vec![], only())]));
        assert_eq!(times(&bus, Property::LightIntensity), [0.0]);
        // A bone alone means everything of it, as before there were settings.
        run(&mut bus, edit(vec![remove(1.0, vec![0], vec![])]));
        assert!(times(&bus, Property::LightColor).is_empty());
        assert!(times(&bus, Property::Translation).is_empty());
        for _ in 0..3 {
            run(&mut bus, EngineCommand::Undo);
        }
        assert_eq!(bus.document(), keyed);
        for _ in 0..3 {
            run(&mut bus, EngineCommand::Redo);
        }
        assert_eq!(times(&bus, Property::LightIntensity), [0.0]);
    }

    #[test]
    fn keys_have_the_limits_of_the_light_itself() {
        let (mut bus, id, _) = lit();
        let rig = run(&mut bus, animate(id)).rigs[0];
        let before = bus.document();
        for (setting, value) in [
            (Keyed::LightIntensity, vec![-1.0]),
            (Keyed::LightIntensity, vec![f32::NAN]),
            (Keyed::LightColor, vec![1.0]),
            (Keyed::LightAngle, vec![200.0]),
            (Keyed::CameraAngle, vec![0.0]),
            (Keyed::CameraNear, vec![0.0]),
            (Keyed::LightWidth, vec![]),
            (Keyed::Translation, vec![0.0, 0.0, 0.0]),
        ] {
            let edits = vec![set(0.0, setting, value.clone())];
            let result =
                bus.dispatch(CommandSource::Editor, EngineCommand::EditClips { id: rig, edits });
            assert!(result.is_err(), "{setting:?} {value:?}");
        }
        assert_eq!(bus.document(), before);
    }

    #[test]
    fn a_dragged_setting_is_one_step() {
        let (mut bus, id, _) = lit();
        let rig = run(&mut bus, animate(id)).rigs[0];
        let before = bus.document();
        for value in [1.0, 2.0, 3.0] {
            let edits = vec![set(0.5, Keyed::LightIntensity, vec![value])];
            let command = EngineCommand::EditClips { id: rig, edits };
            bus.dispatch_gesture(CommandSource::Editor, command, Some(7)).unwrap();
        }
        let clip = &bus.scene().rig(rig).unwrap().rig.clips[0];
        assert_eq!(clip.channels()[0].values, [3.0]);
        run(&mut bus, EngineCommand::Undo);
        assert_eq!(bus.document(), before);
    }
}

/// Constraints of Blender lead until somebody takes over, which is one step back.
#[test]
fn one_side_leads_what_constraints_move() {
    use aether_core::{Driven, Link, LinkId, LinkedItem, LinkedKind};
    let mut bus = CommandBus::default();
    let mut lamp = || {
        let spawn = EngineCommand::spawn(EntityDesc::light("Lamp", Light::POINT));
        bus.dispatch(CommandSource::Editor, spawn).unwrap().created[0]
    };
    let (follower, fixed, free) = (lamp(), lamp(), lamp());
    let item = |entity, driven| LinkedItem {
        entity: Some(entity),
        driven,
        ..LinkedItem::new(LinkedKind::Object)
    };
    let by = || vec!["Track To (Cart)".to_owned()];
    let items = [
        ("a".into(), item(follower, Some(Driven { by: by(), ..Driven::default() }))),
        ("b".into(), item(fixed, Some(Driven { by: by(), locked: true, ..Driven::default() }))),
        ("c".into(), item(free, None)),
    ];
    let link = Link { items: items.into(), ..Link::default() };
    let add =
        EngineCommand::AddLink { id: Some(LinkId(90)), name: "Room".into(), link: link.into() };
    bus.dispatch(CommandSource::Editor, add).unwrap();
    assert_eq!(bus.document().version, 11);

    let lead = |id, aether| EngineCommand::LeadMovement { id, aether };
    let animate = EngineCommand::AnimateLamp { id: follower, holder: None, rig: None, clip: None };
    assert!(bus.scene().is_led_elsewhere(follower) && !bus.scene().is_led_elsewhere(free));
    for refused in [lead(fixed, true), lead(free, true), animate.clone()] {
        bus.dispatch(CommandSource::Editor, refused).unwrap_err();
    }
    bus.dispatch(CommandSource::Editor, lead(follower, true)).unwrap();
    assert!(!bus.scene().is_led_elsewhere(follower));
    run(&mut bus, EngineCommand::Undo);
    assert!(bus.scene().is_led_elsewhere(follower));
    run(&mut bus, EngineCommand::Redo);
    bus.dispatch(CommandSource::Editor, animate).unwrap();
    run(&mut bus, EngineCommand::Undo);
    bus.dispatch(CommandSource::Editor, lead(follower, false)).unwrap();
    assert!(bus.scene().is_led_elsewhere(follower));
}

#[test]
fn see_through_materials_can_be_undone_and_only_they_need_a_newer_version() {
    let mut bus = CommandBus::default();
    let id = spawn(&mut bus, None, Vec3::ZERO);
    let before = doc(&bus);
    let older = before.version;
    assert!(older < SceneDocument::VERSION);
    let glass = Material { opacity: 0.25, surface: SurfaceMode::Blend, ..Material::default() };
    let holes = Material { surface: SurfaceMode::Mask { cutoff: 0.3 }, ..Material::default() };
    let painted = Material { vertex_colors: true, ..Material::default() };
    for material in [glass, holes, painted] {
        run(&mut bus, EngineCommand::SetMaterial { id, material: Some(material) });
        let after = doc(&bus);
        assert_eq!(after.version, SceneDocument::VERSION, "{material:?}");
        let text = serde_json::to_string(&after).unwrap();
        assert_eq!(serde_json::from_str::<SceneDocument>(&text).unwrap(), after);
        run(&mut bus, EngineCommand::Undo);
        assert_eq!(doc(&bus), before);
        run(&mut bus, EngineCommand::Redo);
        assert_eq!(doc(&bus), after);
        run(&mut bus, EngineCommand::Undo);
    }
}
