//! The half of the engine that runs on the main thread.

use std::collections::VecDeque;

use aether_core::AudioSettings;
use rtrb::{Consumer, Producer, PushError, RingBuffer};

use crate::mixer::{Ended, Message, Mixer, Playable, SLOTS};
use crate::space::Place;

/// Sounds that can be heard at once.
pub const MAX_VOICES: usize = 64;

/// A sound that was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Handle(u32);

struct Voice {
    handle: Handle,
    loudness: f32,
    stopping: bool,
}

/// Sends sounds to a [`Mixer`] through a queue that neither side ever waits for.
pub struct AudioEngine {
    messages: Producer<Message>,
    /// Messages that found the queue full.
    waiting: VecDeque<Message>,
    ended: Consumer<Ended>,
    voices: Vec<Voice>,
    next: u32,
}

impl AudioEngine {
    pub fn new(sample_rate: u32) -> (Self, Mixer) {
        let (messages, receive) = RingBuffer::new(1024);
        // Room for every sound that can exist, so the mixer can always give them back.
        let (send, ended) = RingBuffer::new(SLOTS);
        let engine = Self {
            messages,
            waiting: VecDeque::new(),
            ended,
            voices: Vec::with_capacity(SLOTS),
            next: 0,
        };
        (engine, Mixer::new(sample_rate, receive, send))
    }

    fn send(&mut self, message: Message) {
        if self.waiting.is_empty() {
            if let Err(PushError::Full(message)) = self.messages.push(message) {
                self.waiting.push_back(message);
            }
        } else {
            self.waiting.push_back(message);
        }
    }

    /// Call this once per frame: it frees sounds that have ended.
    pub fn update(&mut self) {
        while let Ok(Ended { voice, sound }) = self.ended.pop() {
            drop(sound);
            self.voices.retain(|v| v.handle.0 != voice);
        }
        while let Some(message) = self.waiting.pop_front() {
            if let Err(PushError::Full(message)) = self.messages.push(message) {
                self.waiting.push_front(message);
                break;
            }
        }
    }

    /// Starts a sound. If too many play already, the quietest one gives way; if that would be
    /// this one, it does not start.
    pub fn play(&mut self, sound: Playable, looped: bool, place: Place) -> Option<Handle> {
        let loudness = loudness(&place);
        if self.count() >= MAX_VOICES {
            let quietest = self
                .voices
                .iter()
                .filter(|v| !v.stopping)
                .min_by(|a, b| a.loudness.total_cmp(&b.loudness))?;
            if quietest.loudness > loudness {
                return None;
            }
            self.stop(quietest.handle);
        }
        if self.voices.len() >= SLOTS {
            return None;
        }
        let handle = Handle(self.next);
        self.next = self.next.wrapping_add(1);
        self.voices.push(Voice { handle, loudness, stopping: false });
        self.send(Message::Play { voice: handle.0, sound, looped, place });
        Some(handle)
    }

    /// Moves a sound or changes how loud or fast it plays.
    pub fn place(&mut self, handle: Handle, place: Place) {
        if let Some(voice) = self.voices.iter_mut().find(|v| v.handle == handle && !v.stopping) {
            voice.loudness = loudness(&place);
            // The next frame sends a newer one anyway, so it is not worth waiting.
            if self.waiting.is_empty() {
                let _ = self.messages.push(Message::Place { voice: handle.0, place });
            }
        }
    }

    /// Fades a sound out quickly.
    pub fn stop(&mut self, handle: Handle) {
        if let Some(voice) = self.voices.iter_mut().find(|v| v.handle == handle && !v.stopping) {
            voice.stopping = true;
            self.send(Message::Stop { voice: handle.0 });
        }
    }

    pub fn stop_all(&mut self) {
        for i in 0..self.voices.len() {
            self.stop(self.voices[i].handle);
        }
    }

    pub fn pause(&mut self, paused: bool) {
        self.send(Message::Pause(paused));
    }

    pub fn set(&mut self, settings: AudioSettings) {
        self.send(Message::Settings(settings));
    }

    /// Whether the sound has neither ended nor been stopped.
    pub fn is_playing(&self, handle: Handle) -> bool {
        self.voices.iter().any(|v| v.handle == handle && !v.stopping)
    }

    /// Sounds that play, without those that fade out.
    pub fn count(&self) -> usize {
        self.voices.iter().filter(|v| !v.stopping).count()
    }
}

fn loudness(place: &Place) -> f32 {
    place.gain[0].max(place.gain[1])
}
