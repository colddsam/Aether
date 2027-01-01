//! Works out where bones are at a moment of a clip, and bends meshes with them.

use aether_core::asset::Rig;
use aether_core::asset::rig::*;
use aether_core::glam::{Affine3A, Quat, Vec3, Vec3A};

/// A setting of the lights and cameras that hang on a bone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    pub bone: u16,
    pub property: Property,
    /// Up to three numbers times the share that clips have in them, and that share. The rest comes
    /// from the component.
    pub value: [f32; 4],
}

/// What a model does at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pose {
    pub bones: Vec<BonePose>,
    /// How much of each shape shows.
    pub morphs: Vec<f32>,
    /// All that any clip of the rig changes, sorted.
    pub settings: Vec<Setting>,
}

impl Pose {
    /// One that never has to grow.
    pub fn for_rig(rig: &Rig) -> Self {
        let channels = rig.clips.iter().flat_map(|c| c.channels());
        let mut settings: Vec<(u16, Property)> =
            channels.filter(|c| c.property.is_setting()).map(|c| (c.bone, c.property)).collect();
        settings.sort_unstable();
        settings.dedup();
        let new = |(bone, property)| Setting { bone, property, value: [0.0; 4] };
        Self {
            settings: settings.into_iter().map(new).collect(),
            bones: Vec::with_capacity(rig.bones.len()),
            morphs: Vec::with_capacity(rig.morphs.len()),
        }
    }
}

/// Fills in the pose of every bone and shape. Bones that the clip does not move rest, and such
/// shapes are as in `morphs`.
pub fn sample(rig: &Rig, clip: Option<u32>, time: f32, morphs: &[f32], out: &mut Pose) {
    out.bones.clear();
    out.bones.extend(rig.bones.iter().map(|b| b.rest));
    out.morphs.clear();
    out.morphs.extend_from_slice(morphs);
    out.settings.iter_mut().for_each(|s| s.value = [0.0; 4]);
    let Some(clip) = clip.and_then(|c| rig.clips.get(c as usize)) else { return };
    for channel in clip.channels() {
        let target = usize::from(channel.bone);
        if channel.property == Property::Weight {
            out.morphs[target] = channel.value(time)[0];
        } else if channel.property.is_setting() {
            let key = (channel.bone, channel.property);
            let place = out.settings.binary_search_by_key(&key, |s| (s.bone, s.property));
            if let Ok(place) = place {
                let [a, b, c, _] = channel.value(time);
                out.settings[place].value = [a, b, c, 1.0];
            }
        } else {
            channel.apply(time, &mut out.bones[target]);
        }
    }
}

/// Moves `pose` towards `other`; at a share of 1 it is there.
pub fn blend(pose: &mut Pose, other: &Pose, share: f32) {
    for (pose, other) in pose.bones.iter_mut().zip(&other.bones) {
        *pose = pose.blend(other, share);
    }
    for (pose, other) in pose.morphs.iter_mut().zip(&other.morphs) {
        *pose += (other - *pose) * share;
    }
    for (pose, other) in pose.settings.iter_mut().zip(&other.settings) {
        pose.blend(other, share);
    }
}

impl Setting {
    pub(crate) fn blend(&mut self, other: &Self, share: f32) {
        self.value.iter_mut().zip(other.value).for_each(|(v, o)| *v += (o - *v) * share);
    }

    /// Adds how `other` differs from the component.
    pub(crate) fn add(&mut self, other: &Self, share: f32) {
        self.value.iter_mut().zip(other.value).for_each(|(v, o)| *v += o * share);
    }
}

/// Adds how `other` differs from the resting pose of a bone.
pub fn add(pose: &mut BonePose, other: &BonePose, rest: &BonePose, share: f32) {
    let turn = rest.rotation.inverse() * other.rotation;
    pose.rotation = (pose.rotation * Quat::IDENTITY.slerp(turn, share)).normalize();
    pose.translation += (other.translation - rest.translation) * share;
    let growth = other.scale / rest.scale;
    if growth.is_finite() {
        pose.scale *= Vec3::ONE.lerp(growth, share);
    }
}

/// Where the bones are in the space of the model.
pub fn places(rig: &Rig, pose: &[BonePose], out: &mut Vec<Affine3A>) {
    out.clear();
    for (bone, pose) in rig.bones.iter().zip(pose) {
        let parent = bone.parent.map_or(Affine3A::IDENTITY, |p| out[usize::from(p)]);
        out.push(parent * pose.affine());
    }
}

/// Memory that bending meshes uses again and again.
#[derive(Default)]
pub struct Work {
    matrices: Vec<Affine3A>,
    shaped: Vec<Vec3>,
    /// The result.
    pub points: Vec<Vec3>,
}

/// Moves the points of a mesh with shapes and then with the bones, or only with shapes if there
/// are none.
pub fn bend(
    skin: &Skin,
    ties: &Ties,
    bones: Option<&[Affine3A]>,
    morphs: &[f32],
    points: &[Vec3],
    work: &mut Work,
) {
    let Work { matrices, shaped, points: out } = work;
    let weight = |s: &Shift| morphs.get(usize::from(s.morph)).copied().unwrap_or(0.0);
    let mut points = points;
    if ties.shifts.iter().any(|s| weight(s) != 0.0) {
        shaped.clear();
        shaped.extend_from_slice(points);
        for shift in &ties.shifts {
            let weight = weight(shift);
            if weight != 0.0 {
                for (&point, &by) in shift.points.iter().zip(&shift.by) {
                    shaped[point as usize] += by * weight;
                }
            }
        }
        points = shaped;
    }
    out.clear();
    let Some(bones) = bones else { return out.extend_from_slice(points) };
    matrices.clear();
    let moves = skin.bones.iter().zip(&skin.binds);
    matrices.extend(moves.map(|(&bone, bind)| skin.to_mesh * bones[usize::from(bone)] * *bind));
    if ties.weights.is_empty() {
        out.extend(points.iter().map(|&p| matrices[0].transform_point3(p)));
        return;
    }
    out.extend(points.iter().zip(&ties.weights).map(|(&p, w)| {
        let mut sum = Vec3A::ZERO;
        for (&bone, &weight) in w.bones.iter().zip(&w.weights) {
            // The strongest come first.
            if weight == 0 {
                break;
            }
            let moved = matrices[usize::from(bone)].transform_point3a(p.into());
            sum += moved * (f32::from(weight) / 65535.0);
        }
        Vec3::from(sum)
    }));
}
