//! Reads skins and animations of `.glb` files. The readers of the `gltf` crate panic if a file
//! is wrong in certain ways, so numbers are read here, with checks.

use std::borrow::Cow;

use aether_asset::rig::*;
use glam::{Affine3A, Mat4, Quat, Vec3};
use gltf::accessor::{DataType, Dimensions};
use gltf::buffer::View;

use crate::glb::{GlbError, LIGHTS, LUMENS_PER_WATT, light_number};
use crate::glb_motion::{POINTER, together};

/// Largest amount of keys, weights and matrices in a file, in numbers. Many accessors can share
/// the same bytes, so the size of the file is no limit.
const MAX_NUMBERS: usize = 1 << 26;

fn broken() -> GlbError {
    GlbError::Unsupported("the file has animation data that is damaged")
}

pub(crate) struct Numbers<'a> {
    blob: &'a [u8],
    left: usize,
}

/// `count` elements of `width` components, or `None` if they do not lie in the view.
fn elements(
    blob: &[u8],
    view: &View<'_>,
    offset: usize,
    kind: DataType,
    [count, width]: [usize; 2],
    normalize: bool,
) -> Option<Vec<f32>> {
    let size = kind.size() * width;
    let stride = view.stride().unwrap_or(size);
    let bytes = blob.get(view.offset()..view.offset().checked_add(view.length())?)?;
    let bytes = bytes.get(offset..)?;
    if count == 0
        || stride < size
        || (count - 1).checked_mul(stride)?.checked_add(size)? > bytes.len()
    {
        return None;
    }
    let read = |b: &[u8]| {
        // The smallest signed value has no positive counterpart, hence `max`.
        let (value, most) = match kind {
            DataType::I8 => (f32::from(b[0] as i8), 127.0),
            DataType::U8 => (f32::from(b[0]), 255.0),
            DataType::I16 => (f32::from(i16::from_le_bytes([b[0], b[1]])), 32767.0),
            DataType::U16 => (f32::from(u16::from_le_bytes([b[0], b[1]])), 65535.0),
            DataType::U32 => return u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
            DataType::F32 => return f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        };
        if normalize { (value / most).max(-1.0) } else { value }
    };
    let mut out = Vec::with_capacity(count * width);
    for element in 0..count {
        let element = &bytes[element * stride..][..size];
        out.extend(element.chunks_exact(kind.size()).map(read));
    }
    Some(out)
}

impl<'a> Numbers<'a> {
    pub fn new(blob: Option<&'a [u8]>) -> Self {
        Self { blob: blob.unwrap_or_default(), left: MAX_NUMBERS }
    }

    fn read(
        &mut self,
        accessor: &gltf::Accessor<'_>,
        shape: Dimensions,
        normalize: bool,
    ) -> Result<Vec<f32>, GlbError> {
        let (count, width) = (accessor.count(), shape.multiplicity());
        let total = count.checked_mul(width).ok_or_else(broken)?;
        self.left = self
            .left
            .checked_sub(total)
            .ok_or(GlbError::Unsupported("the file has too much animation data"))?;
        if accessor.dimensions() != shape || count == 0 {
            return Err(broken());
        }
        let (kind, blob) = (accessor.data_type(), self.blob);
        let mut out = match accessor.view() {
            Some(view) => elements(blob, &view, accessor.offset(), kind, [count, width], normalize)
                .ok_or_else(broken)?,
            None => vec![0.0; total],
        };
        if let Some(sparse) = accessor.sparse() {
            use gltf::accessor::sparse::IndexType;
            let (indices, values) = (sparse.indices(), sparse.values());
            let index_kind = match indices.index_type() {
                IndexType::U8 => DataType::U8,
                IndexType::U16 => DataType::U16,
                IndexType::U32 => DataType::U32,
            };
            let changed = sparse.count();
            if changed > count {
                return Err(broken());
            }
            let places =
                elements(blob, &indices.view(), indices.offset(), index_kind, [changed, 1], false)
                    .ok_or_else(broken)?;
            let values =
                elements(blob, &values.view(), values.offset(), kind, [changed, width], normalize)
                    .ok_or_else(broken)?;
            for (&place, value) in places.iter().zip(values.chunks_exact(width)) {
                let start = place as usize * width;
                out.get_mut(start..start + width).ok_or_else(broken)?.copy_from_slice(value);
            }
        }
        if out.iter().all(|v| v.is_finite()) { Ok(out) } else { Err(broken()) }
    }

