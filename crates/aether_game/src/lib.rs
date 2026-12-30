//! Runs a scene as a game: physics, animation, scripts and sound in step. The editor's Play
//! button and exported games both use it, so a game behaves the same in either.

pub mod autoplay;
pub mod package;
pub mod telemetry;

use aether_animation::{Animations, Ground};
use aether_audio::Audio;
use aether_core::glam::{Quat, Vec3};
use aether_core::{BodyKind, CommandBus, CommandSource, EntityId, Scene, Transform};
use aether_physics::{Clock, Physics, TICK, Touch};
use aether_script::{Input, Scripts};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlayState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

#[derive(Default)]
pub struct Game {
    pub physics: Physics,
    pub animations: Animations,
    pub audio: Audio,
    pub scripts: Scripts,
    clock: Clock,
    state: PlayState,
    /// Seconds that the scene has played.
    seconds: f32,
    /// Seconds that went by since the last [`Self::play_audio`].
    passed: f32,
    ticks: u64,
    /// What touched in the latest tick.
    touches: Vec<Touch>,
    /// How far clips moved their animators in the latest tick.
    ways: Vec<(EntityId, Ground)>,
    /// Characters that a clip makes walk.
    walking: Vec<EntityId>,
}

/// What moves when a clip with root motion moves an animator: the character or body that it is
/// a part of, or else the entity itself.
fn mover(scene: &Scene, animator: EntityId) -> EntityId {
    let above = || std::iter::successors(Some(animator), |&id| scene.parent(id));
    let moves = |id: &EntityId| scene.body(*id).is_some_and(|b| b.kind != BodyKind::Static);
    let character = above().find(|&id| scene.character(id).is_some());
    character.or_else(|| above().find(moves)).unwrap_or(animator)
}

impl Game {
    pub fn state(&self) -> PlayState {
        self.state
    }
    pub fn seconds(&self) -> f32 {
        self.seconds
    }
    /// Ticks since the scene began to play.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Starts, pauses, goes on or stops. Stopping restores the scene.
    pub fn set_state(&mut self, bus: &mut CommandBus, state: PlayState) {
        match (self.state, state) {
            (PlayState::Stopped, PlayState::Playing) => {
                // Physics has to see meshes in their own shape.
                if let Err(error) = self.animations.end_preview(bus) {
                    report(bus, format!("Could not end the preview: {error}"));
                }
                bus.begin_play();
                (self.seconds, self.ticks) = (0.0, 0);
                self.clock = Clock::default();
                self.physics.start(bus);
                self.animations.start(bus);
                self.audio.start(bus);
                self.scripts.start(bus);
                self.touches.clear();
                self.walking.clear();
            }
            // There is nothing to pause.
            (PlayState::Stopped, PlayState::Paused) => return,
            (_, PlayState::Stopped) => {
                if let Err(error) = bus.end_play() {
                    report(bus, format!("Could not restore the scene: {error}"));
                    return;
                }
                self.physics.stop();
                self.animations.stop();
                self.audio.stop();
                self.scripts.stop();
            }
            _ => self.audio.pause(state == PlayState::Paused),
        }
        self.state = state;
    }

    /// Lets time go by, if the scene plays.
    pub fn pass_time(&mut self, seconds: f32) {
        if self.state == PlayState::Playing {
            self.seconds += seconds;
            self.clock.add(seconds);
            self.passed = seconds;
        }
    }

    /// Runs the ticks that are due and moves the scene along.
    pub fn simulate(&mut self, bus: &mut CommandBus) {
        if self.state != PlayState::Playing {
            return;
        }
        while self.clock.next_tick() {
            self.tick(bus);
        }
        self.show(bus, self.clock.share());
    }

    /// Runs some ticks at once and pauses.
    pub fn step(&mut self, bus: &mut CommandBus, ticks: u32) {
        if self.state == PlayState::Stopped {
            self.set_state(bus, PlayState::Playing);
        }
        self.set_state(bus, PlayState::Paused);
        for _ in 0..ticks {
            self.tick(bus);
            self.seconds += TICK;
        }
        self.show(bus, 1.0);
    }

