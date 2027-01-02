//! Skeletons are edited and meshes tied to them.

use aether_asset::rig::*;
use aether_dcc::glam::{Affine3A, Quat, Vec3};
use aether_dcc::rigging::*;
use aether_dcc::{BMesh, DccOp, SelectAction, Shape};

fn bone(name: &str, parent: Option<u16>, translation: Vec3) -> NewBone {
    NewBone { name: name.into(), parent, translation, rotation: Quat::IDENTITY }
}

/// Hips with a spine and head, and a leg.
fn skeleton() -> Rig {
    let turn = Quat::from_rotation_z(0.4);
    new_rig(&[
        NewBone { rotation: turn, ..bone("Hips", None, Vec3::Y) },
        NewBone { rotation: turn, ..bone("Spine", Some(0), Vec3::Y * 0.4) },
        bone("Head", Some(1), Vec3::new(0.1, 0.5, 0.0)),
        bone("Leg", Some(0), Vec3::new(0.2, -0.1, 0.0)),
    ])
    .unwrap()
}

/// A skin on all bones and a clip that moves them in every way.
fn moving() -> Rig {
    let mut rig = skeleton();
    let to_mesh = Affine3A::from_translation(Vec3::X);
    let back = to_mesh.inverse();
    let binds = rig.rest_places().iter().map(|p| p.inverse() * back).collect();
    let weights = vec![PointWeights::new(&mut [(0, 0.4), (1, 0.3), (2, 0.2), (3, 0.1)])];
    let ties = Ties { weights, shifts: Vec::new() };
    rig.skins.push(Skin { name: "Body".into(), bones: vec![0, 1, 2, 3], binds, to_mesh, ties });
    let channel = |bone: u16, property, interpolation, times: &[f32], values: Vec<f32>| Channel {
        bone,
        property,
        interpolation,
        times: times.to_vec(),
        values,
    };
    let turned = rig.bones[1].rest.rotation * Quat::from_rotation_x(0.7);
    let spline = [Vec3::Z, Vec3::Y * 0.4, Vec3::X, Vec3::NEG_X, Vec3::Y * 0.6, Vec3::ZERO];
    let from_to = [rig.bones[1].rest.rotation, turned].iter().flat_map(|q| q.to_array()).collect();
    let spline = spline.iter().flat_map(Vec3::to_array).collect();
    let channels = vec![
        channel(1, Property::Rotation, Interpolation::Linear, &[0.0, 1.0], from_to),
        channel(1, Property::Translation, Interpolation::Cubic, &[0.0, 1.0], spline),
        channel(2, Property::Scale, Interpolation::Step, &[0.5], vec![1.0, 2.0, 1.0]),
        channel(3, Property::Translation, Interpolation::Linear, &[2.0], vec![0.3, -0.1, 0.0]),
    ];
    rig.clips.push(Clip::new("Bow", channels));
    rig.validate().unwrap();
    rig
}

/// Where a clip moves a point of the mesh.
fn moved(rig: &Rig, time: Option<f32>, point: Vec3) -> Vec3 {
    let mut poses: Vec<BonePose> = rig.bones.iter().map(|b| b.rest).collect();
    if let Some(time) = time {
        for c in rig.clips[0].channels() {
            c.apply(time, &mut poses[usize::from(c.bone)]);
        }
    }
    let mut places: Vec<Affine3A> = Vec::new();
    for (bone, pose) in rig.bones.iter().zip(&poses) {
        let above = bone.parent.map_or(Affine3A::IDENTITY, |p| places[usize::from(p)]);
        places.push(above * pose.affine());
    }
    let skin = &rig.skins[0];
    let w = &skin.ties.weights[0];
    let part = |i: usize| {
        let slot = usize::from(w.bones[i]);
        let at = skin.to_mesh * places[usize::from(skin.bones[slot])] * skin.binds[slot];
        at.transform_point3(point) * (f32::from(w.weights[i]) / 65535.0)
    };
    (0..4).map(part).sum()
}

