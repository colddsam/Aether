//! What all formats are read into and written from: nodes with polygon meshes, materials,
//! skins and clips. Lengths are metres and Y is up once the root nodes are applied.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use aether_asset::rig::*;
use aether_core::interchange::{self, ShownScene};
use aether_core::{
    Camera, EntityId, EntityRecord, Light, MeshSource, Scene, SplatCloud, Transform,
};
use aether_dcc::glb::{GlbFile, GlbImage, GlbMaterial, GlbNode};
use aether_dcc::glb_motion::GlbShape;
use aether_dcc::{BMesh, MAX_UV_SETS, MeshDocument, RenderMesh};
use glam::{Affine3A, Vec2, Vec3, Vec4};

use crate::Error;

const MAX_NODES: usize = 100_000;

/// The content of a file.
#[derive(Clone, Debug, Default)]
pub struct Model {
    /// Parents come before their children.
    pub nodes: Vec<Node>,
    pub images: Vec<GlbImage>,
    pub materials: Vec<Surface>,
    pub skins: Vec<ModelSkin>,
    pub clips: Vec<ModelClip>,
    /// What was left out or changed.
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub parent: Option<usize>,
    pub pose: BonePose,
    pub visible: bool,
    pub mesh: Option<Arc<Mesh>>,
    /// Material of each slot of the mesh.
    pub materials: Vec<Option<usize>>,
    /// Index into [`Model::skins`]. A mesh without one follows its node.
    pub skin: Option<usize>,
    pub light: Option<Light>,
    pub camera: Option<Camera>,
    pub splats: Option<SplatCloud>,
    /// Path of the prim that the node was made from, in OpenUSD files.
    pub prim: Option<String>,
    /// The same for each slot of the mesh, for files that name the parts.
    pub part_prims: Vec<String>,
    /// The entity that the node was made from, in models of scenes.
    pub entity: Option<EntityId>,
    /// Whether it is a bone, in models of scenes.
    pub is_bone: bool,
}

impl Node {
    pub fn new(name: impl Into<String>, parent: Option<usize>) -> Self {
        Self {
            name: name.into(),
            parent,
            pose: BonePose::IDENTITY,
            visible: true,
            mesh: None,
            materials: Vec::new(),
            skin: None,
            light: None,
            camera: None,
            splats: None,
            prim: None,
            part_prims: Vec::new(),
            entity: None,
            is_bone: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub name: String,
    pub values: GlbMaterial,
}

/// Polygons. Lists of corners go face by face.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub points: Vec<Vec3>,
    /// Corners of each face.
    pub sizes: Vec<u32>,
    /// The point of each corner, counter-clockwise seen from outside.
    pub corners: Vec<u32>,
    /// For each corner, or empty.
    pub normals: Vec<Vec3>,
    /// For each corner, or empty. The origin is at the bottom left.
    pub uvs: Vec<Vec2>,
    /// Further sets of UVs, at most 3, each like `uvs`.
    pub more_uvs: Vec<Vec<Vec2>>,
    /// Linear RGB and alpha of each corner, or empty.
    pub colors: Vec<Vec4>,
    /// Material slot of each face, or empty if all have the first.
    pub slots: Vec<u32>,
    /// For each point, or empty. Bones are indices into [`ModelSkin::joints`].
    pub weights: Vec<PointWeights>,
    /// Shapes, with numbers of points.
    pub shapes: Vec<MeshShape>,
}

/// A shape that a mesh can take.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshShape {
    pub name: String,
    pub rest: f32,
    pub moved: Vec<(u32, Vec3)>,
}

#[derive(Clone, Debug)]
pub struct ModelSkin {
    pub name: String,
    /// Nodes that move the mesh.
    pub joints: Vec<usize>,
    /// For each of them, the way from the mesh to the joint.
    pub binds: Vec<Affine3A>,
}

#[derive(Clone, Debug, Default)]
pub struct ModelClip {
    pub name: String,
    /// Keys by the node that they move. The bone in the channel means nothing.
    pub channels: Vec<(usize, Channel)>,
    /// Keys by node and number of the shape.
    pub shapes: Vec<(usize, usize, Channel)>,
}

const MAX_FACE_CORNERS: u32 = 20_000;

