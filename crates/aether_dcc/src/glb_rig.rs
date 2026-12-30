//! Reads skins and animations of `.glb` files. The readers of the `gltf` crate panic if a file
//! is wrong in certain ways, so numbers are read here, with checks.

use aether_asset::rig::*;
use glam::{Affine3A, Mat4, Quat, Vec3};
use gltf::accessor::{DataType, Dimensions};
use gltf::buffer::View;

use crate::glb::GlbError;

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

    /// What moves each vertex of a primitive.
    pub fn weights(
        &mut self,
        primitive: &gltf::Primitive<'_>,
        joints: usize,
    ) -> Result<Vec<PointWeights>, GlbError> {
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
        let mut out = Vec::with_capacity(count);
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
            out.push(PointWeights::new(&mut influences));
        }
        Ok(out)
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
            let sampler = channel.sampler();
            let interpolation = match sampler.interpolation() {
                gltf::animation::Interpolation::Step => Interpolation::Step,
                gltf::animation::Interpolation::Linear => Interpolation::Linear,
                gltf::animation::Interpolation::CubicSpline => Interpolation::Cubic,
            };
            let all_times = self.read(&sampler.input(), Dimensions::Scalar, false)?;
            let all_values = self.read(&sampler.output(), shape, true)?;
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
                if !out.times.is_empty() {
                    channels.push(out);
                }
            }
        }
        Ok(channels)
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
}

impl Skeleton {
    /// `None` if nothing visible moves.
    pub fn read(
        gltf: &gltf::Gltf,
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
        let mut moves: Vec<bool> = Vec::with_capacity(nodes.len());
        for Visited { node, parent } in nodes {
            moves.push(named[node.index()] || parent.is_some_and(|p| moves[p]));
        }
        let has_shapes =
            |node: &gltf::Node<'_>| node.mesh().is_some_and(|mesh| shape_count(&mesh) > 0);
        let is_shown = |(v, moves): (&Visited<'_>, &bool)| {
            v.node.mesh().is_some() && (*moves || v.node.skin().is_some() || has_shapes(&v.node))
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
        for animation in gltf.animations() {
            let channels = numbers.clip(&animation, |node| bones[node], shapes_of)?;
            // Clips of things that do not exist here would do nothing.
            if !channels.is_empty() {
                rig.clips.push(Clip::new(clip_name(&rig.clips, animation.name()), channels));
            }
        }
        let places = rig.rest_places();
        Ok(Some(Self { rig, moves, bones, shapes: first_shapes, places }))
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
            kept[i] |= !self.moves[i] && !is_only_mesh && (!is_bone || has_mesh);
            if let (true, Some(parent)) = (kept[i], parent) {
                kept[*parent] = true;
            }
        }
        kept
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
