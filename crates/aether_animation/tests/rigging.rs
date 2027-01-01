//! Skeletons made and changed in the editor, in scenes that play.

mod common;

use aether_animation::Animations;
use aether_core::asset::Rig;
use aether_core::dcc::rigging::*;
use aether_core::dcc::sculpt::Falloff;
use aether_core::dcc::{DccOp, Shape};
use aether_core::glam::{Quat, Vec3};
use aether_core::*;
use common::*;

fn run(bus: &mut CommandBus, command: EngineCommand) -> CommandReport {
    bus.dispatch(CommandSource::Editor, command).unwrap()
}

/// Checks that a command can be written, undone exactly and redone.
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

fn rig_of(bus: &CommandBus, id: RigId) -> Rig {
    bus.scene().rig(id).unwrap().rig.as_ref().clone()
}

fn bone(name: &str, parent: Option<u16>, translation: Vec3) -> NewBone {
    NewBone { name: name.into(), parent, translation, rotation: Quat::IDENTITY }
}

/// Every point of a mesh as a clip shows it, without its animator's scene being played.
fn shown(bus: &mut CommandBus, root: EntityId, clip: u32, seconds: f32) -> Vec<Vec3> {
    let mut animator = bus.scene().animator(root).unwrap();
    animator.clip = Some(clip);
    run(bus, EngineCommand::SetAnimator { id: root, animator: Some(animator) });
    let mut animations = Animations::default();
    animations.preview(bus, root, seconds).unwrap();
    assert!(animations.take_problems().is_empty());
    let out = corners(bus, named(bus, "Body"));
    animations.end_preview(bus).unwrap();
    out
}

#[test]
fn a_mesh_gets_a_skeleton_of_its_own() {
    let mut bus = CommandBus::default();
    let mesh = EngineCommand::CreateMesh(CreateMesh {
        id: None,
        parent: None,
        name: Some("Worm".into()),
        shape: Shape::Cylinder { radius: 0.2, height: 2.0, segments: 16 },
        transform: Transform::from_translation(Vec3::new(3.0, 1.0, 0.0)),
        material: Material::default(),
    });
    let id = run(&mut bus, mesh).created[0];
    let bones = vec![bone("Low", None, Vec3::NEG_Y), bone("High", Some(0), Vec3::Y)];
    let create = EngineCommand::CreateRig { id: None, name: "Worm".into(), bones };
    let rig = round_trip(&mut bus, create).rigs[0];
    let weigh = |bone, change| EngineCommand::EditWeights(EditWeights { id, bone, change });
    let all = WeightEdit::Set { weight: 1.0 };
    let error = bus.dispatch(CommandSource::Agent, weigh(0, all.clone())).unwrap_err();
    assert!(error.to_string().contains("bind_skin"), "{error}");

    round_trip(&mut bus, EngineCommand::BindSkin { id, rig });
    assert_eq!(bus.scene().skin(id), Some(Skinned { rig, skin: 0 }));
    assert_eq!(bus.scene().animator(id).unwrap().rig, rig);
    // Tying it again uses the same skin.
    run(&mut bus, EngineCommand::BindSkin { id, rig });
    assert_eq!(rig_of(&bus, rig).skins.len(), 1);

    // A new bone takes no part until it is painted.
    let edits = vec![RigEdit::AddBone(bone("Tip", Some(1), Vec3::Y * 0.5))];
    round_trip(&mut bus, EngineCommand::EditRig { id: rig, edits });
    let of = |bus: &CommandBus, bone: u16| -> f32 {
        let ties = bus.scene().ties_of(id).unwrap();
        let parts = ties.weights.iter().flat_map(|w| std::iter::zip(w.bones, w.weights));
        parts.filter(|(b, _)| *b == bone).map(|(_, w)| f32::from(w)).sum()
    };
    assert_eq!(of(&bus, 2), 0.0);
    let stroke = |points, brush| {
        let (radius, strength, falloff) = (0.5, 0.8, Falloff::Linear);
        WeightEdit::Paint(WeightStroke { brush, radius, strength, falloff, points })
    };
    let top = vec![Vec3::Y, Vec3::new(0.1, 1.0, 0.0)];
    round_trip(&mut bus, weigh(2, stroke(top.clone(), PaintWeights::Add)));
    let painted = of(&bus, 2);
    assert!(painted > 0.0);
    round_trip(&mut bus, weigh(2, stroke(top, PaintWeights::Subtract)));
    assert!(of(&bus, 2) < painted);
    round_trip(&mut bus, weigh(0, all));
    assert_eq!(of(&bus, 2), 0.0);
    // Without the last weight of a bone, the one above takes over.
    round_trip(&mut bus, weigh(0, WeightEdit::Set { weight: 0.0 }));
    assert_eq!(of(&bus, 0), 0.0);
}