    /// What moves each vertex of a primitive, and how many vertices have more bones than can be
    /// kept.
    pub fn weights(
        &mut self,
        primitive: &gltf::Primitive<'_>,
        joints: usize,
    ) -> Result<(Vec<PointWeights>, usize), GlbError> {
        use gltf::Semantic::{Joints, Weights};
        let mut sets = Vec::new();
        while let (Some(bones), Some(weights)) =
            (primitive.get(&Joints(sets.len() as u32)), primitive.get(&Weights(sets.len() as u32)))
        {
            let bones = self.read(&bones, Dimensions::Vec4, false)?;
            let weights = self.read(&weights, Dimensions::Vec4, true)?;
            if bones.len() != weights.len() {
                return Err(broken());
            }
            sets.push((bones, weights));
        }
        let count = sets.iter().map(|(bones, _)| bones.len() / 4).min().unwrap_or(0);
        let mut influences = Vec::new();
        let (mut out, mut cut) = (Vec::with_capacity(count), 0);
        for vertex in 0..count {
            influences.clear();
            for (bones, weights) in &sets {
                for i in 4 * vertex..4 * vertex + 4 {
                    if weights[i] > 0.0 {
                        if bones[i] as usize >= joints {
                            return Err(broken());
                        }
                        influences.push((bones[i] as u16, weights[i]));
                    }
                }
            }
            cut += usize::from(influences.len() > PointWeights::MOST);
            out.push(PointWeights::new(&mut influences));
        }
        Ok((out, cut))
    }

    /// How far each shape moves each vertex of a primitive. Shapes that move none are empty.
    pub fn shifts(
        &mut self,
        primitive: &gltf::Primitive<'_>,
        vertices: usize,
    ) -> Result<Vec<Vec<Vec3>>, GlbError> {
        let mut out = Vec::new();
        for target in primitive.morph_targets() {
            let Some(accessor) = target.positions() else {
                out.push(Vec::new());
                continue;
            };
            let numbers = self.read(&accessor, Dimensions::Vec3, true)?;
            if numbers.len() != vertices * 3 {
                return Err(broken());
            }
            out.push(numbers.as_chunks::<3>().0.iter().copied().map(Vec3::from).collect());
        }
        Ok(out)
    }

    /// `shapes_of` gives the first shape of a node and how many it has.
    fn clip(
        &mut self,
        animation: &gltf::Animation<'_>,
        bone_of: impl Fn(usize) -> Option<u16>,
        shapes_of: impl Fn(usize) -> Option<(u16, usize)>,
    ) -> Result<Vec<Channel>, GlbError> {
        let mut channels = Vec::new();
        for channel in animation.channels() {
            let (property, shape) = match channel.target().property() {
                gltf::animation::Property::Translation => (Property::Translation, Dimensions::Vec3),
                gltf::animation::Property::Rotation => (Property::Rotation, Dimensions::Vec4),
                gltf::animation::Property::Scale => (Property::Scale, Dimensions::Vec3),
                gltf::animation::Property::MorphTargetWeights => {
                    (Property::Weight, Dimensions::Scalar)
                }
            };
            let node = channel.target().node().index();
            // A clip moves all shapes of a node at once.
            let targets = if property == Property::Weight {
                shapes_of(node)
            } else {
                bone_of(node).map(|bone| (bone, 1))
            };
            let Some((first, count)) = targets.filter(|(_, count)| *count > 0) else { continue };
            let all = self.track(&channel.sampler(), shape, first, property, count)?;
            channels.extend(all.into_iter().filter(|c| !c.times.is_empty()));
        }
        Ok(channels)
    }

