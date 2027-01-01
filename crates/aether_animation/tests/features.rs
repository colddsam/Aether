//! Shapes, blend trees, inverse kinematics, attachments, root motion, clips for other rigs, and
//! the way into files and back.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use aether_animation::{Animations, Ground};
use aether_core::asset::Rig;
use aether_core::asset::rig::*;
use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use common::*;

const TICK: f32 = 1.0 / 64.0;

fn run(bus: &mut CommandBus, command: EngineCommand) -> CommandReport {
    bus.dispatch(CommandSource::Editor, command).unwrap()
}

/// Checks that a command can be undone, redone and written to a file.
#[track_caller]
fn round_trip(bus: &mut CommandBus, command: EngineCommand) -> CommandReport {
    let before = bus.document();
    let json = serde_json::to_string(&command).unwrap();
    assert_eq!(serde_json::from_str::<EngineCommand>(&json).unwrap(), command);
    let report = run(bus, command);
    let after = bus.document();
    assert_ne!(before, after);
    run(bus, EngineCommand::Undo);
    assert_eq!(bus.document(), before);
    run(bus, EngineCommand::Redo);
    assert_eq!(bus.document(), after);
    let read = SceneDocument::from_json(&after.to_json().unwrap()).unwrap();
    assert_eq!(SceneDocument::capture(&read.build().unwrap()), after);
    report
}

fn set_animator(bus: &mut CommandBus, id: EntityId, change: impl FnOnce(&mut Animator)) {
    let mut animator = bus.scene().animator(id).unwrap();
    change(&mut animator);
    run(bus, EngineCommand::SetAnimator { id, animator: Some(animator) });
}

fn start(bus: &mut CommandBus) -> Animations {
    bus.begin_play();
    let mut animations = Animations::default();
    animations.start(bus);
    animations
}

fn pass(bus: &mut CommandBus, animations: &mut Animations, ticks: u32) {
    for _ in 0..ticks {
        animations.sync(bus);
        animations.begin_tick();
        animations.tick(TICK);
    }
    animations.show(bus, 1.0).unwrap();
}

/// The right corners of the face: the one at the front, which "Out" moves, and the other.
fn right_side(bus: &CommandBus) -> [Vec3; 2] {
    let id = named(bus, "Face");
    let (rest, _) = bus.scene().mesh(id).unwrap().triangulate();
    let shown = corners(bus, id);
    [1.0, -1.0].map(|z| {
        let place = rest.positions.iter().position(|p| *p == Vec3::new(1.0, 0.0, z)).unwrap();
        shown[place]
    })
}

#[test]
fn shapes_are_imported_set_and_played() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &face());
    let rig = bus.scene().rigs().next().unwrap().1.rig.clone();
    let morphs: Vec<_> = rig.morphs.iter().map(|m| (m.name.as_str(), m.rest)).collect();
    // Weights of the node win over those of the mesh.
    assert_eq!(morphs, [("Up", 0.25), ("Out", 0.0)]);
    assert_eq!(rig.skins[0].ties.shifts.len(), 2);

    // While the scene is edited, the shapes show as they are set.
    let mut animations = Animations::default();
    animations.show_rest(&mut bus).unwrap();
    assert_near(right_side(&bus)[0], Vec3::new(1.0, 0.25, 1.0));
    let set = |weights: &[(&str, f32)]| {
        let morphs = weights.iter().map(|(name, w)| ((*name).to_owned(), *w)).collect();
        EngineCommand::SetMorphs { id: root, morphs: Some(Morphs(morphs)) }
    };
    round_trip(&mut bus, set(&[("Out", 0.5), ("Unknown", 1.0)]));
    let (depth, revision) = (bus.undo_depth(), bus.edits());
    animations.show_rest(&mut bus).unwrap();
    assert_near(right_side(&bus)[0], Vec3::new(2.0, 0.25, 1.0));
    assert_near(right_side(&bus)[1], Vec3::new(1.0, 0.25, -1.0));
    assert_eq!((bus.undo_depth(), bus.edits()), (depth, revision));
    let revision = bus.revision();
    animations.show_rest(&mut bus).unwrap();
    assert_eq!(bus.revision(), revision, "nothing has to be drawn again");
    round_trip(&mut bus, set(&[("Up", 0.0)]));
    animations.show_rest(&mut bus).unwrap();
    assert_near(right_side(&bus)[0], Vec3::new(1.0, 0.0, 1.0));
    assert!(bus.dispatch(CommandSource::Agent, set(&[("Up", f32::NAN)])).is_err());
    animations.end_preview(&mut bus).unwrap();

    // A clip moves them, too: a quarter through "Up" is at 0.25 and "Out" at 0.75.
    let mut animations = start(&mut bus);
    pass(&mut bus, &mut animations, 16);
    assert_near(right_side(&bus)[0], Vec3::new(1.0 + 1.5, 0.25, 1.0));
    // Without one, scripts do.
    animations.play(root, None, true, Some(0.0));
    assert!(animations.set_morph(root, "Up", 2.0));
    assert!(!animations.set_morph(root, "Down", 2.0));
    pass(&mut bus, &mut animations, 1);
    assert_near(right_side(&bus)[0], Vec3::new(1.0, 2.0, 1.0));
    // Another edit does not take that back.
    run(&mut bus, EngineCommand::Rename { id: root, name: "Head".into() });
    pass(&mut bus, &mut animations, 1);
    assert_near(right_side(&bus)[0], Vec3::new(1.0, 2.0, 1.0));
}

