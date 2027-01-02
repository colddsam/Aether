//! Skeletons, how meshes hang on them, and the clips that move them.

use base64::{Engine, engine::general_purpose::STANDARD};
use bytemuck::{Pod, Zeroable};
use glam::{Affine3A, Quat, Vec3};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::bytes::{Damaged, Decoder, Encoder};

/// Where a bone is, relative to its parent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BonePose {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl BonePose {
    pub const IDENTITY: Self =
        Self { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };

    pub fn affine(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// Goes from here (0) to `other` (1). Rotations take the short way.
    pub fn blend(&self, other: &Self, share: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, share),
            rotation: self.rotation.slerp(other.rotation, share),
            scale: self.scale.lerp(other.scale, share),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bone {
    pub name: String,
    /// Index of an earlier bone.
    pub parent: Option<u16>,
    /// Its place when no clip moves it.
    pub rest: BonePose,
}

/// The bones that move a point of a mesh, the strongest first. They are indices into
/// [`Skin::bones`], and the weights add up to 65535.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Pod, Zeroable)]
pub struct PointWeights {
    pub bones: [u16; PointWeights::MOST],
    pub weights: [u16; PointWeights::MOST],
}

/// Most points need no more than this, and files hold no more unless some point does.
const FEW: usize = 4;

impl PointWeights {
    /// How many bones can move a point.
    pub const MOST: usize = 8;

    /// All of a point on the first bone.
    pub const FIRST: Self =
        Self { bones: [0; Self::MOST], weights: [u16::MAX, 0, 0, 0, 0, 0, 0, 0] };

    pub fn or_first(weights: Option<&Self>) -> Self {
        weights.copied().unwrap_or(Self::FIRST)
    }

    /// What to say about points of a file that have more bones than can be kept.
    pub fn warning(name: &str, points: usize) -> String {
        format!(
            "{name}: {points} points have more than {} bones; only the strongest were kept",
            Self::MOST
        )
    }

    /// How many bones move the point.
    pub fn count(&self) -> usize {
        self.weights.iter().take_while(|w| **w > 0).count()
    }

    /// How many numbers for each point hold all of these weights: 4 or 8.
    pub fn width(all: &[Self]) -> usize {
        if all.iter().any(|w| w.weights[FEW] > 0) { Self::MOST } else { FEW }
    }

    /// Keeps the eight strongest influences. A point without any follows the first bone.
    pub fn new(influences: &mut [(u16, f32)]) -> Self {
        Self::strongest(influences, Self::MOST)
    }

    /// Keeps the strongest influences, at most `most` of them.
    pub fn strongest(influences: &mut [(u16, f32)], most: usize) -> Self {
        let strength = |w: f32| if w.is_finite() { w.max(0.0) } else { 0.0 };
        influences
            .sort_unstable_by(|a, b| strength(b.1).total_cmp(&strength(a.1)).then(a.0.cmp(&b.0)));
        let strongest = &influences[..influences.len().min(most.min(Self::MOST))];
        let sum: f32 = strongest.iter().map(|i| strength(i.1)).sum();
        let mut new = Self::FIRST;
        if !(sum.is_finite() && sum > 0.0) {
            return new;
        }
        for (i, &(bone, weight)) in strongest.iter().enumerate() {
            new.weights[i] = (strength(weight) / sum * 65535.0).round() as u16;
            new.bones[i] = if new.weights[i] > 0 { bone } else { 0 };
        }
        // What rounding lost or added goes to the strongest.
        let others: u32 = new.weights[1..].iter().map(|&w| u32::from(w)).sum();
        new.weights[0] = (65535 - others) as u16;
        new
    }
}

/// [`PointWeights`] of a point that few bones move, as they are in most files.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct FewWeights {
    bones: [u16; FEW],
    weights: [u16; FEW],
}

impl From<&PointWeights> for FewWeights {
    fn from(w: &PointWeights) -> Self {
        let first = |all: [u16; PointWeights::MOST]| std::array::from_fn(|i| all[i]);
        Self { bones: first(w.bones), weights: first(w.weights) }
    }
}