    /// The keys of a sampler for `count` targets from `first` on.
    fn track(
        &mut self,
        sampler: &gltf::animation::Sampler<'_>,
        shape: Dimensions,
        first: u16,
        property: Property,
        count: usize,
    ) -> Result<Vec<Channel>, GlbError> {
        let interpolation = match sampler.interpolation() {
            gltf::animation::Interpolation::Step => Interpolation::Step,
            gltf::animation::Interpolation::Linear => Interpolation::Linear,
            gltf::animation::Interpolation::CubicSpline => Interpolation::Cubic,
        };
        let all_times = self.read(&sampler.input(), Dimensions::Scalar, false)?;
        let all_values = self.read(&sampler.output(), shape, true)?;
        let mut channels = Vec::with_capacity(count);
        for i in 0..count {
            let bone = first + i as u16;
            let (times, values) = (Vec::new(), Vec::new());
            let mut out = Channel { bone, property, interpolation, times, values };
            let stride = out.stride();
            if all_values.len() != all_times.len() * stride * count {
                return Err(broken());
            }
            // Some exporters write the same moment twice; the first one counts.
            for (&time, key) in all_times.iter().zip(all_values.chunks_exact(stride * count)) {
                if time >= 0.0 && out.times.last().is_none_or(|&last| time > last) {
                    out.times.push(time);
                    if count == 1 {
                        out.values.extend(key);
                    } else {
                        // All tangents before, then all values, then all tangents after.
                        out.values.extend(key.iter().skip(i).step_by(count));
                    }
                }
            }
            channels.push(out);
        }
        Ok(channels)
    }
}

/// What a pointer of `KHR_animation_pointer` means. Lights and cameras by their number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meant {
    Light(usize, LightValue),
    Camera(usize, Property),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LightValue {
    Color,
    Intensity,
    Range,
    Inner,
    Outer,
}

struct Pointer {
    animation: usize,
    sampler: usize,
    meant: Meant,
}

/// Keys that change something else than nodes. The `gltf` crate does not know them and would
/// refuse the whole file.
#[derive(Default)]
pub(crate) struct Pointers {
    known: Vec<Pointer>,
    /// How many mean something that Aether has no keys for.
    unknown: usize,
}

fn meant_by(pointer: &str) -> Option<Meant> {
    let mut parts = pointer.strip_prefix('/')?.split('/');
    let mut next = || parts.next();
    let meant = match next()? {
        "cameras" => {
            let number = next()?.parse().ok()?;
            let property = match (next()?, next()?) {
                ("perspective", "yfov") => Property::CameraAngle,
                ("orthographic", "ymag") => Property::CameraHeight,
                (_, "znear") => Property::CameraNear,
                (_, "zfar") => Property::CameraFar,
                _ => return None,
            };
            Meant::Camera(number, property)
        }
        "extensions" if next()? == LIGHTS && next()? == "lights" => {
            let number = next()?.parse().ok()?;
            let value = match next()? {
                "color" => LightValue::Color,
                "intensity" => LightValue::Intensity,
                "range" => LightValue::Range,
                "spot" => match next()? {
                    "innerConeAngle" => LightValue::Inner,
                    "outerConeAngle" => LightValue::Outer,
                    _ => return None,
                },
                _ => return None,
            };
            Meant::Light(number, value)
        }
        _ => return None,
    };
    next().is_none().then_some(meant)
}

impl Pointers {
    /// Takes them out of a file, if there are any.
    pub fn take(data: &[u8]) -> (Cow<'_, [u8]>, Self) {
        Self::try_take(data)
            .map_or_else(|| (Cow::Borrowed(data), Self::default()), |(d, p)| (Cow::Owned(d), p))
    }

