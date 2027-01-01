//! Imports an animated model, plays it, and checks where its points end up.

mod common;

use aether_animation::Animations;
use aether_core::glam::Vec3;
use aether_core::*;
use common::*;

const TICK: f32 = 1.0 / 64.0;

fn run(bus: &mut CommandBus, command: EngineCommand) -> CommandReport {
    bus.dispatch(CommandSource::Editor, command).unwrap()
}

/// Imports the arm and plays one of its clips.
fn playing(clip: u32, change: impl FnOnce(&mut Animator)) -> (CommandBus, Animations, EntityId) {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let mut animator = bus.scene().animator(root).unwrap();
    animator.clip = Some(clip);
    change(&mut animator);
    run(&mut bus, EngineCommand::SetAnimator { id: root, animator: Some(animator) });
    bus.begin_play();
    let mut animations = Animations::default();
    animations.start(&bus);
    (bus, animations, root)
}

fn pass(bus: &mut CommandBus, animations: &mut Animations, ticks: u32) {
    for _ in 0..ticks {
        animations.sync(bus);
        animations.tick(TICK);
    }
    animations.show(bus, 1.0).unwrap();
}

#[test]
fn importing_builds_a_rig_in_one_undo_step() {
    let mut bus = CommandBus::default();
    let empty = bus.document();
    let root = import(&mut bus, &arm());
    let scene = bus.scene();
    let (rig_id, asset) = scene.rigs().next().unwrap();
    let rig = &asset.rig;
    let names: Vec<_> = rig.bones.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["Armature", "Shoulder", "Elbow", "Sword"]);
    let clips: Vec<_> = rig.clips.iter().map(|c| (c.name.as_str(), c.seconds())).collect();
    assert_eq!(clips, [("Bend", 1.0), ("Slide", 2.0), ("Hop", 1.0)]);
    assert_eq!(scene.animator(root), Some(Animator { clip: Some(0), ..Animator::new(rig_id) }));

    // Bones are no entities.
    let count = bus.document().entities.len();
    assert_eq!(count, 4, "the model with its body, sword and rock");
    let (body, sword, rock) = (named(&bus, "Body"), named(&bus, "Sword"), named(&bus, "Rock"));
    let skin = |id| scene.skin(id).map(|s: Skinned| rig.skins[s.skin as usize].clone());
    assert_eq!(skin(body).unwrap().ties.weights.len(), 12);
    assert!(skin(sword).unwrap().ties.weights.is_empty());
    assert!(skin(rock).is_none());
    // At rest everything is where the file has it. The place of the skinned node is ignored.
    assert_near(hand(&bus), Vec3::Y * 2.0);
    assert_near(
        corners(&bus, sword).iter().copied().reduce(Vec3::max).unwrap(),
        Vec3::new(0.5, 2.5, 0.0),
    );
    assert_near(corners(&bus, rock).iter().copied().reduce(Vec3::min).unwrap(), Vec3::X * 5.0);

    let imported = bus.document();
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), empty);
    run(&mut bus, EngineCommand::Redo);
    assert_eq!(bus.document(), imported);
    let read = SceneDocument::from_json(&imported.to_json().unwrap()).unwrap();
    assert_eq!(read, imported);
    assert_eq!(SceneDocument::capture(&read.build().unwrap()), imported);
}

#[test]
fn clips_move_meshes_as_the_file_says() {
    let near = |clip, ticks, wanted| {
        let (mut bus, mut animations, _) = playing(clip, |a| a.looped = false);
        pass(&mut bus, &mut animations, ticks);
        assert_near(hand(&bus), wanted);
        (bus, animations)
    };
    // The hand is 2 above the elbow, which is 2 above the ground, all at half size.
    near(0, 0, Vec3::new(0.0, 2.0, 0.0));
    let angle = 45f32.to_radians();
    near(0, 32, Vec3::new(-angle.sin(), 1.0 + angle.cos(), 0.0));
    let (bus, _) = near(0, 64, Vec3::new(-1.0, 1.0, 0.0));
    // The sword goes with the hand: its tip pointed up, and now points to the side.
    let tip = corners(&bus, named(&bus, "Sword"));
    assert!(tip.iter().any(|p| p.abs_diff_eq(Vec3::new(-1.5, 1.0, 0.0), 2e-3)), "{tip:?}");
    // The middle follows both bones half: one half stays, the other turns about the elbow.
    let body = named(&bus, "Body");
    let (rest, _) = bus.scene().mesh(body).unwrap().triangulate();
    let shown = corners(&bus, body);
    let middle = rest.positions.iter().position(|p| p.abs_diff_eq(Vec3::new(0.2, 2.0, 0.2), 1e-6));
    assert_near(shown[middle.unwrap()], Vec3::new(0.05, 1.05, 0.1));
    // It stays at the end.
    near(0, 200, Vec3::new(-1.0, 1.0, 0.0));

    // Halfway: 0 and 4 with a tangent of 3 at the start, so 2 + 3 * 2 / 8.
    near(1, 64, Vec3::new((2.0 + 0.75) / 2.0, 2.0, 0.0));
    near(2, 31, Vec3::new(0.0, 2.0, 0.0));
    near(2, 33, Vec3::new(0.0, 2.5, 0.0));
}