#[test]
fn weights_worked_out_in_steps_are_the_same() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let rig = bus.scene().animator(root).unwrap().rig;
    let id = named(&bus, "Body");
    let mut job = SkinJob::new(bus.scene(), id, rig).unwrap();
    let stale = SkinJob::new(bus.scene(), id, rig).unwrap();
    let mut progress = 0.0;
    while !job.advance() {
        assert!(job.progress() >= progress && job.progress() < 1.0);
        progress = job.progress();
        assert!(job.is_current(bus.scene()));
    }
    let command = job.finish(bus.scene()).unwrap();
    let before = bus.document();
    round_trip(&mut bus, command);
    let in_steps = bus.document();
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), before);
    run(&mut bus, EngineCommand::BindSkin { id, rig });
    assert_eq!(bus.document(), in_steps);
    // A job for a mesh that has changed since does not write over it.
    assert!(!stale.is_current(bus.scene()));
    assert!(stale.finish(bus.scene()).is_err());
}

#[test]
fn clips_are_recorded_and_play_like_imported_ones() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let animator = bus.scene().animator(root).unwrap();
    let rig = animator.rig;
    let edit = |edits| EngineCommand::EditClips { id: rig, edits };
    let count = rig_of(&bus, rig).clips.len() as u32;
    let add = ClipEdit::AddClip { name: "Wave".into(), copy: None };
    round_trip(&mut bus, edit(vec![add]));
    let key = |degrees: f32| BoneKey {
        bone: 2,
        translation: None,
        rotation: Some(Quat::from_rotation_z(degrees.to_radians())),
        scale: None,
    };
    let set = |time, degrees| ClipEdit::SetKeys {
        clip: count,
        time,
        bones: vec![key(degrees)],
        shapes: vec![],
        settings: Vec::new(),
    };
    let still = shown(&mut bus, root, count, 0.0);
    // A recording is one step, and so is a pose that is dragged into place.
    let recording = (0..=30).map(|i| set(i as f32 / 30.0, i as f32 * 3.0)).collect();
    round_trip(&mut bus, edit(recording));
    let before = bus.document();
    let depth = bus.undo_depth();
    for degrees in [10.0, 200.0, 45.0] {
        let drag = edit(vec![set(0.5, degrees)]);
        bus.dispatch_gesture(CommandSource::Editor, drag, Some(9)).unwrap();
    }
    assert_eq!(bus.undo_depth(), depth + 1);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), before);

    // The unsaved pose looks as it will once it is a key, and changes nothing.
    let mut animations = Animations::default();
    let mut bent = rig_of(&bus, rig).bones[2].rest;
    bent.rotation = Quat::from_rotation_z(60f32.to_radians());
    animations.preview_pose(&mut bus, root, Some(count), 1.0, &[(2, bent)], &[]).unwrap();
    let body = named(&bus, "Body");
    let posed = corners(&bus, body);
    assert_eq!(bus.document(), before);
    animations.end_preview(&mut bus).unwrap();
    run(&mut bus, edit(vec![set(1.0, 60.0)]));
    let keyed = shown(&mut bus, root, count, 1.0);
    posed.iter().zip(&keyed).for_each(|(a, b)| assert_near(*a, *b));
    assert!(still.iter().zip(&keyed).any(|(a, b)| a.distance(*b) > 0.3));

    // It plays in a game that was saved and loaded.
    let saved = SceneDocument::from_json(&bus.document().to_json().unwrap()).unwrap();
    run(&mut bus, EngineCommand::LoadScene { scene: saved });
    let mut playing = Animations::default();
    bus.begin_play();
    playing.start(&bus);
    (0..60).for_each(|_| playing.tick(0.5 / 60.0));
    playing.show(&mut bus, 1.0).unwrap();
    let half = corners(&bus, body);
    assert!(half.iter().zip(&still).any(|(a, b)| a.distance(*b) > 0.1));
}