impl Mesh {
    /// Where the corners of each face begin and end.
    pub fn faces(&self) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        self.sizes.iter().scan(0, |start, &size| {
            let range = *start..*start + size as usize;
            *start = range.end;
            Some(range)
        })
    }

    pub fn slot(&self, face: usize) -> usize {
        self.slots.get(face).map_or(0, |&s| s as usize)
    }

    pub fn slot_count(&self) -> usize {
        self.slots.iter().max().map_or(1, |&s| s as usize + 1)
    }

    pub(crate) fn push_face(&mut self, corners: impl IntoIterator<Item = u32>) {
        let before = self.corners.len();
        self.corners.extend(corners);
        self.sizes.push((self.corners.len() - before) as u32);
    }

    /// Faces cut into triangles, as numbers of corners, with the number of the face.
    pub fn triangles(&self) -> Vec<([usize; 3], usize)> {
        let mut out = Vec::with_capacity(self.corners.len());
        for (f, range) in self.faces().enumerate() {
            let polygon: Vec<Vec3> =
                range.clone().map(|c| self.points[self.corners[c] as usize]).collect();
            for t in crate::polygon::triangulate(&polygon) {
                out.push((t.map(|i| range.start + i), f));
            }
        }
        out
    }

    /// Checks what files can get wrong.
    fn validate(&self) -> Result<(), Error> {
        let corners = self.corners.len();
        let fits = |len: usize, count: usize| len == 0 || len == count;
        let is_whole = self.sizes.iter().map(|&s| s as usize).sum::<usize>() == corners
            && self.corners.iter().all(|&c| (c as usize) < self.points.len())
            && fits(self.normals.len(), corners)
            && fits(self.uvs.len(), corners)
            && self.more_uvs.len() < MAX_UV_SETS
            && self.more_uvs.iter().all(|uvs| uvs.len() == corners)
            && fits(self.colors.len(), corners)
            && fits(self.slots.len(), self.sizes.len())
            && fits(self.weights.len(), self.points.len())
            && self
                .shapes
                .iter()
                .flat_map(|s| &s.moved)
                .all(|(p, by)| (*p as usize) < self.points.len() && by.is_finite());
        if !is_whole {
            return Err(Error::damaged("a mesh has an index that points nowhere"));
        }
        // Cutting a face into triangles takes the square of its corners.
        if self.sizes.iter().any(|&s| s > MAX_FACE_CORNERS) {
            return Err(Error::Limit("a face has too many corners (at most 20000)"));
        }
        if self.points.iter().any(|p| !p.is_finite()) {
            return Err(Error::damaged("a mesh has positions that are not finite"));
        }
        Ok(())
    }

    /// The faces of one slot as a mesh that can be edited. Its weights belong to the points in
    /// the order of the mesh.
    pub(crate) fn part(
        &self,
        slot: usize,
        dropped: &mut usize,
    ) -> Result<Option<(BMesh, Ties)>, Error> {
        let mut doc = MeshDocument::default();
        let mut more_uvs = vec![Vec::new(); self.more_uvs.len()];
        let mut number: HashMap<u32, u32> = HashMap::new();
        let mut origin: Vec<u32> = Vec::new();
        let mut seen: HashSet<Vec<u32>> = HashSet::new();
        // Normals at both ends of an edge, by its points, for finding sharp ones.
        let mut ends: HashMap<[u32; 2], ([Vec3; 2], bool)> = HashMap::new();
        for (f, range) in self.faces().enumerate().filter(|(f, _)| self.slot(*f) == slot) {
            let _ = f;
            let mut corners: Vec<usize> = range.collect();
            corners.dedup_by_key(|c| self.corners[*c]);
            while corners.len() > 1
                && self.corners[corners[0]] == self.corners[corners[corners.len() - 1]]
            {
                corners.pop();
            }
            let mut key: Vec<u32> = corners.iter().map(|&c| self.corners[c]).collect();
            key.sort_unstable();
            let count = key.len();
            key.dedup();
            if count < 3 || key.len() != count {
                *dropped += 1;
                continue;
            }
            // The back of a two-sided sheet gets its own points.
            let is_back = !seen.insert(key);
            let points: Vec<u32> = corners
                .iter()
                .map(|&c| {
                    let point = self.corners[c];
                    let mut add = || {
                        origin.push(point);
                        doc.positions.extend(self.points[point as usize].to_array());
                        origin.len() as u32 - 1
                    };
                    if is_back { add() } else { *number.entry(point).or_insert_with(add) }
                })
                .collect();
            doc.face_sizes.push(points.len() as u32);
            doc.face_verts.extend(&points);
            let usable = |uv: Vec2| if uv.is_finite() { uv } else { Vec2::ZERO };
            if !self.uvs.is_empty() {
                doc.uvs.extend(corners.iter().flat_map(|&c| usable(self.uvs[c]).to_array()));
            }
            for (out, uvs) in more_uvs.iter_mut().zip(&self.more_uvs) {
                out.extend(corners.iter().flat_map(|&c| usable(uvs[c]).to_array()));
            }
            if !self.colors.is_empty() {
                let color = |c: Vec4| if c.is_finite() { c.max(Vec4::ZERO) } else { Vec4::ONE };
                doc.colors.extend(corners.iter().flat_map(|&c| color(self.colors[c]).to_array()));
            }
            if self.normals.is_empty() {
                doc.face_flags.push(0);
                continue;
            }
            let flat = corners.iter().enumerate().fold(Vec3::ZERO, |sum, (i, &c)| {
                let at = |c: usize| self.points[self.corners[c] as usize];
                sum + at(c).cross(at(corners[(i + 1) % corners.len()]))
            });
            let flat = flat.normalize_or(Vec3::Y);
            let normal = |c: usize| {
                let n = self.normals[c];
                if n.is_finite() { n.normalize_or(flat) } else { flat }
            };
            let is_smooth = corners.iter().any(|&c| normal(c).dot(flat) < 0.9998);
            doc.face_flags.push(if is_smooth { 8 } else { 0 });
            for i in 0..points.len() {
                let j = (i + 1) % points.len();
                let (mut edge, mut at) =
                    ([points[i], points[j]], [normal(corners[i]), normal(corners[j])]);
                if edge[0] > edge[1] {
                    edge.reverse();
                    at.reverse();
                }
                let known = ends.entry(edge).or_insert((at, false));
                known.1 |= (0..2).any(|k| known.0[k].dot(at[k]) < 0.999);
            }
        }
        if doc.face_sizes.is_empty() {
            return Ok(None);
        }
        let mut sharp: Vec<[u32; 2]> =
            ends.into_iter().filter(|(_, (_, sharp))| *sharp).map(|(edge, _)| edge).collect();
        sharp.sort_unstable();
        doc.more_uvs = more_uvs.concat();
        doc.edge_flags = vec![4; sharp.len()];
        doc.edges = sharp.into_flattened();
        let mesh = BMesh::try_from(&doc).map_err(Error::Damaged)?;
        let mut places: HashMap<u32, Vec<u32>> = HashMap::new();
        for (to, &from) in (0..).zip(&origin) {
            places.entry(from).or_default().push(to);
        }
        let weights = if self.weights.is_empty() {
            Vec::new()
        } else {
            origin.iter().map(|&p| self.weights[p as usize]).collect()
        };
        let shifts = (0..).zip(&self.shapes).map(|(morph, shape)| {
            let mut moved: BTreeMap<u32, Vec3> = BTreeMap::new();
            for (point, by) in shape.moved.iter().filter(|(_, by)| *by != Vec3::ZERO) {
                moved.extend(places.get(point).into_iter().flatten().map(|&to| (to, *by)));
            }
            let (points, by) = moved.into_iter().unzip();
            Shift { morph, points, by }
        });
        Ok(Some((mesh, Ties { weights, shifts: shifts.collect() })))
    }
}