#[test]
fn speed_and_loops_are_kept() {
    let (mut bus, mut animations, _) = playing(0, |a| a.speed = 2.0);
    // 48 ticks at double speed are 1.5 s, which is half of the second round.
    pass(&mut bus, &mut animations, 48);
    let angle = 45f32.to_radians();
    assert_near(hand(&bus), Vec3::new(-angle.sin(), 1.0 + angle.cos(), 0.0));

    let (mut bus, mut animations, root) = playing(0, |a| {
        a.speed = -1.0;
        a.looped = false;
    });
    animations.show(&mut bus, 1.0).unwrap();
    assert_near(hand(&bus), Vec3::new(-1.0, 1.0, 0.0));
    assert_eq!(animations.playing(root), Some(0));
    pass(&mut bus, &mut animations, 70);
    assert_near(hand(&bus), Vec3::Y * 2.0);
    assert_eq!(animations.playing(root), None);
}

#[test]
fn clips_fade_into_each_other() {
    let (mut bus, mut animations, root) = playing(2, |a| a.looped = false);
    pass(&mut bus, &mut animations, 64);
    assert_near(hand(&bus), Vec3::Y * 2.5);
    // Half a second into a fade of one second, the shoulder is halfway down again.
    animations.play(root, None, true, Some(1.0));
    pass(&mut bus, &mut animations, 32);
    assert_near(hand(&bus), Vec3::Y * 2.25);
    pass(&mut bus, &mut animations, 32);
    assert_near(hand(&bus), Vec3::Y * 2.0);

    // Many changes in a row neither fail nor jump.
    let mut last = hand(&bus);
    for i in 0..200 {
        animations.play(root, Some(i / 5 % 2), true, Some(0.5));
        pass(&mut bus, &mut animations, 1);
        let now = hand(&bus);
        assert!(now.distance(last) < 0.3, "{last} to {now} in tick {i}");
        last = now;
    }

    // An edited component fades, too, and between ticks the pose is in between.
    let mut animator = bus.scene().animator(root).unwrap();
    (animator.clip, animator.fade) = (Some(0), 0.0);
    run(&mut bus, EngineCommand::SetAnimator { id: root, animator: Some(animator) });
    animations.sync(&bus);
    assert_eq!(animations.playing(root), Some(0));
    pass(&mut bus, &mut animations, 1);
    let end = hand(&bus);
    animations.show(&mut bus, 0.0).unwrap();
    assert_near(hand(&bus), Vec3::Y * 2.0);
    animations.show(&mut bus, 0.5).unwrap();
    assert!(hand(&bus).x < 0.0 && hand(&bus).x > end.x);
}

#[test]
fn stopping_restores_the_scene() {
    let (mut bus, mut animations, _) = playing(0, |_| {});
    let edited = bus.document();
    pass(&mut bus, &mut animations, 40);
    assert_eq!(bus.document(), edited);
    bus.end_play().unwrap();
    animations.stop();
    assert_near(hand(&bus), Vec3::Y * 2.0);
    assert_eq!(bus.document(), edited);
}

