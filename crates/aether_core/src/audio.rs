//! Sounds of the scene and the components that play and hear them. `aether_audio` reads them
//! while the scene plays.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::physics::{check, from_zero};
use crate::scene::{Scene, SceneError};

/// Identifies a sound file of the scene. Several entities can play the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct SoundId(pub u64);

impl std::fmt::Display for SoundId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// The bytes of a `.wav` or `.ogg` file. Clones share the memory. Serialized as base64.
#[derive(Clone, PartialEq)]
pub struct SoundFile(Arc<[u8]>);

impl std::fmt::Debug for SoundFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SoundFile({} bytes)", self.0.len())
    }
}

impl SoundFile {
    /// Only looks at the start of the file. Whether it can be played is known once it is
    /// decoded, by `aether_audio`.
    pub fn new(data: impl Into<Arc<[u8]>>) -> Result<Self, String> {
        let data = data.into();
        let is_wav = data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WAVE");
        if is_wav || data.starts_with(b"OggS") {
            Ok(Self(data))
        } else {
            Err("this is neither a .wav nor an .ogg file".to_owned())
        }
    }

    pub fn data(&self) -> &[u8] {
        &self.0
    }
    /// Identifies the content cheaply: equal for clones, different for other live files.
    pub fn address(&self) -> usize {
        self.0.as_ptr() as usize
    }
}

impl Serialize for SoundFile {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&*self.0))
    }
}

impl<'de> Deserialize<'de> for SoundFile {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let data = STANDARD.decode(text).map_err(serde::de::Error::custom)?;
        Self::new(data).map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for SoundFile {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SoundFile".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "A .wav or .ogg (Vorbis) file in base64"
        })
    }
}

#[derive(Clone, Debug)]
pub struct SoundAsset {
    pub name: String,
    pub file: SoundFile,
}

/// A sound as stored in scene files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SoundRecord {
    pub id: SoundId,
    pub name: String,
    pub file: SoundFile,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Wave {
    #[default]
    Sine,
    Triangle,
    Saw,
    Square,
}

impl Wave {
    pub const ALL: [Self; 4] = [Self::Sine, Self::Triangle, Self::Saw, Self::Square];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Sine => "Sine",
            Self::Triangle => "Triangle",
            Self::Saw => "Saw",
            Self::Square => "Square",
        }
    }
}

/// A synthesized sound: a tone and noise go through a low-pass filter, and their loudness
/// follows an ADSR envelope.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Patch {
    pub wave: Wave,
    /// Pitch at the start, in Hz.
    pub frequency: f32,
    /// Pitch at the end; it glides there.
    pub end_frequency: f32,
    /// Loudness of the tone.
    pub tone: f32,
    /// Loudness of the white noise.
    pub noise: f32,
    /// Where the filter starts to dampen, in Hz, at the start.
    pub cutoff: f32,
    pub end_cutoff: f32,
    /// From 0 to 1. Higher values make the filter ring.
    pub resonance: f32,
    /// Seconds until full loudness.
    pub attack: f32,
    /// Seconds from there to `sustain`.
    pub decay: f32,
    /// Loudness that is held, from 0 to 1.
    pub sustain: f32,
    /// Seconds to fade out after `duration`.
    pub release: f32,
    /// Seconds until the release, and the time that both glides take.
    pub duration: f32,
}