/// A model in the form that scenes take.
pub(crate) struct Lowered {
    pub file: GlbFile<Arc<BMesh>>,
    /// The node of the model that each node of the file was made from, and the slot if it only
    /// has that part of the mesh.
    pub origin: Vec<(usize, Option<usize>)>,
    pub warnings: Vec<String>,
}

/// A name that no other clip has, since scripts choose clips by name.
fn free_name(clips: &[Clip], name: &str) -> String {
    let name: String = name.trim().chars().take(120).collect();
    let name = if name.is_empty() { format!("Clip {}", clips.len() + 1) } else { name };
    let names = std::iter::once(name.clone()).chain((2..).map(|i| format!("{name} {i}")));
    names.into_iter().find(|n| clips.iter().all(|c| c.name != *n)).unwrap_or(name)
}

fn short(name: &str) -> String {
    name.trim().chars().take(128).collect()
}

fn tidy(pose: BonePose) -> BonePose {
    let fix = |v: Vec3, other: Vec3| if v.is_finite() { v } else { other };
    BonePose {
        translation: fix(pose.translation, Vec3::ZERO),
        rotation: if pose.rotation.is_finite() && pose.rotation.length_squared() > 1e-12 {
            pose.rotation.normalize()
        } else {
            glam::Quat::IDENTITY
        },
        scale: fix(pose.scale, Vec3::ONE),
    }
}

impl Model {
    /// Puts all roots below a new node.
    pub fn wrap(&mut self, name: &str, pose: BonePose) {
        for node in &mut self.nodes {
            node.parent = Some(node.parent.map_or(0, |p| p + 1));
        }
        self.nodes.insert(0, Node { pose, ..Node::new(name, None) });
        self.skins.iter_mut().flat_map(|s| &mut s.joints).for_each(|j| *j += 1);
        for clip in &mut self.clips {
            clip.channels.iter_mut().for_each(|c| c.0 += 1);
            clip.shapes.iter_mut().for_each(|c| c.0 += 1);
        }
    }