    /// `None` if there are none, or if the file is broken, which others will say.
    fn try_take(data: &[u8]) -> Option<(Vec<u8>, Self)> {
        use serde_json::Value;
        let size = u32::from_le_bytes(data.get(12..16)?.try_into().ok()?) as usize;
        if data.get(..4)? != b"glTF" || data.get(16..20)? != b"JSON" {
            return None;
        }
        let (text, others) = data.get(20..)?.split_at_checked(size)?;
        if !text.windows(POINTER.len()).any(|w| w == POINTER.as_bytes()) {
            return None;
        }
        let mut root: Value = serde_json::from_slice(text).ok()?;
        let mut pointers = Self::default();
        let animations = root.get_mut("animations").and_then(Value::as_array_mut);
        for (animation, value) in animations.into_iter().flatten().enumerate() {
            let Some(channels) = value.get_mut("channels").and_then(Value::as_array_mut) else {
                continue;
            };
            channels.retain_mut(|channel| {
                let Some(target) = channel.get_mut("target") else { return true };
                if target.get("path").and_then(Value::as_str) != Some("pointer") {
                    return true;
                }
                let pointer = &target["extensions"][POINTER]["pointer"];
                let pointer = pointer.as_str().unwrap_or_default().to_owned();
                // Another way to say what the format can say by itself.
                if let Some(["", "nodes", node, path]) =
                    pointer.split('/').collect::<Vec<_>>().first_chunk::<4>()
                    && let Ok(node) = node.parse::<u32>()
                    && ["translation", "rotation", "scale", "weights"].contains(path)
                {
                    *target = serde_json::json!({"node": node, "path": path});
                    return true;
                }
                let sampler = channel.get("sampler").and_then(Value::as_u64);
                match (meant_by(&pointer), sampler.and_then(|s| usize::try_from(s).ok())) {
                    (Some(meant), Some(sampler)) => {
                        pointers.known.push(Pointer { animation, sampler, meant });
                    }
                    _ => pointers.unknown += 1,
                }
                false
            });
        }
        for list in ["extensionsUsed", "extensionsRequired"] {
            if let Some(names) = root.get_mut(list).and_then(Value::as_array_mut) {
                names.retain(|n| n.as_str() != Some(POINTER));
            }
        }
        let mut text = serde_json::to_vec(&root).ok()?;
        text.resize(text.len().next_multiple_of(4), b' ');
        let mut out = Vec::with_capacity(20 + text.len() + others.len());
        out.extend(&data[..8]);
        out.extend(u32::try_from(20 + text.len() + others.len()).ok()?.to_le_bytes());
        out.extend(u32::try_from(text.len()).ok()?.to_le_bytes());
        out.extend(b"JSON");
        out.extend(text);
        out.extend(others);
        Some((out, pointers))
    }

    pub fn warnings(&self) -> Vec<String> {
        let text = || {
            format!(
                "{} keyed values are left out: clips can change places, shapes, lights and \
                 cameras, but nothing else",
                self.unknown
            )
        };
        (self.unknown > 0).then(text).into_iter().collect()
    }

    /// The light and camera that a node has, as far as keys change them.
    fn changes(&self, gltf: &gltf::Gltf, node: &gltf::Node<'_>) -> [Option<usize>; 2] {
        let light = light_number(gltf.as_json(), node);
        let camera = node.camera().map(|c| c.index());
        let has = |is_it: &dyn Fn(&Meant) -> bool| self.known.iter().any(|p| is_it(&p.meant));
        [
            light.filter(|n| has(&|m| matches!(m, Meant::Light(i, _) if i == n))),
            camera.filter(|n| has(&|m| matches!(m, Meant::Camera(i, _) if i == n))),
        ]
    }