#[test]
fn new_points_take_part_in_shapes() {
    let mut bus = CommandBus::default();
    import(&mut bus, &face());
    let id = named(&bus, "Face");
    let op = dcc::DccOp::Subdivide { levels: 2 };
    run(&mut bus, EngineCommand::Dcc(DccCommand { id, op }));
    let mut animations = start(&mut bus);
    pass(&mut bus, &mut animations, 32);
    // Halfway through "Talk", everything on the right is lifted by 0.5, and the middle by 0.25.
    let shown = corners(&bus, id);
    let (rest, _) = bus.scene().mesh(id).unwrap().triangulate();
    for (rest, shown) in rest.positions.iter().zip(shown) {
        let lift = (rest.x + 1.0) / 4.0;
        assert!((shown.y - lift).abs() < 0.08, "{rest} {shown}");
    }
    assert!(animations.take_problems().is_empty());
}

/// A model that is one bone, with clips that move it.
fn walker() -> (CommandBus, EntityId) {
    let ways = [
        // Two metres forwards in 1 s, with a bob of the hips.
        ("Walk", 1.0, vec![[0.0, 1.0, 0.0], [0.0, 1.2, 1.0], [0.0, 1.0, 2.0]]),
        ("Run", 0.5, vec![[0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [0.0, 1.0, 2.0]]),
        ("Side", 1.0, vec![[0.0, 1.0, 0.0], [0.5, 1.0, 0.0], [1.0, 1.0, 0.0]]),
        ("Stand", 1.0, vec![[0.0, 1.0, 0.0]]),
    ];
    let mut clips: Vec<Clip> = ways
        .into_iter()
        .map(|(name, seconds, places)| {
            let last = (places.len() - 1).max(1) as f32;
            let channel = Channel {
                bone: 0,
                property: Property::Translation,
                interpolation: Interpolation::Linear,
                times: (0..places.len()).map(|i| i as f32 / last * seconds).collect(),
                values: places.concat(),
            };
            Clip::new(name, vec![channel])
        })
        .collect();
    // A quarter turn to the left in 1 s.
    let turn = Channel {
        bone: 0,
        property: Property::Rotation,
        interpolation: Interpolation::Linear,
        times: vec![0.0, 1.0],
        values: [Quat::IDENTITY, Quat::from_rotation_y(90f32.to_radians())]
            .map(|q| q.to_array())
            .concat(),
    };
    clips.push(Clip::new("Turn", vec![turn]));
    let bone = |name: &str, parent, translation| Bone {
        name: name.into(),
        parent,
        rest: BonePose { translation, ..BonePose::IDENTITY },
    };
    let rig = Rig {
        bones: vec![bone("Hips", None, Vec3::Y), bone("Head", Some(0), Vec3::Y)],
        clips,
        ..Rig::default()
    };
    let mut bus = CommandBus::default();
    let add = EngineCommand::AddRig { id: None, name: "Walker".into(), rig: Arc::new(rig) };
    let rig = run(&mut bus, add).rigs[0];
    let animator = Animator { clip: Some(0), ..Animator::new(rig) };
    let entity = EntityDesc { animator: Some(animator), ..EntityDesc::empty("Walker") };
    let id = run(&mut bus, EngineCommand::spawn(entity)).created[0];
    (bus, id)
}

fn hips(animations: &Animations, id: EntityId) -> Vec3 {
    animations.bones(id).unwrap()[0].translation.into()
}

fn clip(clip: u32) -> BlendNode {
    BlendNode::Clip { clip, speed: 1.0 }
}

fn parameter(name: &str, value: f32) -> BlendParameter {
    BlendParameter { name: name.into(), value }
}

#[test]
fn root_motion_moves_the_entity_instead_of_the_model() {
    let (mut bus, id) = walker();
    set_animator(&mut bus, id, |a| a.root_motion = Some(0));
    let mut animations = start(&mut bus);
    let mut sum = Ground::NONE;
    let mut go = |bus: &mut CommandBus, animations: &mut Animations, ticks| {
        for _ in 0..ticks {
            pass(bus, animations, 1);
            animations.take_ways(|_, way| sum = sum.then(&way));
        }
        sum
    };
    // Two and a half rounds: 5 m. The hips only go up and down.
    let way = go(&mut bus, &mut animations, 160);
    assert_near(way.shift, Vec3::Z * 5.0);
    assert_near(hips(&animations, id), Vec3::Y * 1.2);
    // Backwards, over the start.
    animations.set_speed(id, -1.0);
    let way = go(&mut bus, &mut animations, 64);
    assert_near(way.shift, Vec3::Z * 3.0);
    // Turns add up, too, and later steps go the new way.
    animations.set_speed(id, 1.0);
    animations.play(id, Some(4), true, Some(0.0));
    let way = go(&mut bus, &mut animations, 64);
    assert!((way.turn.to_degrees() - 90.0).abs() < 0.1, "{way:?}");
    assert_near(way.shift, Vec3::Z * 3.0);
    animations.play(id, Some(0), true, Some(0.0));
    let way = go(&mut bus, &mut animations, 64);
    assert_near(way.shift, Vec3::new(2.0, 0.0, 3.0));
    // A clip that is over stands still.
    animations.play(id, Some(1), false, Some(0.0));
    let way = go(&mut bus, &mut animations, 100);
    assert_near(way.shift, Vec3::new(4.0, 0.0, 3.0));
}

#[test]
fn blend_trees_mix_clips_in_step() {
    let (mut bus, id) = walker();
    set_animator(&mut bus, id, |a| (a.clip, a.root_motion) = (None, Some(0)));
    let line = BlendNode::Line {
        parameter: "speed".into(),
        points: vec![
            LinePoint { at: 0.0, node: clip(3) },
            LinePoint { at: 2.0, node: clip(0) },
            LinePoint { at: 4.0, node: clip(1) },
        ],
    };
    let tree = BlendTree { parameters: vec![parameter("speed", 2.0)], root: line };
    round_trip(&mut bus, EngineCommand::SetBlendTree { id, blend_tree: Some(tree.clone()) });
    let mut animations = start(&mut bus);
    let metres = |bus: &mut CommandBus, animations: &mut Animations| {
        // Without the first ticks, in which the old value still counts.
        pass(bus, animations, 2);
        animations.take_ways(|_, _| {});
        pass(bus, animations, 64);
        let mut shift = Vec3::ZERO;
        animations.take_ways(|_, way| shift = way.shift);
        shift
    };
    assert_near(metres(&mut bus, &mut animations), Vec3::Z * 2.0);
    assert!(animations.set_parameter(id, "speed", 4.0));
    assert_near(metres(&mut bus, &mut animations), Vec3::Z * 4.0);
    // Between walking and running, one round takes 0.75 s and both feet keep in step.
    animations.set_parameter(id, "speed", 3.0);
    assert_near(metres(&mut bus, &mut animations), Vec3::Z * (2.0 / 0.75));
    assert_eq!(animations.tree_seconds(id), Some(0.75));
    animations.set_parameter(id, "speed", -5.0);
    assert_near(metres(&mut bus, &mut animations), Vec3::ZERO);
    assert_eq!(animations.parameter(id, "speed"), Some(-5.0));
    assert!(!animations.set_parameter(id, "height", 1.0));
    // A clip covers the tree, and `None` goes back to it.
    animations.play(id, Some(2), true, Some(0.0));
    assert_near(metres(&mut bus, &mut animations), Vec3::X);
    animations.play(id, None, true, Some(0.0));
    animations.set_parameter(id, "speed", 2.0);
    assert_near(metres(&mut bus, &mut animations), Vec3::Z * 2.0);
    bus.end_play().unwrap();

    // Forwards and to the side.
    let plane = BlendNode::Plane {
        x: "x".into(),
        y: "y".into(),
        points: vec![
            PlanePoint { at: [0.0, 0.0], node: clip(3) },
            PlanePoint { at: [1.0, 0.0], node: clip(2) },
            PlanePoint { at: [0.0, 2.0], node: clip(0) },
        ],
    };
    let parameters = vec![parameter("x", 0.5), parameter("y", 0.0)];
    let blend_tree = Some(BlendTree { parameters, root: plane });
    run(&mut bus, EngineCommand::SetBlendTree { id, blend_tree });
    let mut animations = start(&mut bus);
    assert_near(metres(&mut bus, &mut animations), Vec3::X * 0.5);
    animations.set_parameter(id, "x", 0.0);
    animations.set_parameter(id, "y", 2.0);
    assert_near(metres(&mut bus, &mut animations), Vec3::Z * 2.0);
}

#[test]
fn layers_cover_or_add_parts_of_the_body() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    set_animator(&mut bus, root, |a| a.clip = None);
    let layer = |bone, additive| BlendTree {
        parameters: vec![parameter("bend", 1.0)],
        // The shoulder hops, and the elbow bends.
        root: BlendNode::Layer {
            base: Box::new(clip(2)),
            over: Box::new(clip(0)),
            weight: Some("bend".into()),
            bone,
            additive,
        },
    };
    let mut at_end = |tree: BlendTree, bend: f32| {
        run(&mut bus, EngineCommand::SetBlendTree { id: root, blend_tree: Some(tree) });
        let mut animations = start(&mut bus);
        animations.set_parameter(root, "bend", bend);
        pass(&mut bus, &mut animations, 63);
        let end = hand(&bus);
        bus.end_play().unwrap();
        end
    };
    let near = |a: Vec3, b: Vec3| assert!(a.abs_diff_eq(b, 0.03), "{a} is not {b}");
    // Bone 2 is the elbow. Without a bone, the bending clip also lets the shoulder rest.
    near(at_end(layer(Some(2), false), 1.0), Vec3::new(-1.0, 1.5, 0.0));
    near(at_end(layer(Some(2), false), 0.0), Vec3::new(0.0, 2.5, 0.0));
    near(at_end(layer(None, false), 1.0), Vec3::new(-1.0, 1.0, 0.0));
    near(at_end(layer(None, true), 1.0), Vec3::new(-1.0, 1.5, 0.0));
    let half = 45f32.to_radians();
    near(at_end(layer(None, true), 0.5), Vec3::new(-half.sin(), 1.5 + half.cos(), 0.0));
}