    /// Where the nodes are in the model at rest.
    pub fn places(&self) -> Vec<Affine3A> {
        let mut out: Vec<Affine3A> = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            let parent = node.parent.map_or(Affine3A::IDENTITY, |p| out[p]);
            out.push(parent * node.pose.affine());
        }
        out
    }

    /// Turns whatever clips or skins move into a rig, as the import of glTF does, and splits
    /// meshes by material.
    pub(crate) fn lower(mut self) -> Result<Lowered, Error> {
        if self.nodes.len() > MAX_NODES {
            return Err(Error::Limit("the file has too many objects (at most 100000)"));
        }
        for (i, node) in self.nodes.iter_mut().enumerate() {
            if node.parent.is_some_and(|p| p >= i) {
                return Err(Error::damaged("an object is its own parent"));
            }
            node.pose = tidy(node.pose);
            if let Some(mesh) = &node.mesh {
                mesh.validate()?;
            }
        }
        let mut warnings = std::mem::take(&mut self.warnings);
        let count = self.nodes.len();
        let has_shapes = |n: &Node| n.mesh.as_ref().is_some_and(|m| !m.shapes.is_empty());
        self.skins.iter_mut().for_each(|s| s.binds.resize(s.joints.len(), Affine3A::IDENTITY));
        for node in &mut self.nodes {
            node.skin = node.skin.filter(|&s| {
                self.skins.get(s).is_some_and(|s| {
                    !s.joints.is_empty()
                        && s.joints.iter().all(|&j| j < count)
                        && s.binds.iter().all(|b| b.is_finite())
                })
            });
        }
        let mut moves = vec![false; count];
        self.skins.iter().flat_map(|s| &s.joints).for_each(|&j| {
            if let Some(m) = moves.get_mut(j) {
                *m = true;
            }
        });
        for clip in &mut self.clips {
            clip.channels.retain(|(node, c)| *node < count && is_usable(c));
            clip.shapes.retain(|(node, _, c)| *node < count && is_usable(c));
            clip.channels.iter().for_each(|(node, _)| moves[*node] = true);
        }
        for i in 0..count {
            moves[i] |= self.nodes[i].parent.is_some_and(|p| moves[p]);
        }
        let shown = |i: usize| {
            let n = &self.nodes[i];
            n.mesh.is_some() && (moves[i] || n.skin.is_some() || has_shapes(n))
        };
        // Files with nothing but movement keep their bones, so that clips can be copied.
        let is_animated = (0..count).any(shown)
            || (self.nodes.iter().all(|n| n.mesh.is_none())
                && self.clips.iter().any(|c| !c.channels.is_empty()));
        if !is_animated {
            moves.fill(false);
        }
        let mut needed = moves.clone();
        for (needed, n) in needed.iter_mut().zip(&self.nodes) {
            *needed |= is_animated && has_shapes(n) && n.skin.is_none();
        }
        for i in (0..count).rev() {
            if let Some(parent) = self.nodes[i].parent {
                needed[parent] |= needed[i];
            }
        }
        if needed.iter().filter(|n| **n).count() > Rig::MAX_BONES {
            return Err(Error::Limit("the file moves too many objects (at most 4096)"));
        }

        let mut rig = Rig::default();
        let mut bones: Vec<Option<u16>> = vec![None; count];
        let mut first_shape: Vec<u16> = vec![0; count];
        for (i, node) in self.nodes.iter().enumerate() {
            if needed[i] {
                let parent = node.parent.and_then(|p| bones[p]);
                bones[i] = Some(rig.bones.len() as u16);
                rig.bones.push(Bone { name: short(&node.name), parent, rest: node.pose });
            }
            if let Some(mesh) = node.mesh.as_ref().filter(|_| is_animated) {
                first_shape[i] = rig.morphs.len() as u16;
                rig.morphs.extend(mesh.shapes.iter().map(|s| Morph {
                    name: short(&s.name),
                    rest: if s.rest.is_finite() { s.rest } else { 0.0 },
                }));
                if rig.morphs.len() > Rig::MAX_MORPHS {
                    return Err(Error::Limit("the file has too many shapes (at most 4096)"));
                }
            }
        }
        for clip in self.clips.iter().filter(|_| is_animated) {
            let bones = clip
                .channels
                .iter()
                .filter_map(|(node, c)| Some(Channel { bone: bones[*node]?, ..c.clone() }));
            let shapes = clip.shapes.iter().filter_map(|(node, shape, c)| {
                let shapes = self.nodes[*node].mesh.as_ref()?.shapes.len();
                let bone = first_shape[*node] + *shape as u16;
                (*shape < shapes).then(|| Channel { bone, ..c.clone() })
            });
            let channels: Vec<Channel> = bones.chain(shapes).collect();
            if !channels.is_empty() {
                rig.clips.push(Clip::new(free_name(&rig.clips, &clip.name), channels));
            }
        }

        // Nodes that do not move stay nodes, except for bones that carry nothing else.
        let carries = |n: &Node| n.light.is_some() || n.camera.is_some() || n.splats.is_some();
        let mut kept = vec![false; count];
        let mut is_parent = vec![false; count];
        self.nodes.iter().filter_map(|n| n.parent).for_each(|p| is_parent[p] = true);
        for (i, node) in self.nodes.iter().enumerate().rev() {
            let is_bent = is_animated && node.skin.is_some();
            let has_mesh = node.mesh.is_some() && !is_bent;
            let is_only_mesh =
                (is_bent || (is_animated && has_shapes(node))) && !is_parent[i] && !carries(node);
            kept[i] |=
                !moves[i] && !is_only_mesh && (bones[i].is_none() || has_mesh || carries(node));
            if let (true, Some(parent)) = (kept[i], node.parent) {
                kept[parent] = true;
            }
        }
        let places = rig.rest_places();
        type Parts = Arc<Vec<(usize, Arc<BMesh>, Ties)>>;
        let mut known: HashMap<*const Mesh, Parts> = HashMap::new();
        let (mut out, mut origin) = (Vec::new(), Vec::new());
        let mut new_place: Vec<Option<usize>> = vec![None; count];
        let (mut dropped, mut lost) = (0, 0);
        for (i, node) in self.nodes.iter().enumerate() {
            if kept[i] {
                new_place[i] = Some(out.len());
                let parent = node.parent.and_then(|p| new_place[p]);
                out.push(at(short(&node.name), parent, node.pose));
                origin.push((i, None));
            } else if carries(node) {
                lost += 1;
            }
            let Some(mesh) = &node.mesh else { continue };
            let parts = match known.get(&Arc::as_ptr(mesh)) {
                Some(parts) => parts.clone(),
                None => {
                    let mut parts = Vec::new();
                    for slot in 0..mesh.slot_count() {
                        if let Some((mesh, ties)) = mesh.part(slot, &mut dropped)? {
                            parts.push((slot, Arc::new(mesh), ties));
                        }
                    }
                    let parts = Arc::new(parts);
                    known.insert(Arc::as_ptr(mesh), parts.clone());
                    parts
                }
            };
            let is_single = parts.len() == 1;
            let part_of = |slot: usize| (i, (!is_single).then_some(slot));
            for (number, (slot, mesh, ties)) in parts.iter().enumerate() {
                let material = node
                    .materials
                    .get(*slot)
                    .copied()
                    .flatten()
                    .and_then(|m| self.materials.get(m))
                    .map(|m| m.values.clone())
                    .unwrap_or_default();
                let part_name = if is_single {
                    short(&node.name)
                } else {
                    short(&format!("{} part {}", node.name, number + 1))
                };
                let on_bones = is_animated && (moves[i] || node.skin.is_some() || has_shapes(node));
                let shown = Some((mesh.clone(), material));
                if on_bones {
                    let (bones, binds) = match node.skin.map(|s| &self.skins[s]) {
                        Some(skin) => {
                            let joints = skin.joints.iter();
                            (joints.map(|&j| bones[j].unwrap_or(0)).collect(), skin.binds.clone())
                        }
                        None => (vec![bones[i].unwrap_or(0)], vec![Affine3A::IDENTITY]),
                    };
                    let (skin, pose) = tie(&places, &part_name, ties, bones, binds, first_shape[i]);
                    rig.skins.push(skin);
                    let skin = Some(rig.skins.len() as u32 - 1);
                    out.push(GlbNode { mesh: shown, skin, ..at(part_name, None, pose) });
                    origin.push(part_of(*slot));
                } else if let (Some(place), true) = (new_place[i], is_single) {
                    out[place].mesh = shown;
                } else {
                    let new = at(part_name, new_place[i], BonePose::IDENTITY);
                    out.push(GlbNode { mesh: shown, ..new });
                    origin.push(part_of(*slot));
                }
            }
        }
        if dropped > 0 {
            warnings.push(format!("{dropped} faces without area were left out"));
        }
        if lost > 0 {
            warnings.push(format!("{lost} lights and cameras on moving objects were left out"));
        }
        let rig = Some(rig).filter(|r| is_animated && !r.bones.is_empty());
        if let Some(Err(error)) = rig.as_ref().map(Rig::validate) {
            return Err(Error::damaged(error));
        }
        Ok(Lowered {
            file: GlbFile { nodes: out, images: self.images, rig, warnings: Vec::new() },
            origin,
            warnings,
        })
    }

    /// The entity with its descendants, or the whole scene.
    pub fn of_scene(scene: &Scene, root: Option<EntityId>) -> Result<Self, Error> {
        let model = interchange::with_shown(scene, root, |shown| gather(scene, &shown));
        let mut model = model.ok_or(Error::Empty)?;
        let records = root.map_or_else(|| scene.records(), |id| scene.subtree(id));
        model.warnings.splice(0..0, interchange::lost_motion(&records));
        Ok(model)
    }
}

