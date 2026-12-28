//! The half of the engine that runs on the audio thread. It never allocates, frees, locks or
//! waits: everything it needs exists beforehand, and used sounds go back to be freed.

use std::sync::Arc;

use aether_core::{AudioSettings, Patch};
use rtrb::{Consumer, Producer};

use crate::clip::Clip;
use crate::reverb::Reverb;
use crate::space::{Place, smoothing};
use crate::synth::Synth;

/// Sounds that can exist at once, including those that are fading out.
pub(crate) const SLOTS: usize = 96;
/// Frames that are mixed at once.
const BLOCK: usize = 64;
/// Samples kept for the delay between the ears: enough for 192 kHz.
const LINE: usize = 256;

#[derive(Clone, Debug)]
pub enum Playable {
    Clip(Arc<Clip>),
    Patch(Patch),
}

pub(crate) enum Message {
    Play { voice: u32, sound: Playable, looped: bool, place: Place },
    Place { voice: u32, place: Place },
    Stop { voice: u32 },
    Pause(bool),
    Settings(AudioSettings),
}

/// A sound that has ended. Dropping it on the main thread frees it there.
pub(crate) struct Ended {
    pub voice: u32,
    pub sound: Option<Arc<Clip>>,
}

enum Generator {
    Clip { clip: Arc<Clip>, position: f64, looped: bool },
    Synth(Synth),
}

struct Voice {
    id: u32,
    generator: Generator,
    spatial: bool,
    /// Current values, which follow the wanted ones without jumps.
    gain: [f32; 2],
    delay: [f32; 2],
    smoothing: [f32; 2],
    rate: f32,
    reverb: f32,
    wanted: Place,
    line: [f32; LINE],
    next: usize,
    low: [f32; 2],
    /// Loudness of the fade that ends a stopped sound.
    fade: f32,
    stopping: bool,
    /// Samples since the generator ran dry; the delay line still holds some then.
    silent: usize,
}

pub struct Mixer {
    messages: Consumer<Message>,
    ended: Producer<Ended>,
    sample_rate: f32,
    /// Boxed, as the array would take a large part of the main thread's stack while it is made.
    voices: Box<[Option<Voice>]>,
    reverb: Reverb,
    settings: AudioSettings,
    volume: f32,
    reverb_volume: f32,
    /// Fades to 0 while paused.
    running: f32,
    paused: bool,
    mixed: [[f32; 2]; BLOCK],
    /// Frames of `mixed` that are not played yet.
    left: usize,
}

/// Leaves quiet sounds alone and keeps loud ones below 1.
fn limit(v: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let over = v.abs() - KNEE;
    if over <= 0.0 { v } else { v.signum() * (KNEE + (1.0 - KNEE) * (over / (1.0 - KNEE)).tanh()) }
}

impl Mixer {
    pub(crate) fn new(
        sample_rate: u32,
        messages: Consumer<Message>,
        ended: Producer<Ended>,
    ) -> Self {
        let settings = AudioSettings::default();
        let sample_rate = sample_rate as f32;
        let mut reverb = Reverb::new(sample_rate);
        reverb.set(settings.reverb_seconds, settings.reverb_damping);
        Self {
            messages,
            ended,
            sample_rate,
            voices: (0..SLOTS).map(|_| None).collect(),
            reverb,
            settings,
            volume: settings.volume,
            reverb_volume: settings.reverb,
            running: 1.0,
            paused: false,
            mixed: [[0.0; 2]; BLOCK],
            left: 0,
        }
    }

    /// Fills the device's buffer, in which the channels take turns.
    pub fn fill(&mut self, out: &mut [f32], channels: usize) {
        for frame in out.chunks_mut(channels.max(1)) {
            if self.left == 0 {
                self.receive();
                self.mix();
                self.left = BLOCK;
            }
            let [left, right] = self.mixed[BLOCK - self.left];
            self.left -= 1;
            match frame {
                [one] => *one = (left + right) * 0.5,
                [l, r, rest @ ..] => {
                    (*l, *r) = (left, right);
                    rest.fill(0.0);
                }
                [] => {}
            }
        }
    }

    fn receive(&mut self) {
        while let Ok(message) = self.messages.pop() {
            match message {
                Message::Play { voice, sound, looped, place } => {
                    let voice = Voice::new(voice, sound, looped, place, self.sample_rate);
                    // The engine never has more sounds than there are slots.
                    if let Some(slot) = self.voices.iter_mut().find(|v| v.is_none()) {
                        *slot = Some(voice);
                    } else {
                        let _ = self.ended.push(voice.end());
                    }
                }
                Message::Place { voice, place } => {
                    if let Some(voice) = self.voices.iter_mut().flatten().find(|v| v.id == voice) {
                        voice.wanted = place;
                    }
                }
                Message::Stop { voice } => {
                    if let Some(voice) = self.voices.iter_mut().flatten().find(|v| v.id == voice) {
                        voice.stop();
                    }
                }
                Message::Pause(paused) => self.paused = paused,
                Message::Settings(settings) => {
                    if (settings.reverb_seconds, settings.reverb_damping)
                        != (self.settings.reverb_seconds, self.settings.reverb_damping)
                    {
                        self.reverb.set(settings.reverb_seconds, settings.reverb_damping);
                    }
                    self.settings = settings;
                }
            }
        }
    }