#[test]
fn wrong_trees_and_goals_are_refused() {
    let (mut bus, id) = walker();
    let before = bus.document();
    let line = |points: Vec<(f32, u32)>| BlendNode::Line {
        parameter: "a".into(),
        points: points.into_iter().map(|(at, c)| LinePoint { at, node: clip(c) }).collect(),
    };
    let mut deep = clip(0);
    for _ in 0..8 {
        deep = BlendNode::Line {
            parameter: "a".into(),
            points: vec![LinePoint { at: 0.0, node: deep }],
        };
    }
    let wide = |count: u32| line((0..count).map(|i| (i as f32, 0)).collect());
    let layer = BlendNode::Layer {
        base: Box::new(clip(0)),
        over: Box::new(clip(0)),
        weight: None,
        bone: Some(2),
        additive: false,
    };
    let named = |names: &[&str], root| BlendTree {
        parameters: names.iter().map(|n| parameter(n, 0.0)).collect(),
        root,
    };
    for tree in [
        named(&["a"], clip(5)),
        named(&["a"], BlendNode::Clip { clip: 0, speed: 0.0 }),
        named(&["b"], wide(2)),
        named(&["a", "a"], clip(0)),
        named(&[" "], clip(0)),
        named(&["a"], wide(0)),
        named(&["a"], wide(33)),
        named(&["a"], line(vec![(1.0, 0), (1.0, 1)])),
        named(&["a"], line(vec![(f32::NAN, 0)])),
        named(&["a"], deep),
        named(&["a"], layer),
    ] {
        let command = EngineCommand::SetBlendTree { id, blend_tree: Some(tree.clone()) };
        assert!(bus.dispatch(CommandSource::Agent, command).is_err(), "{tree:?}");
    }
    let other = run(&mut bus, EngineCommand::spawn(EntityDesc::empty("Other"))).created[0];
    let good = Ik::new(id, 1);
    for ik in [
        Ik { turning: 0, ..good },
        Ik { turning: 17, ..good },
        Ik { weight: 1.5, ..good },
        Ik { animator: other, ..good },
        Ik { pole: Some(other), ..good },
    ] {
        let command = EngineCommand::SetIk { id: other, ik: Some(ik) };
        assert!(bus.dispatch(CommandSource::Agent, command).is_err(), "{ik:?}");
    }
    let rig = bus.scene().animator(id).unwrap().rig;
    for attachment in [Attachment { rig, bone: 2 }, Attachment { rig: RigId(99), bone: 0 }] {
        let command = EngineCommand::SetAttachment { id: other, attachment: Some(attachment) };
        assert!(bus.dispatch(CommandSource::Agent, command).is_err());
    }
    let animator = Some(Animator { root_motion: Some(2), ..Animator::new(rig) });
    let command = EngineCommand::SetAnimator { id, animator };
    assert!(bus.dispatch(CommandSource::Agent, command).is_err());
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), before);

    // A rig cannot lose what its users need.
    run(
        &mut bus,
        EngineCommand::SetBlendTree {
            id,
            blend_tree: Some(named(&["a"], line(vec![(0.0, 3), (1.0, 4)]))),
        },
    );
    let mut smaller = bus.scene().rig(rig).unwrap().rig.as_ref().clone();
    smaller.clips.truncate(4);
    let before = bus.document();
    let command = EngineCommand::SetRig { id: rig, rig: Arc::new(smaller) };
    assert!(bus.dispatch(CommandSource::Agent, command.clone()).is_err());
    assert_eq!(bus.document(), before);
    run(&mut bus, EngineCommand::SetBlendTree { id, blend_tree: None });
    round_trip(&mut bus, command);
}