fn few_weights(d: &mut Decoder<'_>) -> Result<Vec<PointWeights>, Damaged> {
    let all = |few: [u16; FEW]| std::array::from_fn(|i| few.get(i).copied().unwrap_or(0));
    let point = |w: FewWeights| PointWeights { bones: all(w.bones), weights: all(w.weights) };
    Ok(d.list::<FewWeights>()?.into_iter().map(point).collect())
}

/// How far a shape moves some points of a mesh when it is fully on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shift {
    /// Index into [`Rig::morphs`].
    pub morph: u16,
    /// Numbers of the points, growing.
    pub points: Vec<u32>,
    /// One for each of them, in the space of the mesh.
    pub by: Vec<Vec3>,
}

/// What moves the points of a mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ties {
    /// One for each point. If empty, the whole mesh follows the first bone.
    pub weights: Vec<PointWeights>,
    pub shifts: Vec<Shift>,
}

impl Ties {
    pub fn is_empty(&self) -> bool {
        self.weights.is_empty() && self.shifts.is_empty()
    }

    /// Whether a mesh with `points` points can be moved by a skin with `bones` bones, in a rig
    /// with `morphs` shapes.
    pub fn fits(&self, points: usize, bones: usize, morphs: usize) -> bool {
        (self.weights.is_empty() || self.weights.len() == points)
            && self.weights.iter().all(|w| {
                w.bones.iter().all(|&b| usize::from(b) < bones)
                    && w.weights.iter().map(|&w| u32::from(w)).sum::<u32>() == 65535
            })
            && self.shifts.iter().all(|s| {
                usize::from(s.morph) < morphs
                    && s.points.len() == s.by.len()
                    && s.points.windows(2).all(|p| p[0] < p[1])
                    && s.points.last().is_none_or(|&p| (p as usize) < points)
                    && s.by.iter().all(|v| v.is_finite())
            })
    }

    pub fn heap_bytes(&self) -> usize {
        size_of_val(&*self.weights) + self.shifts.iter().map(|s| 16 * s.points.len()).sum::<usize>()
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Encoder::default();
        let is_wide = self.is_wide();
        out.number(is_wide.into());
        self.encode(&mut out, is_wide);
        out.finish()
    }

    /// Whether more than four bones move some point.
    pub fn is_wide(&self) -> bool {
        PointWeights::width(&self.weights) > FEW
    }

    /// With `is_wide`, eight bones for each point are written, and otherwise four.
    pub(crate) fn encode(&self, e: &mut Encoder, is_wide: bool) {
        if is_wide {
            e.list(&self.weights);
        } else {
            e.list(&self.weights.iter().map(FewWeights::from).collect::<Vec<_>>());
        }
        e.number(self.shifts.len() as u32);
        for s in &self.shifts {
            e.number(s.morph.into()).list(&s.points);
            e.list(&s.by.iter().map(Vec3::to_array).collect::<Vec<_>>());
        }
    }

    /// Reads what [`Self::encode`] wrote. The result still has to be checked with [`Self::fits`].
    pub(crate) fn decode(d: &mut Decoder<'_>, is_wide: bool) -> Result<Self, Damaged> {
        let weights = if is_wide { d.list()? } else { few_weights(d)? };
        let mut ties = Self { weights, shifts: Vec::new() };
        for _ in 0..d.number()? {
            let morph = u16::try_from(d.number()?).map_err(|_| Damaged)?;
            let points = d.list()?;
            let by = d.list::<[f32; 3]>()?.into_iter().map(Vec3::from_array).collect();
            ties.shifts.push(Shift { morph, points, by });
        }
        Ok(ties)
    }
}

/// A shape that a mesh can take, such as a smile. The meshes of a rig share it by its number.
#[derive(Clone, Debug, PartialEq)]
pub struct Morph {
    pub name: String,
    /// How much of it shows when nothing sets it.
    pub rest: f32,
}