const POINT: Vec3 = Vec3::new(1.3, 1.2, 0.4);

fn close(a: Vec3, b: Vec3) {
    assert!(a.distance(b) < 1e-4, "{a} is not {b}");
}

#[test]
fn meshes_keep_their_shape_when_bones_move() {
    let rig = moving();
    close(moved(&rig, None, POINT), POINT);
    let rest = |bone, keep_children| RigEdit::SetRest {
        bone,
        translation: Some(Vec3::new(0.3, 0.5, -0.2)),
        rotation: Some(Quat::from_rotation_y(0.8)),
        scale: None,
        keep_children,
    };
    let edits = [
        rest(1, false),
        rest(0, true),
        RigEdit::SetParent { bone: 3, parent: Some(2) },
        RigEdit::SetParent { bone: 1, parent: None },
        RigEdit::AddBone(bone("Hand", Some(2), Vec3::X)),
        RigEdit::RemoveBone { bone: 1 },
        RigEdit::RemoveBone { bone: 0 },
        RigEdit::RenameBone { bone: 0, name: "Root".into() },
    ];
    // One after the other, and all at once.
    for end in 1..=edits.len() {
        let edited = edit_rig(&rig, &edits[..end]).unwrap().rig;
        close(moved(&edited, None, POINT), POINT);
    }
    let last = edit_rig(&rig, &edits).unwrap().rig;
    assert_eq!(last.bones.len(), 3);
    assert_eq!(last.bones[0].name, "Root");
    assert_eq!(last.skins[0].bones.len(), 5);
}

#[test]
fn rearranging_bones_keeps_places_and_names() {
    let rig = moving();
    let places = rig.rest_places();
    let keep = RigEdit::SetRest {
        bone: 0,
        translation: Some(Vec3::ZERO),
        rotation: None,
        scale: None,
        keep_children: true,
    };
    let after = edit_rig(&rig, &[keep]).unwrap().rig.rest_places();
    close(after[1].translation.into(), places[1].translation.into());
    close(after[2].translation.into(), places[2].translation.into());

    // The hips go below the leg, which has to come first from then on.
    let edited = edit_rig(
        &rig,
        &[
            RigEdit::SetParent { bone: 3, parent: None },
            RigEdit::SetParent { bone: 0, parent: Some(3) },
        ],
    )
    .unwrap();
    let names: Vec<&str> = edited.rig.bones.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["Leg", "Hips", "Spine", "Head"]);
    let homes: Vec<u16> = edited.homes.iter().map(|h| h.bone).collect();
    assert_eq!(homes, [1, 2, 3, 0]);
    assert_eq!(edited.rig.skins[0].bones, homes);
    let bones: Vec<u16> = edited.rig.clips[0].channels().iter().map(|c| c.bone).collect();
    assert_eq!(bones, [2, 2, 3, 0]);
    for (old, new) in places.iter().zip(&homes) {
        let new = edited.rig.rest_places()[usize::from(*new)];
        assert!(old.abs_diff_eq(new, 1e-5));
    }
    // The hips rest in this clip, so the leg moves the same with and without them above it.
    let free = edit_rig(&rig, &[RigEdit::SetParent { bone: 3, parent: None }]).unwrap().rig;
    for time in [0.0, 0.3, 0.9] {
        close(moved(&free, Some(time), POINT), moved(&rig, Some(time), POINT));
    }
}

