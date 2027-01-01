//! What one animator plays, and how it goes over from one clip to the next.

use std::sync::Arc;

use aether_core::asset::Rig;
use aether_core::asset::rig::BonePose;
use aether_core::glam::Affine3A;
use aether_core::{Animator, BlendTree, Morphs};

use crate::ground::{self, Ground};
use crate::ik::{self, Goal};
use crate::pose::{self, Pose, Setting};
use crate::tree::Tree;

/// A clip that plays. Times have 64 bits, so that hours of play stay smooth.
#[derive(Clone, Copy, Debug, Default)]
struct Layer {
    clip: Option<u32>,
    looped: bool,
    /// Moment of the clip that it began at.
    start: f32,
    /// How far the clip has run, in its own seconds.
    run: f64,
    /// How much of that was in the latest tick.
    step: f64,
    /// Seconds since it began to fade in, and how long that takes.
    age: f64,
    age_step: f64,
    fade: f32,
}

impl Layer {
    fn time(&self, rig: &Rig, back: f64) -> f32 {
        let length = clip_seconds(rig, self.clip);
        let time = f64::from(self.start) + self.run - self.step * back;
        if length <= 0.0 {
            0.0
        } else if self.looped {
            time.rem_euclid(f64::from(length)) as f32
        } else {
            time.clamp(0.0, f64::from(length)) as f32
        }
    }

    /// How far the latest tick took a bone over the ground.
    fn way(&self, rig: &Rig, bone: u16) -> Ground {
        let Some(clip) = self.clip.filter(|_| self.step != 0.0) else { return Ground::NONE };
        let length = f64::from(clip_seconds(rig, self.clip));
        if length <= 0.0 {
            return Ground::NONE;
        }
        let now = f64::from(self.start) + self.run;
        let round = |time: f64| (time / length).floor() as i32;
        let rounds = if self.looped { round(now) - round(now - self.step) } else { 0 };
        ground::between(rig, clip, bone, [self.time(rig, 1.0), self.time(rig, 0.0)], rounds)
    }

    fn share(&self, back: f64) -> f32 {
        let age = (self.age - self.age_step * back) as f32;
        if self.fade > 0.0 { (age / self.fade).clamp(0.0, 1.0) } else { 1.0 }
    }

    fn is_finished(&self, rig: &Rig) -> bool {
        let length = clip_seconds(rig, self.clip);
        let time = f64::from(self.start) + self.run;
        self.clip.is_none()
            || (!self.looped && self.run != 0.0 && !(0.0..f64::from(length)).contains(&time))
    }
}

fn clip_seconds(rig: &Rig, clip: Option<u32>) -> f32 {
    clip.and_then(|c| rig.clips.get(c as usize)).map_or(0.0, |c| c.seconds())
}

/// Clips that can fade into each other at the same time.
const LAYERS: usize = 4;

type Posed = (Vec<(u16, BonePose)>, Vec<(u16, f32)>);

pub(crate) struct Player {
    pub rig: Arc<Rig>,
    /// The component as it was last read.
    pub animator: Animator,
    speed: f32,
    /// The oldest first. Each fades in over those before it.
    layers: [Layer; LAYERS],
    count: usize,
    /// Plays wherever a layer has no clip.
    tree: Option<Tree>,
    /// How much of each shape shows where no clip moves it.
    morphs: Vec<f32>,
    /// The component that they are from, apart from what scripts have set.
    source: Option<Morphs>,
    pose: Pose,
    other: Pose,
    /// Shapes as they were last shown.
    pub shown_morphs: Vec<f32>,
    /// Lights and cameras as they were last shown.
    pub shown_settings: Vec<Setting>,
    pub bones: Vec<Affine3A>,
    old_bones: Vec<Affine3A>,
    /// How far the entity has to move, since it was last asked.
    way: Ground,
    /// Bones and shapes that are being posed by hand, if this shows a pose.
    posed: Option<Posed>,
}

impl Player {
    pub fn new(rig: Arc<Rig>, animator: Animator) -> Self {
        let pose = Pose::for_rig(&rig);
        let mut new = Self {
            shown_settings: pose.settings.clone(),
            bones: rig.rest_places(),
            old_bones: Vec::with_capacity(rig.bones.len()),
            pose,
            other: Pose::for_rig(&rig),
            morphs: rig.morphs.iter().map(|m| m.rest).collect(),
            source: None,
            shown_morphs: Vec::with_capacity(rig.morphs.len()),
            tree: None,
            way: Ground::NONE,
            rig,
            animator,
            speed: animator.speed,
            layers: Default::default(),
            count: 0,
            posed: None,
        };
        new.play(animator.clip, animator.looped, 0.0);
        new
    }