fn is_usable(c: &Channel) -> bool {
    !c.times.is_empty()
        && c.values.len() == c.times.len() * c.stride()
        && c.times.iter().chain(&c.values).all(|v| v.is_finite())
        && c.times[0] >= 0.0
        && c.times.windows(2).all(|t| t[0] < t[1])
}

fn at<M>(name: String, parent: Option<usize>, pose: BonePose) -> GlbNode<M> {
    GlbNode::at(name, parent, pose)
}

/// Ties a mesh to bones, and says where it belongs so that it looks right at rest.
fn tie(
    places: &[Affine3A],
    name: &str,
    ties: &Ties,
    bones: Vec<u16>,
    binds: Vec<Affine3A>,
    first_shape: u16,
) -> (Skin, BonePose) {
    let place = places[usize::from(bones[0])] * binds[0];
    let (scale, rotation, translation) = place.to_scale_rotation_translation();
    let mut place = BonePose { translation, rotation, scale };
    let mut to_mesh = place.affine().inverse();
    let is_usable = rotation.is_normalized()
        && translation.is_finite()
        && scale.is_finite()
        && scale.abs().min_element() > 1e-9
        && to_mesh.is_finite();
    if !is_usable {
        (place, to_mesh) = (BonePose::IDENTITY, Affine3A::IDENTITY);
    }
    let mut ties = ties.clone();
    ties.shifts.retain(|s| !s.points.is_empty());
    ties.shifts.iter_mut().for_each(|s| s.morph += first_shape);
    (Skin { name: name.to_owned(), bones, binds, to_mesh, ties }, place)
}