#[test]
fn clips_keep_their_movement_relative_to_the_resting_pose() {
    let rig = moving();
    // Once the bone is gone, what it did is gone, and the rest goes on.
    let edited = edit_rig(&rig, &[RigEdit::RemoveBone { bone: 1 }]).unwrap();
    assert_eq!(edited.homes[1].bone, 0);
    assert!(edited.homes[1].removed);
    let removed = rig.rest_places()[1];
    let heir = edited.rig.rest_places()[0];
    assert!((heir * edited.homes[1].way).abs_diff_eq(removed, 1e-5));
    assert_eq!(edited.rig.clips[0].channels().len(), 2);
    assert_eq!(edited.rig.clips[0].seconds(), 2.0);

    let shift = RigEdit::SetRest {
        bone: 1,
        translation: Some(Vec3::new(0.0, 0.9, 0.3)),
        rotation: None,
        scale: None,
        keep_children: false,
    };
    let lower = edit_rig(&rig, &[shift]).unwrap().rig;
    let at = |rig: &Rig, i: usize| rig.clips[0].channels()[1].values[i * 3..][..3].to_vec();
    let by = |a: Vec<f32>, b: Vec<f32>| Vec3::from_slice(&a) - Vec3::from_slice(&b);
    // Keys move along, their tangents stay.
    close(by(at(&lower, 1), at(&rig, 1)), Vec3::new(0.0, 0.5, 0.3));
    close(by(at(&lower, 0), at(&rig, 0)), Vec3::ZERO);
}

#[test]
fn impossible_edits_are_refused() {
    let rig = skeleton();
    let refused = |edit: RigEdit| edit_rig(&rig, &[edit]).err().expect("an error").to_string();
    assert!(refused(RigEdit::SetParent { bone: 0, parent: Some(2) }).contains("below itself"));
    assert!(refused(RigEdit::RemoveBone { bone: 9 }).contains("no bone 9"));
    assert!(refused(RigEdit::AddBone(bone("Leg", None, Vec3::X))).contains("named Leg"));
    assert!(refused(RigEdit::AddBone(bone("Arm", Some(4), Vec3::X))).contains("earlier"));
    assert!(refused(RigEdit::RenameBone { bone: 1, name: " ".into() }).contains("names"));
    let turn = |rotation| RigEdit::SetRest {
        bone: 0,
        translation: None,
        rotation,
        scale: Some(Vec3::splat(f32::NAN)),
        keep_children: false,
    };
    assert!(refused(turn(Some(Quat::from_xyzw(0.0, 0.0, 0.0, 0.0)))).contains("not zero"));
    assert!(edit_rig(&rig, &[turn(None)]).is_err());
    let one = new_rig(&[bone("Only", None, Vec3::ZERO)]).unwrap();
    assert!(edit_rig(&one, &[RigEdit::RemoveBone { bone: 0 }]).is_err());
    assert!(new_rig(&[]).is_err());
}

fn capsule() -> BMesh {
    let cube = Shape::Cube { size: 1.0 };
    let mut mesh = cube.build().unwrap();
    DccOp::Subdivide { levels: 3 }.run(&mut mesh).unwrap();
    DccOp::Select(SelectAction::All).run(&mut mesh).unwrap();
    let scale = Vec3::new(0.5, 4.0, 0.5);
    let (translation, rotation) = (Vec3::ZERO, Quat::IDENTITY);
    let stretch = DccOp::Transform { translation, rotation, scale, pivot: Some(Vec3::ZERO) };
    stretch.run(&mut mesh).unwrap();
    DccOp::Select(SelectAction::None).run(&mut mesh).unwrap();
    mesh
}

fn share(w: &PointWeights, bone: u16) -> f32 {
    let all = w.bones.iter().zip(&w.weights);
    all.filter(|(b, w)| **b == bone && **w > 0).map(|(_, &w)| f32::from(w) / 65535.0).sum()
}

