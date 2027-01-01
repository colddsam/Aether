//! Changes to the clips of a rig: poses are kept as keys, and clips play what is between them.

use aether_asset::rig::{BonePose, Channel, Clip, Interpolation, Property, Rig};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::edit::{LONGEST_NAME, unit};
use crate::ops::DccError;

/// Keys that are closer than this, in seconds, are at the same moment.
pub const SAME_MOMENT: f32 = 5e-4;
/// Seconds that a clip can have at most.
pub const LONGEST_CLIP: f32 = 3600.0;
const MOST_CLIPS: usize = 4096;
/// Shapes can show this many times over, or as much the other way round.
const MOST_WEIGHT: f32 = 10.0;

/// How a bone is at a moment, relative to its parent. What is omitted gets no key.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BoneKey {
    pub bone: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<[f32; 3]>"))]
    pub translation: Option<Vec3>,
    /// Unit quaternion, `[x, y, z, w]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<[f32; 4]>"))]
    pub rotation: Option<Quat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<[f32; 3]>"))]
    pub scale: Option<Vec3>,
}

impl BoneKey {
    /// What of a pose differs from another one, or `None` if nothing does.
    pub fn between(bone: u16, from: &BonePose, to: &BonePose) -> Option<Self> {
        let key = Self {
            bone,
            translation: (from.translation != to.translation).then_some(to.translation),
            rotation: (from.rotation != to.rotation).then_some(to.rotation),
            scale: (from.scale != to.scale).then_some(to.scale),
        };
        (key.translation.is_some() || key.rotation.is_some() || key.scale.is_some()).then_some(key)
    }

    pub fn whole(bone: u16, pose: &BonePose) -> Self {
        let BonePose { translation, rotation, scale } = *pose;
        Self { bone, translation: Some(translation), rotation: Some(rotation), scale: Some(scale) }
    }
}

/// How much of a shape shows at a moment.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ShapeKey {
    /// Its number in the rig.
    pub shape: u16,
    /// 0 for nothing of it, 1 for all; from -10 to 10.
    pub weight: f32,
}

/// Something of a bone that can have keys of its own. The settings are those of the lights and
/// cameras that hang on it, with the units of their components.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Keyed {
    Translation,
    Rotation,
    Scale,
    LightColor,
    LightIntensity,
    LightRange,
    LightAngle,
    LightBlend,
    LightWidth,
    LightHeight,
    CameraAngle,
    CameraHeight,
    CameraNear,
    CameraFar,
}

impl From<Keyed> for Property {
    fn from(keyed: Keyed) -> Self {
        match keyed {
            Keyed::Translation => Self::Translation,
            Keyed::Rotation => Self::Rotation,
            Keyed::Scale => Self::Scale,
            Keyed::LightColor => Self::LightColor,
            Keyed::LightIntensity => Self::LightIntensity,
            Keyed::LightRange => Self::LightRange,
            Keyed::LightAngle => Self::LightAngle,
            Keyed::LightBlend => Self::LightBlend,
            Keyed::LightWidth => Self::LightWidth,
            Keyed::LightHeight => Self::LightHeight,
            Keyed::CameraAngle => Self::CameraAngle,
            Keyed::CameraHeight => Self::CameraHeight,
            Keyed::CameraNear => Self::CameraNear,
            Keyed::CameraFar => Self::CameraFar,
        }
    }
}

/// A setting of the light or camera on a bone at a moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SettingKey {
    pub bone: u16,
    /// Places belong into `bones` instead.
    pub setting: Keyed,
    /// Three numbers for a colour, and one for everything else. The same limits hold as for the
    /// light or camera itself.
    pub value: Vec<f32>,
}

/// One of the things of a bone that can have keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BoneSetting {
    pub bone: u16,
    pub setting: Keyed,
}

/// Which keys of a clip are meant. Without any of them, all are.
#[derive(Clone, Copy, Debug, Default)]
pub struct Chosen<'a> {
    /// Everything of these bones, settings included.
    pub bones: &'a [u16],
    pub shapes: &'a [u16],
    pub settings: &'a [BoneSetting],
}

impl Chosen<'_> {
    fn has(&self, channel: &Channel) -> bool {
        if self.bones.is_empty() && self.shapes.is_empty() && self.settings.is_empty() {
            return true;
        }
        if channel.property == Property::Weight {
            return self.shapes.contains(&channel.bone);
        }
        let is_it = |s: &BoneSetting| {
            (s.bone, Property::from(s.setting)) == (channel.bone, channel.property)
        };
        self.bones.contains(&channel.bone) || self.settings.iter().any(is_it)
    }
}

