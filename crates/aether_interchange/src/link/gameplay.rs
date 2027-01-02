//! What makes a game of a scene, in packages: joints, soft bodies, characters, sounds and
//! scripts. Entities are named by the IDs of their objects, and sounds and scripts by their place
//! in the package.

use std::collections::{BTreeMap, HashMap, HashSet};

use aether_core::check_script_name;
use aether_core::interchange::clean_name;
use aether_core::{
    AudioSource, Character, EngineCommand, EntityDesc, EntityId, Joint, JointKind, Patch, Pins,
    Scene, ScriptId, ScriptSource, SoftBody, Sound, SoundFile, SoundId, SynthPreset,
};
use glam::Vec3;
use serde::{Deserialize, Serialize};

use super::package::{Object, Package};
use super::state::{Fields, Index, near, sum};
use crate::Error;

pub(super) const JOINT: &str = "joint";
pub(super) const SOFT_BODY: &str = "soft_body";
pub(super) const CHARACTER: &str = "character";
pub(super) const AUDIO_SOURCE: &str = "audio_source";
pub(super) const AUDIO_LISTENER: &str = "audio_listener";
pub(super) const SCRIPT: &str = "script";

/// Each has a checksum of its own. An empty one means that there is none.
pub(super) const FIELDS: [&str; 6] =
    [JOINT, SOFT_BODY, CHARACTER, AUDIO_SOURCE, AUDIO_LISTENER, SCRIPT];

/// A sound file. Several objects can play the same one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundInfo {
    pub name: String,
    pub file: SoundFile,
}

/// A script. It runs in Aether only; other programs keep it with the object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptInfo {
    pub name: String,
    pub source: ScriptSource,
}

/// Like [`Joint`], but with the ID of the other object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointInfo {
    pub kind: JointKind,
    /// The object that it is tied to. Without one, it is tied to the world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
    #[serde(default)]
    pub anchor: Vec3,
    #[serde(default)]
    pub other_anchor: Vec3,
    #[serde(default)]
    pub compliance: f32,
    #[serde(default)]
    pub damping: f32,
}

/// What an object plays.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Played {
    /// A file, by its place in [`Package::sounds`].
    File { sound: usize },
    /// A ready-made synthesized sound. `rendered` is the same as a file, for other programs.
    Synth {
        preset: SynthPreset,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rendered: Option<usize>,
    },
    /// A synthesized sound with settings of its own.
    Patch {
        patch: Patch,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rendered: Option<usize>,
    },
}

/// Like [`AudioSource`], but with sounds of the package.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceInfo {
    pub sound: Played,
    pub volume: f32,
    pub pitch: f32,
    pub looped: bool,
    pub autoplay: bool,
    pub spatial: bool,
    pub min_distance: f32,
    pub max_distance: f32,
    pub doppler: f32,
    pub reverb: f32,
}

impl SourceInfo {
    fn new(s: &AudioSource, sound: Played) -> Self {
        let AudioSource { volume, pitch, looped, autoplay, spatial, .. } = *s;
        let AudioSource { min_distance, max_distance, doppler, reverb, .. } = *s;
        Self {
            sound,
            volume,
            pitch,
            looped,
            autoplay,
            spatial,
            min_distance,
            max_distance,
            doppler,
            reverb,
        }
    }

    fn source(&self, sound: Sound) -> AudioSource {
        let Self { volume, pitch, looped, autoplay, spatial, .. } = *self;
        let Self { min_distance, max_distance, doppler, reverb, .. } = *self;
        AudioSource {
            sound,
            volume,
            pitch,
            looped,
            autoplay,
            spatial,
            min_distance,
            max_distance,
            doppler,
            reverb,
        }
    }

    /// The same without files, to check its numbers.
    fn plain(&self) -> AudioSource {
        self.source(match self.sound {
            Played::File { .. } => AudioSource::default().sound,
            Played::Synth { preset, .. } => Sound::Synth { preset },
            Played::Patch { patch, .. } => Sound::Patch { patch },
        })
    }