#[test]
fn automatic_weights_follow_the_nearest_bones_smoothly() {
    let mut mesh = capsule();
    let bones = [[Vec3::NEG_Y * 1.6, Vec3::ZERO], [Vec3::ZERO, Vec3::Y * 1.6]].map(|l| vec![l]);
    let weights = automatic_weights(&mesh, &bones);
    assert_eq!(weights.len(), mesh.vert_count());
    let mut middle = 0;
    for ((_, vert), w) in mesh.verts().zip(&weights) {
        let upper = share(w, 1);
        match vert.position.y {
            y if y > 0.8 => assert!(upper > 0.95, "{y}: {upper}"),
            y if y < -0.8 => assert!(upper < 0.05, "{y}: {upper}"),
            y if y.abs() < 1e-4 => {
                middle += 1;
                assert!((upper - 0.5).abs() < 0.02, "{upper}");
            }
            _ => {}
        }
    }
    assert!(middle > 8);
    mesh.set_weights(&weights, false);
    assert!(mesh.has_weights());
    assert_eq!(mesh.ties().unwrap().weights.len(), mesh.vert_count());
}

#[test]
fn bones_do_not_reach_through_a_gap() {
    // Two legs next to each other, and a bone in each.
    let leg = |x: f32| {
        let mut mesh = capsule();
        DccOp::Select(SelectAction::All).run(&mut mesh).unwrap();
        let (translation, rotation) = (Vec3::X * x, Quat::IDENTITY);
        let go = DccOp::Transform { translation, rotation, scale: Vec3::ONE, pivot: None };
        go.run(&mut mesh).unwrap();
        mesh
    };
    let line = |x: f32| vec![[Vec3::new(x, -1.6, 0.0), Vec3::new(x, 1.6, 0.0)]];
    for (x, own) in [(-0.3, 0), (0.3, 1)] {
        let mesh = leg(x);
        let weights = automatic_weights(&mesh, &[line(-0.3), line(0.3)]);
        assert!(weights.iter().all(|w| share(w, own) > 0.99));
    }
}

#[test]
fn painting_keeps_the_sum_and_undoes_exactly() {
    let mut mesh = capsule();
    let bones = [[Vec3::NEG_Y * 1.6, Vec3::ZERO], [Vec3::ZERO, Vec3::Y * 1.6]].map(|l| vec![l]);
    mesh.set_weights(&automatic_weights(&mesh, &bones), false);
    let before = mesh.ties().unwrap();
    let at = |mesh: &BMesh, y: f32| {
        let near = |p: Vec3| (p.y - y).abs() + p.z;
        let (v, _) =
            mesh.verts().min_by(|a, b| near(a.1.position).total_cmp(&near(b.1.position))).unwrap();
        v
    };
    let top = at(&mesh, 1.5);
    let stroke = |brush, strength| {
        WeightEdit::Paint(WeightStroke {
            brush,
            radius: 0.6,
            strength,
            falloff: aether_dcc::sculpt::Falloff::Smooth,
            points: vec![mesh.position(top), mesh.position(top) - Vec3::Y * 0.2],
        })
    };
    let mut painted = mesh.clone();
    let stamp = painted.shape_stamp();
    let new = edit_weights(&painted, &[0], Some(1), &stroke(PaintWeights::Add, 1.0)).unwrap();
    let undo = DccOp::SetWeights(new.clone()).run_in_place(&mut painted).unwrap().unwrap();
    assert_ne!(painted.shape_stamp(), stamp);
    assert!(share(&painted.weights_of(top), 0) > 0.99);
    assert!(new.vertices.len() < mesh.vert_count() / 2);
    let ties = painted.ties().unwrap();
    assert!(ties.fits(mesh.vert_count(), 2, 0));
    // Exactly half of what was left.
    let half = edit_weights(&mesh, &[1], Some(0), &stroke(PaintWeights::Subtract, 0.5)).unwrap();
    let mut other = mesh.clone();
    DccOp::SetWeights(half).run(&mut other).unwrap();
    let old = share(&mesh.weights_of(top), 1);
    assert!((share(&other.weights_of(top), 1) - old / 2.0).abs() < 1e-3);

    undo.run_in_place(&mut painted).unwrap();
    assert_eq!(painted.ties().unwrap(), before);

    // Smoothing takes away edges between bones.
    let all = |weight| WeightEdit::Set { weight };
    let hard = edit_weights(&mesh, &[1], Some(0), &all(0.0)).unwrap();
    let mut mesh = mesh.clone();
    DccOp::SetWeights(hard).run(&mut mesh).unwrap();
    assert!(mesh.verts().all(|(v, _)| share(&mesh.weights_of(v), 0) == 1.0));
    let new = edit_weights(&mesh, &[1], Some(0), &stroke(PaintWeights::Add, 1.0)).unwrap();
    DccOp::SetWeights(new).run(&mut mesh).unwrap();
    let sharp = share(&mesh.weights_of(top), 1);
    let new = edit_weights(&mesh, &[1], Some(0), &stroke(PaintWeights::Smooth, 1.0)).unwrap();
    DccOp::SetWeights(new).run(&mut mesh).unwrap();
    assert!(share(&mesh.weights_of(top), 1) < sharp);
}

