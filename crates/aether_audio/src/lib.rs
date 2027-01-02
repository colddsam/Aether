//! Plays the sounds of a scene in 3D.
//!
//! [`AudioEngine`] lives on the main thread and sends messages through a lock-free queue to a
//! [`Mixer`] on the audio thread. [`Audio`] connects both to a scene and to the sound card.

mod clip;
mod engine;
mod mixer;
mod render;
mod reverb;
mod scene_sync;
pub mod space;
mod synth;

use aether_core::{EngineCommand, EntityId, Scene, Sound, SoundFile, SoundId};

pub use clip::Clip;
pub use engine::{AudioEngine, Handle, MAX_VOICES};
pub use mixer::{Mixer, Playable};
pub use render::render;
pub use scene_sync::Audio;
pub use space::{Emitter, Listener, Place};

/// A command that adds a sound file to the scene and lets an entity play it. Decodes the file
/// first, so one that cannot be played is refused. A file that the scene has already is used
/// again.
pub fn use_file(
    scene: &Scene,
    name: &str,
    data: Vec<u8>,
    id: EntityId,
) -> Result<EngineCommand, String> {
    let (add, clip) = add_file(scene, name, data)?;
    let source = scene.audio_source(id).unwrap_or_default();
    let audio_source = Some(aether_core::AudioSource { sound: Sound::Clip { clip }, ..source });
    let play = EngineCommand::SetAudioSource { id, audio_source };
    let commands = add.into_iter().chain([play]).collect();
    Ok(EngineCommand::Batch { label: format!("Use sound {name}"), commands })
}

/// The ID that a sound file has in the scene, and the command that adds it if it is missing.
pub fn add_file(
    scene: &Scene,
    name: &str,
    data: Vec<u8>,
) -> Result<(Option<EngineCommand>, SoundId), String> {
    let file = SoundFile::new(data)?;
    if let Some((id, _)) = scene.sounds().find(|(_, s)| s.file == file) {
        return Ok((None, id));
    }
    Clip::from_file(file.data())?;
    let id = SoundId(scene.next_asset_id());
    let name = name.to_owned();
    Ok((Some(EngineCommand::AddSound { id: Some(id), name, file }), id))
}