/// How one mesh hangs on the bones.
#[derive(Clone, Debug, PartialEq)]
pub struct Skin {
    pub name: String,
    /// Indices into [`Rig::bones`].
    pub bones: Vec<u16>,
    /// For each of them, the way from the mesh to the bone when the two were tied together.
    pub binds: Vec<Affine3A>,
    /// The way from the model to the space of the mesh.
    pub to_mesh: Affine3A,
    /// For the mesh as it was imported. A mesh whose points were edited has its own.
    pub ties: Ties,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Property {
    Translation,
    Rotation,
    Scale,
    /// How much of a shape shows, usually from 0 to 1.
    Weight,
    // Settings of the lights and cameras that hang on the bone, as in their components.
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

impl Property {
    /// In the order of their numbers in files.
    const ALL: [Self; 15] = [
        Self::Translation,
        Self::Rotation,
        Self::Scale,
        Self::Weight,
        Self::LightColor,
        Self::LightIntensity,
        Self::LightRange,
        Self::LightAngle,
        Self::LightBlend,
        Self::LightWidth,
        Self::LightHeight,
        Self::CameraAngle,
        Self::CameraHeight,
        Self::CameraNear,
        Self::CameraFar,
    ];

    /// Whether it says where a bone is.
    pub fn is_place(self) -> bool {
        matches!(self, Self::Translation | Self::Rotation | Self::Scale)
    }

    /// Whether it belongs to the light or camera that hangs on a bone.
    pub fn is_setting(self) -> bool {
        !self.is_place() && self != Self::Weight
    }

    /// Numbers of one value.
    pub fn width(self) -> usize {
        match self {
            Self::Rotation => 4,
            Self::Translation | Self::Scale | Self::LightColor => 3,
            _ => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interpolation {
    /// Holds each key until the next.
    Step,
    Linear,
    /// Each key has a tangent before and after its value.
    Cubic,
}

/// Keys for one property of one bone, or for one shape.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    /// Index of the bone, or of the shape for [`Property::Weight`].
    pub bone: u16,
    pub property: Property,
    pub interpolation: Interpolation,
    /// In seconds, growing.
    pub times: Vec<f32>,
    /// All numbers of the keys, one key after the other.
    pub values: Vec<f32>,
}

impl Channel {
    /// Numbers of one value.
    pub fn width(&self) -> usize {
        self.property.width()
    }
    /// Numbers of one key.
    pub fn stride(&self) -> usize {
        self.width() * if self.interpolation == Interpolation::Cubic { 3 } else { 1 }
    }

    /// The value at a moment, in the first [`Self::width`] numbers. Before the first and after
    /// the last key it stays what it is there.
    pub fn value(&self, time: f32) -> [f32; 4] {
        let (width, stride) = (self.width(), self.stride());
        let is_cubic = self.interpolation == Interpolation::Cubic;
        // Part 0 of a cubic key is the tangent before it, part 1 the value and part 2 the one
        // after.
        let part = |key: usize, part: usize| {
            let mut out = [0.0; 4];
            let start = key * stride + part * width;
            out[..width].copy_from_slice(&self.values[start..start + width]);
            out
        };
        let at = |key| part(key, usize::from(is_cubic));
        let next = self.times.partition_point(|&t| t <= time);
        if next == 0 {
            return at(0);
        }
        if next == self.times.len() {
            return at(next - 1);
        }
        let last = next - 1;
        let length = self.times[next] - self.times[last];
        let t = (time - self.times[last]) / length;
        let (a, b) = (at(last), at(next));
        match self.interpolation {
            Interpolation::Step => a,
            Interpolation::Linear if self.property == Property::Rotation => {
                Quat::from_array(a).normalize().slerp(Quat::from_array(b).normalize(), t).to_array()
            }
            Interpolation::Linear => std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t),
            Interpolation::Cubic => {
                let (leave, arrive) = (part(last, 2), part(next, 0));
                let (t2, t3) = (t * t, t * t * t);
                std::array::from_fn(|i| {
                    (2.0 * t3 - 3.0 * t2 + 1.0) * a[i]
                        + (t3 - 2.0 * t2 + t) * length * leave[i]
                        + (3.0 * t2 - 2.0 * t3) * b[i]
                        + (t3 - t2) * length * arrive[i]
                })
            }
        }
    }

    /// Writes the value at a moment into the pose of the bone that this moves.
    pub fn apply(&self, time: f32, pose: &mut BonePose) {
        let v = self.value(time);
        match self.property {
            Property::Translation => pose.translation = Vec3::from_slice(&v[..3]),
            Property::Scale => pose.scale = Vec3::from_slice(&v[..3]),
            Property::Rotation => {
                let rotation = Quat::from_array(v);
                // Splines can go through zero, which is no rotation.
                if rotation.length_squared() > 1e-12 {
                    pose.rotation = rotation.normalize();
                }
            }
            // Shapes, lights and cameras are no bones.
            _ => {}
        }
    }
}

/// One movement, such as walking.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub name: String,
    channels: Vec<Channel>,
    seconds: f32,
}

impl Clip {
    pub fn new(name: impl Into<String>, channels: Vec<Channel>) -> Self {
        let seconds = channels.iter().filter_map(|c| c.times.last()).fold(0.0, |a, &b| b.max(a));
        Self { name: name.into(), channels, seconds }
    }
    pub fn channels(&self) -> &[Channel] {
        &self.channels
    }
    pub fn seconds(&self) -> f32 {
        self.seconds
    }
}

/// Everything about the movement of one model. Serialized as base64.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rig {
    /// Parents come before their children.
    pub bones: Vec<Bone>,
    pub morphs: Vec<Morph>,
    pub skins: Vec<Skin>,
    pub clips: Vec<Clip>,
}

const MAGIC: u32 = u32::from_le_bytes(*b"ARIG");
/// Version 1 had no shapes, version 2 no settings of lights and cameras, and version 3 no points
/// that more than four bones move. Rigs are written as the oldest version from 2 on that holds
/// them, so that older builds can read them.
const VERSION: u32 = 4;
const NO_PARENT: u32 = u32::MAX;

fn text(encoder: &mut Encoder, text: &str) {
    encoder.list(text.as_bytes());
}

fn read_text(decoder: &mut Decoder<'_>) -> Result<String, Damaged> {
    String::from_utf8(decoder.list()?).map_err(|_| Damaged)
}

fn read_affines(decoder: &mut Decoder<'_>) -> Result<Vec<Affine3A>, Damaged> {
    let numbers = decoder.list::<f32>()?;
    let (all, rest) = numbers.as_chunks::<12>();
    if rest.is_empty() {
        Ok(all.iter().map(Affine3A::from_cols_array).collect())
    } else {
        Err(Damaged)
    }
}

impl Rig {
    pub const MAX_BONES: usize = 4096;
    pub const MAX_MORPHS: usize = 4096;