#[test]
fn wrong_weights_are_refused() {
    let mut mesh = capsule();
    let set = |vertices: Vec<u32>, weights: Vec<u32>| {
        DccOp::SetWeights(VertexWeights { vertices, weights })
    };
    assert!(set(vec![1], vec![0, 0, 65535]).run(&mut mesh.clone()).is_err());
    assert!(set(vec![1], vec![0, 0, 65534, 0]).run(&mut mesh.clone()).is_err());
    assert!(set(vec![1], vec![0, 0, 65535 << 16, 0]).run(&mut mesh.clone()).is_err());
    assert!(set(vec![1, 1], [0, 0, 65535, 0].repeat(2)).run(&mut mesh.clone()).is_err());
    let op = set(vec![1], vec![3, 0, 65535, 0]);
    let json = serde_json::to_string(&op).unwrap();
    assert_eq!(serde_json::from_str::<DccOp>(&json).unwrap(), op);
    op.run(&mut mesh).unwrap();
    let far = WeightEdit::Paint(WeightStroke {
        brush: PaintWeights::Add,
        radius: 0.1,
        strength: 1.0,
        falloff: aether_dcc::sculpt::Falloff::Linear,
        points: vec![Vec3::splat(50.0)],
    });
    assert!(edit_weights(&mesh, &[0], None, &far).is_err());
    assert!(edit_weights(&mesh, &[], None, &WeightEdit::Set { weight: 1.0 }).is_err());
    assert!(edit_weights(&mesh, &[0], None, &WeightEdit::Set { weight: 1.5 }).is_err());
}

/// How long automatic weights take. Run with `--release --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn speed_of_automatic_weights() {
    let mut mesh = capsule();
    DccOp::Subdivide { levels: 3 }.run(&mut mesh).unwrap();
    let line = |i: i32| vec![[i as f32, i as f32 + 1.0].map(|y| Vec3::Y * ((y - 10.0) * 0.16))];
    let bones: Vec<_> = (0..20).map(line).collect();
    let start = std::time::Instant::now();
    let mut job = WeightJob::new(&mesh, bones);
    let mut steps = vec![start.elapsed()];
    loop {
        let start = std::time::Instant::now();
        let is_done = job.advance();
        steps.push(start.elapsed());
        if is_done {
            break;
        }
    }
    let count = steps.len();
    println!("first steps: {:?}", &steps[..3]);
    let sum: std::time::Duration = steps.iter().sum();
    steps.sort();
    println!(
        "{} vertices, 20 bones: {sum:?} in {count} steps, the longest {:?}",
        mesh.vert_count(),
        &steps[count - 4..]
    );
}

fn turned(bone: u16, degrees: f32) -> BoneKey {
    let rotation = Some(Quat::from_rotation_z(degrees.to_radians()));
    BoneKey { bone, translation: None, rotation, scale: None }
}