fn spawn_at(bus: &mut CommandBus, name: &str, parent: Option<EntityId>, at: Vec3) -> EntityId {
    let entity = EntityDesc::empty(name).at(Transform::from_translation(at));
    run(bus, EngineCommand::Spawn { id: None, parent, index: None, entity }).created[0]
}

fn place(bus: &CommandBus, id: EntityId) -> Vec3 {
    bus.scene().world_transform(id).unwrap().translation.into()
}

#[test]
fn hands_reach_for_goals() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    // Bones: Armature, Shoulder (at 0), Elbow (at 1 m), Sword (at 2 m).
    let goal = spawn_at(&mut bus, "Goal", None, Vec3::new(1.0, 1.0, 0.0));
    let pole = spawn_at(&mut bus, "Pole", None, Vec3::new(0.0, 0.0, 9.0));
    let ik = Ik { pole: Some(pole), ..Ik::new(root, 3) };
    round_trip(&mut bus, EngineCommand::SetIk { id: goal, ik: Some(ik) });
    set_animator(&mut bus, root, |a| a.clip = None);
    // The model stands somewhere else, turned.
    let transform = Transform::from_translation(Vec3::X * 0.5).with_rotation(turn(30.0));
    run(&mut bus, EngineCommand::SetTransform { id: root, transform });
    let world = |bus: &CommandBus, animations: &Animations, bone: usize| -> Vec3 {
        let place = bus.scene().world_transform(root).unwrap();
        (place * animations.bones(root).unwrap()[bone]).translation.into()
    };
    let mut animations = Animations::default();
    animations.preview(&mut bus, root, 0.0).unwrap();
    assert_near(world(&bus, &animations, 3), Vec3::new(1.0, 1.0, 0.0));
    assert!(world(&bus, &animations, 2).z > 0.5, "the elbow points to the pole");
    assert_near(hand(&bus), Vec3::new(1.0, 1.0, 0.0));
    // The goal can be moved while the preview shows.
    let transform = Transform::from_translation(Vec3::new(0.5, 9.0, 0.0));
    run(&mut bus, EngineCommand::SetTransform { id: goal, transform });
    animations.preview(&mut bus, root, 0.0).unwrap();
    assert_near(world(&bus, &animations, 3), Vec3::new(0.5, 2.0, 0.0));
    animations.end_preview(&mut bus).unwrap();

    // Half of the way, and none of it.
    let transform = Transform::from_translation(Vec3::new(1.0, 1.0, 0.0));
    run(&mut bus, EngineCommand::SetTransform { id: goal, transform });
    let mut animations = start(&mut bus);
    assert!(animations.set_pull(goal, 0.0) && !animations.set_pull(pole, 1.0));
    pass(&mut bus, &mut animations, 1);
    let far = world(&bus, &animations, 3).distance(Vec3::new(1.0, 1.0, 0.0));
    animations.set_pull(goal, 0.5);
    pass(&mut bus, &mut animations, 1);
    let half = world(&bus, &animations, 3).distance(Vec3::new(1.0, 1.0, 0.0));
    assert!(half > 0.05 && half < far, "{half} {far}");
    let now = animations.bone_now(bus.scene(), root, 3).unwrap();
    assert!(now.abs_diff_eq(animations.bones(root).unwrap()[3], 1e-6));

    // Nothing breaks when the animator goes.
    run(&mut bus, EngineCommand::Delete { id: root });
    pass(&mut bus, &mut animations, 1);
    let problems = animations.take_problems();
    assert!(problems.len() == 1 && problems[0].contains("Goal"), "{problems:?}");
}