    /// Where the bones are in the model when no clip moves them.
    pub fn rest_places(&self) -> Vec<Affine3A> {
        let mut places: Vec<Affine3A> = Vec::with_capacity(self.bones.len());
        for bone in &self.bones {
            let parent = bone.parent.map_or(Affine3A::IDENTITY, |p| places[usize::from(p)]);
            places.push(parent * bone.rest.affine());
        }
        places
    }

    pub fn clip_named(&self, name: &str) -> Option<u32> {
        self.clips.iter().position(|c| c.name == name).map(|i| i as u32)
    }

    /// The first bone with this name.
    pub fn bone_named(&self, name: &str) -> Option<u16> {
        self.bones.iter().position(|b| b.name == name).map(|i| i as u16)
    }

    /// Whether `bone` is `ancestor` or below it.
    pub fn is_below(&self, bone: u16, ancestor: u16) -> bool {
        let up = |&b: &u16| self.bones.get(usize::from(b))?.parent;
        std::iter::successors(Some(bone), up).any(|b| b == ancestor)
    }

    /// Whether any clip changes lights or cameras.
    pub fn has_settings(&self) -> bool {
        self.clips.iter().flat_map(|c| &c.channels).any(|c| c.property.is_setting())
    }

    /// Whether more than four bones move some point of a skin.
    pub fn is_wide(&self) -> bool {
        self.skins.iter().any(|s| s.ties.is_wide())
    }