#[test]
fn keys_are_set_moved_and_removed() {
    let bone = |parent| NewBone {
        name: format!("B{parent:?}"),
        parent,
        translation: Vec3::Y,
        rotation: Quat::IDENTITY,
    };
    let rig = new_rig(&[bone(None), bone(Some(0))]).unwrap();
    let add = |name: &str, copy| ClipEdit::AddClip { name: name.into(), copy };
    let set = |time, bones| ClipEdit::SetKeys {
        clip: 0,
        time,
        bones,
        shapes: vec![],
        settings: Vec::new(),
    };
    let edit = |rig: &Rig, edits: &[ClipEdit]| edit_clips(rig, edits).unwrap().rig;
    let rig = edit(&rig, &[add("Wave", None), set(1.0, vec![turned(1, 90.0)])]);
    // Keys can come in any order, and one that is there is replaced.
    let rig = edit(&rig, &[set(0.0, vec![turned(1, 0.0)]), set(1.0001, vec![turned(1, 60.0)])]);
    let clip = &rig.clips[0];
    assert_eq!((clip.seconds(), key_times(clip, &[], &[])), (1.0, vec![0.0, 1.0]));
    let angle = |rig: &Rig, time: f32| {
        let mut pose = rig.bones[1].rest;
        rig.clips[0].channels().iter().for_each(|c| c.apply(time, &mut pose));
        pose.rotation.to_axis_angle().1.to_degrees()
    };
    assert!((angle(&rig, 0.5) - 30.0).abs() < 1e-3);
    // The clip survives being saved.
    let saved = Rig::from_bytes(&rig.to_bytes()).unwrap();
    assert_eq!(saved, rig);

    let shift = |from, to, bones| ClipEdit::MoveKeys {
        clip: 0,
        from,
        to,
        bones,
        shapes: vec![],
        settings: Vec::new(),
    };
    let moved = edit(&rig, &[shift(1.0, 2.0, vec![])]);
    assert_eq!((moved.clips[0].seconds(), moved.clips[0].channels()[0].times.len()), (2.0, 2));
    // On top of another key, it takes its place.
    let onto = edit(&rig, &[shift(1.0, 0.0, vec![1])]);
    assert_eq!(onto.clips[0].channels()[0].times, [0.0]);
    let remove = |time, bones| ClipEdit::RemoveKeys {
        clip: 0,
        time,
        bones,
        shapes: vec![],
        settings: Vec::new(),
    };
    let gone = edit(&rig, &[remove(0.0, vec![]), remove(1.0, vec![])]);
    assert!(gone.clips[0].channels().is_empty() && gone.clips[0].seconds() == 0.0);

    let copied = edit_clips(&rig, &[add("Nod", Some(0)), ClipEdit::RemoveClip { clip: 0 }]);
    let copied = copied.unwrap();
    assert_eq!(copied.homes, [None]);
    assert_eq!(copied.rig.clips[0].channels(), rig.clips[0].channels());

    let far = BoneKey { translation: Some(Vec3::NAN), ..turned(1, 0.0) };
    for wrong in [
        add("Wave", None),
        add(" ", None),
        add("Nod", Some(7)),
        ClipEdit::RemoveClip { clip: 1 },
        ClipEdit::RenameClip { clip: 0, name: String::new() },
        set(-1.0, vec![turned(1, 0.0)]),
        set(f32::NAN, vec![turned(1, 0.0)]),
        set(0.0, vec![turned(2, 0.0)]),
        set(0.0, vec![far]),
        remove(0.5, vec![]),
        remove(0.0, vec![0]),
        shift(0.0, 1e9, vec![]),
    ] {
        assert!(edit_clips(&rig, std::slice::from_ref(&wrong)).is_err(), "{wrong:?}");
    }
}