    fn files(&self) -> Option<usize> {
        match self.sound {
            Played::File { sound } => Some(sound),
            Played::Synth { rendered, .. } | Played::Patch { rendered, .. } => rendered,
        }
    }
}

/// Makes a file of a synthesized sound. It gets its settings and whether it is looped.
pub type RenderSound<'a> = &'a dyn Fn(&Patch, bool) -> Option<SoundFile>;

impl Package {
    /// Adds synthesized sounds as files, since other programs cannot make them.
    pub fn render_sounds(&mut self, render: RenderSound<'_>) {
        let mut known: BTreeMap<String, usize> = BTreeMap::new();
        for source in self.objects.iter_mut().filter_map(|o| o.audio_source.as_mut()) {
            let looped = source.looped;
            let (name, patch, rendered) = match &mut source.sound {
                Played::File { .. } => continue,
                Played::Synth { preset, rendered } => (preset.name(), preset.patch(), rendered),
                Played::Patch { patch, rendered } => ("Synthesized", *patch, rendered),
            };
            let key = format!("{patch:?}{looped}");
            if let Some(number) = known.get(&key) {
                *rendered = Some(*number);
            } else if let Some(file) = render(&patch, looped) {
                *rendered = Some(self.sounds.len());
                known.insert(key, self.sounds.len());
                self.sounds.push(SoundInfo { name: name.to_owned(), file });
            }
        }
    }
}

/// Takes out what the format of a package does not have, and refuses what cannot be.
pub(super) fn tidy(package: &mut Package, is_known: bool) -> Result<(), Error> {
    if !is_known {
        package.sounds.clear();
        package.scripts.clear();
        for o in &mut package.objects {
            (o.joint, o.soft_body, o.character) = (None, None, None);
            (o.audio_source, o.audio_listener, o.script) = (None, None, None);
        }
        return Ok(());
    }
    let (sounds, scripts) = (package.sounds.len(), package.scripts.len());
    for script in &package.scripts {
        let check = script.source.validate();
        check.map_err(|e| Error::damaged(format!("the script {}: {e}", script.name)))?;
    }
    for o in &package.objects {
        let joint = o.joint.as_ref().map(|j| joint(j, None));
        let checks = [
            ("joint", joint.map_or(Ok(()), |j| j.validate())),
            ("soft body", o.soft_body.map_or(Ok(()), |b| b.validate())),
            ("character", o.character.map_or(Ok(()), |c| c.validate())),
            ("sound", o.audio_source.map_or(Ok(()), |s| s.plain().validate_settings())),
            ("listener", o.audio_listener.map_or(Ok(()), |l| l.validate())),
        ];
        for (what, check) in checks {
            check.map_err(|e| Error::damaged(format!("the {what} of {}: {e}", o.name)))?;
        }
        let file = o.audio_source.and_then(|s| s.files());
        if file.is_some_and(|n| n >= sounds) || o.script.is_some_and(|n| n >= scripts) {
            return Err(Error::damaged(format!("a sound or script of {} is missing", o.name)));
        }
    }
    Ok(())
}

fn joint(j: &JointInfo, other: Option<EntityId>) -> Joint {
    let JointInfo { kind, anchor, other_anchor, compliance, damping, .. } = *j;
    Joint { kind, other, anchor, other_anchor, compliance, damping }
}

// Checksums. They are the same for what is here and for what is in a package.

fn joint_sum(j: &Joint, other: &str) -> String {
    let kind = match j.kind {
        // How long the axis is means nothing.
        JointKind::Revolute { axis, limits } => {
            let axis = axis.normalize_or_zero().to_array().map(near);
            format!("hinge{axis:?}{:?}", limits.map(|l| l.map(near)))
        }
        JointKind::Distance { length, rope } => format!("distance{:?}{rope}", length.map(near)),
        JointKind::Fixed | JointKind::Spherical => j.kind.name().to_owned(),
    };
    let places = [j.anchor, j.other_anchor].map(|v| v.to_array().map(near));
    sum(format!("{kind}{places:?}{:?} {other}", [j.compliance, j.damping].map(near)))
}