    /// Takes over a changed component.
    pub fn follow(&mut self, animator: Animator) {
        let old = std::mem::replace(&mut self.animator, animator);
        if old.speed != animator.speed {
            self.speed = animator.speed;
        }
        if old.clip != animator.clip {
            self.play(animator.clip, animator.looped, animator.fade);
        } else if old.looped != animator.looped {
            self.latest_mut().looped = animator.looped;
        }
    }

    /// Takes over changed shapes and a changed blend tree.
    pub fn follow_parts(&mut self, morphs: Option<Morphs>, tree: Option<BlendTree>) {
        if self.source != morphs {
            for (weight, morph) in self.morphs.iter_mut().zip(&self.rig.morphs) {
                let of = |m: &Option<Morphs>| m.as_ref()?.0.get(&morph.name).copied();
                if of(&self.source) != of(&morphs) {
                    *weight = of(&morphs).unwrap_or(morph.rest);
                }
            }
            self.source = morphs;
        }
        match (&mut self.tree, tree) {
            (Some(old), Some(new)) => old.follow(&new, &self.rig),
            (old, new) => *old = new.map(|t| Tree::new(&t, &self.rig)),
        }
    }

    /// Sets every shape with this name. Returns whether there is one.
    pub fn set_morph(&mut self, name: &str, weight: f32) -> bool {
        let named = self.morphs.iter_mut().zip(&self.rig.morphs).filter(|(_, m)| m.name == name);
        named.map(|(w, _)| *w = weight).count() > 0
    }

    pub fn morph(&self, name: &str) -> Option<f32> {
        let place = self.rig.morphs.iter().position(|m| m.name == name)?;
        self.morphs.get(place).copied()
    }

    pub fn morphs(&self) -> &[f32] {
        &self.morphs
    }

    pub fn tree(&self) -> Option<&Tree> {
        self.tree.as_ref()
    }
    pub fn tree_mut(&mut self) -> Option<&mut Tree> {
        self.tree.as_mut()
    }

    fn latest(&self) -> &Layer {
        &self.layers[self.count.max(1) - 1]
    }
    fn latest_mut(&mut self) -> &mut Layer {
        &mut self.layers[self.count.max(1) - 1]
    }