#[test]
fn shapes_have_keys_of_their_own() {
    let bone = NewBone {
        name: "B".into(),
        parent: None,
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };
    let mut rig = new_rig(&[bone]).unwrap();
    rig.morphs = ["Smile", "Blink"].map(|name| Morph { name: name.into(), rest: 0.0 }).into();
    let set = |time, shapes: &[(u16, f32)], bones| {
        let key = |&(shape, weight): &(u16, f32)| ShapeKey { shape, weight };
        ClipEdit::SetKeys {
            clip: 0,
            time,
            bones,
            shapes: shapes.iter().map(key).collect(),
            settings: Vec::new(),
        }
    };
    let edit = |rig: &Rig, edits: &[ClipEdit]| edit_clips(rig, edits).unwrap().rig;
    let add = ClipEdit::AddClip { name: "Talk".into(), copy: None };
    let keys = [
        add,
        // Bone 0 and shape 0 have the same number, but nothing to do with each other.
        set(0.0, &[(0, 0.0)], vec![turned(0, 0.0)]),
        set(1.0, &[(0, 1.0), (1, -0.5)], vec![]),
        set(2.0, &[(0, 0.5)], vec![turned(0, 90.0)]),
    ];
    let rig = edit(&rig, &keys);
    let weights = |rig: &Rig, shape: u16| {
        let of = |c: &&Channel| (c.bone, c.property) == (shape, Property::Weight);
        rig.clips[0].channels().iter().find(of).map(|c| (c.times.clone(), c.values.clone()))
    };
    assert_eq!(weights(&rig, 0), Some((vec![0.0, 1.0, 2.0], vec![0.0, 1.0, 0.5])));
    assert_eq!(weights(&rig, 1), Some((vec![1.0], vec![-0.5])));
    let clip = &rig.clips[0];
    assert_eq!(key_times(clip, &[], &[]), [0.0, 1.0, 2.0]);
    assert_eq!(key_times(clip, &[0], &[]), [0.0, 2.0]);
    assert_eq!(key_times(clip, &[0], &[1]), [0.0, 1.0, 2.0]);
    assert_eq!(key_times(clip, &[], &[1]), [1.0]);
    assert_eq!(Rig::from_bytes(&rig.to_bytes()).unwrap(), rig, "files keep them");

    // One shape, without the bone of the same number, and all at once.
    let remove = |bones, shapes| ClipEdit::RemoveKeys {
        clip: 0,
        time: 0.0,
        bones,
        shapes,
        settings: Vec::new(),
    };
    let gone = edit(&rig, &[remove(vec![], vec![0])]);
    assert_eq!(weights(&gone, 0).unwrap().0, [1.0, 2.0]);
    assert_eq!(key_times(&gone.clips[0], &[0], &[]), [0.0, 2.0]);
    let gone = edit(&rig, &[remove(vec![0], vec![])]);
    assert_eq!(
        (weights(&gone, 0).unwrap().0.len(), key_times(&gone.clips[0], &[0], &[]).len()),
        (3, 1)
    );
    let shift = |bones, shapes| ClipEdit::MoveKeys {
        clip: 0,
        from: 2.0,
        to: 3.0,
        bones,
        shapes,
        settings: Vec::new(),
    };
    let moved = edit(&rig, &[shift(vec![], vec![0])]);
    assert_eq!(key_times(&moved.clips[0], &[], &[0]), [0.0, 1.0, 3.0]);
    assert_eq!(key_times(&moved.clips[0], &[0], &[]), [0.0, 2.0]);
    let moved = edit(&rig, &[shift(vec![], vec![])]);
    assert_eq!(key_times(&moved.clips[0], &[], &[]), [0.0, 1.0, 3.0]);

    for wrong in [
        set(0.0, &[(2, 0.0)], vec![]),
        set(0.0, &[(0, f32::NAN)], vec![]),
        set(0.0, &[(0, f32::INFINITY)], vec![]),
        set(0.0, &[(0, 10.5)], vec![]),
        remove(vec![], vec![1]),
        remove(vec![], vec![7]),
        shift(vec![], vec![1]),
    ] {
        assert!(edit_clips(&rig, std::slice::from_ref(&wrong)).is_err(), "{wrong:?}");
    }
}