fn soft_sum(s: &SoftBody) -> String {
    let pins = match s.pins {
        Pins::None => String::new(),
        Pins::Corners => "corners".to_owned(),
        Pins::Side { direction } => {
            format!("{:?}", direction.normalize_or_zero().to_array().map(near))
        }
    };
    let numbers = [s.mass, s.stretch, s.bend, s.thickness, s.friction, s.damping, s.pressure];
    sum(format!("{:?}{}{pins}", numbers.map(near), s.collide_with_self))
}

fn character_sum(c: &Character) -> String {
    let numbers =
        [c.radius, c.height, c.max_slope_degrees, c.step_height, c.gravity_scale, c.push_mass];
    sum(format!("{:?}", numbers.map(near)))
}

/// `file` is the content of the file, if it plays one.
fn source_sum(s: &AudioSource, file: Option<&[u8]>) -> String {
    let sound = match (s.sound, file) {
        (_, Some(file)) => sum(file),
        (Sound::Synth { preset }, None) => preset.name().to_owned(),
        (Sound::Patch { patch }, None) => format!("{patch:?}"),
        (Sound::Clip { .. }, None) => String::new(),
    };
    let numbers = [s.volume, s.pitch, s.min_distance, s.max_distance, s.doppler, s.reverb];
    let switches = [s.looped, s.autoplay, s.spatial];
    sum(format!("{sound}{:?}{switches:?}", numbers.map(near)))
}

fn script_sum(name: &str, source: &ScriptSource) -> String {
    sum(format!("{name}\n{}", serde_json::to_string(source).unwrap_or_default()))
}

fn or_empty<T>(value: Option<T>, sum: impl Fn(&T) -> String) -> String {
    value.as_ref().map_or_else(String::new, sum)
}

fn fields(sums: [String; 6]) -> Fields {
    FIELDS.map(str::to_owned).into_iter().zip(sums).collect()
}

pub(super) fn theirs(package: &Package, o: &Object) -> Fields {
    let sound = |s: &SourceInfo| {
        let file = match s.sound {
            Played::File { sound } => package.sounds.get(sound).map(|s| s.file.data()),
            _ => None,
        };
        source_sum(&s.plain(), file)
    };
    let script = o.script.and_then(|n| package.scripts.get(n));
    fields([
        or_empty(o.joint.as_ref(), |j| {
            joint_sum(&joint(j, None), j.other.as_deref().unwrap_or(""))
        }),
        or_empty(o.soft_body, soft_sum),
        or_empty(o.character, character_sum),
        or_empty(o.audio_source, sound),
        or_empty(o.audio_listener, |l| sum(format!("{}", near(l.volume)))),
        or_empty(script, |s| script_sum(&s.name, &s.source)),
    ])
}

/// The ID that an entity has in packages. One that is not shared would get it if it were.
fn id_of(index: &Index<'_>, entity: EntityId) -> String {
    index.entity(entity).map_or_else(|| format!("aether-{}", entity.0), |(_, id)| id.to_owned())
}

pub(super) fn ours(scene: &Scene, index: &Index<'_>, desc: &EntityDesc) -> Fields {
    let other = |j: &Joint| j.other.map(|o| id_of(index, o)).unwrap_or_default();
    let sound = |s: &AudioSource| {
        let file = match s.sound {
            Sound::Clip { clip } => scene.sound(clip).map(|s| s.file.data()),
            _ => None,
        };
        source_sum(s, file)
    };
    let script = desc.script.and_then(|s| scene.script_asset(s));
    fields([
        or_empty(desc.joint, |j| joint_sum(j, &other(j))),
        or_empty(desc.soft_body, soft_sum),
        or_empty(desc.character, character_sum),
        or_empty(desc.audio_source, sound),
        or_empty(desc.audio_listener, |l| sum(format!("{}", near(l.volume)))),
        or_empty(script, |s| script_sum(&s.name, &s.source)),
    ])
}