    /// The keys of a clip for the lights and cameras of nodes, given with their bones.
    fn channels(
        &self,
        gltf: &gltf::Gltf,
        animation: &gltf::Animation<'_>,
        lamps: &[(u16, [Option<usize>; 2])],
        numbers: &mut Numbers<'_>,
    ) -> Result<Vec<Channel>, GlbError> {
        let mut read =
            |meant: Meant, property: Property, factor: f32| -> Result<Option<Channel>, GlbError> {
                let pointer = (self.known.iter())
                    .find(|p| p.animation == animation.index() && p.meant == meant);
                let Some(pointer) = pointer else { return Ok(None) };
                let sampler = animation.samplers().nth(pointer.sampler).ok_or_else(broken)?;
                let shape =
                    if property.width() == 3 { Dimensions::Vec3 } else { Dimensions::Scalar };
                let mut all = numbers.track(&sampler, shape, 0, property, 1)?;
                let mut channel = all.pop().filter(|c| !c.times.is_empty());
                let values = channel.iter_mut().flat_map(|c| &mut c.values);
                values.for_each(|v| *v *= factor);
                Ok(channel)
            };
        let mut out = Vec::new();
        let degrees = 1f32.to_degrees();
        for &(bone, [light, camera]) in lamps {
            let mut own = Vec::new();
            if let Some(number) = light {
                let mut one =
                    |value, property, factor| read(Meant::Light(number, value), property, factor);
                own.extend(one(LightValue::Color, Property::LightColor, 1.0)?);
                let per_lumen = 1.0 / LUMENS_PER_WATT;
                let mut glow = one(LightValue::Intensity, Property::LightIntensity, per_lumen)?;
                if let Some(glow) = &mut glow {
                    calm_blender(gltf.as_json(), number, glow);
                }
                own.extend(glow);
                own.extend(one(LightValue::Range, Property::LightRange, 1.0)?);
                let inner = one(LightValue::Inner, Property::LightBlend, 1.0)?;
                let outer = one(LightValue::Outer, Property::LightBlend, 1.0)?;
                let rest = gltf.as_json().extensions.as_ref();
                let rest = rest.and_then(|e| e.khr_lights_punctual.as_ref()?.lights.get(number));
                let rest = rest.and_then(|l| l.spot.as_ref());
                let rest = rest.map_or([0.0, 0.8], |s| [s.inner_cone_angle, s.outer_cone_angle]);
                let blend = |inner: f32, outer: f32| {
                    let blend = 1.0 - inner / outer.max(1e-4);
                    if blend > 2e-4 { blend.min(1.0) } else { 0.0 }
                };
                // Most only open and close, with an edge that stays as it is.
                let soft = together([inner.as_ref(), outer.as_ref()], rest, blend);
                let usual = blend(rest[0], rest[1]);
                own.extend(soft.filter(|c| c.values.iter().any(|v| (v - usual).abs() > 1e-3)));
                own.extend(outer.map(|mut c| {
                    c.property = Property::LightAngle;
                    c.values.iter_mut().for_each(|v| *v *= 2.0 * degrees);
                    c
                }));
            }
            if let Some(number) = camera {
                for (property, factor) in [
                    (Property::CameraAngle, degrees),
                    (Property::CameraHeight, 2.0),
                    (Property::CameraNear, 1.0),
                    (Property::CameraFar, 1.0),
                ] {
                    own.extend(read(Meant::Camera(number, property), property, factor)?);
                }
            }
            out.extend(own.into_iter().map(|c| Channel { bone, ..c }));
        }
        Ok(out)
    }
}

/// Blender up to at least 5.3 writes the power of a light as `intensity`, divided by the whole
/// sphere, but leaves that division out for its keys. They are then 12.6 times too bright. Keys
/// that fit the light as they are stay.
fn calm_blender(root: &gltf::json::Root, light: usize, keys: &mut Channel) {
    use gltf::json::extensions::scene::khr_lights_punctual::Type;
    use gltf::json::validation::Checked;
    let program = root.asset.generator.as_deref().unwrap_or_default();
    let lights = root.extensions.as_ref().and_then(|e| e.khr_lights_punctual.as_ref());
    let Some(light) = lights.and_then(|l| l.lights.get(light)) else { return };
    let is_sun = matches!(light.type_, Checked::Valid(Type::Directional));
    if is_sun || !program.contains("Khronos glTF Blender I/O") {
        return;
    }
    let sphere = 4.0 * std::f32::consts::PI;
    let usual = light.intensity / LUMENS_PER_WATT * sphere;
    let (low, high) =
        keys.values.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    if (low * 0.999..=high * 1.001).contains(&usual) {
        keys.values.iter_mut().for_each(|v| *v /= sphere);
    }
}

