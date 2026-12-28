//! Keeps the sounds in step with the scene while it plays.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use aether_core::glam::Vec3;
use aether_core::{
    AudioListener, AudioSettings, AudioSource, CommandBus, EntityId, Scene, Sound, SoundId,
    SynthPreset, Transform,
};
use aether_platform::AudioOutput;

use crate::clip::Clip;
use crate::engine::{AudioEngine, Handle};
use crate::mixer::{Mixer, Playable};
use crate::space::{Emitter, Listener, place};

/// Faster than this counts as a jump to another place, which has no Doppler effect.
const FASTEST: f32 = 150.0;

/// Plays the audio sources of a scene.
#[derive(Default)]
pub struct Audio {
    engine: Option<AudioEngine>,
    /// Missing in tests, and while there is no sound card.
    output: Option<AudioOutput>,
    /// Gets the sound card once it is open. That can take half a second.
    #[cfg(not(target_arch = "wasm32"))]
    opening: Option<std::sync::mpsc::Receiver<Opened>>,
    /// Decoded files, with the address of what they were decoded from.
    clips: HashMap<SoundId, (usize, Option<Arc<Clip>>)>,
    sources: BTreeMap<EntityId, Playing>,
    /// Sounds that no entity plays, at a fixed place.
    single: Vec<Single>,
    listener: Listener,
    listener_moved: Moved,
    settings: Option<AudioSettings>,
    edits: Option<u64>,
    is_playing: bool,
    is_paused: bool,
    problems: Vec<String>,
    found: Vec<EntityId>,
}

type Opened = Result<(AudioEngine, AudioOutput), String>;

fn open_output() -> Opened {
    let mut engine = None;
    let output = AudioOutput::open(|sample_rate| {
        let (new, mut mixer) = AudioEngine::new(sample_rate);
        engine = Some(new);
        move |out: &mut [f32], channels: usize| mixer.fill(out, channels)
    })?;
    Ok((engine.ok_or("the audio device did not start")?, output))
}

struct Playing {
    source: AudioSource,
    /// Whether the sound should be heard, even if louder ones keep it from it.
    on: bool,
    handle: Option<Handle>,
    moved: Moved,
}

struct Single {
    source: AudioSource,
    emitter: Emitter,
    handle: Handle,
}

/// Finds out how fast something moves from where it is.
#[derive(Clone, Copy, Default)]
struct Moved {
    last: Option<Vec3>,
    velocity: Vec3,
}

impl Moved {
    fn to(&mut self, position: Vec3, seconds: f32) -> Emitter {
        if let Some(last) = self.last.filter(|_| seconds > 1e-5) {
            let velocity = (position - last) / seconds;
            let velocity = if velocity.length() < FASTEST { velocity } else { Vec3::ZERO };
            // Frames take unequal time, which would be heard as warbling.
            self.velocity += (velocity - self.velocity) * (seconds * 20.0).min(1.0);
        }
        self.last = Some(position);
        Emitter { position, velocity: self.velocity }
    }
}

fn position_of(scene: &Scene, id: EntityId) -> Option<Vec3> {
    scene.world_transform(id).map(|t| t.translation.into())
}

impl Audio {
    /// Mixes into a buffer instead of a sound card, for tests and tools.
    pub fn offline(sample_rate: u32) -> (Self, Mixer) {
        let (engine, mixer) = AudioEngine::new(sample_rate);
        (Self { engine: Some(engine), ..Self::default() }, mixer)
    }

    /// Opens the sound card unless it is open. Call this only once a sound is needed: browsers
    /// want a click first. On desktop it happens in the background, and `update` takes it over.
    pub fn open(&mut self) {
        if self.engine.is_some() {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        self.opened(open_output());
        #[cfg(not(target_arch = "wasm32"))]
        if self.opening.is_none() {
            let (send, receive) = std::sync::mpsc::channel();
            self.opening = Some(receive);
            // Nobody listens any more if the program ends meanwhile.
            std::thread::spawn(move || drop(send.send(open_output())));
        }
    }

    /// Takes over a sound card that was opened in the background.
    #[cfg(not(target_arch = "wasm32"))]
    fn finish_opening(&mut self, wait: bool) {
        use std::sync::mpsc::TryRecvError;
        let Some(opening) = &self.opening else { return };
        let gone = || Err("the audio device did not start".to_owned());
        let result = if wait {
            opening.recv().unwrap_or_else(|_| gone())
        } else {
            match opening.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => gone(),
            }
        };
        self.opening = None;
        self.opened(result);
    }