/// Which of these an entity has, by field.
pub(super) fn has(desc: &EntityDesc) -> impl Iterator<Item = &'static str> {
    let has = [
        desc.joint.is_some(),
        desc.soft_body.is_some(),
        desc.character.is_some(),
        desc.audio_source.is_some(),
        desc.audio_listener.is_some(),
        desc.script.is_some(),
    ];
    FIELDS.into_iter().zip(has).filter(|(_, has)| *has).map(|(field, _)| field)
}

/// An entity on its way to another program.
pub(super) struct Sent<'a> {
    pub scene: &'a Scene,
    pub index: &'a Index<'a>,
    /// What the other program has.
    pub state: &'a Package,
    pub desc: &'a EntityDesc,
}

impl Sent<'_> {
    /// Puts what the entity has into its object, as far as the other program knows it. Sounds and
    /// scripts can be large, so they only go along if they changed.
    pub fn put(&self, package: &mut Package, out: &mut Object) {
        let Self { scene, index, state, desc } = *self;
        let knows = |field: &str| state.knows(field);
        let unknown: Vec<String> =
            has(desc).filter(|f| !knows(f)).map(|f| f.replace('_', " ")).collect();
        if !(unknown.is_empty() || state.silent.iter().any(|f| f == JOINT)) {
            package.warnings.push(format!(
                "{}: {} stayed here, since the other program has an older connector",
                desc.name,
                unknown.join(", ")
            ));
        }
        let is_new = |field: &str| knows(field) && out.fields.iter().any(|f| f == field);
        let (sends_source, sends_script) = (is_new(AUDIO_SOURCE), is_new(SCRIPT));
        if let Some(j) = desc.joint.filter(|_| knows(JOINT)) {
            if let Some(other) = j.other.filter(|o| index.entity(*o).is_none()) {
                let other = scene.name(other).map_or("nothing".to_owned(), |n| n.to_string());
                package.warnings.push(format!(
                    "{}: its joint is tied to {other}, which is not shared",
                    desc.name
                ));
            }
            let Joint { kind, other, anchor, other_anchor, compliance, damping } = j;
            let other = other.map(|o| id_of(index, o));
            out.joint = Some(JointInfo { kind, other, anchor, other_anchor, compliance, damping });
        }
        out.soft_body = desc.soft_body.filter(|_| knows(SOFT_BODY));
        out.character = desc.character.filter(|_| knows(CHARACTER));
        out.audio_listener = desc.audio_listener.filter(|_| knows(AUDIO_LISTENER));
        out.audio_source = desc.audio_source.filter(|_| sends_source).and_then(|s| {
            let sound = match s.sound {
                Sound::Synth { preset } => Played::Synth { preset, rendered: None },
                Sound::Patch { patch } => Played::Patch { patch, rendered: None },
                Sound::Clip { clip } => {
                    let asset = scene.sound(clip)?;
                    let same = |s: &SoundInfo| s.file == asset.file;
                    let known = package.sounds.iter().position(same);
                    Played::File {
                        sound: known.unwrap_or_else(|| {
                            let (name, file) = (asset.name.clone(), asset.file.clone());
                            package.sounds.push(SoundInfo { name, file });
                            package.sounds.len() - 1
                        }),
                    }
                }
            };
            Some(SourceInfo::new(&s, sound))
        });
        let script = desc.script.filter(|_| sends_script).and_then(|s| scene.script_asset(s));
        out.script = script.map(|asset| {
            let same = |s: &ScriptInfo| s.name == asset.name && s.source == asset.source;
            package.scripts.iter().position(same).unwrap_or_else(|| {
                let (name, source) = (asset.name.clone(), asset.source.clone());
                package.scripts.push(ScriptInfo { name, source });
                package.scripts.len() - 1
            })
        });
    }
}

/// Takes over what came. Everything that changes has to be in the scene already.
pub(super) struct Taken<'a> {
    pub scene: &'a Scene,
    pub package: &'a Package,
    /// Object, entity, and which fields to take.
    pub objects: Vec<(&'a Object, EntityId, Vec<&'static str>)>,
    /// Finds the entity of an object.
    pub entity: &'a dyn Fn(&str) -> Option<EntityId>,
    pub next_asset: u64,
    pub warnings: Vec<String>,
}