/// A node of the file, in an order where parents come first.
pub(crate) struct Visited<'a> {
    pub node: gltf::Node<'a>,
    pub parent: Option<usize>,
}

pub(crate) fn pose_of(node: &gltf::Node<'_>) -> BonePose {
    let (translation, rotation, scale) = node.transform().decomposed();
    BonePose {
        translation: translation.into(),
        rotation: Quat::from_array(rotation).normalize(),
        scale: scale.into(),
    }
}

/// A name that no other clip has, since scripts choose clips by name.
fn clip_name(clips: &[Clip], name: Option<&str>) -> String {
    let name: String = name.unwrap_or_default().trim().chars().take(120).collect();
    let name = if name.is_empty() { format!("Clip {}", clips.len() + 1) } else { name };
    let names = std::iter::once(name.clone()).chain((2..).map(|i| format!("{name} {i}")));
    names.into_iter().find(|n| clips.iter().all(|c| c.name != *n)).unwrap_or(name)
}

fn shape_count(mesh: &gltf::Mesh<'_>) -> usize {
    mesh.primitives().map(|p| p.morph_targets().len()).max().unwrap_or(0)
}

/// What a node's shapes are called, and how much of each shows at rest.
fn shapes(node: &gltf::Node<'_>, mesh: &gltf::Mesh<'_>) -> Vec<Morph> {
    #[derive(serde::Deserialize)]
    struct Extras {
        #[serde(rename = "targetNames")]
        names: Vec<String>,
    }
    // Not part of the standard, but what most programs write.
    let extras = mesh.extras().as_ref().and_then(|e| serde_json::from_str::<Extras>(e.get()).ok());
    let names = extras.map(|e| e.names).unwrap_or_default();
    let weights = node.weights().or_else(|| mesh.weights()).unwrap_or_default();
    (0..shape_count(mesh))
        .map(|i| {
            let name = names.get(i).map(|n| n.trim()).filter(|n| !n.is_empty());
            let name = name.map_or_else(|| format!("Shape {}", i + 1), str::to_owned);
            let rest = weights.get(i).copied().filter(|w| w.is_finite()).unwrap_or(0.0);
            Morph { name: name.chars().take(128).collect(), rest }
        })
        .collect()
}

/// The nodes that move become bones.
pub(crate) struct Skeleton {
    pub rig: Rig,
    /// Whether each visited node is moved by a clip or a joint, itself or through a parent.
    pub moves: Vec<bool>,
    /// Bone of each node of the file.
    bones: Vec<Option<u16>>,
    /// Number of the first shape of each node that has any.
    shapes: Vec<Option<u16>>,
    places: Vec<Affine3A>,
    /// Whether each node of the file has a light or camera.
    lamps: Vec<bool>,
}

