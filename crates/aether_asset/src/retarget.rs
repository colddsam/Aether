//! Rewrites clips for another skeleton.
//!
//! Each bone takes over how far its counterpart has turned away from its resting pose, as seen
//! from the model. So the two may have different proportions, and bones whose axes point
//! elsewhere, as long as both models rest in about the same pose and look the same way. Only the
//! topmost bone, usually the hips, also takes over where its counterpart goes, scaled by height.

use glam::{Affine3A, Quat, Vec3};

use crate::rig::*;

/// Turns and moves this small are left out of clips.
const NOTHING: f32 = 1e-5;
/// Between keys that are further apart, more are added, as turns are not straight lines.
const STEP: f32 = 1.0 / 30.0;
/// Long clips get fewer keys than one for each step.
const MAX_KEYS: usize = 20_000;

/// Reduces a bone's name to what different programs have in common: `mixamorig:LeftForeArm`,
/// `forearm.L` and `lowerarm_l` are all `forearmleft`.
pub fn plain_name(name: &str) -> String {
    let name = name.rsplit([':', '|']).next().unwrap_or(name);
    // Words begin at capital letters, and after anything that is no letter.
    let mut words: Vec<String> = vec![String::new()];
    let mut before = ' ';
    for c in name.chars() {
        let begins = (c.is_uppercase() && before.is_lowercase())
            || c.is_numeric() != before.is_numeric()
            || !c.is_alphanumeric();
        if begins {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut().filter(|_| c.is_alphanumeric()) {
            word.extend(c.to_lowercase());
        }
        before = c;
    }
    let mut side = "";
    words.retain(|word| match word.as_str() {
        "l" | "left" => {
            side = "left";
            false
        }
        "r" | "right" => {
            side = "right";
            false
        }
        "" | "def" | "bip" | "bone" | "joint" | "jnt" => false,
        _ => true,
    });
    // Leading zeros say nothing.
    let joined: String = words
        .iter()
        .map(|w| if w.starts_with('0') { w.trim_start_matches('0') } else { w })
        .collect();
    let same = match joined.as_str() {
        "pelvis" | "hip" => "hips",
        "upperarm" => "arm",
        "lowerarm" => "forearm",
        "thigh" | "upperleg" => "upleg",
        "calf" | "shin" | "lowerleg" => "leg",
        "clavicle" | "collar" => "shoulder",
        "toe" | "toes" | "ball" => "toebase",
        other => other,
    };
    format!("{same}{side}")
}

/// For each bone of `to`, its counterpart in `from`. `pairs` of names come first; the other
/// bones are matched by what their names have in common.
pub fn match_bones(
    from: &Rig,
    to: &Rig,
    pairs: &[[String; 2]],
) -> Result<Vec<Option<u16>>, String> {
    let mut found = vec![None; to.bones.len()];
    let mut is_taken = vec![false; from.bones.len()];
    let find = |rig: &Rig, name: &str| {
        rig.bone_named(name).ok_or_else(|| format!("there is no bone {name:?}"))
    };
    for [source, target] in pairs {
        let source = find(from, source)?;
        found[usize::from(find(to, target)?)] = Some(source);
        is_taken[usize::from(source)] = true;
    }
    let plain: Vec<String> = from.bones.iter().map(|b| plain_name(&b.name)).collect();
    for (bone, found) in to.bones.iter().zip(&mut found).filter(|(_, f)| f.is_none()) {
        let name = plain_name(&bone.name);
        // The same name is better than one that only means the same.
        let same = |i: &usize| !is_taken[*i] && from.bones[*i].name == bone.name;
        let alike = |i: &usize| !is_taken[*i] && !name.is_empty() && plain[*i] == name;
        let source = (0..from.bones.len()).find(same).or_else(|| (0..from.bones.len()).find(alike));
        if let Some(source) = source {
            is_taken[source] = true;
            *found = Some(source as u16);
        }
    }
    if found.iter().all(Option::is_none) {
        return Err("the two rigs have no bone in common; say which belong together".into());
    }
    Ok(found)
}

/// Turns of all bones as seen from the model.
fn turns(rig: &Rig, pose: &[BonePose]) -> Vec<Quat> {
    let mut out: Vec<Quat> = Vec::with_capacity(pose.len());
    for (bone, pose) in rig.bones.iter().zip(pose) {
        let parent = bone.parent.map_or(Quat::IDENTITY, |p| out[usize::from(p)]);
        out.push((parent * pose.rotation).normalize());
    }
    out
}

fn places(rig: &Rig, pose: &[BonePose]) -> Vec<Affine3A> {
    let mut out: Vec<Affine3A> = Vec::with_capacity(pose.len());
    for (bone, pose) in rig.bones.iter().zip(pose) {
        let parent = bone.parent.map_or(Affine3A::IDENTITY, |p| out[usize::from(p)]);
        out.push(parent * pose.affine());
    }
    out
}

fn rest(rig: &Rig) -> Vec<BonePose> {
    rig.bones.iter().map(|b| b.rest).collect()
}

/// How high a bone is above the lowest one, or how far the skeleton reaches if it lies flat.
fn height(places: &[Affine3A], bone: usize) -> f32 {
    let at = |p: &Affine3A| Vec3::from(p.translation);
    let lowest = places.iter().map(|p| at(p).y).fold(f32::INFINITY, f32::min);
    let above = at(&places[bone]).y - lowest;
    let reach = places.iter().map(|p| at(p).distance(at(&places[bone]))).fold(0.0, f32::max);
    if above > reach * 0.1 { above } else { reach }
}

/// All moments at which something in a clip changes, with more in between.
fn moments(clip: &Clip) -> Vec<f32> {
    let mut keys: Vec<f32> = clip.channels().iter().flat_map(|c| c.times.iter().copied()).collect();
    // A step is two keys right after one another.
    for channel in clip.channels().iter().filter(|c| c.interpolation == Interpolation::Step) {
        keys.extend(channel.times.iter().map(|&t| t.next_down()).filter(|&t| t > 0.0));
    }
    keys.push(0.0);
    keys.sort_unstable_by(f32::total_cmp);
    keys.dedup();
    let step = STEP.max(clip.seconds() / MAX_KEYS as f32);
    let mut out = Vec::with_capacity(keys.len());
    for pair in keys.windows(2) {
        let parts = ((pair[1] - pair[0]) / step).ceil().max(1.0) as usize;
        let inner = (0..parts).map(|i| pair[0] + (pair[1] - pair[0]) * i as f32 / parts as f32);
        out.extend(inner);
    }
    out.extend(keys.last());
    out.dedup();
    out
}

/// A channel through the given values, or `None` if they never leave the resting one.
fn channel<const N: usize>(
    bone: usize,
    property: Property,
    times: &[f32],
    values: Vec<[f32; N]>,
    rest: [f32; N],
) -> Option<Channel> {
    let near = |a: &[f32; N], b: &[f32; N]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < NOTHING);
    if values.iter().all(|v| near(v, &rest)) {
        return None;
    }
    // Keys inside of a stretch where nothing changes are left out.
    let is_needed = |i: usize| {
        i == 0
            || i + 1 == values.len()
            || !near(&values[i], &values[i - 1])
            || !near(&values[i], &values[i + 1])
    };
    let kept: Vec<usize> = (0..values.len()).filter(|&i| is_needed(i)).collect();
    Some(Channel {
        bone: bone as u16,
        property,
        interpolation: Interpolation::Linear,
        times: kept.iter().map(|&i| times[i]).collect(),
        values: kept.iter().flat_map(|&i| values[i]).collect(),
    })
}