/// By hand, from the first key to the game that plays them.
#[test]
fn shapes_are_keyed_shown_and_played() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &face());
    let id = bus.scene().animator(root).unwrap().rig;
    let edit = |edits| EngineCommand::EditClips { id, edits };
    let count = rig_of(&bus, id).clips.len() as u32;
    round_trip(&mut bus, edit(vec![ClipEdit::AddClip { name: "Wink".into(), copy: None }]));
    // "Up" lifts everything by its weight.
    let set = |time, weight| {
        let (bones, shapes) = (vec![], vec![ShapeKey { shape: 0, weight }]);
        ClipEdit::SetKeys { clip: count, time, bones, shapes, settings: Vec::new() }
    };
    let corner = |bus: &CommandBus| {
        let points = corners(bus, named(bus, "Face"));
        points.iter().map(|p| p.y).fold(f32::MIN, f32::max)
    };
    round_trip(&mut bus, edit(vec![set(0.0, 0.0)]));

    // A weight without a key is shown, but changes nothing.
    let before = bus.document();
    let mut animations = Animations::default();
    animations.preview_pose(&mut bus, root, Some(count), 1.0, &[], &[(0, 0.75)]).unwrap();
    assert!((corner(&bus) - 0.75).abs() < 1e-5);
    assert_eq!(bus.document(), before);
    animations.end_preview(&mut bus).unwrap();

    // Dragging a slider is one step, and undo takes all of it back.
    let depth = bus.undo_depth();
    for weight in [0.2, 0.9, 1.0] {
        let drag = edit(vec![set(1.0, weight)]);
        bus.dispatch_gesture(CommandSource::Editor, drag, Some(4)).unwrap();
    }
    assert_eq!(bus.undo_depth(), depth + 1);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), before);
    run(&mut bus, EngineCommand::Redo);
    let (bones, shapes) = (vec![], vec![0]);
    let shift =
        ClipEdit::MoveKeys { clip: count, from: 1.0, to: 2.0, bones, shapes, settings: Vec::new() };
    round_trip(&mut bus, edit(vec![shift]));

    // The keys are saved with the scene, and play in it.
    let animator = Animator { clip: Some(count), ..bus.scene().animator(root).unwrap() };
    run(&mut bus, EngineCommand::SetAnimator { id: root, animator: Some(animator) });
    let saved = SceneDocument::from_json(&bus.document().to_json().unwrap()).unwrap();
    run(&mut bus, EngineCommand::LoadScene { scene: saved });
    let mut playing = Animations::default();
    bus.begin_play();
    playing.start(&bus);
    (0..60).for_each(|_| playing.tick(1.0 / 60.0));
    playing.show(&mut bus, 1.0).unwrap();
    assert!((corner(&bus) - 0.5).abs() < 0.01, "{}", corner(&bus));
}

#[test]
fn whatever_plays_clips_follows_them() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let animator = bus.scene().animator(root).unwrap();
    let rig = animator.rig;
    let edit = |edits| EngineCommand::EditClips { id: rig, edits };
    run(
        &mut bus,
        EngineCommand::SetAnimator {
            id: root,
            animator: Some(Animator { clip: Some(2), ..animator }),
        },
    );
    let clip = |clip| BlendNode::Clip { clip, speed: 1.0 };
    let tree = |a, b| BlendNode::Layer {
        base: Box::new(clip(a)),
        over: Box::new(clip(b)),
        weight: None,
        bone: None,
        additive: false,
    };
    let blend_tree = Some(BlendTree { parameters: Vec::new(), root: tree(1, 2) });
    run(&mut bus, EngineCommand::SetBlendTree { id: root, blend_tree });
    round_trip(&mut bus, edit(vec![ClipEdit::RemoveClip { clip: 0 }]));
    assert_eq!(bus.scene().animator(root).unwrap().clip, Some(1));
    assert_eq!(bus.scene().blend_tree(root).unwrap().root, tree(0, 1));
    // One that a blend tree needs stays, and nothing changes.
    let before = bus.document();
    let remove = || edit(vec![ClipEdit::RemoveClip { clip: 1 }]);
    let error = bus.dispatch(CommandSource::Agent, remove()).unwrap_err();
    assert!(error.to_string().contains("blend tree"), "{error}");
    assert_eq!(bus.document(), before);
    run(&mut bus, EngineCommand::SetBlendTree { id: root, blend_tree: None });
    round_trip(&mut bus, remove());
    assert_eq!(bus.scene().animator(root).unwrap().clip, None);
}