fn pose(t: Transform) -> BonePose {
    BonePose { translation: t.translation, rotation: t.rotation, scale: t.scale }
}

/// Polygons of a mesh, and for each of its points the number that weights and shapes use.
pub(crate) fn polygons(source: &MeshSource) -> Mesh {
    if let Some(mesh) = source.custom() {
        let shown = RenderMesh::new(mesh);
        let mut normals = HashMap::new();
        for (t, face) in shown.indices.as_chunks::<3>().0.iter().zip(&shown.triangle_faces) {
            for &i in t {
                normals.insert((*face, shown.sources[i as usize]), shown.normals[i as usize]);
            }
        }
        // The order in which `RenderMesh::point_of` numbers them.
        let mut used: Vec<_> = shown.sources.clone();
        used.sort_unstable();
        used.dedup();
        let mut out =
            Mesh { points: used.iter().map(|&v| mesh.position(v)).collect(), ..Mesh::default() };
        let layers = mesh.corner_layers();
        out.more_uvs = vec![Vec::new(); layers.uv_sets - 1];
        for (f, _) in mesh.faces() {
            let flat = mesh.face_normal(f);
            let before = out.corners.len();
            for l in mesh.face_loops(f) {
                let Some(corner) = mesh.corner(l) else { continue };
                let Ok(point) = used.binary_search(&corner.vert) else { continue };
                out.corners.push(point as u32);
                let values = mesh.corner_values(l);
                out.uvs.push(corner.uv);
                for (out, uv) in out.more_uvs.iter_mut().zip(&values.uvs[1..]) {
                    out.push(*uv);
                }
                if layers.colors {
                    out.colors.push(values.color);
                }
                let normal = normals.get(&(f, corner.vert)).copied().unwrap_or(flat);
                out.normals.push(normal.normalize_or(Vec3::Y));
            }
            out.sizes.push((out.corners.len() - before) as u32);
        }
        return out;
    }
    let (triangles, point_of) = source.triangulate();
    let count = point_of.iter().max().map_or(0, |&p| p as usize + 1);
    let mut points = vec![Vec3::ZERO; count];
    for (position, &point) in triangles.positions.iter().zip(&point_of) {
        points[point as usize] = *position;
    }
    let corner = |i: &u32| *i as usize;
    let each = |uvs: &Vec<Vec2>| triangles.indices.iter().map(|i| uvs[corner(i)]).collect();
    let colors = triangles.indices.iter().filter_map(|i| triangles.colors.get(corner(i)));
    Mesh {
        points,
        sizes: vec![3; triangles.indices.len() / 3],
        corners: triangles.indices.iter().map(|i| point_of[corner(i)]).collect(),
        normals: triangles.indices.iter().map(|i| triangles.normals[corner(i)]).collect(),
        uvs: each(&triangles.uvs),
        more_uvs: triangles.more_uvs.iter().map(each).collect(),
        colors: colors.copied().collect(),
        ..Mesh::default()
    }
}