impl Default for Patch {
    fn default() -> Self {
        Self {
            wave: Wave::Sine,
            frequency: 440.0,
            end_frequency: 440.0,
            tone: 0.5,
            noise: 0.0,
            cutoff: 20_000.0,
            end_cutoff: 20_000.0,
            resonance: 0.0,
            attack: 0.005,
            decay: 0.1,
            sustain: 0.5,
            release: 0.1,
            duration: 0.3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SynthPreset {
    Footstep,
    Impact,
    Jump,
    Pickup,
    Click,
    Confirm,
    Laser,
    Explosion,
    /// Lasts as long as it is looped.
    Wind,
    /// Lasts as long as it is looped.
    Engine,
}

impl SynthPreset {
    pub const ALL: [Self; 10] = [
        Self::Footstep,
        Self::Impact,
        Self::Jump,
        Self::Pickup,
        Self::Click,
        Self::Confirm,
        Self::Laser,
        Self::Explosion,
        Self::Wind,
        Self::Engine,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Footstep => "Footstep",
            Self::Impact => "Impact",
            Self::Jump => "Jump",
            Self::Pickup => "Pickup",
            Self::Click => "Click",
            Self::Confirm => "Confirm",
            Self::Laser => "Laser",
            Self::Explosion => "Explosion",
            Self::Wind => "Wind",
            Self::Engine => "Engine",
        }
    }

    /// The preset with this name; upper and lower case are the same.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(name))
    }

    pub fn patch(self) -> Patch {
        let base = Patch::default();
        match self {
            Self::Footstep => Patch {
                frequency: 90.0,
                end_frequency: 50.0,
                tone: 0.5,
                noise: 0.7,
                cutoff: 1400.0,
                end_cutoff: 250.0,
                attack: 0.002,
                decay: 0.09,
                sustain: 0.0,
                release: 0.02,
                duration: 0.1,
                ..base
            },
            Self::Impact => Patch {
                wave: Wave::Triangle,
                frequency: 170.0,
                end_frequency: 45.0,
                tone: 0.9,
                noise: 0.6,
                cutoff: 4000.0,
                end_cutoff: 150.0,
                attack: 0.001,
                decay: 0.25,
                sustain: 0.0,
                release: 0.05,
                duration: 0.26,
                ..base
            },
            Self::Jump => Patch {
                wave: Wave::Triangle,
                frequency: 220.0,
                end_frequency: 520.0,
                tone: 0.6,
                decay: 0.15,
                sustain: 0.2,
                release: 0.06,
                duration: 0.16,
                ..base
            },
            Self::Pickup => Patch {
                wave: Wave::Square,
                frequency: 660.0,
                end_frequency: 1320.0,
                tone: 0.3,
                cutoff: 6000.0,
                end_cutoff: 6000.0,
                decay: 0.12,
                sustain: 0.3,
                release: 0.12,
                duration: 0.12,
                ..base
            },
            Self::Click => Patch {
                frequency: 1800.0,
                end_frequency: 1200.0,
                tone: 0.4,
                noise: 0.1,
                attack: 0.0005,
                decay: 0.02,
                sustain: 0.0,
                release: 0.01,
                duration: 0.025,
                ..base
            },
            Self::Confirm => Patch {
                frequency: 740.0,
                end_frequency: 1110.0,
                tone: 0.45,
                attack: 0.004,
                decay: 0.1,
                sustain: 0.4,
                release: 0.15,
                duration: 0.12,
                ..base
            },
            Self::Laser => Patch {
                wave: Wave::Saw,
                frequency: 1900.0,
                end_frequency: 160.0,
                tone: 0.45,
                cutoff: 9000.0,
                end_cutoff: 1200.0,
                resonance: 0.4,
                attack: 0.001,
                decay: 0.2,
                sustain: 0.2,
                release: 0.05,
                duration: 0.22,
                ..base
            },
            Self::Explosion => Patch {
                frequency: 70.0,
                end_frequency: 28.0,
                tone: 0.8,
                noise: 1.0,
                cutoff: 2500.0,
                end_cutoff: 90.0,
                attack: 0.003,
                decay: 1.1,
                sustain: 0.0,
                release: 0.2,
                duration: 1.2,
                ..base
            },
            Self::Wind => Patch {
                tone: 0.0,
                noise: 0.6,
                cutoff: 420.0,
                end_cutoff: 420.0,
                resonance: 0.35,
                attack: 0.6,
                decay: 0.1,
                sustain: 1.0,
                release: 0.8,
                duration: 2.0,
                ..base
            },
            Self::Engine => Patch {
                wave: Wave::Saw,
                frequency: 62.0,
                end_frequency: 62.0,
                tone: 0.6,
                noise: 0.08,
                cutoff: 480.0,
                end_cutoff: 480.0,
                resonance: 0.2,
                attack: 0.2,
                decay: 0.1,
                sustain: 1.0,
                release: 0.3,
                duration: 2.0,
            },
        }
    }
}

/// What an audio source plays.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Sound {
    /// A sound file of the scene.
    Clip { clip: SoundId },
    /// A ready-made synthesized sound.
    Synth { preset: SynthPreset },
    /// A synthesized sound with settings of its own.
    Patch { patch: Patch },
}

impl Sound {
    /// How to synthesize it, if it is not a file.
    pub fn patch(&self) -> Option<Patch> {
        match self {
            Self::Clip { .. } => None,
            Self::Synth { preset } => Some(preset.patch()),
            Self::Patch { patch } => Some(*patch),
        }
    }
}

