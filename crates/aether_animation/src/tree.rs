//! Plays blend trees: works out how much of each clip shows, and keeps the clips in step.

use aether_core::asset::Rig;
use aether_core::glam::Vec2;
use aether_core::{BlendNode, BlendTree};

use crate::ground::{self, Ground};
use crate::pose::{self, Pose};

/// A part of a tree, with numbers instead of names. Children are numbers of other parts.
enum Part {
    Clip {
        clip: u32,
        speed: f32,
        group: usize,
    },
    Line {
        parameter: usize,
        points: Vec<(f32, usize)>,
    },
    Plane {
        parameters: [usize; 2],
        points: Vec<(Vec2, usize)>,
    },
    Layer {
        base: usize,
        over: usize,
        weight: Option<usize>,
        mask: Option<Vec<bool>>,
        additive: bool,
    },
}

/// Clips that keep in step.
struct Group {
    /// The part that all of them are in.
    root: usize,
    /// Rounds since the start, and how much of that was in the latest tick.
    phase: f64,
    step: f64,
}

pub(crate) struct Tree {
    /// The component that this was made from.
    source: BlendTree,
    parts: Vec<Part>,
    root: usize,
    groups: Vec<Group>,
    values: Vec<f32>,
    /// Those of the tick before.
    old_values: Vec<f32>,
    /// One pose for each level.
    poses: Vec<Pose>,
}

type Weights = [f32; BlendTree::MOST_POINTS];

impl Tree {
    pub fn new(source: &BlendTree, rig: &Rig) -> Self {
        let values: Vec<f32> = source.parameters.iter().map(|p| p.value).collect();
        let mut new = Self {
            source: source.clone(),
            parts: Vec::new(),
            root: 0,
            groups: Vec::new(),
            old_values: values.clone(),
            values,
            poses: (0..=BlendTree::MOST_DEPTH).map(|_| Pose::for_rig(rig)).collect(),
        };
        new.root = new.add(&source.root, None, rig);
        new
    }

    /// Takes over an edited component. Parameters that a script has set stay, and so do the
    /// moments of the clips.
    pub fn follow(&mut self, source: &BlendTree, rig: &Rig) {
        if self.source == *source {
            return;
        }
        let mut new = Self::new(source, rig);
        for (i, parameter) in source.parameters.iter().enumerate() {
            let old = self.source.parameters.iter().position(|p| p == parameter);
            if let Some(old) = old {
                new.values[i] = self.values[old];
                new.old_values[i] = self.old_values[old];
            }
        }
        for (new, old) in new.groups.iter_mut().zip(&self.groups) {
            (new.phase, new.step) = (old.phase, old.step);
        }
        *self = new;
    }

    fn add(&mut self, node: &BlendNode, group: Option<usize>, rig: &Rig) -> usize {
        let names = &self.source.parameters;
        // Checked when the component was set.
        let find = |name: &String| names.iter().position(|p| p.name == *name).unwrap_or(0);
        let parameters = match node {
            BlendNode::Line { parameter, .. } => [find(parameter), 0],
            BlendNode::Plane { x, y, .. } => [find(x), find(y)],
            BlendNode::Layer { weight: Some(weight), .. } => [find(weight), 0],
            _ => [0; 2],
        };
        // The place of the part comes before those of its children.
        let place = self.parts.len();
        self.parts.push(Part::Line { parameter: 0, points: Vec::new() });
        let group = if matches!(node, BlendNode::Layer { .. }) {
            group
        } else {
            Some(group.unwrap_or_else(|| {
                self.groups.push(Group { root: place, phase: 0.0, step: 0.0 });
                self.groups.len() - 1
            }))
        };
        self.parts[place] = match node {
            BlendNode::Clip { clip, speed } => {
                Part::Clip { clip: *clip, speed: *speed, group: group.unwrap_or(0) }
            }
            BlendNode::Line { points, .. } => Part::Line {
                parameter: parameters[0],
                points: points.iter().map(|p| (p.at, self.add(&p.node, group, rig))).collect(),
            },
            BlendNode::Plane { points, .. } => {
                let add =
                    |p: &aether_core::PlanePoint| (Vec2::from(p.at), self.add(&p.node, group, rig));
                Part::Plane { parameters, points: points.iter().map(add).collect() }
            }
            BlendNode::Layer { base, over, weight, bone, additive } => Part::Layer {
                base: self.add(base, group, rig),
                over: self.add(over, group, rig),
                weight: weight.as_ref().map(|_| parameters[0]),
                mask: bone
                    .map(|top| (0..rig.bones.len() as u16).map(|b| rig.is_below(b, top)).collect()),
                additive: *additive,
            },
        };
        place
    }

    pub fn set(&mut self, name: &str, value: f32) -> bool {
        let place = self.source.parameters.iter().position(|p| p.name == name);
        place.map(|i| self.values[i] = value).is_some()
    }

    pub fn get(&self, name: &str) -> Option<f32> {
        let place = self.source.parameters.iter().position(|p| p.name == name)?;
        Some(self.values[place])
    }