#[test]
fn a_bone_can_take_the_rotation_of_its_goal() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let goal = spawn_at(&mut bus, "Goal", None, Vec3::new(0.6, 1.0, 0.2));
    let transform = bus.scene().transform(goal).unwrap().with_rotation(turn(70.0));
    run(&mut bus, EngineCommand::SetTransform { id: goal, transform });
    let ik = Ik { align: true, ..Ik::new(root, 3) };
    run(&mut bus, EngineCommand::SetIk { id: goal, ik: Some(ik) });
    let mut animations = Animations::default();
    animations.preview(&mut bus, root, 0.4).unwrap();
    let (_, rotation, at) = animations.bones(root).unwrap()[3].to_scale_rotation_translation();
    assert_near(at, Vec3::new(0.6, 1.0, 0.2));
    assert!(rotation.angle_between(turn(70.0)) < 1e-3, "{rotation}");
}

#[test]
fn things_hang_on_bones() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let rig = bus.scene().animator(root).unwrap().rig;
    let lamp = spawn_at(&mut bus, "Lamp", Some(root), Vec3::Y);
    let bulb = spawn_at(&mut bus, "Bulb", Some(lamp), Vec3::Y);
    // On the elbow, which rests at 1 m and has half the size.
    let attachment = Some(Attachment { rig, bone: 2 });
    round_trip(&mut bus, EngineCommand::SetAttachment { id: lamp, attachment });
    assert_near(place(&bus, lamp), Vec3::Y * 1.5);
    assert_near(place(&bus, bulb), Vec3::Y * 2.0);
    let before = bus.document();

    let mut animations = Animations::default();
    animations.preview(&mut bus, root, 1.0).unwrap();
    assert_near(place(&bus, lamp), Vec3::new(-0.5, 1.0, 0.0));
    assert_near(place(&bus, bulb), Vec3::new(-1.0, 1.0, 0.0));
    let revision = bus.revision();
    animations.preview(&mut bus, root, 1.0).unwrap();
    assert_eq!(bus.revision(), revision);
    animations.end_preview(&mut bus).unwrap();
    assert_near(place(&bus, bulb), Vec3::Y * 2.0);
    assert_eq!(bus.document(), before);

    let mut animations = start(&mut bus);
    pass(&mut bus, &mut animations, 63);
    let shown = place(&bus, lamp);
    assert!(shown.abs_diff_eq(Vec3::new(-0.5, 1.0, 0.0), 0.02), "{shown}");
    // At the end of a tick, scripts and physics see the same.
    animations.show(&mut bus, 0.0).unwrap();
    assert!(!animations.attach(&mut bus));
    let now = bus.scene().current_transform(lamp).unwrap().translation;
    assert_near(now.into(), shown);
    bus.end_play().unwrap();
    assert_eq!(bus.document(), before);

    // Taken off and put elsewhere, it stays where it is.
    let command =
        EngineCommand::Reparent { id: lamp, parent: None, index: None, keep_world_transform: true };
    round_trip(&mut bus, command);
    assert_near(place(&bus, lamp), Vec3::Y * 1.5);
    let command = EngineCommand::Reparent {
        id: lamp,
        parent: Some(root),
        index: None,
        keep_world_transform: true,
    };
    round_trip(&mut bus, command);
    assert_near(place(&bus, lamp), Vec3::Y * 1.5);
    assert_near(bus.scene().transform(lamp).unwrap().translation, Vec3::Y);
    // The rig is still in use.
    run(
        &mut bus,
        EngineCommand::Reparent {
            id: lamp,
            parent: None,
            index: None,
            keep_world_transform: false,
        },
    );
    run(&mut bus, EngineCommand::Delete { id: root });
    assert!(bus.dispatch(CommandSource::Editor, EngineCommand::RemoveRig { id: rig }).is_err());
}