/// How long the main thread has to stand still. Run with `--release --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn time_that_tying_takes_from_the_main_thread() {
    let mut bus = CommandBus::default();
    let mesh = EngineCommand::CreateMesh(CreateMesh {
        id: None,
        parent: None,
        name: None,
        shape: Shape::Cylinder { radius: 0.3, height: 3.0, segments: 48 },
        transform: Transform::IDENTITY,
        material: Material::default(),
    });
    let id = run(&mut bus, mesh).created[0];
    for _ in 0..2 {
        run(&mut bus, EngineCommand::Dcc(DccCommand { id, op: DccOp::Subdivide { levels: 2 } }));
    }
    let bones = (0..20u16).map(|i| {
        let at = if i == 0 { Vec3::NEG_Y * 1.5 } else { Vec3::Y * 0.15 };
        bone(&format!("B{i}"), i.checked_sub(1), at)
    });
    let create = EngineCommand::CreateRig { id: None, name: "Rig".into(), bones: bones.collect() };
    let rig = run(&mut bus, create).rigs[0];
    let count = bus.scene().editable_mesh(id).unwrap().vert_count();
    let clock = std::time::Instant::now;
    let start = clock();
    let mut job = SkinJob::new(bus.scene(), id, rig).unwrap();
    let begin = start.elapsed();
    let (start, mut longest) = (clock(), std::time::Duration::ZERO);
    loop {
        let start = clock();
        let is_done = job.advance();
        longest = longest.max(start.elapsed());
        if is_done {
            break;
        }
    }
    let work = start.elapsed();
    let start = clock();
    let command = job.finish(bus.scene()).unwrap();
    let finish = start.elapsed();
    let start = clock();
    run(&mut bus, command);
    let apply = start.elapsed();
    println!(
        "{count} vertices: begin {begin:?}, work {work:?} (longest step {longest:?}), finish {finish:?}, apply {apply:?}"
    );
}

#[test]
fn dragging_is_one_step_and_starts_over_each_time() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let rig = bus.scene().animator(root).unwrap().rig;
    let body = named(&bus, "Body");
    let before = bus.document();
    let depth = bus.undo_depth();
    for y in [1.0, 5.0, 2.5] {
        let edits = vec![RigEdit::SetRest {
            bone: 2,
            translation: Some(Vec3::Y * y),
            rotation: None,
            scale: None,
            keep_children: false,
        }];
        let drag = EngineCommand::EditRig { id: rig, edits };
        bus.dispatch_gesture(CommandSource::Editor, drag, Some(1)).unwrap();
    }
    assert_eq!(bus.undo_depth(), depth + 1);
    assert_eq!(rig_of(&bus, rig).bones[2].rest.translation, Vec3::Y * 2.5);
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), before);

    let mut points = Vec::new();
    for y in [0.0, 2.0, 4.0] {
        points.push(Vec3::new(0.2, y, 0.2));
        let stroke = WeightStroke {
            brush: PaintWeights::Add,
            radius: 0.5,
            strength: 0.5,
            falloff: Falloff::Constant,
            points: points.clone(),
        };
        let change = WeightEdit::Paint(stroke);
        let paint = EngineCommand::EditWeights(EditWeights { id: body, bone: 2, change });
        bus.dispatch_gesture(CommandSource::Editor, paint, Some(2)).unwrap();
    }
    assert_eq!(bus.undo_depth(), depth + 1);
    // Half of what it lacked, not more, although the stroke ran three times.
    let ties = bus.scene().ties_of(body).unwrap();
    let share = |w: &aether_core::asset::rig::PointWeights| {
        let skin = bus.scene().skin(body).unwrap().skin as usize;
        let slot = rig_of(&bus, rig).skins[skin].bones.iter().position(|b| *b == 2).unwrap() as u16;
        let parts = std::iter::zip(w.bones, w.weights).filter(|(b, w)| *b == slot && *w > 0);
        parts.map(|(_, w)| f32::from(w) / 65535.0).sum::<f32>()
    };
    let least = ties.weights.iter().map(share).filter(|s| *s > 0.0).fold(1.0, f32::min);
    assert!((least - 0.5).abs() < 1e-3, "{least}");
    run(&mut bus, EngineCommand::Undo);
    assert_eq!(bus.document(), before);
}

