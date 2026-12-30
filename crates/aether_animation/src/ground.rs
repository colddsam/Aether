//! Root motion: takes the way of a bone over the ground out of a clip, so that it can move the
//! whole entity instead.

use std::f32::consts::PI;

use aether_core::asset::Rig;
use aether_core::asset::rig::BonePose;
use aether_core::glam::{Affine3A, Quat, Vec3};

/// A move along the ground and a turn about the vertical axis, in the space of the model. The
/// turn comes first.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ground {
    pub shift: Vec3,
    pub turn: f32,
}

impl Ground {
    pub const NONE: Self = Self { shift: Vec3::ZERO, turn: 0.0 };

    fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.turn)
    }

    /// How a bone was moved from where it rests.
    fn between(rest: &Affine3A, now: &Affine3A) -> Self {
        let turn_of = |a: &Affine3A| a.to_scale_rotation_translation().1;
        let turn = turn_of(now) * turn_of(rest).inverse();
        // The part of the turn that is about the vertical axis.
        let turn = if turn.y == 0.0 && turn.w == 0.0 { 0.0 } else { 2.0 * turn.y.atan2(turn.w) };
        let (rest, now) = (Vec3::from(rest.translation), Vec3::from(now.translation));
        let shift = now - Quat::from_rotation_y(turn) * rest;
        Self { shift: Vec3::new(shift.x, 0.0, shift.z), turn }
    }

    /// First this and then `next`, which is seen from here.
    pub fn then(&self, next: &Self) -> Self {
        Self { shift: self.shift + self.rotation() * next.shift, turn: self.turn + next.turn }
    }

    pub fn inverse(&self) -> Self {
        Self { shift: -(self.rotation().inverse() * self.shift), turn: -self.turn }
    }

    pub fn affine(&self) -> Affine3A {
        Affine3A::from_rotation_translation(self.rotation(), self.shift)
    }

    /// With the short way around for the turn.
    fn tidy(mut self) -> Self {
        self.turn = (self.turn + PI).rem_euclid(2.0 * PI) - PI;
        self
    }

    pub fn blend(&self, other: &Self, share: f32) -> Self {
        Self {
            shift: self.shift.lerp(other.shift, share),
            turn: self.turn + (other.turn - self.turn) * share,
        }
    }
}

fn chain(rig: &Rig, bone: u16) -> impl Iterator<Item = u16> + '_ {
    std::iter::successors(Some(bone), |&b| rig.bones.get(usize::from(b))?.parent)
}

/// Where a bone is in the model, with the poses that `pose` gives.
fn place(rig: &Rig, bone: u16, pose: impl Fn(u16) -> BonePose) -> Affine3A {
    chain(rig, bone).fold(Affine3A::IDENTITY, |below, bone| pose(bone).affine() * below)
}

fn rest(rig: &Rig, bone: u16) -> Affine3A {
    place(rig, bone, |b| rig.bones[usize::from(b)].rest)
}

/// How far a clip has taken a bone at some moment.
fn at(rig: &Rig, clip: u32, bone: u16, time: f32) -> Ground {
    let channels = rig.clips.get(clip as usize).map_or(&[][..], |c| c.channels());
    let now = place(rig, bone, |b| {
        let mut pose = rig.bones[usize::from(b)].rest;
        channels.iter().filter(|c| c.bone == b).for_each(|c| c.apply(time, &mut pose));
        pose
    });
    Ground::between(&rest(rig, bone), &now)
}

/// How far a clip takes a bone from one moment to another. `rounds` says how often it started
/// over in between, or below zero, how often it did so backwards.
pub fn between(rig: &Rig, clip: u32, bone: u16, [from, to]: [f32; 2], rounds: i32) -> Ground {
    let at = |time| at(rig, clip, bone, time);
    if rounds == 0 {
        return at(from).inverse().then(&at(to)).tidy();
    }
    let (begin, end) = (at(0.0), at(rig.clips[clip as usize].seconds()));
    let round = begin.inverse().then(&end).tidy();
    let round = if rounds < 0 { round.inverse() } else { round };
    // As if the clip went on instead: to the end, whole rounds, and on from the start.
    let (edge, start) = if rounds < 0 { (begin, end) } else { (end, begin) };
    let mut way = at(from).inverse().then(&edge).tidy();
    // Very short clips can start over many times in one tick.
    for _ in 1..rounds.unsigned_abs().min(64) {
        way = way.then(&round);
    }
    way.then(&start.inverse().then(&at(to)).tidy())
}

/// Puts a bone back to where it rests on the ground, with everything below it.
pub fn hold_still(rig: &Rig, bone: u16, bones: &mut [BonePose]) {
    let now = place(rig, bone, |b| bones[usize::from(b)]);
    let way = Ground::between(&rest(rig, bone), &now);
    if way == Ground::NONE {
        return;
    }
    let above = rig.bones[usize::from(bone)].parent;
    let above = above.map_or(Affine3A::IDENTITY, |p| place(rig, p, |b| bones[usize::from(b)]));
    let pose = &mut bones[usize::from(bone)];
    let local = above.inverse() * way.inverse().affine() * above * pose.affine();
    let (scale, rotation, translation) = local.to_scale_rotation_translation();
    // Bones without size have no way back.
    if scale.is_finite() && rotation.is_normalized() && translation.is_finite() {
        *pose = BonePose { translation, rotation, scale };
    }
}