#[test]
fn copies_pull_and_hang_on_their_own() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let rig = bus.scene().animator(root).unwrap().rig;
    // Something on the hand of the arm that guides the same arm's elbow.
    let goal = spawn_at(&mut bus, "Goal", Some(root), Vec3::new(1.0, 1.0, 0.0));
    let ik = Some(Ik { pole: Some(root), ..Ik::new(root, 3) });
    run(&mut bus, EngineCommand::SetIk { id: goal, ik });
    let held = spawn_at(&mut bus, "Held", Some(root), Vec3::ZERO);
    let attachment = Some(Attachment { rig, bone: 3 });
    run(&mut bus, EngineCommand::SetAttachment { id: held, attachment });
    let copy = EngineCommand::duplicate(bus.scene(), root).unwrap();
    let created = run(&mut bus, copy).created;
    let transform = Transform::from_translation(Vec3::X * 10.0);
    run(&mut bus, EngineCommand::SetTransform { id: created[0], transform });
    let new_ik = created.iter().find_map(|&id| bus.scene().ik(id)).unwrap();
    assert_eq!((new_ik.animator, new_ik.pole), (created[0], Some(created[0])));
    let mut animations = start(&mut bus);
    pass(&mut bus, &mut animations, 10);
    assert_near(place(&bus, held), Vec3::new(1.0, 1.0, 0.0));
    let copied = created.iter().find(|&&id| bus.scene().attachment(id).is_some()).unwrap();
    assert_near(place(&bus, *copied), Vec3::new(11.0, 1.0, 0.0));
}