    fn mix(&mut self) {
        self.mixed.fill([0.0; 2]);
        if self.paused && self.running == 0.0 {
            // Stopping has to work while paused.
            for slot in &mut self.voices {
                if slot.as_ref().is_some_and(|v| v.stopping)
                    && let Some(voice) = slot.take()
                {
                    let _ = self.ended.push(voice.end());
                }
            }
            return;
        }
        let mut echo = [0.0; BLOCK];
        for slot in &mut self.voices {
            let Some(voice) = slot else { continue };
            voice.mix(&mut self.mixed, &mut echo, self.sample_rate);
            if voice.is_done()
                && let Some(voice) = slot.take()
            {
                let _ = self.ended.push(voice.end());
            }
        }
        // About 20 ms for fades and changes of volume.
        let quick = 1.0 / (0.02 * self.sample_rate);
        for (frame, echo) in self.mixed.iter_mut().zip(echo) {
            let wanted = if self.paused { 0.0 } else { 1.0 };
            self.running += (wanted - self.running).clamp(-quick, quick);
            self.volume += (self.settings.volume - self.volume) * quick;
            self.reverb_volume += (self.settings.reverb - self.reverb_volume) * quick;
            let wet = self.reverb.run(echo);
            for (side, wet) in frame.iter_mut().zip(wet) {
                *side = limit((*side + wet * self.reverb_volume) * self.volume * self.running);
            }
        }
    }
}

impl Voice {
    fn new(id: u32, sound: Playable, looped: bool, place: Place, sample_rate: f32) -> Self {
        let generator = match sound {
            Playable::Clip(clip) => Generator::Clip { clip, position: 0.0, looped },
            Playable::Patch(patch) => {
                Generator::Synth(Synth::new(patch, looped, sample_rate, id.wrapping_add(1)))
            }
        };
        Self {
            id,
            generator,
            spatial: place.spatial,
            gain: place.gain,
            delay: place.delay.map(|d| d * sample_rate),
            smoothing: place.brightness.map(|b| smoothing(b, sample_rate)),
            rate: place.rate,
            reverb: place.reverb,
            wanted: place,
            line: [0.0; LINE],
            next: 0,
            low: [0.0; 2],
            fade: 1.0,
            stopping: false,
            silent: 0,
        }
    }

    fn end(self) -> Ended {
        let sound = match self.generator {
            Generator::Clip { clip, .. } => Some(clip),
            Generator::Synth(_) => None,
        };
        Ended { voice: self.id, sound }
    }

    fn stop(&mut self) {
        self.stopping = true;
        if let Generator::Synth(synth) = &mut self.generator {
            synth.release();
        }
    }

    fn is_done(&self) -> bool {
        self.silent > LINE || self.fade <= 0.0
    }

    fn mix(&mut self, out: &mut [[f32; 2]; BLOCK], echo: &mut [f32; BLOCK], sample_rate: f32) {
        // Follow the wanted values within about 15 ms.
        let follow = 1.0 / (0.015 * sample_rate);
        let place = self.wanted;
        let wanted_delay = place.delay.map(|d| (d * sample_rate).min(LINE as f32 - 3.0));
        let wanted_smoothing = place.brightness.map(|b| smoothing(b, sample_rate));
        self.rate += (place.rate - self.rate) * (follow * BLOCK as f32).min(1.0);

        let mut sides = [[0.0f32; 2]; BLOCK];
        match &mut self.generator {
            Generator::Clip { clip, position, looped } => {
                let step =
                    f64::from(self.rate) * f64::from(clip.sample_rate) / f64::from(sample_rate);
                let length = clip.frames() as f64;
                for frame in &mut sides {
                    if *position >= length {
                        if *looped {
                            *position %= length;
                        } else {
                            self.silent += 1;
                            continue;
                        }
                    }
                    *frame = clip.sample(*position, *looped);
                    *position += step;
                }
            }
            Generator::Synth(synth) => {
                if synth.is_done() {
                    self.silent += BLOCK;
                } else {
                    let mut block = [0.0; BLOCK];
                    synth.render(&mut block, self.rate);
                    sides = block.map(|v| [v; 2]);
                }
            }
        }
        // Synthesized sounds fade by their own release.
        let falls = self.stopping && matches!(self.generator, Generator::Clip { .. });
        let fall = if falls { 1.0 / (0.01 * sample_rate) } else { 0.0 };

        for ((sides, out), echo) in sides.into_iter().zip(out).zip(echo) {
            self.fade = (self.fade - fall).max(0.0);
            self.reverb += (place.reverb - self.reverb) * follow;
            for ear in 0..2 {
                self.gain[ear] += (place.gain[ear] - self.gain[ear]) * follow;
            }
            let middle = (sides[0] + sides[1]) * 0.5;
            *echo += middle * self.reverb * self.fade;
            if !self.spatial {
                for ear in 0..2 {
                    out[ear] += sides[ear] * self.gain[ear] * self.fade;
                }
                continue;
            }
            self.line[self.next] = middle;
            for ear in 0..2 {
                self.delay[ear] += (wanted_delay[ear] - self.delay[ear]) * follow;
                self.smoothing[ear] += (wanted_smoothing[ear] - self.smoothing[ear]) * follow;
                let whole = self.delay[ear] as usize;
                let part = self.delay[ear] - whole as f32;
                let at = |back: usize| self.line[(self.next + LINE - back) % LINE];
                let heard = at(whole) + (at(whole + 1) - at(whole)) * part;
                self.low[ear] += (heard - self.low[ear]) * self.smoothing[ear];
                if self.low[ear].abs() < 1e-15 {
                    self.low[ear] = 0.0;
                }
                out[ear] += self.low[ear] * self.gain[ear] * self.fade;
            }
            self.next = (self.next + 1) % LINE;
        }
    }
}