    fn tick(&mut self, bus: &mut CommandBus) {
        self.physics.sync(bus);
        self.animations.sync(bus);
        let Self { physics, animations, audio, .. } = self;
        animations.begin_tick();
        self.scripts.tick(bus, physics, animations, audio, &self.touches);
        self.animations.tick(TICK);
        self.move_along(bus);
        if self.animations.attach(bus) {
            // Bodies on bones have to arrive with this tick. This cannot fail while playing.
            let _ = bus.simulate(|_| {});
            self.physics.sync_moved(bus.scene());
        }
        self.physics.world.tick();
        self.physics.take_touches(&mut self.touches);
        self.ticks += 1;
    }

    /// Lets clips with root motion move their entities.
    fn move_along(&mut self, bus: &mut CommandBus) {
        let Self { physics, animations, ways, walking, .. } = self;
        ways.clear();
        animations.take_ways(|id, way| ways.push((id, way)));
        let mut has_parts = false;
        for &(animator, way) in ways.iter() {
            let scene = bus.scene();
            let Some(world) = scene.current_transform(animator) else { continue };
            let id = mover(scene, animator);
            let (is_walker, is_dynamic) = (
                scene.character(id).is_some(),
                scene.body(id).is_some_and(|b| b.kind == BodyKind::Dynamic),
            );
            if way == Ground::NONE {
                // Told to walk once, a character goes on until told otherwise.
                if let Some(i) = walking.iter().position(|w| *w == id) {
                    walking.swap_remove(i);
                    physics.walk_along(id, Vec3::ZERO);
                }
                continue;
            }
            let shift = world.transform_vector3(way.shift);
            let (_, facing, center) = world.to_scale_rotation_translation();
            let turn = facing * Quat::from_rotation_y(way.turn) * facing.inverse();
            let now = physics.pose(id).or_else(|| {
                let (_, rotation, position) =
                    scene.current_transform(id)?.to_scale_rotation_translation();
                Some((position, rotation))
            });
            let Some((position, rotation)) = now else { continue };
            let shift = shift + turn * (position - center) - (position - center);
            let rotation = (turn * rotation).normalize();
            if !(shift.is_finite() && rotation.is_normalized()) {
                continue;
            }
            has_parts |= scene.children(id).is_some_and(|c| !c.is_empty());
            if is_walker {
                physics.walk_along(id, shift / TICK);
                if !walking.contains(&id) {
                    walking.push(id);
                }
            } else if is_dynamic {
                let fall = physics.velocity(id).map_or(0.0, |v| v.y);
                physics.set_velocity(id, (shift / TICK).with_y(fall));
            }
            let place = if is_walker || is_dynamic { position } else { position + shift };
            if place != position || way.turn != 0.0 {
                physics.set_pose(id, place, rotation);
                bus.place(id, place, rotation);
            }
        }
        if has_parts {
            let _ = bus.simulate(|_| {});
            physics.sync_moved(bus.scene());
        }
    }

    fn show(&mut self, bus: &mut CommandBus, share: f32) {
        let shown = self.physics.show(bus, share);
        if let Err(error) = shown.and_then(|()| self.animations.show(bus, share)) {
            report(bus, format!("Could not show the simulation: {error}"));
        }
        for problem in self.animations.take_problems() {
            report(bus, problem);
        }
    }

    /// Changes which keys the player holds.
    pub fn input(&mut self, change: impl FnOnce(&mut Input)) {
        self.scripts.input(change);
    }

    /// Brings the sounds up to date. `ears` is where the scene is seen from.
    pub fn play_audio(&mut self, bus: &mut CommandBus, ears: Transform) {
        self.audio.update(bus, ears, std::mem::take(&mut self.passed));
        for problem in self.audio.take_problems() {
            report(bus, problem);
        }
    }
}

fn report(bus: &mut CommandBus, problem: String) {
    bus.note(CommandSource::System, problem, true);
}