#[test]
fn clips_are_copied_to_other_rigs() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let from = bus.scene().animator(root).unwrap().rig;
    // The same arm at twice the size, with other names.
    let mut rig = bus.scene().rig(from).unwrap().rig.as_ref().clone();
    rig.clips.clear();
    for (bone, name) in rig.bones.iter_mut().zip(["Base", "arm_up", "arm_low", "Blade"]) {
        bone.name = name.into();
        bone.rest.translation *= 2.0;
    }
    let add = EngineCommand::AddRig { id: None, name: "Big".into(), rig: Arc::new(rig) };
    let to = run(&mut bus, add).rigs[0];
    let bones = [["Shoulder", "arm_up"], ["Elbow", "arm_low"]].map(|p| p.map(str::to_owned));
    let command = |clips: Vec<u32>, bones: &[[String; 2]]| EngineCommand::RetargetClips {
        from,
        to,
        clips,
        bones: bones.to_vec(),
    };
    assert!(bus.dispatch(CommandSource::Agent, command(vec![], &[])).is_err());
    assert!(bus.dispatch(CommandSource::Agent, command(vec![7], &bones)).is_err());
    round_trip(&mut bus, command(vec![], &bones));
    round_trip(&mut bus, command(vec![0], &bones));
    let rig = bus.scene().rig(to).unwrap().rig.clone();
    let names: Vec<_> = rig.clips.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Bend", "Slide", "Hop", "Bend 2"]);

    let entity = EntityDesc {
        animator: Some(Animator { clip: Some(0), looped: false, ..Animator::new(to) }),
        ..EntityDesc::empty("Big")
    };
    let big = run(&mut bus, EngineCommand::spawn(entity)).created[0];
    let mut animations = Animations::default();
    let mut blade = |bus: &mut CommandBus, clip| -> Vec3 {
        set_animator(bus, big, |a| a.clip = Some(clip));
        animations.preview(bus, big, 1.0).unwrap();
        animations.bones(big).unwrap()[3].translation.into()
    };
    assert_near(blade(&mut bus, 0), Vec3::new(-2.0, 2.0, 0.0));
    let slide = blade(&mut bus, 1);
    assert!((slide.x - 2.75).abs() < 0.02 && (slide.y - 4.0).abs() < 0.02, "{slide}");
}

/// Places of points of all meshes at some moments of all clips, by the names of entities.
fn dance(bus: &mut CommandBus, root: EntityId, clips: usize) -> Vec<BTreeMap<String, Vec<Vec3>>> {
    let mut animations = Animations::default();
    let mut out = Vec::new();
    let ids: Vec<_> =
        bus.document().entities.iter().map(|r| (r.id, r.entity.name.clone())).collect();
    for clip in 0..clips {
        set_animator(bus, root, |a| a.clip = Some(clip as u32));
        for seconds in [0.0, 0.3, 0.8, 1.0] {
            animations.preview(bus, root, seconds).unwrap();
            assert!(animations.take_problems().is_empty());
            let meshes = ids.iter().filter(|(id, _)| bus.scene().triangles(*id).is_some());
            let sorted = |id| {
                let mut points: Vec<Vec3> = corners(bus, id);
                let key = |p: &Vec3| (p * 100.0).round().to_array().map(|v| v as i32);
                points.sort_by_key(key);
                points.dedup_by_key(|p| key(p));
                points
            };
            out.push(meshes.map(|(id, name)| (name.clone(), sorted(*id))).collect());
        }
    }
    animations.end_preview(bus).unwrap();
    out
}

#[test]
fn exported_models_move_as_before() {
    for (model, clips) in [(arm(), 3), (face(), 2)] {
        let mut bus = CommandBus::default();
        let root = import(&mut bus, &model);
        // Weights that only the mesh itself knows are written, too.
        if clips == 3 {
            let (id, op) = (named(&bus, "Body"), dcc::DccOp::Subdivide { levels: 1 });
            run(&mut bus, EngineCommand::Dcc(DccCommand { id, op }));
        }
        let transform = Transform::from_translation(Vec3::new(0.3, 0.0, 2.0));
        run(&mut bus, EngineCommand::SetTransform { id: root, transform });
        let (glb, warnings) = interchange::export_glb(bus.scene(), None).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        // A second round has to give the same again.
        let mut last = dance(&mut bus, root, clips);
        let mut glb = glb;
        for _ in 0..2 {
            let mut other = CommandBus::default();
            let root = import(&mut other, &glb);
            let rig = other.scene().rigs().next().unwrap().1.rig.clone();
            let names: Vec<_> = rig.clips.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(
                names,
                if clips == 3 { vec!["Bend", "Slide", "Hop"] } else { vec!["Talk", "Grow"] }
            );
            if clips == 2 {
                let morphs: Vec<_> = rig.morphs.iter().map(|m| (m.name.as_str(), m.rest)).collect();
                assert_eq!(morphs, [("Up", 0.25), ("Out", 0.0)]);
            }
            let now = dance(&mut other, root, clips);
            for (i, (a, b)) in last.iter().zip(&now).enumerate() {
                assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
                for (name, points) in a {
                    let missing =
                        points.iter().find(|p| b[name].iter().all(|q| q.distance(**p) > 0.02));
                    assert_eq!(missing, None, "{name} at moment {i}");
                }
            }
            last = now;
            glb = interchange::export_glb(other.scene(), None).unwrap().0;
        }
    }
}

