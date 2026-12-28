use aether_core::glam::{Quat, Vec3};
use aether_core::picking::{Ray, pick};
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
    match rng.below(if depth == 0 { 11 } else { 10 }) {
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
        _ => EngineCommand::Batch {
            label: "batch".into(),
            commands: (0..1 + rng.below(5)).map(|_| random_command(rng, scene, 1)).collect(),
        },
    }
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
        for [a, b, c] in mesh.triangles() {
            let p = &mesh.positions;
            let face = (p[b] - p[a]).cross(p[c] - p[a]);
            assert!(face.length() > 1e-9, "{primitive:?} has a degenerate triangle");
            for v in [a, b, c] {
                assert!(face.dot(mesh.normals[v]) > 0.0, "{primitive:?} winds inwards");
            }
        }
        let bounds = mesh.bounds();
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
