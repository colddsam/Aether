//! Runs a scene as a game: physics, scripts and sound in step. The editor's Play button and
//! exported games both use it, so a game behaves the same in either.

pub mod autoplay;
pub mod package;
pub mod telemetry;

use aether_audio::Audio;
use aether_core::{CommandBus, CommandSource, Transform};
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
                bus.begin_play();
                (self.seconds, self.ticks) = (0.0, 0);
                self.clock = Clock::default();
                self.physics.start(bus);
                self.audio.start(bus);
                self.scripts.start(bus);
                self.touches.clear();
            }
            // There is nothing to pause.
            (PlayState::Stopped, PlayState::Paused) => return,
            (_, PlayState::Stopped) => {
                if let Err(error) = bus.end_play() {
                    report(bus, format!("Could not restore the scene: {error}"));
                    return;
                }
                self.physics.stop();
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
        self.scripts.tick(bus, &mut self.physics, &mut self.audio, &self.touches);
        self.physics.world.tick();
        self.physics.take_touches(&mut self.touches);
        self.ticks += 1;
    }

    fn show(&mut self, bus: &mut CommandBus, share: f32) {
        if let Err(error) = self.physics.show(bus, share) {
            report(bus, format!("Could not show the simulation: {error}"));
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