#[test]
fn whatever_uses_bones_follows_them() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let animator = bus.scene().animator(root).unwrap();
    let rig = animator.rig;
    let names = |bus: &CommandBus| -> Vec<String> {
        rig_of(bus, rig).bones.iter().map(|b| b.name.clone()).collect()
    };
    assert_eq!(names(&bus), ["Armature", "Shoulder", "Elbow", "Sword"]);
    let held = EntityDesc {
        attachment: Some(Attachment { rig, bone: 3 }),
        ..EntityDesc::empty("Held").at(Transform::from_translation(Vec3::new(0.3, 0.2, 0.1)))
    };
    let spawn = EngineCommand::Spawn { id: None, parent: Some(root), index: None, entity: held };
    let sword = run(&mut bus, spawn).created[0];
    let animator = Some(Animator { root_motion: Some(1), ..animator });
    run(&mut bus, EngineCommand::SetAnimator { id: root, animator });
    let goal = run(&mut bus, EngineCommand::spawn(EntityDesc::empty("Goal"))).created[0];
    // It would turn other bones once there is one more in between.
    let ik = Some(Ik { weight: 0.0, ..Ik::new(root, 2) });
    run(&mut bus, EngineCommand::SetIk { id: goal, ik });
    let clip = || Box::new(BlendNode::Clip { clip: 0, speed: 1.0 });
    let layer = BlendNode::Layer {
        base: clip(),
        over: clip(),
        weight: None,
        bone: Some(2),
        additive: false,
    };
    let blend_tree = Some(BlendTree { parameters: Vec::new(), root: layer });
    run(&mut bus, EngineCommand::SetBlendTree { id: root, blend_tree });
    let layer_bone = |bus: &CommandBus| match bus.scene().blend_tree(root).unwrap().root {
        BlendNode::Layer { bone, .. } => bone,
        _ => None,
    };

    // The shoulder goes below a new bone, which therefore has to come before it.
    let edits = vec![
        RigEdit::AddBone(bone("Chest", Some(0), Vec3::NEG_Y)),
        RigEdit::SetParent { bone: 1, parent: Some(4) },
    ];
    let before = [0.0, 0.6].map(|t| shown(&mut bus, root, 0, t));
    let place = bus.scene().world_transform(sword).unwrap();
    round_trip(&mut bus, EngineCommand::EditRig { id: rig, edits });
    assert_eq!(names(&bus), ["Armature", "Chest", "Shoulder", "Elbow", "Sword"]);
    assert_eq!(bus.scene().animator(root).unwrap().root_motion, Some(2));
    assert_eq!(bus.scene().ik(goal).unwrap().bone, 3);
    assert_eq!(bus.scene().attachment(sword).unwrap().bone, 4);
    assert_eq!(layer_bone(&bus), Some(3));
    for (before, t) in before.iter().zip([0.0, 0.6]) {
        let after = shown(&mut bus, root, 0, t);
        before.iter().zip(after).for_each(|(a, b)| assert_near(*a, b));
    }

    // Without its bone, the sword hangs on the elbow and stays where it is. Nothing can be
    // pulled by a bone that is gone.
    let edits = vec![RigEdit::RemoveBone { bone: 4 }, RigEdit::RemoveBone { bone: 2 }];
    round_trip(&mut bus, EngineCommand::EditRig { id: rig, edits });
    assert_eq!(names(&bus), ["Armature", "Chest", "Elbow"]);
    assert_eq!(bus.scene().attachment(sword).unwrap().bone, 2);
    assert!(bus.scene().world_transform(sword).unwrap().abs_diff_eq(place, 1e-4));
    assert_eq!(bus.scene().animator(root).unwrap().root_motion, None);
    round_trip(
        &mut bus,
        EngineCommand::EditRig { id: rig, edits: vec![RigEdit::RemoveBone { bone: 2 }] },
    );
    assert_eq!(bus.scene().ik(goal), None);
    let last = shown(&mut bus, root, 0, 0.6);
    last.iter().zip(&before[0]).for_each(|(a, b)| assert_near(*a, *b));
}

#[test]
fn imported_models_can_be_tied_anew_and_exported() {
    let mut bus = CommandBus::default();
    let root = import(&mut bus, &arm());
    let rig = bus.scene().animator(root).unwrap().rig;
    let id = named(&bus, "Body");
    round_trip(&mut bus, EngineCommand::BindSkin { id, rig });
    // The mesh stays where it is, and its upper end still follows the elbow.
    let rest = shown(&mut bus, root, 0, 0.0);
    let bent = shown(&mut bus, root, 0, 1.0);
    assert!(rest.iter().zip(&bent).any(|(a, b)| a.distance(*b) > 0.5));
    let (glb, warnings) = interchange::export_glb(bus.scene(), None).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let mut other = CommandBus::default();
    let root = import(&mut other, &glb);
    let again = shown(&mut other, root, 0, 1.0);
    let has = |p: &Vec3| again.iter().any(|q| p.abs_diff_eq(*q, 2e-3));
    assert!(bent.iter().all(has));
    // Editing the shape afterwards keeps the weights.
    run(&mut bus, EngineCommand::Dcc(DccCommand { id, op: DccOp::Subdivide { levels: 1 } }));
    let ties = bus.scene().ties_of(id).unwrap();
    assert!(ties.weights.iter().any(|w| w.weights[0] < 65535));
}