#[test]
fn previews_are_no_edits() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    bus.mark_saved();
    let (before, depth, edits) = (bus.document(), bus.undo_depth(), bus.edits());
    let mut animations = Animations::default();
    animations.preview(&mut bus, root, 1.0).unwrap();
    assert_near(hand(&bus), Vec3::new(-1.0, 1.0, 0.0));
    assert_eq!((bus.undo_depth(), bus.edits(), bus.is_dirty()), (depth, edits, false));
    assert_eq!(bus.document(), before);

    // Nothing moves, so nothing has to be drawn again.
    let revision = bus.revision();
    animations.preview(&mut bus, root, 1.0).unwrap();
    assert_eq!(bus.revision(), revision);

    // An edit in between does not disturb it.
    let body = named(&bus, "Body");
    run(&mut bus, EngineCommand::Rename { id: body, name: "Body".into() });
    animations.preview(&mut bus, root, 1.0).unwrap();
    assert_near(hand(&bus), Vec3::new(-1.0, 1.0, 0.0));

    animations.end_preview(&mut bus).unwrap();
    assert_near(hand(&bus), Vec3::Y * 2.0);
    animations.preview(&mut bus, root, 1.0).unwrap();
    run(&mut bus, EngineCommand::Delete { id: root });
    animations.preview(&mut bus, root, 0.5).unwrap();
    animations.end_preview(&mut bus).unwrap();
    bus.begin_play();
    assert!(bus.preview(|_| ()).is_err());
}

#[test]
fn copies_move_on_their_own() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let copy = EngineCommand::duplicate(bus.scene(), root).unwrap();
    let copy = run(&mut bus, copy).created[0];
    let animator = bus.scene().animator(copy).map(|a| Animator { clip: None, ..a });
    run(&mut bus, EngineCommand::SetAnimator { id: copy, animator });
    let mut animations = Animations::default();
    bus.begin_play();
    animations.start(&bus);
    assert_eq!(animations.counts(), (2, 4));
    pass(&mut bus, &mut animations, 32);
    let bodies: Vec<_> = bus.document().entities;
    let bodies: Vec<_> = bodies.iter().filter(|r| r.entity.skin.is_some()).map(|r| r.id).collect();
    assert_eq!(bodies.len(), 4);
    let low = |id| corners(&bus, id).iter().copied().reduce(Vec3::min).unwrap().x;
    assert!(
        low(bodies[0]) < -0.5 && low(bodies[2]) > -0.2,
        "{} {}",
        low(bodies[0]),
        low(bodies[2])
    );
}

#[test]
fn meshes_follow_their_bones_after_their_points_were_edited() {
    let mut bus = CommandBus::default();
    import(&mut bus, &arm());
    let body = named(&bus, "Body");
    let edit = |bus: &mut CommandBus, op| {
        run(bus, EngineCommand::Dcc(DccCommand { id: body, op }));
    };
    let before = bus.document();
    // The top of the arm, which follows the elbow alone.
    edit(&mut bus, dcc::DccOp::Select(dcc::SelectAction::Mode { mode: dcc::SelectMode::Face }));
    let combine = dcc::Combine::Replace;
    let action = dcc::SelectAction::Normal { direction: Vec3::Y, max_angle_degrees: 1.0, combine };
    edit(&mut bus, dcc::DccOp::Select(action));
    edit(&mut bus, dcc::DccOp::Inset { thickness: 0.1, depth: 0.0, individual: false });
    edit(&mut bus, dcc::DccOp::Subdivide { levels: 1 });
    let mesh = bus.scene().mesh(body).unwrap();
    assert!(mesh.ties().unwrap().weights.len() > 40);
    let edited = bus.document();
    let read = SceneDocument::from_json(&edited.to_json().unwrap()).unwrap();
    assert_eq!(SceneDocument::capture(&read.build().unwrap()), edited);

    bus.begin_play();
    let mut animations = Animations::default();
    animations.start(&bus);
    let mut animate = |bus: &mut CommandBus, ticks| {
        pass(bus, &mut animations, ticks);
        assert!(animations.take_problems().is_empty());
        hand(bus)
    };
    let end = animate(&mut bus, 63);
    assert!(end.abs_diff_eq(Vec3::new(-1.0, 1.0, 0.0), 0.05), "{end}");
    // An edit while it plays counts at once.
    edit(&mut bus, dcc::DccOp::Subdivide { levels: 1 });
    let end = animate(&mut bus, 0);
    assert!(end.abs_diff_eq(Vec3::new(-1.0, 1.0, 0.0), 0.05), "{end}");
    bus.end_play().unwrap();
    for _ in 0..4 {
        run(&mut bus, EngineCommand::Undo);
    }
    assert_eq!(bus.document(), before);
    assert_eq!(bus.scene().mesh(body).unwrap().ties(), None);
}

