//! Inverse kinematics: turns the bones above another one so that it gets to a wanted place.

use aether_core::Ik;
use aether_core::asset::Rig;
use aether_core::asset::rig::BonePose;
use aether_core::glam::{Affine3A, Quat, Vec3};

const MOST: usize = Ik::MOST_TURNING as usize + 1;
/// Rounds for chains of more than two bones. Most need fewer.
const ROUNDS: usize = 24;

/// Where to pull a bone, in the space of the model.
pub(crate) struct Goal {
    pub bone: u16,
    pub turning: u8,
    pub place: Vec3,
    /// The rotation to give the bone, too.
    pub rotation: Option<Quat>,
    /// Where elbows and knees point.
    pub pole: Option<Vec3>,
    pub weight: f32,
}

/// Any direction at a right angle to `axis`.
fn beside(axis: Vec3) -> Vec3 {
    axis.normalize_or(Vec3::Y).any_orthonormal_vector()
}

/// The part of `v` at a right angle to `axis`, as a direction, if there is one.
fn across(v: Vec3, axis: Vec3) -> Option<Vec3> {
    let part = v - axis * v.dot(axis);
    (part.length_squared() > 1e-8 * v.length_squared()).then(|| part.try_normalize()).flatten()
}

/// Moves the joints of a chain so that the last one gets as near to `goal` as it can. The first
/// one stays, and so do the distances between neighbours.
fn solve(joints: &mut [Vec3], goal: Vec3, pole: Option<Vec3>) {
    let count = joints.len();
    let mut lengths = [0.0; MOST];
    for i in 1..count {
        lengths[i] = joints[i].distance(joints[i - 1]);
    }
    let lengths = &lengths[1..count];
    let (total, longest) =
        (lengths.iter().sum::<f32>(), lengths.iter().fold(0.0f32, |a, &b| a.max(b)));
    let root = joints[0];
    let Some(axis) = (goal - root).try_normalize().filter(|_| total > 1e-6) else { return };
    // Neither further than the whole chain reaches, nor nearer than its longest part allows.
    let nearest = (2.0 * longest - total).max(0.0);
    let far = goal.distance(root).clamp(nearest, total);
    let goal = root + axis * far;

    // First the whole chain turns towards the goal. So elbows keep their side.
    let end = (joints[count - 1] - root).normalize_or(axis);
    let turn = Quat::from_rotation_arc(end, axis);
    joints[1..].iter_mut().for_each(|j| *j = root + turn * (*j - root));
    let mut bend = joints[1..count - 1].iter().find_map(|j| across(*j - root, axis));
    if let Some(pole) = pole.and_then(|p| across(p - root, axis)) {
        // Then it turns about its own axis.
        if let Some(bend) = bend {
            let about = bend.cross(pole).dot(axis).atan2(bend.dot(pole));
            let turn = Quat::from_axis_angle(axis, about);
            joints[1..].iter_mut().for_each(|j| *j = root + turn * (*j - root));
        }
        bend = Some(pole);
    }
    let bend = bend.unwrap_or_else(|| beside(axis));
    if far >= total * 0.999_999 {
        let mut along = 0.0;
        for (joint, length) in joints[1..].iter_mut().zip(lengths) {
            along += length;
            *joint = root + axis * along;
        }
    } else if let [a, b] = *lengths {
        let along = (a * a + far * far - b * b) / (2.0 * far.max(1e-6));
        let along = along.clamp(-a, a);
        joints[1] = root + axis * along + bend * (a * a - along * along).max(0.0).sqrt();
        joints[2] = goal;
    } else if count > 2 {
        // FABRIK (Aristidou and Lasenby 2011) cannot bend a straight chain, so it gets a push.
        if joints[1..count - 1].iter().all(|j| across(*j - root, axis).is_none()) {
            for joint in &mut joints[1..count - 1] {
                *joint += bend * total * 0.01;
            }
        }
        for _ in 0..ROUNDS {
            joints[count - 1] = goal;
            for i in (1..count - 1).rev() {
                let way = (joints[i] - joints[i + 1]).normalize_or(-axis);
                joints[i] = joints[i + 1] + way * lengths[i];
            }
            for i in 1..count {
                let way = (joints[i] - joints[i - 1]).normalize_or(axis);
                joints[i] = joints[i - 1] + way * lengths[i - 1];
            }
            if joints[count - 1].distance(goal) < total * 1e-5 {
                break;
            }
        }
    }
}

fn rotation_of(place: &Affine3A) -> Quat {
    let (_, rotation, _) = place.to_scale_rotation_translation();
    if rotation.is_normalized() { rotation } else { Quat::IDENTITY }
}

