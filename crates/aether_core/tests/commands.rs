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
    assert_eq!(document.version, SceneDocument::VERSION);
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