#[test]
fn meshes_with_other_points_stay_as_they_are() {
    let (mut bus, mut animations, _) = playing(0, |_| {});
    let body = named(&bus, "Body");
    pass(&mut bus, &mut animations, 1);
    assert!(animations.take_problems().is_empty());
    // Nobody knows how this one should move.
    let mesh = dcc::Shape::CUBE.build().unwrap();
    run(&mut bus, EngineCommand::SetMesh { id: body, mesh: Some(mesh.into()) });
    let rest = corners(&bus, body);
    pass(&mut bus, &mut animations, 30);
    pass(&mut bus, &mut animations, 30);
    let problems = animations.take_problems();
    assert!(problems.len() == 1 && problems[0].contains("Body"), "{problems:?}");
    assert_eq!(corners(&bus, body), rest);
}

#[test]
fn wrong_components_are_refused() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let animator = bus.scene().animator(root).unwrap();
    let body = named(&bus, "Body");
    let before = bus.document();
    let set = |change: fn(&mut Animator)| {
        let mut wrong = animator;
        change(&mut wrong);
        EngineCommand::SetAnimator { id: root, animator: Some(wrong) }
    };
    let rig = animator.rig;
    for command in [
        set(|a| a.clip = Some(3)),
        set(|a| a.speed = f32::NAN),
        set(|a| a.speed = 11.0),
        set(|a| a.fade = -1.0),
        set(|a| a.rig = RigId(999)),
        EngineCommand::SetSkin { id: body, skin: Some(Skinned { rig, skin: 2 }) },
        EngineCommand::RemoveRig { id: rig },
    ] {
        assert!(bus.dispatch(CommandSource::Editor, command.clone()).is_err(), "{command:?}");
    }
    assert_eq!(bus.document(), before);

    run(&mut bus, EngineCommand::Delete { id: root });
    run(&mut bus, EngineCommand::RemoveRig { id: rig });
    assert_eq!(bus.scene().rigs().count(), 0);
    run(&mut bus, EngineCommand::Undo);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), before);
}

#[test]
fn files_of_older_versions_open() {
    for version in 1..=5 {
        let json = format!(
            r#"{{"version":{version},"name":"Old","entities":[{{"id":3,"index":0,"name":"Box","mesh":"cube"}}]}}"#
        );
        let document = SceneDocument::from_json(&json).unwrap();
        assert_eq!(document.version, 6);
        assert!(!document.to_json().unwrap().contains("rigs"));
        document.build().unwrap();
    }
    let too_new =
        format!(r#"{{"version":{},"name":"New","entities":[]}}"#, SceneDocument::VERSION + 1);
    assert!(SceneDocument::from_json(&too_new).is_err());
}

#[test]
fn damaged_files_are_refused_or_safe() {
    let (json, bin) = unpack(&arm());
    let scene = Scene::default();
    let import = |json: &str, bin: &[u8]| {
        interchange::import_glb(&scene, &pack(json.to_owned(), bin), "Wrong")
    };
    assert!(import(&json, &bin).is_ok());
    for (from, to) in [
        // Joints that are floats, times that are vectors, turns with three numbers.
        (
            r#""componentType":5121,"count":12,"type":"VEC4"}"#,
            r#""componentType":5126,"count":12,"type":"VEC4"}"#,
        ),
        (r#""count":2,"type":"SCALAR""#, r#""count":2,"type":"VEC3""#),
        (r#""count":2,"type":"VEC4""#, r#""count":2,"type":"VEC3""#),
        // Too many and too few keys, matrices and weights.
        (r#""count":2,"type":"SCALAR""#, r#""count":0,"type":"SCALAR""#),
        (r#""count":2,"type":"SCALAR""#, r#""count":4000000000,"type":"SCALAR""#),
        (r#""count":2,"type":"VEC4""#, r#""count":1,"type":"VEC4""#),
        (r#""count":2,"type":"MAT4""#, r#""count":1,"type":"MAT4""#),
        // A joint that the skin does not have.
        (r#""joints":[2,1]"#, r#""joints":[2]"#),
    ] {
        assert!(json.contains(from), "{from}");
        assert!(import(&json.replace(from, to), &bin).is_err(), "{to}");
    }
    assert!(import(&json, &bin[..bin.len() / 2]).is_err());
    // Whatever is read from wrong bytes has to play without a panic.
    for i in 0..bin.len() {
        let mut wrong = bin.clone();
        wrong[i] = !wrong[i];
        let Ok(command) = import(&json, &wrong) else { continue };
        let mut bus = CommandBus::default();
        let Ok(report) = bus.dispatch(CommandSource::Editor, command) else { continue };
        let mut animations = Animations::default();
        for seconds in [0.0, 0.7] {
            animations.preview(&mut bus, report.created[0], seconds).unwrap();
        }
    }
}