    /// A parameter `back` ticks ago, from 0 to 1.
    fn value(&self, parameter: usize, back: f64) -> f32 {
        let (now, old) = (self.values[parameter], self.old_values[parameter]);
        now + (old - now) * back as f32
    }

    /// Calls `visit` with the children that show and their shares, which add up to 1.
    fn for_each_shown(&self, part: &Part, back: f64, mut visit: impl FnMut(usize, f32)) {
        match part {
            Part::Line { parameter, points } => {
                let value = self.value(*parameter, back);
                let next = points.partition_point(|(at, _)| *at <= value);
                match (next.checked_sub(1).and_then(|i| points.get(i)), points.get(next)) {
                    (Some(a), Some(b)) => {
                        let share = (value - a.0) / (b.0 - a.0);
                        visit(a.1, 1.0 - share);
                        if share > 0.0 {
                            visit(b.1, share);
                        }
                    }
                    (Some(only), None) | (None, Some(only)) => visit(only.1, 1.0),
                    (None, None) => {}
                }
            }
            Part::Plane { parameters, points } => {
                let at = parameters.map(|p| self.value(p, back));
                let (weights, sum) = plane_weights(points, Vec2::from(at));
                for (&(_, child), weight) in points.iter().zip(weights) {
                    if weight > 0.0 {
                        visit(child, weight / sum);
                    }
                }
            }
            _ => {}
        }
    }

    /// Seconds of one round of a part, or 0 if nothing in it moves.
    fn length(&self, rig: &Rig, part: usize) -> f32 {
        match &self.parts[part] {
            Part::Clip { clip, speed, .. } => rig.clips[*clip as usize].seconds() / speed,
            Part::Layer { base, .. } => self.length(rig, *base),
            part => {
                let (mut length, mut sum) = (0.0, 0.0);
                self.for_each_shown(part, 0.0, |child, share| {
                    let child = self.length(rig, child);
                    if child > 0.0 {
                        length += child * share;
                        sum += share;
                    }
                });
                if sum > 0.0 { length / sum } else { 0.0 }
            }
        }
    }

    pub fn tick(&mut self, rig: &Rig, seconds: f64) {
        for i in 0..self.groups.len() {
            let length = f64::from(self.length(rig, self.groups[i].root));
            let group = &mut self.groups[i];
            group.step = if length > 0.0 { seconds / length } else { 0.0 };
            group.phase += group.step;
        }
    }

    /// Called at the start of a tick, before parameters are set.
    pub fn remember(&mut self) {
        self.old_values.copy_from_slice(&self.values);
    }

    /// Shows one moment, in seconds since the start.
    pub fn hold(&mut self, rig: &Rig, seconds: f32) {
        self.remember();
        for i in 0..self.groups.len() {
            let length = self.length(rig, self.groups[i].root);
            let phase = if length > 0.0 { f64::from(seconds / length) } else { 0.0 };
            (self.groups[i].phase, self.groups[i].step) = (phase, 0.0);
        }
    }

    /// Seconds until the clips that move the ground are where they were.
    pub fn seconds(&self, rig: &Rig) -> f32 {
        self.length(rig, self.root)
    }

    pub fn sample(
        &mut self,
        rig: &Rig,
        root: Option<u16>,
        morphs: &[f32],
        back: f64,
        out: &mut Pose,
    ) {
        let mut poses = std::mem::take(&mut self.poses);
        self.sample_part(rig, root, morphs, back, self.root, &mut poses);
        std::mem::swap(out, &mut poses[0]);
        self.poses = poses;
    }

    /// The first pose is the result; the others are for the parts below.
    fn sample_part(
        &self,
        rig: &Rig,
        root: Option<u16>,
        morphs: &[f32],
        back: f64,
        part: usize,
        poses: &mut [Pose],
    ) {
        match &self.parts[part] {
            Part::Clip { clip, group, .. } => {
                let Some(out) = poses.first_mut() else { return };
                let group = &self.groups[*group];
                let phase = (group.phase - group.step * back).rem_euclid(1.0);
                let seconds = f64::from(rig.clips[*clip as usize].seconds());
                pose::sample(rig, Some(*clip), (phase * seconds) as f32, morphs, out);
                if let Some(root) = root {
                    ground::hold_still(rig, root, &mut out.bones);
                }
            }
            Part::Layer { base, over, weight, mask, additive } => {
                self.sample_part(rig, root, morphs, back, *base, poses);
                let Some((out, below)) = poses.split_first_mut() else { return };
                let share = weight.map_or(1.0, |w| self.value(w, back).clamp(0.0, 1.0));
                if share == 0.0 {
                    return;
                }
                self.sample_part(rig, root, morphs, back, *over, below);
                let over = &below[0];
                let is_covered = |bone: usize| mask.as_ref().is_none_or(|m| m[bone]);
                for (bone, (pose, over)) in out.bones.iter_mut().zip(&over.bones).enumerate() {
                    if !is_covered(bone) {
                        continue;
                    }
                    if *additive {
                        pose::add(pose, over, &rig.bones[bone].rest, share);
                    } else {
                        *pose = pose.blend(over, share);
                    }
                }
                for (pose, over) in out.settings.iter_mut().zip(&over.settings) {
                    if !is_covered(usize::from(pose.bone)) {
                        continue;
                    }
                    if *additive {
                        pose.add(over, share);
                    } else {
                        pose.blend(over, share);
                    }
                }
                // Shapes belong to no bone.
                if mask.is_none() {
                    let all = out.morphs.iter_mut().zip(&over.morphs).zip(morphs);
                    for ((pose, over), rest) in all {
                        *pose += (over - if *additive { *rest } else { *pose }) * share;
                    }
                }
            }
            part => {
                let mut done = 0.0;
                self.for_each_shown(part, back, |child, share| {
                    done += share;
                    if done == share {
                        self.sample_part(rig, root, morphs, back, child, poses);
                    } else if let Some((out, below)) = poses.split_first_mut() {
                        self.sample_part(rig, root, morphs, back, child, below);
                        pose::blend(out, &below[0], share / done);
                    }
                });
            }
        }
    }

