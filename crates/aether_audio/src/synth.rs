//! Makes the sound of a [`Patch`]: an oscillator and noise, a low-pass filter and an envelope.

use std::f32::consts::{PI, TAU};

use aether_core::{Patch, Wave};

pub(crate) struct Synth {
    patch: Patch,
    looped: bool,
    sample: f32,
    time: f32,
    /// Position within the wave, from 0 to 1.
    phase: f32,
    frequency: f32,
    glide: f32,
    cutoff: f32,
    cutoff_glide: f32,
    noise: u32,
    filter: Filter,
    /// Loudness when the release began, and seconds since then.
    release: Option<[f32; 2]>,
}

/// State-variable low-pass filter in Zavalishin's topology-preserving form. It stays stable
/// while the cutoff moves.
#[derive(Default)]
struct Filter {
    state: [f32; 2],
    g: f32,
    damping: f32,
}

impl Filter {
    fn tune(&mut self, cutoff: f32, resonance: f32, sample: f32) {
        self.g = (PI * (cutoff * sample).min(0.45)).tan();
        self.damping = 2.0 - 1.9 * resonance;
    }

    fn run(&mut self, input: f32) -> f32 {
        let [band, low] = self.state;
        let a = 1.0 / (1.0 + self.g * (self.g + self.damping));
        let v1 = a * (band + self.g * (input - low));
        let v2 = low + self.g * v1;
        self.state = [2.0 * v1 - band, 2.0 * v2 - low];
        v2
    }
}

/// Rounds the corners of a wave, whose overtones would otherwise come back as false tones.
fn corner(phase: f32, step: f32) -> f32 {
    if phase < step {
        let t = phase / step;
        2.0 * t - t * t - 1.0
    } else if phase > 1.0 - step {
        let t = (phase - 1.0) / step;
        t * t + 2.0 * t + 1.0
    } else {
        0.0
    }
}

/// Samples between two updates of the glides.
const CONTROL: u32 = 16;

impl Synth {
    pub fn new(patch: Patch, looped: bool, sample_rate: f32, seed: u32) -> Self {
        let updates = (patch.duration * sample_rate / CONTROL as f32).max(1.0);
        Self {
            patch,
            looped,
            sample: 1.0 / sample_rate,
            time: 0.0,
            phase: 0.0,
            frequency: patch.frequency,
            glide: (patch.end_frequency / patch.frequency).powf(1.0 / updates),
            cutoff: patch.cutoff,
            cutoff_glide: (patch.end_cutoff / patch.cutoff).powf(1.0 / updates),
            noise: seed.wrapping_mul(0x9E37_79B9) | 1,
            filter: Filter::default(),
            release: None,
        }
    }

    pub fn is_done(&self) -> bool {
        self.release.is_some_and(|[_, seconds]| seconds >= self.patch.release)
    }

    fn held_loudness(&self) -> f32 {
        let Patch { attack, decay, sustain, .. } = self.patch;
        if self.time < attack {
            self.time / attack
        } else if self.time < attack + decay {
            let left = 1.0 - (self.time - attack) / decay;
            // Ears expect loudness to fall quickly at first.
            sustain + (1.0 - sustain) * left * left
        } else {
            sustain
        }
    }

    /// Starts to fade out.
    pub fn release(&mut self) {
        if self.release.is_none() {
            self.release = Some([self.held_loudness(), 0.0]);
        }
    }

    /// Fills the block. `pitch` multiplies the frequency.
    pub fn render(&mut self, out: &mut [f32], pitch: f32) {
        let Patch { tone, noise, resonance, wave, duration, release, .. } = self.patch;
        for part in out.chunks_mut(CONTROL as usize) {
            self.filter.tune(self.cutoff, resonance, self.sample);
            let step = (self.frequency * pitch * self.sample).min(0.45);
            for out in part {
                let p = self.phase;
                let value = match wave {
                    Wave::Sine => (p * TAU).sin(),
                    Wave::Triangle => 1.0 - 4.0 * (p - 0.5).abs(),
                    Wave::Saw => 2.0 * p - 1.0 - corner(p, step),
                    Wave::Square => {
                        let half = (p + 0.5).fract();
                        let sign = if p < 0.5 { 1.0 } else { -1.0 };
                        sign + corner(p, step) - corner(half, step)
                    }
                };
                self.phase = (p + step).fract();
                // Xorshift.
                self.noise ^= self.noise << 13;
                self.noise ^= self.noise >> 17;
                self.noise ^= self.noise << 5;
                let hiss = self.noise as f32 * (2.0 / u32::MAX as f32) - 1.0;

                let loudness = match &mut self.release {
                    Some([from, seconds]) => {
                        let left = 1.0 - (*seconds / release.max(self.sample)).min(1.0);
                        *seconds += self.sample;
                        *from * left * left
                    }
                    None => self.held_loudness(),
                };
                *out = self.filter.run(value * tone + hiss * noise) * loudness;
                self.time += self.sample;
                if self.time >= duration && !self.looped && self.release.is_none() {
                    self.release();
                }
            }
            if self.time < duration {
                self.frequency *= self.glide;
                self.cutoff *= self.cutoff_glide;
            }
        }
    }
}