    /// Approximate memory in use.
    pub fn heap_bytes(&self) -> usize {
        let skins = self.skins.iter().map(|s| s.ties.heap_bytes() + size_of_val(&*s.binds));
        let channels = self.clips.iter().flat_map(|c| &c.channels);
        size_of_val(&*self.bones)
            + skins.sum::<usize>()
            + channels.map(|c| 4 * (c.times.len() + c.values.len())).sum::<usize>()
    }

    /// Everything that playing relies on.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.bones.is_empty() || self.bones.len() > Self::MAX_BONES {
            return Err("a rig needs from 1 to 4096 bones");
        }
        for (i, Bone { parent, rest, .. }) in self.bones.iter().enumerate() {
            if parent.is_some_and(|p| usize::from(p) >= i) {
                return Err("bones have to come after their parents");
            }
            if !(rest.translation.is_finite()
                && rest.scale.is_finite()
                && rest.rotation.is_normalized())
            {
                return Err("bones need finite places and unit rotations");
            }
        }
        if self.morphs.len() > Self::MAX_MORPHS || self.morphs.iter().any(|m| !m.rest.is_finite()) {
            return Err("a rig can have 4096 shapes, whose weights have to be finite");
        }
        for skin in &self.skins {
            if skin.bones.is_empty() || skin.bones.len() != skin.binds.len() {
                return Err("a skin needs one bind for each of its bones");
            }
            // Without weights, only the mesh knows how many points there are.
            let points =
                if skin.ties.weights.is_empty() { usize::MAX } else { skin.ties.weights.len() };
            if skin.bones.iter().any(|&b| usize::from(b) >= self.bones.len())
                || !skin.ties.fits(points, skin.bones.len(), self.morphs.len())
            {
                return Err("a skin has weights or shapes that do not fit the rig");
            }
            if !skin.to_mesh.is_finite() || skin.binds.iter().any(|b| !b.is_finite()) {
                return Err("a skin has numbers that are not finite");
            }
        }
        for channel in self.clips.iter().flat_map(|c| &c.channels) {
            let is_weight = channel.property == Property::Weight;
            let targets = if is_weight { self.morphs.len() } else { self.bones.len() };
            if usize::from(channel.bone) >= targets {
                return Err("a clip moves a bone or shape that does not exist");
            }
            if channel.times.is_empty()
                || channel.values.len() != channel.times.len() * channel.stride()
            {
                return Err("a clip has keys without values");
            }
            let grows = channel.times.windows(2).all(|t| t[0] < t[1]);
            if !(grows && channel.times[0] >= 0.0)
                || channel.times.iter().chain(&channel.values).any(|v| !v.is_finite())
            {
                return Err("a clip has keys that are out of order or not finite");
            }
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut e = Encoder::default();
        let version = match (self.is_wide(), self.has_settings()) {
            (true, _) => VERSION,
            (false, true) => 3,
            (false, false) => 2,
        };
        e.number(MAGIC).number(version);
        e.number(self.bones.len() as u32);
        for Bone { name, parent, rest } in &self.bones {
            text(&mut e, name);
            e.number(parent.map_or(NO_PARENT, u32::from));
            let mut numbers = [0.0; 10];
            numbers[..3].copy_from_slice(&rest.translation.to_array());
            numbers[3..7].copy_from_slice(&rest.rotation.to_array());
            numbers[7..].copy_from_slice(&rest.scale.to_array());
            e.list(&numbers);
        }
        e.number(self.morphs.len() as u32);
        for Morph { name, rest } in &self.morphs {
            text(&mut e, name);
            e.list(&[*rest]);
        }
        e.number(self.skins.len() as u32);
        for skin in &self.skins {
            text(&mut e, &skin.name);
            e.list(&skin.bones);
            let binds: Vec<f32> = skin.binds.iter().flat_map(Affine3A::to_cols_array).collect();
            e.list(&binds).list(&skin.to_mesh.to_cols_array());
            skin.ties.encode(&mut e, version >= 4);
        }
        e.number(self.clips.len() as u32);
        for clip in &self.clips {
            text(&mut e, &clip.name);
            e.number(clip.channels.len() as u32);
            for c in &clip.channels {
                e.number(c.bone.into()).number(c.property as u32).number(c.interpolation as u32);
                e.list(&c.times).list(&c.values);
            }
        }
        e.finish()
    }