impl Taken<'_> {
    fn new_asset(&mut self) -> u64 {
        self.next_asset += 1;
        self.next_asset - 1
    }

    pub fn commands(&mut self) -> Vec<EngineCommand> {
        let mut out = Vec::new();
        let sounds = self.sounds(&mut out);
        let scripts = self.scripts(&mut out);
        let mut old_sounds: HashSet<SoundId> = HashSet::new();
        for (o, id, fields) in std::mem::take(&mut self.objects) {
            let Some(now) = self.scene.describe(id) else { continue };
            for field in fields {
                match field {
                    JOINT => {
                        let joint = o.joint.as_ref().and_then(|j| self.joint(o, id, j));
                        if joint != now.joint {
                            out.push(EngineCommand::SetJoint { id, joint });
                        }
                    }
                    SOFT_BODY if o.soft_body != now.soft_body => {
                        out.push(EngineCommand::SetSoftBody { id, soft_body: o.soft_body });
                    }
                    CHARACTER if o.character != now.character => {
                        out.push(EngineCommand::SetCharacter { id, character: o.character });
                    }
                    AUDIO_SOURCE => {
                        let audio_source = o.audio_source.and_then(|s| {
                            Some(s.source(match s.sound {
                                Played::File { sound } => {
                                    Sound::Clip { clip: *sounds.get(&sound)? }
                                }
                                _ => s.plain().sound,
                            }))
                        });
                        if let Some(Sound::Clip { clip }) = now.audio_source.map(|s| s.sound) {
                            old_sounds.insert(clip);
                        }
                        if audio_source != now.audio_source {
                            out.push(EngineCommand::SetAudioSource { id, audio_source });
                        }
                    }
                    AUDIO_LISTENER if o.audio_listener != now.audio_listener => {
                        let audio_listener = o.audio_listener;
                        out.push(EngineCommand::SetAudioListener { id, audio_listener });
                    }
                    SCRIPT => {
                        let script = o.script.and_then(|n| scripts.get(&n).copied());
                        if script != now.script {
                            out.push(EngineCommand::SetScript { id, script });
                        }
                    }
                    _ => {}
                }
            }
        }
        // A new version of a sound replaces the old one.
        let plays = |id: EntityId| {
            let change = out.iter().rev().find_map(|c| match c {
                EngineCommand::SetAudioSource { id: of, audio_source } if *of == id => {
                    Some(*audio_source)
                }
                _ => None,
            });
            match change.unwrap_or_else(|| self.scene.audio_source(id))?.sound {
                Sound::Clip { clip } => Some(clip),
                _ => None,
            }
        };
        let used: HashSet<SoundId> =
            self.scene.audio_sources().into_iter().filter_map(plays).collect();
        let gone: Vec<SoundId> = old_sounds.into_iter().filter(|s| !used.contains(s)).collect();
        // Sounds that this batch gives to entities without one before are in use, too.
        let given: HashSet<SoundId> = sounds.values().copied().collect();
        let gone = gone.into_iter().filter(|s| !given.contains(s));
        out.extend(gone.map(|id| EngineCommand::RemoveSound { id }));
        out
    }

    fn joint(&mut self, o: &Object, id: EntityId, j: &JointInfo) -> Option<Joint> {
        let other = match &j.other {
            None => None,
            Some(other) => {
                let found = (self.entity)(other).filter(|e| *e != id && self.scene.contains(*e));
                if found.is_none() {
                    self.warnings.push(format!(
                        "{}: its joint was left out, since what it is tied to is not here",
                        o.name
                    ));
                    return None;
                }
                found
            }
        };
        Some(joint(j, other))
    }

    /// The sounds that are needed, by their number in the package. Equal ones are not added again.
    fn sounds(&mut self, out: &mut Vec<EngineCommand>) -> HashMap<usize, SoundId> {
        let mut ids = HashMap::new();
        for i in 0..self.objects.len() {
            let (o, _, fields) = &self.objects[i];
            let Some(Played::File { sound }) = o.audio_source.map(|s| s.sound) else { continue };
            if !fields.contains(&AUDIO_SOURCE) || ids.contains_key(&sound) {
                continue;
            }
            let Some(SoundInfo { name, file }) = self.package.sounds.get(sound) else { continue };
            let same = self.scene.sounds().find(|(_, s)| s.file == *file).map(|(id, _)| id);
            let id = same.unwrap_or_else(|| {
                let id = SoundId(self.new_asset());
                let name = clean_name(name);
                out.push(EngineCommand::AddSound { id: Some(id), name, file: file.clone() });
                id
            });
            ids.insert(sound, id);
        }
        ids
    }

    /// The same for scripts. A new text goes into the script that is there, if nothing else uses
    /// it.
    fn scripts(&mut self, out: &mut Vec<EngineCommand>) -> HashMap<usize, ScriptId> {
        let mut wanted: BTreeMap<usize, Vec<EntityId>> = BTreeMap::new();
        for (o, id, fields) in &self.objects {
            if let Some(n) = o.script.filter(|_| fields.contains(&SCRIPT)) {
                wanted.entry(n).or_default().push(*id);
            }
        }
        let mut names: HashSet<String> =
            self.scene.scripts().map(|(_, s)| s.name.to_ascii_lowercase()).collect();
        let mut users: HashMap<ScriptId, HashSet<EntityId>> = HashMap::new();
        for id in self.scene.roots().iter().flat_map(|r| self.scene.subtree(*r)).map(|r| r.id) {
            if let Some(script) = self.scene.script(id) {
                users.entry(script).or_default().insert(id);
            }
        }
        let mut ids = HashMap::new();
        let mut taken: HashSet<ScriptId> = HashSet::new();
        for (number, entities) in wanted {
            let Some(ScriptInfo { name, source }) = self.package.scripts.get(number) else {
                continue;
            };
            let same = |(_, s): &(ScriptId, &aether_core::ScriptAsset)| {
                s.source == *source && s.name == *name
            };
            if let Some((id, _)) = self.scene.scripts().find(same) {
                ids.insert(number, id);
                continue;
            }
            let old = entities.iter().filter_map(|e| self.scene.script(*e)).find(|s| {
                let is_taken_by = |e: &EntityId| entities.contains(e);
                users.get(s).is_some_and(|u| u.iter().all(is_taken_by)) && !taken.contains(s)
            });
            let old_name = old.and_then(|s| self.scene.script_asset(s)).map(|s| s.name.clone());
            let is_same_name = old_name.as_ref() == Some(name);
            if let Some(old) = &old_name {
                names.remove(&old.to_ascii_lowercase());
            }
            let name = if is_same_name { name.clone() } else { free_name(name, &names) };
            names.insert(name.to_ascii_lowercase());
            let id = match old {
                Some(id) => {
                    taken.insert(id);
                    if !is_same_name {
                        out.push(EngineCommand::RenameScript { id, name });
                    }
                    out.push(EngineCommand::SetScriptSource { id, source: source.clone() });
                    id
                }
                None => {
                    let id = ScriptId(self.new_asset());
                    let source = source.clone();
                    self.warnings.push(format!(
                        "the script {name} came along; it runs once you play the scene"
                    ));
                    out.push(EngineCommand::AddScript { id: Some(id), name, source });
                    id
                }
            };
            ids.insert(number, id);
        }
        ids
    }
}

/// A name that works as a file name and that no other script has.
fn free_name(name: &str, taken: &HashSet<String>) -> String {
    let fits = |c: char| if c.is_ascii_alphanumeric() || "_- ".contains(c) { c } else { '_' };
    let name: String = name.trim().chars().map(fits).take(56).collect();
    let name = name.trim();
    let name = if check_script_name(name).is_ok() { name } else { "Script" };
    let all = std::iter::once(name.to_owned()).chain((2u32..).map(|n| format!("{name} {n}")));
    all.into_iter()
        .find(|n| !taken.contains(&n.to_ascii_lowercase()))
        .unwrap_or_else(|| name.to_owned())
}