impl Skeleton {
    /// `None` if nothing visible moves.
    pub fn read(
        gltf: &gltf::Gltf,
        pointers: &Pointers,
        nodes: &[Visited<'_>],
        numbers: &mut Numbers<'_>,
    ) -> Result<Option<Self>, GlbError> {
        let count = gltf.nodes().len();
        let mut named = vec![false; count];
        gltf.skins().flat_map(|s| s.joints()).for_each(|n| named[n.index()] = true);
        for channel in gltf.animations().flat_map(|a| a.channels()) {
            let target = channel.target();
            named[target.node().index()] |=
                target.property() != gltf::animation::Property::MorphTargetWeights;
        }
        for node in gltf.nodes() {
            named[node.index()] |= pointers.changes(gltf, &node).iter().any(Option::is_some);
        }
        let mut moves: Vec<bool> = Vec::with_capacity(nodes.len());
        for Visited { node, parent } in nodes {
            moves.push(named[node.index()] || parent.is_some_and(|p| moves[p]));
        }
        let has_shapes =
            |node: &gltf::Node<'_>| node.mesh().is_some_and(|mesh| shape_count(&mesh) > 0);
        let is_lamp =
            |n: gltf::Node<'_>| n.camera().is_some() || light_number(gltf.as_json(), &n).is_some();
        let lamps: Vec<bool> = gltf.nodes().map(is_lamp).collect();
        let is_shown = |(v, moves): (&Visited<'_>, &bool)| {
            v.node.mesh().is_some() && (*moves || v.node.skin().is_some() || has_shapes(&v.node))
                || *moves && lamps[v.node.index()]
        };
        if !nodes.iter().zip(&moves).any(is_shown) {
            return Ok(None);
        }
        // Whatever moving nodes hang on belongs to the skeleton, too.
        let mut needed = moves.clone();
        for (needed, v) in needed.iter_mut().zip(nodes) {
            *needed |= has_shapes(&v.node) && v.node.skin().is_none();
        }
        for i in (0..nodes.len()).rev() {
            if let Some(parent) = nodes[i].parent {
                needed[parent] |= needed[i];
            }
        }
        if needed.iter().filter(|n| **n).count() > Rig::MAX_BONES {
            return Err(GlbError::Unsupported("the file moves too many nodes (at most 4096)"));
        }
        let mut bones = vec![None; count];
        let mut rig = Rig::default();
        for (Visited { node, parent }, _) in nodes.iter().zip(needed).filter(|(_, n)| *n) {
            let parent = parent.and_then(|p| bones[nodes[p].node.index()]);
            bones[node.index()] = Some(rig.bones.len() as u16);
            let name = node.name().unwrap_or("Bone").trim().chars().take(128).collect();
            rig.bones.push(Bone { name, parent, rest: pose_of(node) });
        }
        let mut first_shapes = vec![None; count];
        for Visited { node, .. } in nodes {
            if let Some(mesh) = node.mesh().filter(|_| has_shapes(node)) {
                first_shapes[node.index()] = Some(rig.morphs.len() as u16);
                rig.morphs.extend(shapes(node, &mesh));
                if rig.morphs.len() > Rig::MAX_MORPHS {
                    return Err(GlbError::Unsupported(
                        "the file has too many shapes (at most 4096)",
                    ));
                }
            }
        }
        let shapes_of = |node: usize| {
            let mesh = gltf.nodes().nth(node)?.mesh()?;
            Some((first_shapes[node]?, shape_count(&mesh)))
        };
        let changed: Vec<(u16, [Option<usize>; 2])> = gltf
            .nodes()
            .filter_map(|n| Some((bones[n.index()]?, pointers.changes(gltf, &n))))
            .filter(|(_, changes)| changes.iter().any(Option::is_some))
            .collect();
        for animation in gltf.animations() {
            let mut channels = numbers.clip(&animation, |node| bones[node], shapes_of)?;
            channels.extend(pointers.channels(gltf, &animation, &changed, numbers)?);
            // Clips of things that do not exist here would do nothing.
            if !channels.is_empty() {
                rig.clips.push(Clip::new(clip_name(&rig.clips, animation.name()), channels));
            }
        }
        let places = rig.rest_places();
        Ok(Some(Self { rig, moves, bones, shapes: first_shapes, places, lamps }))
    }

    /// Which visited nodes are still needed as nodes: those that do not move, except for bones
    /// that carry nothing else.
    pub fn kept_nodes(&self, nodes: &[Visited<'_>]) -> Vec<bool> {
        let mut kept = vec![false; nodes.len()];
        for (i, Visited { node, parent }) in nodes.iter().enumerate().rev() {
            let is_bent = self.joints(node).is_some();
            let is_bone = self.bones[node.index()].is_some();
            let has_mesh = node.mesh().is_some() && !is_bent;
            // The place of a mesh that joints bend is not that of its node.
            let is_only_mesh = (is_bent || self.has_shapes(node)) && node.children().len() == 0;
            let is_only_mesh = is_only_mesh && !self.lamps[node.index()];
            kept[i] |= !self.moves[i]
                && !is_only_mesh
                && (!is_bone || has_mesh || self.lamps[node.index()]);
            if let (true, Some(parent)) = (kept[i], parent) {
                kept[*parent] = true;
            }
        }
        kept
    }

    pub fn bone(&self, node: &gltf::Node<'_>) -> Option<u16> {
        self.bones[node.index()]
    }

    pub fn has_shapes(&self, node: &gltf::Node<'_>) -> bool {
        self.shapes[node.index()].is_some()
    }

    /// Number of joints, if the node has a mesh that they bend.
    pub fn joints(&self, node: &gltf::Node<'_>) -> Option<usize> {
        let skin = node.skin()?;
        let count = skin.joints().count();
        let known = skin.joints().all(|j| self.bones[j.index()].is_some());
        (known && count > 0).then_some(count)
    }

    /// Ties a mesh of a node to the bones. The shapes in `ties` are numbered from 0. Returns its number and where the mesh belongs in the
    /// model, so that it looks right while nothing plays.
    pub fn add_skin(
        &mut self,
        node: &gltf::Node<'_>,
        name: &str,
        mut ties: Ties,
        numbers: &mut Numbers<'_>,
    ) -> Result<(u32, BonePose), GlbError> {
        let own = self.bones[node.index()];
        let (bones, binds) = match (self.joints(node), node.skin()) {
            (Some(count), Some(skin)) => {
                let bones: Vec<u16> = skin.joints().filter_map(|j| self.bones[j.index()]).collect();
                let binds = match skin.inverse_bind_matrices() {
                    Some(accessor) => {
                        let all = numbers.read(&accessor, Dimensions::Mat4, false)?;
                        let matrices = all.as_chunks::<16>().0.iter().take(count);
                        matrices.map(|m| Affine3A::from_mat4(Mat4::from_cols_array(m))).collect()
                    }
                    None => vec![Affine3A::IDENTITY; count],
                };
                if binds.len() != bones.len() {
                    return Err(broken());
                }
                (bones, binds)
            }
            _ => (vec![own.ok_or_else(broken)?], vec![Affine3A::IDENTITY]),
        };
        let place = self.places[usize::from(bones[0])] * binds[0];
        let (scale, rotation, translation) = place.to_scale_rotation_translation();
        let mut place = BonePose { translation, rotation, scale };
        let mut to_mesh = place.affine().inverse();
        // A model that grows out of nothing has no place yet.
        if !(rotation.is_normalized()
            && translation.is_finite()
            && scale.is_finite()
            && scale.abs().min_element() > 1e-6
            && to_mesh.is_finite())
        {
            (place, to_mesh) = (BonePose::IDENTITY, Affine3A::IDENTITY);
        }
        let first = self.shapes[node.index()].unwrap_or(0);
        ties.shifts.retain(|s| !s.points.is_empty());
        ties.shifts.iter_mut().for_each(|s| s.morph += first);
        let name = name.to_owned();
        self.rig.skins.push(Skin { name, bones, binds, to_mesh, ties });
        Ok((self.rig.skins.len() as u32 - 1, place))
    }
}

/// Also tells points apart that are at the same place but move differently, such as lips. The
/// last part is a hash of how shapes move them.
pub(crate) type WeldKey = ([u32; 3], PointWeights, u64);

pub(crate) fn weld_key(
    position: Vec3,
    weights: Option<&PointWeights>,
    shifts: impl Iterator<Item = Vec3>,
) -> WeldKey {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    for (i, shift) in shifts.enumerate().filter(|(_, s)| *s != Vec3::ZERO) {
        (i, (shift + Vec3::ZERO).to_array().map(f32::to_bits)).hash(&mut hasher);
    }
    // Adding zero turns -0 into +0, which must weld as well.
    let position = (position + Vec3::ZERO).to_array().map(f32::to_bits);
    (position, weights.copied().unwrap_or_default(), hasher.finish())
}