fn gather(scene: &Scene, shown: &ShownScene<'_>) -> Model {
    let mut model = Model {
        images: shown.file.images.clone(),
        warnings: shown.warnings.clone(),
        ..Model::default()
    };
    let records: HashMap<EntityId, &EntityRecord> =
        shown.records.iter().map(|r| (r.id, r)).collect();
    let mut meshes: HashMap<(Option<u64>, Option<aether_core::Primitive>), Arc<Mesh>> =
        HashMap::new();
    for (i, n) in shown.file.nodes.iter().enumerate() {
        let mut node = Node::new(n.name.clone(), n.parent);
        node.pose = BonePose { translation: n.translation, rotation: n.rotation, scale: n.scale };
        node.skin = n.skin.map(|s| s as usize);
        if let (Some((_, material)), Some(id)) = (&n.mesh, shown.mesh_of.get(&i)) {
            let record = records[id];
            let Some(source) = &record.entity.mesh else { continue };
            let key = (
                source.stamp(),
                match source {
                    MeshSource::Primitive(p) => Some(*p),
                    _ => None,
                },
            );
            let moved = shown.motion.meshes.get(&i);
            let mesh = match (moved, meshes.get(&key)) {
                (None, Some(mesh)) => mesh.clone(),
                _ => {
                    let mut mesh = polygons(source);
                    if let (Some(moved), Some(point_of)) = (moved, shown.points_of.get(id)) {
                        if !moved.weights.is_empty() {
                            mesh.weights = vec![PointWeights::FIRST; mesh.points.len()];
                            for (w, &p) in moved.weights.iter().zip(*point_of) {
                                mesh.weights[p as usize] = *w;
                            }
                        }
                        let shape = |s: &GlbShape| {
                            let by: BTreeMap<u32, Vec3> = s
                                .moved
                                .iter()
                                .map(|(v, by)| (point_of[*v as usize], *by))
                                .collect();
                            MeshShape {
                                name: s.name.clone(),
                                rest: s.weight,
                                moved: by.into_iter().collect(),
                            }
                        };
                        mesh.shapes = moved.shapes.iter().map(shape).collect();
                    }
                    let mesh = Arc::new(mesh);
                    if moved.is_none() {
                        meshes.insert(key, mesh.clone());
                    }
                    mesh
                }
            };
            node.mesh = Some(mesh);
            let graph = record.entity.material_graph.and_then(|g| scene.graph(g));
            let name = graph.map_or(&record.entity.name, |g| &g.name);
            let known = model.materials.iter().position(|m| m.values == *material);
            node.materials = vec![Some(known.unwrap_or_else(|| {
                model.materials.push(Surface { name: name.clone(), values: material.clone() });
                model.materials.len() - 1
            }))];
        }
        node.is_bone = true;
        model.nodes.push(node);
    }
    for (id, &i) in &shown.node_of {
        let (record, node) = (records[id], &mut model.nodes[i]);
        node.entity = Some(*id);
        node.is_bone = false;
        node.visible = record.entity.visible;
        node.pose = pose(record.entity.transform);
        node.light = record.entity.light;
        node.camera = record.entity.camera;
        node.splats = record.entity.splats.and_then(|s| {
            scene.splats().find(|(id, _)| *id == s).map(|(_, asset)| asset.cloud.clone())
        });
    }
    for (&i, id) in &shown.mesh_of {
        model.nodes[i].entity.get_or_insert(*id);
    }
    model.skins = shown
        .motion
        .skins
        .iter()
        .map(|s| ModelSkin {
            name: s.name.clone(),
            joints: s.joints.clone(),
            binds: s.binds.clone(),
        })
        .collect();
    for clip in &shown.motion.clips {
        let shapes = clip.weights.iter().flat_map(|(node, shapes)| {
            let keys = shapes.iter().enumerate();
            keys.filter_map(|(i, s)| Some((*node, i, s.as_ref().ok()?.clone())))
        });
        let places = clip.channels.iter().filter(|(_, c)| c.property.is_place());
        if places.clone().count() < clip.channels.len() {
            let name = &clip.name;
            let text = format!("{name}: only .glb files have keys for lights and cameras");
            model.warnings.push(text);
        }
        model.clips.push(ModelClip {
            name: clip.name.clone(),
            channels: places.cloned().collect(),
            shapes: shapes.collect(),
        });
    }
    model
}

/// A mesh where it is shown at rest, for formats without hierarchy.
pub(crate) struct ShownMesh {
    pub node: usize,
    pub mesh: Mesh,
    pub materials: Vec<Option<usize>>,
}

impl Mesh {
    /// Makes all normals smooth.
    pub(crate) fn smooth(&mut self) {
        let mut sums = vec![Vec3::ZERO; self.points.len()];
        let ranges: Vec<_> = self.faces().collect();
        for range in ranges {
            let polygon = &self.corners[range];
            let at = |i: usize| self.points[polygon[i % polygon.len()] as usize];
            let normal = (0..polygon.len()).fold(Vec3::ZERO, |sum, i| sum + at(i).cross(at(i + 1)));
            polygon.iter().for_each(|&p| sums[p as usize] += normal);
        }
        self.normals =
            self.corners.iter().map(|&c| sums[c as usize].normalize_or(Vec3::Y)).collect();
    }

    /// Turns all faces around.
    pub(crate) fn flip(&mut self) {
        let ranges: Vec<_> = self.faces().collect();
        for range in ranges {
            self.corners[range.clone()].reverse();
            if !self.normals.is_empty() {
                self.normals[range.clone()].reverse();
            }
            for uvs in std::iter::once(&mut self.uvs).chain(&mut self.more_uvs) {
                if !uvs.is_empty() {
                    uvs[range.clone()].reverse();
                }
            }
            if !self.colors.is_empty() {
                self.colors[range].reverse();
            }
        }
    }
}