/// Plays a sound from where the entity is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct AudioSource {
    pub sound: Sound,
    /// 1 is as loud as the file.
    pub volume: f32,
    /// Speed and pitch; 2 is an octave higher.
    pub pitch: f32,
    /// Starts over at the end.
    pub looped: bool,
    /// Plays as soon as the scene does. Scripts can start it otherwise.
    pub autoplay: bool,
    /// Comes from the entity's position. Otherwise it is equally loud everywhere, like music.
    pub spatial: bool,
    /// Full volume up to this distance in metres; at twice the distance it is half as loud.
    pub min_distance: f32,
    /// Silent from this distance on.
    pub max_distance: f32,
    /// How strongly movement changes the pitch; 1 is realistic.
    pub doppler: f32,
    /// How much of the sound goes to the scene's reverb.
    pub reverb: f32,
}

impl Default for AudioSource {
    fn default() -> Self {
        Self {
            sound: Sound::Synth { preset: SynthPreset::Impact },
            volume: 1.0,
            pitch: 1.0,
            looped: false,
            autoplay: true,
            spatial: true,
            min_distance: 1.0,
            max_distance: 50.0,
            doppler: 1.0,
            reverb: 0.3,
        }
    }
}

/// Hears the scene from the entity's position. Without one, the camera does.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct AudioListener {
    pub volume: f32,
}

impl Default for AudioListener {
    fn default() -> Self {
        Self { volume: 1.0 }
    }
}

/// Volume and reverb of the whole scene.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct AudioSettings {
    pub volume: f32,
    /// Loudness of the reverb; 0 turns it off.
    pub reverb: f32,
    /// Seconds until the reverb has faded: 0.5 is a room, 4 a cathedral.
    pub reverb_seconds: f32,
    /// How much faster high tones fade, from 0 (stone) to 1 (carpet).
    pub reverb_damping: f32,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { volume: 1.0, reverb: 0.5, reverb_seconds: 1.2, reverb_damping: 0.4 }
    }
}

impl Patch {
    fn validate(&self) -> Result<(), SceneError> {
        let hertz = [self.frequency, self.end_frequency, self.cutoff, self.end_cutoff];
        check(
            hertz.iter().all(|f| (1.0..=24_000.0).contains(f)),
            "frequencies and cutoffs of a patch must be from 1 to 24000 Hz",
        )?;
        check(
            from_zero(&[self.tone, self.noise], 4.0)
                && from_zero(&[self.sustain, self.resonance], 1.0),
            "tone and noise must be from 0 to 4, sustain and resonance from 0 to 1",
        )?;
        check(
            from_zero(&[self.attack, self.decay, self.release, self.duration], 60.0),
            "the times of a patch must be from 0 to 60 seconds",
        )
    }
}

impl AudioSource {
    pub(crate) fn validate(&self, scene: &Scene) -> Result<(), SceneError> {
        if let Sound::Clip { clip } = self.sound {
            scene.check_sound(clip)?;
        }
        self.validate_settings()
    }

    /// The same without looking for its file.
    pub fn validate_settings(&self) -> Result<(), SceneError> {
        if let Sound::Patch { patch } = self.sound {
            patch.validate()?;
        }
        check(from_zero(&[self.volume], 10.0), "volume must be from 0 to 10")?;
        check((0.05..=20.0).contains(&self.pitch), "pitch must be from 0.05 to 20")?;
        check(
            (0.01..=1e5).contains(&self.min_distance)
                && self.max_distance > self.min_distance
                && self.max_distance <= 1e6,
            "min_distance must be at least 0.01 and max_distance larger than it",
        )?;
        check(
            from_zero(&[self.doppler, self.reverb], 5.0),
            "doppler and reverb must be from 0 to 5",
        )
    }
}

impl AudioListener {
    /// Whether `SetAudioListener` would accept it.
    pub fn validate(&self) -> Result<(), SceneError> {
        check(from_zero(&[self.volume], 10.0), "volume must be from 0 to 10")
    }
}

impl AudioSettings {
    pub(crate) fn validate(&self) -> Result<(), SceneError> {
        check(
            from_zero(&[self.volume, self.reverb], 10.0)
                && (0.05..=30.0).contains(&self.reverb_seconds)
                && from_zero(&[self.reverb_damping], 1.0),
            "audio volumes must be from 0 to 10, reverb_seconds from 0.05 to 30 and \
             reverb_damping from 0 to 1",
        )
    }
}