    /// Reads and checks a rig.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Damaged> {
        let mut d = Decoder::new(bytes);
        let (magic, version) = (d.number()?, d.number()?);
        if magic != MAGIC || !(1..=VERSION).contains(&version) {
            return Err(Damaged);
        }
        let mut rig = Self::default();
        // Lists grow as they are read, so a wrong count cannot ask for much memory.
        for _ in 0..d.number()? {
            let name = read_text(&mut d)?;
            let parent = match d.number()? {
                NO_PARENT => None,
                parent => Some(u16::try_from(parent).map_err(|_| Damaged)?),
            };
            let n: [f32; 10] = d.list()?.try_into().map_err(|_| Damaged)?;
            let rest = BonePose {
                translation: Vec3::from_slice(&n[..3]),
                rotation: Quat::from_slice(&n[3..7]),
                scale: Vec3::from_slice(&n[7..]),
            };
            rig.bones.push(Bone { name, parent, rest });
        }
        let morphs = if version >= 2 { d.number()? } else { 0 };
        for _ in 0..morphs {
            let name = read_text(&mut d)?;
            let [rest] = d.list()?.try_into().map_err(|_| Damaged)?;
            rig.morphs.push(Morph { name, rest });
        }
        for _ in 0..d.number()? {
            let (name, bones) = (read_text(&mut d)?, d.list()?);
            let binds = read_affines(&mut d)?;
            let [to_mesh] = read_affines(&mut d)?.try_into().map_err(|_| Damaged)?;
            let ties = if version >= 2 {
                Ties::decode(&mut d, version >= 4)?
            } else {
                Ties { weights: few_weights(&mut d)?, shifts: Vec::new() }
            };
            rig.skins.push(Skin { name, bones, binds, to_mesh, ties });
        }
        for _ in 0..d.number()? {
            let name = read_text(&mut d)?;
            let mut channels = Vec::new();
            for _ in 0..d.number()? {
                let bone = u16::try_from(d.number()?).map_err(|_| Damaged)?;
                let known = match version {
                    1 => 3,
                    2 => 4,
                    _ => Property::ALL.len(),
                };
                let number = d.number()? as usize;
                let property = *Property::ALL[..known].get(number).ok_or(Damaged)?;
                let interpolation = match d.number()? {
                    0 => Interpolation::Step,
                    1 => Interpolation::Linear,
                    2 => Interpolation::Cubic,
                    _ => return Err(Damaged),
                };
                let (times, values) = (d.list()?, d.list()?);
                channels.push(Channel { bone, property, interpolation, times, values });
            }
            rig.clips.push(Clip::new(name, channels));
        }
        d.finish()?;
        rig.validate().map_err(|_| Damaged)?;
        Ok(rig)
    }
}

impl Serialize for Rig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(self.to_bytes()))
    }
}