    pub fn clip(&self) -> Option<u32> {
        self.latest().clip
    }
    pub fn is_finished(&self) -> bool {
        self.latest().is_finished(&self.rig)
    }
    pub fn time(&self) -> f32 {
        self.latest().time(&self.rig, 0.0)
    }
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed;
    }

    /// Goes over to a clip. Goes on if it already plays, so this can be called in every tick.
    pub fn play(&mut self, clip: Option<u32>, looped: bool, fade: f32) {
        if self.count > 0 {
            let same = self.latest().clip == clip && self.latest().looped == looped;
            if same && (clip.is_none() || !self.is_finished()) {
                return;
            }
        }
        if fade <= 0.0 {
            self.count = 0;
        } else if self.count == LAYERS {
            // The oldest is covered by three others, so few will notice.
            self.layers.rotate_left(1);
            self.count -= 1;
        }
        let start = if self.speed < 0.0 { clip_seconds(&self.rig, clip) } else { 0.0 };
        self.layers[self.count] = Layer { clip, looped, start, fade, ..Layer::default() };
        self.count += 1;
    }

    /// Shows one moment of a clip and nothing else.
    pub fn hold(&mut self, clip: Option<u32>, time: f32) {
        self.layers[0] = Layer { clip, start: time, ..Layer::default() };
        self.count = 1;
        self.posed = None;
        if let Some(tree) = &mut self.tree {
            tree.hold(&self.rig, time);
        }
    }

    /// Shows one moment of a clip exactly as its keys are, apart from some bones and shapes.
    pub fn pose(
        &mut self,
        clip: Option<u32>,
        time: f32,
        bones: &[(u16, BonePose)],
        shapes: &[(u16, f32)],
    ) {
        self.hold(clip, time);
        self.posed = Some((bones.to_vec(), shapes.to_vec()));
    }

    /// How far the entity has to move, seen from the model as it stands.
    pub fn take_way(&mut self) -> Ground {
        std::mem::take(&mut self.way)
    }

    pub fn tick(&mut self, seconds: f32) {
        for layer in &mut self.layers[..self.count] {
            layer.step = f64::from(seconds) * f64::from(self.speed);
            layer.run += layer.step;
            layer.age_step = f64::from(seconds);
            layer.age += layer.age_step;
        }
        if let Some(tree) = &mut self.tree {
            tree.tick(&self.rig, f64::from(seconds) * f64::from(self.speed));
        }
        if let Some(bone) = self.animator.root_motion {
            let mut way = Ground::NONE;
            for (i, layer) in self.layers[..self.count].iter().enumerate() {
                let new = match (layer.clip, &self.tree) {
                    (None, Some(tree)) => tree.way(&self.rig, bone),
                    _ => layer.way(&self.rig, bone),
                };
                way = if i == 0 { new } else { way.blend(&new, layer.share(0.0)) };
            }
            self.way = self.way.then(&way);
        }
        // Whatever is below a clip that has faded in fully cannot be seen, now or a tick ago.
        if let Some(full) = self.layers[..self.count].iter().rposition(|l| l.share(1.0) >= 1.0) {
            self.layers[..self.count].rotate_left(full);
            self.count -= full;
        }
    }

    /// Remembers what parameters were in the last tick, before scripts change them.
    pub fn begin_tick(&mut self) {
        if let Some(tree) = &mut self.tree {
            tree.remember();
        }
    }

    /// Where the bones are after the last tick. `goals` gives what pulls them, in order, as seen
    /// from where they are without.
    pub fn bones_now(
        &mut self,
        goals: impl FnMut(usize, &[Affine3A]) -> Option<Goal>,
        out: &mut Vec<Affine3A>,
    ) {
        self.sample(0.0);
        pose::places(&self.rig, &self.pose.bones, out);
        self.pull(goals, out);
    }

    fn pull(
        &mut self,
        mut goals: impl FnMut(usize, &[Affine3A]) -> Option<Goal>,
        places: &mut Vec<Affine3A>,
    ) {
        for i in 0.. {
            let Some(goal) = goals(i, places) else { break };
            ik::reach(&self.rig, &mut self.pose.bones, places, &goal);
            pose::places(&self.rig, &self.pose.bones, places);
        }
    }

    /// Works out where the bones are, `share` of the way from the last tick but one to the
    /// last. Returns whether they or shapes moved.
    pub fn place_bones(
        &mut self,
        share: f32,
        goals: impl FnMut(usize, &[Affine3A]) -> Option<Goal>,
    ) -> bool {
        self.sample(f64::from(1.0 - share));
        let mut bones = std::mem::take(&mut self.old_bones);
        pose::places(&self.rig, &self.pose.bones, &mut bones);
        self.pull(goals, &mut bones);
        self.old_bones = std::mem::replace(&mut self.bones, bones);
        // The pose itself also changes when only its latest moment is asked for.
        let is_same =
            self.shown_morphs == self.pose.morphs && self.shown_settings == self.pose.settings;
        self.shown_settings.clone_from(&self.pose.settings);
        self.shown_morphs.clone_from(&self.pose.morphs);
        !is_same || self.bones != self.old_bones
    }

    fn sample(&mut self, back: f64) {
        if let Some((bones, shapes)) = &self.posed {
            let layer = self.layers[0];
            pose::sample(&self.rig, layer.clip, layer.start, &self.morphs, &mut self.pose);
            for (bone, pose) in bones {
                if let Some(bone) = self.pose.bones.get_mut(usize::from(*bone)) {
                    *bone = *pose;
                }
            }
            for (shape, weight) in shapes {
                if let Some(shape) = self.pose.morphs.get_mut(usize::from(*shape)) {
                    *shape = *weight;
                }
            }
            return;
        }
        let Self { rig, morphs, tree, layers, pose, other, animator, .. } = self;
        for (i, layer) in layers[..self.count].iter().enumerate() {
            let out = if i == 0 { &mut *pose } else { &mut *other };
            if let (None, Some(tree)) = (layer.clip, tree.as_mut()) {
                tree.sample(rig, animator.root_motion, morphs, back, out);
            } else {
                pose::sample(rig, layer.clip, layer.time(rig, back), morphs, out);
                if let Some(bone) = animator.root_motion {
                    ground::hold_still(rig, bone, &mut out.bones);
                }
            }
            if i > 0 {
                pose::blend(pose, other, layer.share(back));
            }
        }
    }
}