/// One change to the clips of a rig. Clips are given by their index after the changes before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "edit", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClipEdit {
    /// Add a clip as the last one, without keys or as a copy of another.
    AddClip {
        /// Different from those of the other clips.
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        copy: Option<u32>,
    },
    /// Remove a clip. Later ones get the number before theirs, wherever they are used, and
    /// animators that play it rest.
    RemoveClip {
        clip: u32,
    },
    RenameClip {
        clip: u32,
        name: String,
    },
    /// Set how bones, shapes, lights and cameras are at a moment. Keys that are there already are replaced. A clip
    /// ends with its last key.
    SetKeys {
        clip: u32,
        /// In seconds from the start of the clip.
        time: f32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bones: Vec<BoneKey>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shapes: Vec<ShapeKey>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        settings: Vec<SettingKey>,
    },
    /// Remove the keys at a moment.
    RemoveKeys {
        clip: u32,
        time: f32,
        /// Only those of these bones, shapes and settings. If there are none, all of them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bones: Vec<u16>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shapes: Vec<u16>,
        /// Single settings or parts of the place, where `bones` would mean everything of a bone.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        settings: Vec<BoneSetting>,
    },
    /// Move the keys at a moment to another one, where they replace others.
    MoveKeys {
        clip: u32,
        from: f32,
        to: f32,
        /// Only those of these bones, shapes and settings. If there are none, all of them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bones: Vec<u16>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shapes: Vec<u16>,
        /// Single settings or parts of the place, where `bones` would mean everything of a bone.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        settings: Vec<BoneSetting>,
    },
}

pub struct EditedClips {
    pub rig: Rig,
    /// The new number of each clip that there was, or `None` if it is gone.
    pub homes: Vec<Option<u32>>,
}

pub fn edit_clips(rig: &Rig, edits: &[ClipEdit]) -> Result<EditedClips, DccError> {
    let homes = (0..rig.clips.len() as u32).map(Some).collect();
    let mut edited = EditedClips { rig: rig.clone(), homes };
    // Clips can be long, so many keys are put in before one is made from them again.
    let mut open: Option<(usize, Vec<Channel>)> = None;
    for edit in edits {
        let of_keys = match *edit {
            ClipEdit::SetKeys { clip, .. }
            | ClipEdit::RemoveKeys { clip, .. }
            | ClipEdit::MoveKeys { clip, .. } => Some(edited.check(clip)?),
            _ => None,
        };
        if open.as_ref().map(|o| o.0) != of_keys {
            edited.close(open.take());
        }
        match of_keys {
            Some(clip) => {
                let (_, channels) =
                    open.get_or_insert_with(|| (clip, edited.rig.clips[clip].channels().to_vec()));
                edit_keys(&edited.rig, channels, edit)?;
            }
            None => edited.apply(edit)?,
        }
    }
    edited.close(open);
    edited.rig.validate()?;
    Ok(edited)
}

/// Moments at which any of the bones and shapes has a key, or anything at all without both.
pub fn key_times(clip: &Clip, bones: &[u16], shapes: &[u16]) -> Vec<f32> {
    chosen_times(clip, Chosen { bones, shapes, settings: &[] })
}

/// Moments at which any of the chosen things has a key.
pub fn chosen_times(clip: &Clip, chosen: Chosen<'_>) -> Vec<f32> {
    let channels = clip.channels().iter().filter(|c| chosen.has(c));
    let mut times: Vec<f32> = channels.flat_map(|c| c.times.iter().copied()).collect();
    times.sort_unstable_by(f32::total_cmp);
    times.dedup_by(|next, kept| *next - *kept < SAME_MOMENT);
    times
}

/// The same limits as for lights and cameras themselves.
fn check_setting(key: &SettingKey) -> Result<(), DccError> {
    let (least, most) = match key.setting {
        Keyed::Translation | Keyed::Rotation | Keyed::Scale => {
            return Err("the place of a bone belongs into bones, not into settings".into());
        }
        Keyed::LightColor | Keyed::LightIntensity => (0.0, f32::MAX),
        Keyed::LightRange => (1e-3, f32::MAX),
        Keyed::LightAngle => (1.0, 180.0),
        Keyed::LightBlend => (0.0, 1.0),
        Keyed::LightWidth | Keyed::LightHeight => (1e-4, 1e4),
        Keyed::CameraAngle => (1.0, 170.0),
        Keyed::CameraHeight | Keyed::CameraNear => (1e-3, 1e6),
        Keyed::CameraFar => (1e-3, f32::MAX),
    };
    let count = Property::from(key.setting).width();
    if key.value.len() != count {
        let text = format!("{:?} needs {count} numbers", key.setting);
        return Err(DccError::Refused(text));
    }
    if !key.value.iter().all(|v| (least..=most).contains(v)) {
        let text = format!("{:?} has to be between {least} and {most}", key.setting);
        return Err(DccError::Refused(text));
    }
    Ok(())
}