    fn opened(&mut self, result: Opened) {
        match result {
            Ok((mut engine, output)) => {
                engine.pause(self.is_paused);
                (self.engine, self.output) = (Some(engine), Some(output));
                self.settings = None;
            }
            Err(error) => self.problems.push(format!("No sound: {error}")),
        }
    }

    /// Problems since the last call, in words for the user.
    pub fn take_problems(&mut self) -> impl Iterator<Item = String> + '_ {
        self.problems.drain(..)
    }

    /// Sounds that play now.
    pub fn count(&self) -> usize {
        self.engine.as_ref().map_or(0, AudioEngine::count)
    }

    /// Starts the sources of the scene that play by themselves.
    pub fn start(&mut self, bus: &CommandBus) {
        self.stop();
        self.open();
        self.is_playing = true;
        self.load_all(bus.scene());
    }

    pub fn stop(&mut self) {
        (self.is_playing, self.is_paused) = (false, false);
        self.sources.clear();
        self.single.clear();
        self.edits = None;
        self.listener_moved = Moved::default();
        if let Some(engine) = &mut self.engine {
            engine.stop_all();
            engine.pause(false);
        }
    }

    pub fn pause(&mut self, paused: bool) {
        self.is_paused = paused;
        if let Some(engine) = &mut self.engine {
            engine.pause(paused);
        }
    }

    /// Decodes files ahead of time, so scripts do not have to wait for them.
    fn load_all(&mut self, scene: &Scene) {
        self.clips.retain(|id, _| scene.sound(*id).is_some());
        for (id, _) in scene.sounds() {
            self.clip(scene, id);
        }
    }

    fn clip(&mut self, scene: &Scene, id: SoundId) -> Option<Arc<Clip>> {
        let asset = scene.sound(id)?;
        let address = asset.file.address();
        if let Some((from, clip)) = self.clips.get(&id)
            && *from == address
        {
            return clip.clone();
        }
        let clip = match Clip::from_file(asset.file.data()) {
            Ok(clip) => Some(Arc::new(clip)),
            Err(error) => {
                self.problems.push(format!("{}: {error}", asset.name));
                None
            }
        };
        self.clips.insert(id, (address, clip.clone()));
        clip
    }

    fn playable(&mut self, scene: &Scene, sound: &Sound) -> Option<Playable> {
        match sound {
            Sound::Clip { clip } => self.clip(scene, *clip).map(Playable::Clip),
            other => other.patch().map(Playable::Patch),
        }
    }

    /// Call this once per frame, also while nothing plays. `camera` hears the scene unless it
    /// has a listener. `seconds` have passed in the game since the last call.
    pub fn update(&mut self, bus: &CommandBus, camera: Transform, seconds: f32) {
        if let Some(error) = self.output.as_ref().and_then(AudioOutput::error) {
            self.problems.push(format!("The sound output stopped: {error}"));
            (self.engine, self.output) = (None, None);
            self.single.clear();
            self.sources.values_mut().for_each(|s| s.handle = None);
            if self.is_playing {
                self.open();
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.finish_opening(false);
        let Some(mut engine) = self.engine.take() else { return };
        engine.update();
        let scene = bus.scene();
        let settings = scene.environment().audio;
        if self.settings != Some(settings) {
            self.settings = Some(settings);
            engine.set(settings);
        }
        if self.is_playing {
            if self.edits != Some(bus.edits()) {
                self.edits = Some(bus.edits());
                self.follow_edits(scene, &mut engine);
            }
            self.hear(scene, camera, seconds);
            self.move_sources(scene, &mut engine, seconds);
        }
        for single in &self.single {
            engine.place(single.handle, place(&single.source, single.emitter, &self.listener));
        }
        self.single.retain(|s| engine.is_playing(s.handle));
        self.engine = Some(engine);
    }

    /// Picks up sources that were added, changed or removed.
    fn follow_edits(&mut self, scene: &Scene, engine: &mut AudioEngine) {
        let mut found = std::mem::take(&mut self.found);
        scene.collect_with::<AudioSource>(&mut found);
        self.sources.retain(|id, playing| {
            let keep = found.binary_search(id).is_ok();
            if !keep && let Some(handle) = playing.handle {
                engine.stop(handle);
            }
            keep
        });
        for &id in &found {
            let Some(source) = scene.audio_source(id) else { continue };
            match self.sources.get_mut(&id) {
                Some(playing) => {
                    let old = std::mem::replace(&mut playing.source, source);
                    let restart = (old.sound, old.looped, old.spatial)
                        != (source.sound, source.looped, source.spatial);
                    if restart && let Some(handle) = playing.handle.take() {
                        engine.stop(handle);
                        playing.on = true;
                    }
                }
                None => {
                    let moved = Moved::default();
                    let playing = Playing { source, on: source.autoplay, handle: None, moved };
                    self.sources.insert(id, playing);
                }
            }
        }
        self.found = found;
    }

    fn hear(&mut self, scene: &Scene, camera: Transform, seconds: f32) {
        scene.collect_with::<AudioListener>(&mut self.found);
        let ears = self.found.iter().find_map(|&id| {
            let world = scene.world_transform(id)?;
            let (_, rotation, position) = world.to_scale_rotation_translation();
            Some((position, rotation, scene.audio_listener(id)?.volume))
        });
        let (position, rotation, volume) =
            ears.unwrap_or((camera.translation, camera.rotation, 1.0));
        let Emitter { velocity, .. } = self.listener_moved.to(position, seconds);
        self.listener = Listener { position, rotation: rotation.normalize(), velocity, volume };
    }

    fn move_sources(&mut self, scene: &Scene, engine: &mut AudioEngine, seconds: f32) {
        // Taken out, because decoding a new file needs the rest.
        let mut sources = std::mem::take(&mut self.sources);
        for (&id, playing) in &mut sources {
            let Some(position) = position_of(scene, id) else { continue };
            let emitter = playing.moved.to(position, seconds);
            let place = place(&playing.source, emitter, &self.listener);
            match playing.handle.filter(|&handle| engine.is_playing(handle)) {
                Some(handle) => engine.place(handle, place),
                None => {
                    // Loops that had to give way to louder sounds come back.
                    if playing.on
                        && let Some(sound) = self.playable(scene, &playing.source.sound)
                    {
                        playing.handle = engine.play(sound, playing.source.looped, place);
                    }
                    playing.on &= playing.source.looped;
                }
            }
        }
        self.sources = sources;
    }

    /// Plays an entity's audio source from the start.
    pub fn play_source(&mut self, id: EntityId) {
        if let Some(playing) = self.sources.get_mut(&id) {
            if let (Some(handle), Some(engine)) = (playing.handle.take(), &mut self.engine) {
                engine.stop(handle);
            }
            playing.on = true;
        }
    }

    pub fn stop_source(&mut self, id: EntityId) {
        if let Some(playing) = self.sources.get_mut(&id) {
            playing.on = false;
            if let (Some(handle), Some(engine)) = (playing.handle.take(), &mut self.engine) {
                engine.stop(handle);
            }
        }
    }

    /// Plays a sound once, at a place of the world. Returns whether it is heard: it is not while
    /// the sound card still opens.
    pub fn play_at(&mut self, scene: &Scene, source: AudioSource, position: Vec3) -> bool {
        self.open();
        let Some(sound) = self.playable(scene, &source.sound) else { return false };
        let emitter = Emitter { position, velocity: Vec3::ZERO };
        let place = place(&source, emitter, &self.listener);
        let Some(engine) = &mut self.engine else { return false };
        let Some(handle) = engine.play(sound, false, place) else { return false };
        self.single.push(Single { source, emitter, handle });
        true
    }

    /// Plays a sound file of the scene once, at a place of the world.
    pub fn play_clip(&mut self, scene: &Scene, clip: SoundId, position: Vec3, volume: f32) -> bool {
        let source = AudioSource { sound: Sound::Clip { clip }, volume, ..AudioSource::default() };
        self.play_at(scene, source, position)
    }

    pub fn play_synth(&mut self, scene: &Scene, preset: SynthPreset, position: Vec3) -> bool {
        let source = AudioSource { sound: Sound::Synth { preset }, ..AudioSource::default() };
        self.play_at(scene, source, position)
    }

    /// Lets the user hear a sound while editing, once and without a place.
    pub fn preview(&mut self, scene: &Scene, source: AudioSource) {
        self.open();
        #[cfg(not(target_arch = "wasm32"))]
        self.finish_opening(true);
        for single in std::mem::take(&mut self.single) {
            if let Some(engine) = &mut self.engine {
                engine.stop(single.handle);
            }
        }
        let source = AudioSource { spatial: false, ..source };
        self.play_at(scene, source, Vec3::ZERO);
    }
}
