//! Works out how a sound reaches the two ears.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

use aether_core::AudioSource;
use aether_core::glam::{Quat, Vec3};

/// In metres per second.
pub const SPEED_OF_SOUND: f32 = 343.0;
/// Radius of an average head in metres.
const HEAD: f32 = 0.0875;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener {
    pub position: Vec3,
    /// Looks along -Z, with +X to the right.
    pub rotation: Quat,
    pub velocity: Vec3,
    pub volume: f32,
}

impl Default for Listener {
    fn default() -> Self {
        Self { position: Vec3::ZERO, rotation: Quat::IDENTITY, velocity: Vec3::ZERO, volume: 1.0 }
    }
}

/// How to play a sound right now. Index 0 is the left ear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub gain: [f32; 2],
    /// Seconds until the sound reaches the ear, counted from the nearer one.
    pub delay: [f32; 2],
    /// How much of the high tones arrives, from 0 to 1.
    pub brightness: [f32; 2],
    /// Playing speed.
    pub rate: f32,
    /// Loudness in the reverb.
    pub reverb: f32,
    /// Whether both channels of the sound become one before they are placed.
    pub spatial: bool,
}

/// Loudness at a distance: 1 up to `least`, then falling with the distance, and 0 from `most`.
pub fn attenuation(distance: f32, least: f32, most: f32) -> f32 {
    if distance >= most {
        return 0.0;
    }
    // The falloff of nature never ends, so it fades to nothing towards the largest distance.
    let far = (distance - least).max(0.0) / (most - least);
    let fade = 1.0 - far * far * far * far;
    least / distance.max(least) * fade * fade
}

/// The time by which a sound at this angle (0 ahead, positive to the right) reaches the far
/// ear later, after Woodworth's formula for a round head.
pub fn ear_delay(angle: f32) -> f32 {
    HEAD / SPEED_OF_SOUND * (angle + angle.sin())
}

/// Where and how fast a sound moves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Emitter {
    pub position: Vec3,
    pub velocity: Vec3,
}

pub fn place(source: &AudioSource, emitter: Emitter, listener: &Listener) -> Place {
    let volume = source.volume * listener.volume;
    if !source.spatial {
        return Place {
            gain: [volume; 2],
            delay: [0.0; 2],
            brightness: [1.0; 2],
            rate: source.pitch,
            reverb: volume * source.reverb,
            spatial: false,
        };
    }
    let offset = emitter.position - listener.position;
    let distance = offset.length();
    let away = offset / distance.max(1e-6);
    let direction = listener.rotation.inverse() * away;
    // Inside the head there is no direction.
    let nearness = (distance / (HEAD * 4.0)).min(1.0);
    let side = direction.x.clamp(-1.0, 1.0) * nearness;

    let near_gain = volume * attenuation(distance, source.min_distance, source.max_distance);
    // Equal power: the sum of the squares stays the same. The far ear never hears nothing.
    let pan = FRAC_PI_4 * (1.0 + side * 0.85);
    let spread = std::f32::consts::SQRT_2;
    let gain = [pan.cos(), pan.sin()].map(|g| g * spread * near_gain);

    let late = ear_delay(side.abs().asin().min(FRAC_PI_2));
    let delay = if side > 0.0 { [late, 0.0] } else { [0.0, late] };

    // The head keeps high tones from the far ear, the ears themselves dampen what is behind,
    // and air dampens what is far away.
    let behind = direction.z.max(0.0) * nearness;
    let air = 1.0 / (1.0 + distance * 0.004);
    let shadow = |far: f32| (1.0 - 0.75 * far) * (1.0 - 0.4 * behind) * air;
    let brightness = [shadow(side.max(0.0)), shadow((-side).max(0.0))];

    // Speeds along the line between them. Nothing gets faster than sound here.
    let limit = SPEED_OF_SOUND * 0.5;
    let toward = |velocity: Vec3| (velocity.dot(away) * source.doppler).clamp(-limit, limit);
    let doppler =
        (SPEED_OF_SOUND + toward(listener.velocity)) / (SPEED_OF_SOUND + toward(emitter.velocity));

    // Reverb falls more slowly than the sound itself, so far sounds are mostly reverb.
    let echo = attenuation(distance, source.min_distance, source.max_distance).sqrt();
    Place {
        gain,
        delay,
        brightness,
        rate: source.pitch * doppler.clamp(0.25, 4.0),
        reverb: volume * echo * source.reverb,
        spatial: true,
    }
}

/// Smoothing factor of a one-pole low-pass filter for a brightness.
pub(crate) fn smoothing(brightness: f32, sample_rate: f32) -> f32 {
    // From 700 Hz for the darkest to about 20 kHz.
    let cutoff = 700.0 * 30.0f32.powf(brightness.clamp(0.0, 1.0));
    if brightness >= 1.0 { 1.0 } else { 1.0 - (-TAU * cutoff / sample_rate).exp() }
}