#[test]
fn exports_hold_what_hangs_on_bones_and_say_what_they_lack() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let rig = bus.scene().animator(root).unwrap().rig;
    let cube = EntityDesc {
        attachment: Some(Attachment { rig, bone: 3 }),
        ..EntityDesc::mesh(Primitive::Cube, Material::default()).named("Lamp")
    };
    let add = EngineCommand::Spawn { id: None, parent: Some(root), index: None, entity: cube };
    let lamp = run(&mut bus, add).created[0];
    let (glb, warnings) = interchange::export_glb(bus.scene(), None).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut other = CommandBus::default();
    let copy = import(&mut other, &glb);
    for (bus, root) in [(&mut bus, root), (&mut other, copy)] {
        let mut animations = Animations::default();
        animations.preview(bus, root, 1.0).unwrap();
        let id = if root == copy && bus.scene().attachment(lamp).is_none() {
            named(bus, "Lamp")
        } else {
            lamp
        };
        let shown = match bus.scene().triangles(id) {
            Some(_) => corners(bus, id),
            None => vec![place(bus, id)],
        };
        let middle = shown.iter().sum::<Vec3>() / shown.len() as f32;
        assert_near(middle, Vec3::new(-1.0, 1.0, 0.0));
    }

    let goal = spawn_at(&mut bus, "Goal", None, Vec3::ZERO);
    run(&mut bus, EngineCommand::SetIk { id: goal, ik: Some(Ik::new(root, 3)) });
    set_animator(&mut bus, root, |a| a.root_motion = Some(1));
    let tree = BlendTree { parameters: vec![], root: clip(0) };
    run(&mut bus, EngineCommand::SetBlendTree { id: root, blend_tree: Some(tree) });
    let (_, warnings) = interchange::export_glb(bus.scene(), None).unwrap();
    for (what, who) in [("kinematics", "Goal"), ("root motion", "Arm"), ("blend trees", "Arm")] {
        let is_it = |w: &String| w.contains(what) && w.contains(who);
        assert!(warnings.iter().any(is_it), "{what}: {warnings:?}");
    }
    // A mesh alone has no bones to take along.
    let body = named(&bus, "Body");
    let (glb, warnings) = interchange::export_glb(bus.scene(), Some(body)).unwrap();
    assert!(warnings.len() == 1 && warnings[0].contains("Body"), "{warnings:?}");
    let mut other = CommandBus::default();
    import(&mut other, &glb);
    assert_eq!(other.scene().rigs().count(), 0);
}

#[test]
fn damaged_shapes_are_refused_or_safe() {
    let (json, bin) = unpack(&face());
    let scene = Scene::default();
    let import = |json: &str, bin: &[u8]| {
        interchange::import_glb(&scene, &pack(json.to_owned(), bin), "Wrong")
    };
    assert!(import(&json, &bin).is_ok());
    for (from, to) in [
        // Weights that do not fit the number of shapes, and shapes with too few points.
        (r#""count":4,"type":"SCALAR""#, r#""count":3,"type":"SCALAR""#),
        (r#""count":4,"type":"VEC3","min":[0"#, r#""count":3,"type":"VEC3","min":[0"#),
    ] {
        assert!(json.contains(from), "{from}");
        assert!(import(&json.replace(from, to), &bin).is_err(), "{to}");
    }
    // Names are optional and may be anything.
    for names in [r#"["Up"]"#, r#"[1,2]"#, r#""no""#] {
        import(&json.replace(r#"["Up","Out"]"#, names), &bin).unwrap();
    }
    for i in 0..bin.len() {
        let mut wrong = bin.clone();
        wrong[i] = !wrong[i];
        let Ok(command) = import(&json, &wrong) else { continue };
        let mut bus = CommandBus::default();
        let Ok(report) = bus.dispatch(CommandSource::Editor, command) else { continue };
        let mut animations = Animations::default();
        animations.preview(&mut bus, report.created[0], 0.7).unwrap();
        animations.show_rest(&mut bus).unwrap();
    }
}

/// Blender leaves out the data of accessors that are all zeros, which glTF allows: here for a
/// shape that turns no normals, and for one that moves nothing at all.
#[test]
fn accessors_without_data_stand_for_zeros() {
    let (json, bin) = unpack(&face());
    for (target, moved) in [("NORMAL", 2), ("POSITION", 0)] {
        let mut root: serde_json::Value = serde_json::from_str(&json).unwrap();
        let accessors = root["accessors"].as_array_mut().unwrap();
        accessors.push(serde_json::json!({"componentType": 5126, "count": 4, "type": "VEC3"}));
        let zeros = accessors.len() - 1;
        root["meshes"][0]["primitives"][0]["targets"][0][target] = zeros.into();
        let mut bus = CommandBus::default();
        import(&mut bus, &pack(root.to_string(), &bin));
        let (_, asset) = bus.scene().rigs().next().unwrap();
        let up = asset.rig.skins[0].ties.shifts.iter().find(|s| s.morph == 0);
        assert_eq!(up.map_or(0, |s| s.points.len()), moved, "{target}");
    }
}