impl Model {
    /// All meshes in the space of the model, with shapes and bones at rest.
    pub(crate) fn shown_meshes(&self) -> Vec<ShownMesh> {
        let places = self.places();
        let mut out = Vec::new();
        for (i, node) in self.nodes.iter().enumerate() {
            let Some(mesh) = &node.mesh else { continue };
            let mut mesh = Mesh::clone(mesh);
            for shape in std::mem::take(&mut mesh.shapes) {
                for (point, by) in shape.moved.iter().filter(|_| shape.rest != 0.0) {
                    mesh.points[*point as usize] += *by * shape.rest;
                }
            }
            let weights = std::mem::take(&mut mesh.weights);
            let bones: Vec<Affine3A> = match node.skin.and_then(|s| self.skins.get(s)) {
                Some(skin) => {
                    skin.joints.iter().zip(&skin.binds).map(|(&j, b)| places[j] * *b).collect()
                }
                None => vec![places[i]],
            };
            let of_point: Vec<Affine3A> = (0..mesh.points.len())
                .map(|p| {
                    let Some(w) = weights.get(p).filter(|_| node.skin.is_some()) else {
                        return bones.first().copied().unwrap_or(places[i]);
                    };
                    let mut sum = glam::Mat4::ZERO;
                    for (&b, &w) in w.bones.iter().zip(&w.weights).filter(|(_, w)| **w > 0) {
                        if let Some(bone) = bones.get(usize::from(b)) {
                            sum += glam::Mat4::from(*bone) * (f32::from(w) / 65535.0);
                        }
                    }
                    Affine3A::from_mat4(sum)
                })
                .collect();
            for (normal, &point) in mesh.normals.iter_mut().zip(&mesh.corners) {
                let turn = of_point[point as usize].matrix3;
                // Mirrored places turn faces around below, so only the direction matters here.
                let turned = turn.inverse().transpose() * *normal;
                *normal = turned.try_normalize().unwrap_or(*normal);
            }
            for (point, place) in mesh.points.iter_mut().zip(&of_point) {
                *point = place.transform_point3(*point);
            }
            if of_point.first().is_some_and(|p| p.matrix3.determinant() < 0.0) {
                mesh.flip();
            }
            out.push(ShownMesh { node: i, mesh, materials: node.materials.clone() });
        }
        out
    }

    /// Says what formats without movement lose.
    pub(crate) fn warn_still(&self, warnings: &mut Vec<String>, format: &str) {
        if !self.clips.is_empty() || !self.skins.is_empty() {
            warnings.push(format!("{format} has no skeletons or animations; meshes are at rest"));
        }
        if self.nodes.iter().any(|n| n.light.is_some() || n.camera.is_some()) {
            warnings.push(format!("{format} has no lights or cameras"));
        }
    }

    /// Says what of the corners of meshes a format cannot hold.
    pub(crate) fn warn_corners(&self, warnings: &mut Vec<String>, format: &str, colors: bool) {
        let meshes = || self.nodes.iter().filter_map(|n| n.mesh.as_ref());
        if meshes().any(|m| !m.more_uvs.is_empty()) {
            warnings.push(format!("{format} has one set of UVs; further ones were left out"));
        }
        if !colors && meshes().any(|m| !m.colors.is_empty()) {
            warnings.push(format!("{format} has no colours of vertices"));
        }
    }

    /// Makes the alpha of the base colour image of a material that is not opaque what the file
    /// means: one channel of an image, or nothing but the number. Scenes have no image for
    /// opacity alone.
    pub(crate) fn join_opacity(&mut self, material: usize, from: Option<(usize, usize)>) {
        let values = &self.materials[material].values;
        let base = values.textures.base_color;
        if values.surface.is_opaque()
            || from.is_some() && from == base.map(|image| (image, 3))
            || from.is_none() && base.is_none()
        {
            return;
        }
        let file = |i: usize| self.images.get(i).map(|i| &i.file);
        let mask = from.and_then(|(image, channel)| Some((file(image)?, channel)));
        match crate::textures::with_alpha(base.and_then(file), mask) {
            Ok(Some(file)) => {
                let name = format!("{} colour", self.materials[material].name);
                let textures = &mut self.materials[material].values.textures;
                if base.is_none() {
                    textures.on_second.base_color = false;
                }
                textures.base_color = Some(self.images.len());
                self.images.push(GlbImage { name, file });
            }
            Ok(None) => {}
            Err(error) => self.warnings.push(format!("an image was left out: {error}")),
        }
    }

    /// Gives a material one image made of two grey ones.
    pub(crate) fn join_maps(
        &mut self,
        material: usize,
        roughness: Option<usize>,
        metallic: Option<usize>,
    ) {
        if roughness.is_none() && metallic.is_none() {
            return;
        }
        let file = |i: Option<usize>| i.and_then(|i| self.images.get(i)).map(|i| &i.file);
        match crate::textures::join(file(roughness), file(metallic)) {
            Ok(file) => {
                let name = format!("{} surface", self.materials[material].name);
                let image = Some(self.images.len());
                self.images.push(GlbImage { name, file });
                let values = &mut self.materials[material].values;
                values.textures.metallic_roughness = image;
                // The image is multiplied by the values, which were for surfaces without one.
                if roughness.is_some() {
                    values.roughness = 1.0;
                }
                if metallic.is_some() {
                    values.metallic = 1.0;
                }
            }
            Err(error) => self.warnings.push(format!("an image was left out: {error}")),
        }
    }
}