fn check_time(time: f32) -> Result<f32, DccError> {
    if (0.0..=LONGEST_CLIP).contains(&time) {
        Ok(time)
    } else {
        Err("keys have to be between 0 and 3600 seconds".into())
    }
}

/// The key of a channel at a moment.
fn key_at(channel: &Channel, time: f32) -> Option<usize> {
    let next = channel.times.partition_point(|&t| t < time);
    let far = |&key: &usize| (channel.times[key] - time).abs();
    let near = (next.saturating_sub(1)..(next + 1).min(channel.times.len()))
        .min_by(|a, b| far(a).total_cmp(&far(b)));
    near.filter(|key| far(key) < SAME_MOMENT)
}

fn remove_key(channel: &mut Channel, key: usize) -> Vec<f32> {
    let stride = channel.stride();
    channel.times.remove(key);
    channel.values.drain(key * stride..(key + 1) * stride).collect()
}

fn insert_key(channel: &mut Channel, time: f32, values: &[f32]) {
    let key = channel.times.partition_point(|&t| t < time);
    let start = key * channel.stride();
    channel.times.insert(key, time);
    channel.values.splice(start..start, values.iter().copied());
}

/// Sets the value of a channel at a moment. Curves keep their tangents there.
fn set_value(channel: &mut Channel, time: f32, value: &[f32]) {
    let width = channel.width();
    let mut value = value.to_vec();
    if channel.property == Property::Rotation && !channel.times.is_empty() {
        // Both signs are the same rotation, but curves would go the long way round.
        let now = channel.value(time);
        if now.iter().zip(&value).map(|(a, b)| a * b).sum::<f32>() < 0.0 {
            value.iter_mut().for_each(|v| *v = -*v);
        }
    }
    let is_cubic = channel.interpolation == Interpolation::Cubic;
    if let Some(key) = key_at(channel, time) {
        let start = key * channel.stride() + if is_cubic { width } else { 0 };
        channel.values[start..start + width].copy_from_slice(&value);
    } else if is_cubic {
        let [first, last] = [channel.times.first(), channel.times.last()].map(|t| t.copied());
        // Outside of the curve everything stands still.
        let is_inside = first.is_some_and(|t| t < time) && last.is_some_and(|t| time < t);
        let step = 1e-3;
        let (a, b) = (channel.value(time - step), channel.value(time + step));
        let slope = |i: usize| if is_inside { (b[i] - a[i]) / (2.0 * step) } else { 0.0 };
        let tangent: Vec<f32> = (0..width).map(slope).collect();
        insert_key(channel, time, &[&tangent[..], &value, &tangent].concat());
    } else {
        insert_key(channel, time, &value);
    }
}

/// The channel of a bone or shape, which is made if the clip has none yet.
fn channel_of(channels: &mut Vec<Channel>, target: u16, property: Property) -> &mut Channel {
    let is_same = |c: &Channel| (c.bone, c.property) == (target, property);
    let index = channels.iter().position(is_same).unwrap_or_else(|| {
        channels.push(Channel {
            bone: target,
            property,
            interpolation: Interpolation::Linear,
            times: Vec::new(),
            values: Vec::new(),
        });
        channels.len() - 1
    });
    &mut channels[index]
}