    /// How far the latest tick went over the ground.
    pub fn way(&self, rig: &Rig, bone: u16) -> Ground {
        self.way_of(rig, bone, self.root)
    }

    fn way_of(&self, rig: &Rig, bone: u16, part: usize) -> Ground {
        match &self.parts[part] {
            Part::Clip { clip, group, .. } => {
                let group = &self.groups[*group];
                let (old, now) = (group.phase - group.step, group.phase);
                let seconds = f64::from(rig.clips[*clip as usize].seconds());
                let time = |phase: f64| (phase.rem_euclid(1.0) * seconds) as f32;
                let rounds = (now.floor() - old.floor()) as i32;
                ground::between(rig, *clip, bone, [time(old), time(now)], rounds)
            }
            Part::Layer { base, over, weight, mask, additive } => {
                let base = self.way_of(rig, bone, *base);
                if *additive || mask.as_ref().is_some_and(|m| !m[usize::from(bone)]) {
                    return base;
                }
                let share = weight.map_or(1.0, |w| self.value(w, 0.0).clamp(0.0, 1.0));
                base.blend(&self.way_of(rig, bone, *over), share)
            }
            part => {
                let mut way = Ground::NONE;
                self.for_each_shown(part, 0.0, |child, share| {
                    let child = self.way_of(rig, bone, child);
                    way.shift += child.shift * share;
                    way.turn += child.turn * share;
                });
                way
            }
        }
    }
}

/// Weights of points in a plane by gradient bands, after Rune Skovbo Johansen's "Automated
/// Semi-Procedural Animation for Character Locomotion" (2009): each is 1 at its own point, 0 at
/// all others, and changes smoothly in between. Returns their sum, too, which is above 0.
fn plane_weights(points: &[(Vec2, usize)], at: Vec2) -> (Weights, f32) {
    let mut out = [0.0; BlendTree::MOST_POINTS];
    for (i, (point, _)) in points.iter().enumerate() {
        let others = points.iter().enumerate().filter(|(j, _)| *j != i);
        let weight = others.map(|(_, (other, _))| {
            let way = *other - *point;
            1.0 - (at - *point).dot(way) / way.length_squared()
        });
        out[i] = weight.fold(1.0, f32::min).max(0.0);
    }
    let sum: f32 = out.iter().sum();
    if sum > 1e-6 {
        return (out, sum);
    }
    // Rounding, far away from all points: the nearest one is what shows.
    let far = |i: &usize| points[*i].0.distance_squared(at);
    let nearest = (0..points.len()).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(0);
    out[nearest] = 1.0;
    (out, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_weights_are_exact_at_points_and_smooth_between() {
        let points: Vec<(Vec2, usize)> =
            [[0.0, 0.0], [1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, 2.0]]
                .iter()
                .enumerate()
                .map(|(i, p)| (Vec2::from(*p), i))
                .collect();
        for (i, (at, _)) in points.iter().enumerate() {
            let (weights, sum) = plane_weights(&points, *at);
            for (j, w) in weights.iter().enumerate() {
                assert_eq!(w / sum, f32::from(u8::from(i == j)), "{i} {j}");
            }
        }
        let share = |x: f32, y: f32| {
            let (weights, sum) = plane_weights(&points, Vec2::new(x, y));
            weights.map(|w| w / sum)
        };
        assert_eq!(share(0.5, 0.0)[..3], [0.5, 0.5, 0.0]);
        // Far outside, the nearest points still show.
        assert_eq!(share(1e6, 0.0)[1], 1.0);
        let mut last = share(-3.0, -1.0);
        for i in 0..600 {
            let next = share(-3.0 + i as f32 * 0.01, -1.0 + i as f32 * 0.006);
            for (a, b) in last.iter().zip(next) {
                assert!((a - b).abs() < 0.05);
            }
            last = next;
        }
    }
}