/// Turns bones towards a goal. `places` says where the bones are in the model, and is wrong for
/// those that turned afterwards.
pub(crate) fn reach(rig: &Rig, bones: &mut [BonePose], places: &[Affine3A], goal: &Goal) {
    let parent_of = |bone: u16| rig.bones.get(usize::from(bone))?.parent;
    let mut chain = [goal.bone; MOST];
    let mut count = 1;
    // From the pulled bone upwards.
    while count <= usize::from(goal.turning)
        && let Some(parent) = parent_of(chain[count - 1])
    {
        chain[count] = parent;
        count += 1;
    }
    let chain = &mut chain[..count];
    chain.reverse();
    let at = |bone: u16| Vec3::from(places[usize::from(bone)].translation);
    let mut joints = [Vec3::ZERO; MOST];
    for (joint, &bone) in joints.iter_mut().zip(chain.iter()) {
        *joint = at(bone);
    }
    let joints = &mut joints[..count];
    let is_finite = goal.place.is_finite()
        && goal.pole.is_none_or(Vec3::is_finite)
        && joints.iter().all(|j| j.is_finite());
    if !is_finite || goal.weight <= 0.0 {
        return;
    }
    if count > 1 {
        solve(joints, goal.place, goal.pole);
    }

    let above = parent_of(chain[0]);
    // Where the chain gets to with all of the turn, whatever the weight is.
    let mut above = above.map_or(Affine3A::IDENTITY, |p| places[usize::from(p)]);
    for (i, &bone) in chain.iter().enumerate() {
        let pose = &mut bones[usize::from(bone)];
        let old = pose.rotation;
        let outer = rotation_of(&above);
        if let Some(wanted) = joints.get(i + 1) {
            let place = above * pose.affine();
            let next = place * bones[usize::from(chain[i + 1])].affine();
            let from = Vec3::from(place.translation);
            let ways = [Vec3::from(next.translation) - from, *wanted - from];
            if let [Some(now), Some(wanted)] = ways.map(Vec3::try_normalize) {
                let turn = Quat::from_rotation_arc(now, wanted);
                let pose = &mut bones[usize::from(bone)];
                pose.rotation = (outer.inverse() * turn * outer * old).normalize();
            }
        } else if let Some(rotation) = goal.rotation {
            pose.rotation = (outer.inverse() * rotation).normalize();
        }
        let pose = &mut bones[usize::from(bone)];
        if !pose.rotation.is_finite() {
            pose.rotation = old;
        }
        above *= pose.affine();
        if goal.weight < 1.0 {
            pose.rotation = old.slerp(pose.rotation, goal.weight);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lengths(joints: &[Vec3]) -> Vec<f32> {
        joints.windows(2).map(|j| j[0].distance(j[1])).collect()
    }

    /// Checks that joints get to a goal, or as near as they can, without stretching.
    fn check(joints: &[Vec3], goal: Vec3, pole: Option<Vec3>) -> Vec<Vec3> {
        let mut out = joints.to_vec();
        solve(&mut out, goal, pole);
        for (a, b) in lengths(joints).iter().zip(lengths(&out)) {
            assert!((a - b).abs() < 1e-3, "{goal}: {out:?}");
        }
        assert_eq!(out[0], joints[0]);
        let (reach, far) = (lengths(joints).iter().sum::<f32>(), goal.distance(joints[0]));
        let miss = out.last().unwrap().distance(goal);
        let longest = lengths(joints).into_iter().fold(0.0, f32::max);
        let nearest = (2.0 * longest - reach).max(0.0);
        let least = (far - reach).max(nearest - far).max(0.0);
        assert!((miss - least).abs() < 2e-3 * reach.max(1.0), "{goal}: {miss} {least} {out:?}");
        out
    }

    #[test]
    fn chains_reach_whatever_is_near_enough() {
        let straight: Vec<Vec3> = (0..3).map(|i| Vec3::Y * i as f32).collect();
        let bent = vec![Vec3::ZERO, Vec3::new(0.3, 1.0, 0.0), Vec3::new(0.0, 1.7, 0.2)];
        let long: Vec<Vec3> =
            (0..6).map(|i| Vec3::new(0.1 * (i % 2) as f32, i as f32, 0.0)).collect();
        let straight_long: Vec<Vec3> = (0..6).map(|i| Vec3::X * i as f32 * 0.5).collect();
        for joints in [&straight, &bent, &long, &straight_long] {
            for goal in [
                Vec3::new(0.5, 0.9, 0.3),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, -1.0, 0.0),
                Vec3::new(0.0, 1.2, 0.0),
                Vec3::new(10.0, 2.0, 0.0),
                Vec3::new(1.2, 0.0, 0.0),
            ] {
                check(joints, goal, None);
                let out = check(joints, goal, Some(Vec3::new(0.0, 0.0, 5.0)));
                if goal.length() < 1.6 {
                    assert!(out[1].z > 0.0, "{goal}: elbows point to the pole: {out:?}");
                }
            }
        }
        // The bone's own place is no direction to go to.
        let mut still = bent.clone();
        solve(&mut still, Vec3::ZERO, None);
        assert_eq!(still, bent);
    }

    #[test]
    fn elbows_keep_their_side_without_a_pole() {
        let arm = vec![Vec3::ZERO, Vec3::new(1.0, 0.0, 0.4), Vec3::new(2.0, 0.0, 0.0)];
        let out = check(&arm, Vec3::new(1.5, 0.0, 0.0), None);
        assert!(out[1].z > 0.4 && out[1].y.abs() < 1e-5, "{out:?}");
    }
}