/// Writes a clip of `from` anew for `to`. `sources` is from [`match_bones`].
pub fn retarget(from: &Rig, to: &Rig, clip: &Clip, sources: &[Option<u16>]) -> Clip {
    let (from_rest, to_rest) = (rest(from), rest(to));
    let (from_turns, to_turns) = (turns(from, &from_rest), turns(to, &to_rest));
    let (from_places, to_places) = (places(from, &from_rest), places(to, &to_rest));
    // The first bone with a counterpart has none above it, as parents come first.
    let top = sources.iter().position(Option::is_some);
    let top = top.and_then(|t| Some((t, usize::from(sources[t]?))));
    let scale = top.map_or(1.0, |(t, s)| {
        let ratio = height(&to_places, t) / height(&from_places, s);
        if ratio.is_finite() && ratio > 0.0 { ratio } else { 1.0 }
    });

    let times = moments(clip);
    let mut rotations: Vec<Vec<[f32; 4]>> = vec![Vec::new(); to.bones.len()];
    let mut ways: Vec<[f32; 3]> = Vec::new();
    for &time in &times {
        let mut pose = from_rest.clone();
        for channel in clip.channels().iter().filter(|c| c.property.is_place()) {
            channel.apply(time, &mut pose[usize::from(channel.bone)]);
        }
        let now = turns(from, &pose);
        let mut new = to_rest.clone();
        let mut new_turns: Vec<Quat> = Vec::with_capacity(new.len());
        for (i, bone) in to.bones.iter().enumerate() {
            let parent = bone.parent.map_or(Quat::IDENTITY, |p| new_turns[usize::from(p)]);
            if let Some(source) = sources[i].map(usize::from) {
                let turned = now[source] * from_turns[source].inverse();
                let local = (parent.inverse() * turned * to_turns[i]).normalize();
                // The two ways to write a turn must not alternate between keys.
                let last = rotations[i].last().map_or(bone.rest.rotation, |&q| Quat::from_array(q));
                new[i].rotation = if local.dot(last) < 0.0 { -local } else { local };
                rotations[i].push(new[i].rotation.to_array());
            }
            new_turns.push((parent * new[i].rotation).normalize());
        }
        if let Some((target, source)) = top {
            let moved = places(from, &pose)[source].translation - from_places[source].translation;
            let place = to_places[target].translation + moved * scale;
            let parent = to.bones[target].parent;
            let parent = parent.map_or(Affine3A::IDENTITY, |p| to_places[usize::from(p)]);
            let local = parent.inverse().transform_point3a(place);
            let is_finite = local.is_finite();
            ways.push(if is_finite { local.into() } else { to_rest[target].translation.into() });
        }
    }

    let mut channels: Vec<Channel> = Vec::new();
    if let Some((target, _)) = top {
        let rest = to_rest[target].translation.to_array();
        channels.extend(channel(target, Property::Translation, &times, ways, rest));
    }
    for (i, values) in rotations.into_iter().enumerate().filter(|(_, v)| !v.is_empty()) {
        let rest = to_rest[i].rotation.to_array();
        channels.extend(channel(i, Property::Rotation, &times, values, rest));
    }
    // Shapes go by their names.
    for old in clip.channels().iter().filter(|c| c.property == Property::Weight) {
        let name = &from.morphs[usize::from(old.bone)].name;
        let same = to.morphs.iter().enumerate().filter(|(_, m)| m.name == *name);
        channels.extend(same.map(|(i, _)| Channel { bone: i as u16, ..old.clone() }));
    }
    // Lights and cameras stay on the same part of the body.
    for old in clip.channels().iter().filter(|c| c.property.is_setting()) {
        let same = sources.iter().enumerate().filter(|(_, s)| **s == Some(old.bone));
        channels.extend(same.map(|(i, _)| Channel { bone: i as u16, ..old.clone() }));
    }
    // A clip whose end is still must keep its length.
    let length = channels.iter().filter_map(|c| c.times.last()).fold(0.0f32, |a, &b| a.max(b));
    if length < clip.seconds() {
        let bone = top.map_or(0, |(t, _)| t);
        let hold = to_rest[bone].scale.to_array();
        channels.push(Channel {
            bone: bone as u16,
            property: Property::Scale,
            interpolation: Interpolation::Step,
            times: vec![0.0, clip.seconds()],
            values: [hold, hold].concat(),
        });
    }
    Clip::new(clip.name.clone(), channels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bone(name: &str, parent: Option<u16>, at: Vec3, rotation: Quat) -> Bone {
        let rest = BonePose { translation: at, rotation, scale: Vec3::ONE };
        Bone { name: name.into(), parent, rest }
    }

    fn turn(bone: u16, to: Quat) -> Channel {
        Channel {
            bone,
            property: Property::Rotation,
            interpolation: Interpolation::Linear,
            times: vec![0.0, 1.0],
            values: [Quat::IDENTITY, to].map(|q| q.to_array()).concat(),
        }
    }

    /// Hips at height 1 with a thigh that points down.
    fn source() -> Rig {
        let walk = Channel {
            bone: 0,
            property: Property::Translation,
            interpolation: Interpolation::Linear,
            times: vec![0.0, 1.0],
            values: vec![0.0, 1.0, 0.0, 0.0, 1.0, 3.0],
        };
        Rig {
            bones: vec![
                bone("mixamorig:Hips", None, Vec3::Y, Quat::IDENTITY),
                bone("mixamorig:LeftUpLeg", Some(0), Vec3::ZERO, Quat::IDENTITY),
                bone("mixamorig:LeftLeg", Some(1), Vec3::Y * -1.0, Quat::IDENTITY),
            ],
            clips: vec![Clip::new("Walk", vec![walk, turn(1, Quat::from_rotation_x(1.0))])],
            ..Rig::default()
        }
    }

    /// Twice as large, below another bone, and with axes that point elsewhere.
    fn target() -> Rig {
        let tilt = Quat::from_rotation_z(1.2);
        Rig {
            bones: vec![
                bone("Root", None, Vec3::ZERO, Quat::from_rotation_x(-1.5)),
                bone(
                    "pelvis",
                    Some(0),
                    Quat::from_rotation_x(1.5) * (Vec3::Y * 2.0),
                    Quat::from_rotation_x(1.5) * tilt,
                ),
                bone("thigh_l", Some(1), Vec3::ZERO, Quat::from_rotation_y(0.7)),
                bone(
                    "calf_l",
                    Some(2),
                    (tilt * Quat::from_rotation_y(0.7)).inverse() * (Vec3::Y * -2.0),
                    Quat::IDENTITY,
                ),
            ],
            ..Rig::default()
        }
    }

    #[test]
    fn names_of_different_programs_match() {
        for names in [
            &["mixamorig:LeftForeArm", "forearm.L", "lowerarm_l", "Left_LowerArm"][..],
            &["Hips", "pelvis", "Bip|Hip", "DEF-hips"],
            &["RightUpLeg", "thigh.R", "thigh_r", "UpperLeg_R"],
            &["Spine1", "spine_01", "spine.001"],
        ] {
            for name in names {
                assert_eq!(plain_name(name), plain_name(names[0]), "{name}");
            }
        }
        assert_ne!(plain_name("hand_l"), plain_name("hand_r"));
        assert_ne!(plain_name("spine_01"), plain_name("spine_02"));
        assert_ne!(plain_name("spine_10"), plain_name("spine_01"));
    }

    #[test]
    fn clips_fit_another_skeleton() {
        let (from, to) = (source(), target());
        to.validate().unwrap();
        let sources = match_bones(&from, &to, &[]).unwrap();
        assert_eq!(sources, [None, Some(0), Some(1), Some(2)]);
        let clip = retarget(&from, &to, &from.clips[0], &sources);
        assert_eq!(clip.seconds(), 1.0);
        for time in [0.0, 0.37, 1.0] {
            let pose = |rig: &Rig, clip: &Clip| {
                let mut pose = rest(rig);
                for c in clip.channels() {
                    c.apply(time, &mut pose[usize::from(c.bone)]);
                }
                places(rig, &pose)
            };
            let (a, b) = (pose(&from, &from.clips[0]), pose(&to, &clip));
            for i in 0..3 {
                // All of it is twice as large.
                let (a, b) = (a[i].translation * 2.0, b[i + 1].translation);
                assert!(a.abs_diff_eq(b, 2e-3), "bone {i} at {time}: {a} and {b}");
            }
        }
        let mut whole = to.clone();
        whole.clips.push(clip);
        whole.validate().unwrap();
    }

    #[test]
    fn bones_can_be_paired_by_hand() {
        let (from, to) = (source(), target());
        let pair = |a: &str, b: &str| [a.to_owned(), b.to_owned()];
        let pairs = [pair("mixamorig:LeftLeg", "thigh_l")];
        assert_eq!(match_bones(&from, &to, &pairs).unwrap(), [None, Some(0), Some(2), None]);
        assert!(match_bones(&from, &to, &[pair("Tail", "pelvis")]).is_err());
        let mut strange = to;
        strange.bones.iter_mut().for_each(|b| b.name.insert(0, 'x'));
        assert!(match_bones(&from, &strange, &[]).is_err());
    }

    #[test]
    fn steps_and_shapes_are_kept() {
        let mut from = source();
        from.morphs = vec![Morph { name: "Smile".into(), rest: 0.0 }];
        let mut to = target();
        to.morphs = ["Blink", "Smile"].map(|n| Morph { name: n.into(), rest: 0.0 }).into();
        let mut jump = turn(1, Quat::from_rotation_x(1.0));
        jump.interpolation = Interpolation::Step;
        let mut smile = jump.clone();
        (smile.bone, smile.property, smile.values) = (0, Property::Weight, vec![0.0, 1.0]);
        let clip = Clip::new("Jump", vec![jump, smile]);
        let sources = match_bones(&from, &to, &[]).unwrap();
        let clip = retarget(&from, &to, &clip, &sources);
        let thigh = clip.channels().iter().find(|c| c.bone == 2).unwrap();
        let rest = to.bones[2].rest.rotation;
        assert!(Quat::from_array(thigh.value(0.99)).angle_between(rest) < 1e-3);
        assert!(Quat::from_array(thigh.value(1.0)).angle_between(rest) > 0.9);
        let smile = clip.channels().iter().find(|c| c.property == Property::Weight).unwrap();
        assert_eq!((smile.bone, smile.value(1.0)[0]), (1, 1.0));
    }
}