fn edit_keys(rig: &Rig, channels: &mut Vec<Channel>, edit: &ClipEdit) -> Result<(), DccError> {
    let check_bones =
        |bones: &[u16]| match bones.iter().find(|&&b| usize::from(b) >= rig.bones.len()) {
            Some(bone) => Err(DccError::Refused(format!("the rig has no bone {bone}"))),
            None => Ok(()),
        };
    let check_shapes =
        |shapes: &[u16]| match shapes.iter().find(|&&s| usize::from(s) >= rig.morphs.len()) {
            Some(shape) => Err(DccError::Refused(format!("the rig has no shape {shape}"))),
            None => Ok(()),
        };
    match edit {
        ClipEdit::SetKeys { time, bones, shapes, settings, .. } => {
            let time = check_time(*time)?;
            check_bones(&bones.iter().map(|k| k.bone).collect::<Vec<_>>())?;
            for key in bones {
                let finite = |v: Vec3| {
                    if v.is_finite() { Ok(v) } else { Err(DccError::from("keys must be finite")) }
                };
                let rotation = key.rotation.map(unit).transpose()?.map(|r| r.to_array().to_vec());
                let vector = |v: Option<Vec3>| -> Result<_, DccError> {
                    Ok(v.map(finite).transpose()?.map(|v| v.to_array().to_vec()))
                };
                for (property, value) in [
                    (Property::Translation, vector(key.translation)?),
                    (Property::Rotation, rotation),
                    (Property::Scale, vector(key.scale)?),
                ] {
                    let Some(value) = value else { continue };
                    set_value(channel_of(channels, key.bone, property), time, &value);
                }
            }
            check_shapes(&shapes.iter().map(|k| k.shape).collect::<Vec<_>>())?;
            for key in shapes {
                if !(-MOST_WEIGHT..=MOST_WEIGHT).contains(&key.weight) {
                    return Err("shapes need weights from -10 to 10".into());
                }
                let channel = channel_of(channels, key.shape, Property::Weight);
                set_value(channel, time, &[key.weight]);
            }
            check_bones(&settings.iter().map(|k| k.bone).collect::<Vec<_>>())?;
            for key in settings {
                check_setting(key)?;
                let channel = channel_of(channels, key.bone, key.setting.into());
                set_value(channel, time, &key.value);
            }
        }
        ClipEdit::RemoveKeys { time, bones, shapes, settings, .. } => {
            check_bones(bones)?;
            check_shapes(shapes)?;
            check_bones(&settings.iter().map(|s| s.bone).collect::<Vec<_>>())?;
            let chosen = Chosen { bones, shapes, settings };
            let mut any = false;
            for channel in channels.iter_mut().filter(|c| chosen.has(c)) {
                if let Some(key) = key_at(channel, *time) {
                    remove_key(channel, key);
                    any = true;
                }
            }
            if !any {
                return Err("there is no key at this moment".into());
            }
            channels.retain(|c| !c.times.is_empty());
        }
        ClipEdit::MoveKeys { from, to, bones, shapes, settings, .. } => {
            check_bones(bones)?;
            check_shapes(shapes)?;
            check_bones(&settings.iter().map(|s| s.bone).collect::<Vec<_>>())?;
            let chosen = Chosen { bones, shapes, settings };
            let to = check_time(*to)?;
            let mut any = false;
            for channel in channels.iter_mut().filter(|c| chosen.has(c)) {
                let Some(key) = key_at(channel, *from) else { continue };
                any = true;
                let values = remove_key(channel, key);
                if let Some(old) = key_at(channel, to) {
                    remove_key(channel, old);
                }
                insert_key(channel, to, &values);
            }
            if !any {
                return Err("there is no key at this moment".into());
            }
        }
        _ => {}
    }
    Ok(())
}

impl EditedClips {
    fn check(&self, clip: u32) -> Result<usize, DccError> {
        let index = clip as usize;
        if index >= self.rig.clips.len() {
            return Err(DccError::Refused(format!("the rig has no clip {clip}")));
        }
        Ok(index)
    }

    fn close(&mut self, open: Option<(usize, Vec<Channel>)>) {
        if let Some((clip, channels)) = open {
            let clip = &mut self.rig.clips[clip];
            *clip = Clip::new(std::mem::take(&mut clip.name), channels);
        }
    }

    fn check_name(&self, name: &str) -> Result<(), DccError> {
        if name.trim().is_empty() || name.chars().count() > LONGEST_NAME {
            return Err("clips need names of 1 to 128 characters".into());
        }
        // Scripts choose clips by their names.
        if self.rig.clips.iter().any(|c| c.name == name) {
            return Err(DccError::Refused(format!("there already is a clip named {name}")));
        }
        Ok(())
    }

    fn apply(&mut self, edit: &ClipEdit) -> Result<(), DccError> {
        match edit {
            ClipEdit::AddClip { name, copy } => {
                self.check_name(name)?;
                if self.rig.clips.len() >= MOST_CLIPS {
                    return Err("a rig can have at most 4096 clips".into());
                }
                let channels = match copy {
                    Some(clip) => self.rig.clips[self.check(*clip)?].channels().to_vec(),
                    None => Vec::new(),
                };
                self.rig.clips.push(Clip::new(name.clone(), channels));
            }
            ClipEdit::RemoveClip { clip } => {
                self.rig.clips.remove(self.check(*clip)?);
                for home in &mut self.homes {
                    *home = match *home {
                        Some(at) if at == *clip => None,
                        Some(at) if at > *clip => Some(at - 1),
                        other => other,
                    };
                }
            }
            ClipEdit::RenameClip { clip, name } => {
                let clip = self.check(*clip)?;
                if self.rig.clips[clip].name != *name {
                    self.check_name(name)?;
                    self.rig.clips[clip].name.clone_from(name);
                }
            }
            _ => {}
        }
        Ok(())
    }
}