#[test]
fn new_keys_on_a_curve_keep_its_course() {
    let bone = NewBone {
        name: "B".into(),
        parent: None,
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };
    let mut rig = new_rig(&[bone]).unwrap();
    // Up and down again: the tangents lead from 0 to 0 over a hill.
    let curve = Channel {
        bone: 0,
        property: Property::Translation,
        interpolation: Interpolation::Cubic,
        times: vec![0.0, 2.0],
        values: [[0.0; 3], [0.0; 3], [0.0, 3.0, 0.0], [0.0, -3.0, 0.0], [0.0; 3], [0.0; 3]]
            .concat(),
    };
    rig.clips.push(Clip::new("Hill", vec![curve.clone()]));
    let at = curve.value(0.7);
    let key = BoneKey {
        bone: 0,
        translation: Some(Vec3::from_slice(&at[..3])),
        rotation: None,
        scale: None,
    };
    let edit = ClipEdit::SetKeys {
        clip: 0,
        time: 0.7,
        bones: vec![key],
        shapes: vec![],
        settings: Vec::new(),
    };
    let new = edit_clips(&rig, &[edit]).unwrap().rig;
    let new = &new.clips[0].channels()[0];
    assert_eq!(new.times.len(), 3);
    for i in 0..=20 {
        let time = i as f32 * 0.1;
        let (a, b) = (curve.value(time)[1], new.value(time)[1]);
        assert!((a - b).abs() < 5e-3, "{time}: {a} {b}");
    }
}

#[test]
fn vertices_with_many_bones_keep_them_while_painting() {
    let mut mesh = capsule();
    let six =
        |by: f32| PointWeights::new(&mut [0, 1, 2, 3, 4, 5].map(|b| (b, 1.0 + by * f32::from(b))));
    let weights: Vec<_> = (0..mesh.vert_count())
        .map(|i| if i % 2 == 0 { six(0.1) } else { PointWeights::FIRST })
        .collect();
    mesh.set_weights(&weights, false);
    assert!(mesh.has_wide_ties());
    let before = mesh.ties().unwrap();
    let edit = edit_weights(&mesh, &[5], Some(0), &WeightEdit::Set { weight: 0.5 }).unwrap();
    assert_eq!(edit.weights.len(), 8 * edit.vertices.len());
    let json = serde_json::to_string(&edit).unwrap();
    let edit: VertexWeights = serde_json::from_str(&json).unwrap();
    let undo = DccOp::SetWeights(edit).run_in_place(&mut mesh).unwrap().unwrap();
    for (v, _) in mesh.verts() {
        assert!((share(&mesh.weights_of(v), 5) - 0.5).abs() < 1e-3);
    }
    let counts: Vec<usize> = mesh.verts().map(|(v, _)| mesh.weights_of(v).count()).collect();
    assert!(counts.contains(&6) && counts.contains(&2), "{counts:?}");
    undo.run_in_place(&mut mesh).unwrap();
    assert_eq!(mesh.ties().unwrap(), before);

    // Documents hold eight only if some vertex needs them.
    let doc = aether_dcc::MeshDocument::from(&mesh);
    assert_eq!(doc.ties.as_ref().unwrap().per_vertex, 8);
    let text = serde_json::to_string(&doc).unwrap();
    let back = BMesh::try_from(&serde_json::from_str::<aether_dcc::MeshDocument>(&text).unwrap());
    assert_eq!(back.unwrap().ties().unwrap(), before);
    mesh.set_weights(&vec![PointWeights::FIRST; mesh.vert_count()], false);
    let text = serde_json::to_string(&aether_dcc::MeshDocument::from(&mesh)).unwrap();
    assert!(!text.contains("per_vertex"));
}