impl<'de> Deserialize<'de> for Rig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let bytes = STANDARD.decode(text).map_err(serde::de::Error::custom)?;
        Self::from_bytes(&bytes).map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for Rig {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Rig".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "Bones, skins and clips in base64, as made by importing a .glb file"
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig() -> Rig {
        let bone = |name: &str, parent, y| Bone {
            name: name.into(),
            parent,
            rest: BonePose { translation: Vec3::Y * y, ..BonePose::IDENTITY },
        };
        let skin = Skin {
            name: "Body".into(),
            bones: vec![0, 1],
            binds: vec![Affine3A::IDENTITY, Affine3A::from_translation(-Vec3::Y)],
            to_mesh: Affine3A::from_scale(Vec3::splat(2.0)),
            ties: Ties {
                weights: vec![PointWeights::new(&mut [(0, 1.0), (1, 3.0)]); 3],
                shifts: vec![Shift { morph: 0, points: vec![0, 2], by: vec![Vec3::X, Vec3::Y] }],
            },
        };
        let smile = Channel {
            bone: 0,
            property: Property::Weight,
            interpolation: Interpolation::Linear,
            times: vec![0.0, 1.0],
            values: vec![0.0, 1.0],
        };
        let channel = Channel {
            bone: 1,
            property: Property::Rotation,
            interpolation: Interpolation::Linear,
            times: vec![0.0, 1.5],
            values: [Quat::IDENTITY, Quat::from_rotation_z(1.0)].map(|q| q.to_array()).concat(),
        };
        Rig {
            bones: vec![bone("Hip", None, 1.0), bone("Knee", Some(0), 2.0)],
            morphs: vec![Morph { name: "Smile".into(), rest: 0.25 }],
            skins: vec![skin],
            clips: vec![Clip::new("Bend", vec![channel, smile])],
        }
    }

    #[test]
    fn rigs_survive_storage() {
        let rig = rig();
        assert_eq!(Rig::from_bytes(&rig.to_bytes()), Ok(rig.clone()));
        let json = serde_json::to_string(&rig).unwrap();
        assert_eq!(serde_json::from_str::<Rig>(&json).unwrap(), rig);
        assert_eq!(rig.clips[0].seconds(), 1.5);
        assert_eq!(rig.rest_places()[1].translation, glam::Vec3A::Y * 3.0);
    }

    #[test]
    fn keyed_settings_need_a_newer_version() {
        let mut rig = rig();
        assert_eq!(rig.to_bytes()[4], 2, "older builds can read it");
        let all = Property::ALL.into_iter().filter(|p| p.is_setting()).map(|property| Channel {
            bone: 1,
            property,
            interpolation: Interpolation::Cubic,
            times: vec![0.5],
            values: vec![0.25; 3 * property.width()],
        });
        rig.clips.push(Clip::new("Flicker", all.collect()));
        let mut bytes = rig.to_bytes();
        assert_eq!(bytes[4], 3);
        assert_eq!(Rig::from_bytes(&bytes), Ok(rig.clone()));
        for (i, property) in Property::ALL.into_iter().enumerate() {
            assert_eq!(property as usize, i);
        }
        // Nothing that version 2 did not have can hide in it.
        bytes[4] = 2;
        assert_eq!(Rig::from_bytes(&bytes), Err(Damaged));
    }

    /// What version 1 wrote for a rig without shapes.
    fn old_bytes(rig: &Rig) -> Vec<u8> {
        let mut e = Encoder::default();
        e.number(MAGIC).number(1).number(1);
        text(&mut e, "Hip");
        e.number(NO_PARENT).list(&[0.0f32, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
        e.number(1);
        text(&mut e, "Body");
        let place = Affine3A::IDENTITY.to_cols_array();
        e.list(&[0u16]).list(&place).list(&place);
        e.list(&rig.skins[0].ties.weights.iter().map(FewWeights::from).collect::<Vec<_>>());
        e.number(1);
        text(&mut e, "Rise");
        e.number(1).number(0).number(0).number(1).list(&[0.0f32]).list(&[1.0f32, 2.0, 3.0]);
        e.finish()
    }

    #[test]
    fn rigs_of_version_1_are_read() {
        let mut rig = rig();
        rig.skins[0].ties.weights = vec![PointWeights::FIRST; 2];
        let old = Rig::from_bytes(&old_bytes(&rig)).unwrap();
        assert_eq!((old.bones.len(), old.morphs.len()), (1, 0));
        assert_eq!(
            old.skins[0].ties,
            Ties { weights: vec![PointWeights::FIRST; 2], shifts: vec![] }
        );
        assert_eq!(old.clips[0].channels()[0].value(0.0)[..3], [1.0, 2.0, 3.0]);
        assert_eq!(Rig::from_bytes(&old.to_bytes()), Ok(old));
    }

    #[test]
    fn damaged_rigs_are_refused() {
        let bytes = rig().to_bytes();
        for length in 0..bytes.len() {
            assert!(Rig::from_bytes(&bytes[..length]).is_err(), "{length}");
        }
        // Whatever still reads has to be safe to play.
        for i in 0..bytes.len() {
            for bit in [0x01, 0x80, 0xff] {
                let mut wrong = bytes.clone();
                wrong[i] ^= bit;
                if let Ok(rig) = Rig::from_bytes(&wrong) {
                    rig.validate().unwrap();
                }
            }
        }
        let refuse = |change: fn(&mut Rig)| {
            let mut wrong = rig();
            change(&mut wrong);
            assert!(wrong.validate().is_err() && Rig::from_bytes(&wrong.to_bytes()).is_err());
        };
        refuse(|r| r.bones.clear());
        refuse(|r| r.bones[0].parent = Some(0));
        refuse(|r| r.bones[0].rest.rotation = Quat::from_array([0.0; 4]));
        refuse(|r| r.skins[0].bones[1] = 2);
        refuse(|r| r.skins[0].binds.truncate(1));
        refuse(|r| r.skins[0].ties.weights[0].bones[1] = 2);
        refuse(|r| r.skins[0].ties.weights[0].weights = [0; 8]);
        refuse(|r| r.skins[0].ties.shifts[0].morph = 1);
        refuse(|r| r.skins[0].ties.shifts[0].points[1] = 3);
        refuse(|r| r.skins[0].ties.shifts[0].points[1] = 0);
        refuse(|r| r.skins[0].ties.shifts[0].by.truncate(1));
        refuse(|r| r.skins[0].ties.shifts[0].by[0].y = f32::INFINITY);
        refuse(|r| r.morphs.clear());
        refuse(|r| r.morphs[0].rest = f32::NAN);
        refuse(|r| r.clips[0].channels[0].bone = 9);
        refuse(|r| r.clips[0].channels[0].times[1] = 0.0);
        refuse(|r| r.clips[0].channels[0].values[2] = f32::NAN);
        refuse(|r| r.clips[0].channels[0].interpolation = Interpolation::Cubic);
    }

    /// Only rigs that need it are refused by older builds.
    #[test]
    fn eight_bones_for_a_point_take_a_new_version() {
        let mut rig = rig();
        let version = |rig: &Rig| rig.to_bytes()[4];
        let before = rig.to_bytes();
        assert!(version(&rig) < 4);
        rig.skins[0].ties.weights[1] =
            PointWeights::new(&mut [0, 1, 0, 1, 0, 1].map(|bone| (bone, 1.0)));
        assert_eq!((version(&rig), rig.skins[0].ties.weights[1].count()), (4, 6));
        let bytes = rig.to_bytes();
        assert_eq!(Rig::from_bytes(&bytes).unwrap(), rig);
        assert_eq!(bytes.len(), before.len() + 16 * rig.skins[0].ties.weights.len());
        for end in 0..bytes.len() {
            assert!(Rig::from_bytes(&bytes[..end]).is_err());
        }
    }

    #[test]
    fn the_strongest_weights_are_kept() {
        let mut many = [(7, 0.1), (1, 0.2), (2, 0.3), (3, 0.0), (4, 0.25), (5, 0.15)];
        let all = PointWeights::new(&mut many);
        assert_eq!((all.bones, all.count()), ([2, 4, 1, 5, 7, 0, 0, 0], 5));
        assert_eq!(PointWeights::width(&[PointWeights::FIRST, all]), 8);
        let w = PointWeights::strongest(&mut many, 4);
        assert_eq!((w.bones, w.count()), ([2, 4, 1, 5, 0, 0, 0, 0], 4));
        assert_eq!(PointWeights::width(&[w]), 4);
        assert_eq!(w.weights.iter().map(|&w| u32::from(w)).sum::<u32>(), 65535);
        assert!((f32::from(w.weights[0]) / 65535.0 - 0.3 / 0.9).abs() < 1e-4);
        for mut none in [vec![], vec![(3, 0.0)], vec![(3, f32::NAN)], vec![(3, -1.0)]] {
            let w = PointWeights::new(&mut none);
            assert_eq!((w.bones, w.weights), ([0; 8], [65535, 0, 0, 0, 0, 0, 0, 0]));
        }
    }
}
