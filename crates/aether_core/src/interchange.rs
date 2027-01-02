//! glTF import and export at the level of scenes.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use aether_asset::TriangleMesh;
use aether_asset::rig::{PointWeights, Property, Rig, Ties};
use aether_dcc::ImageId;
use aether_dcc::glb::{
    self, GlbCamera, GlbError, GlbFile, GlbImage, GlbLight, GlbLightKind, GlbMaterial, GlbNode,
    Triangles,
};
use aether_dcc::glb_motion::{GlbClip, GlbShape, GlbSkin, Motion, MovedMesh};
use glam::{Affine3A, Vec3};

use crate::animation::{Animator, Attachment, RigId, Skinned};
use crate::command::EngineCommand;
use crate::components::*;
use crate::materials::GraphId;
use crate::scene::Scene;

/// Writes the entity with its descendants, or the whole scene, as a `.glb` file. Bones
/// become empty nodes. Returns warnings about what glTF cannot store.
pub fn export_glb(
    scene: &Scene,
    root: Option<EntityId>,
) -> Result<(Vec<u8>, Vec<String>), GlbError> {
    let written = with_shown(scene, root, |shown| {
        (glb::export_animated(&shown.file, &shown.motion), shown.warnings)
    });
    let (data, mut warnings) =
        written.ok_or(GlbError::Unsupported("there is nothing to export"))?;
    let records = root.map_or_else(|| scene.records(), |id| scene.subtree(id));
    warnings.splice(0..0, lost_motion(&records));
    warnings.extend(lost_lights(scene, &records));
    Ok((data?, warnings))
}

/// What `.glb` files cannot say about lights.
fn lost_lights(scene: &Scene, records: &[EntityRecord]) -> Vec<String> {
    let mut warnings = Vec::new();
    for EntityRecord { entity, .. } in records {
        let name = &entity.name;
        if entity.light.is_some_and(|l| matches!(l.kind, LightKind::Area { .. })) {
            warnings.push(format!(
                "{name}: glTF has no area lights, so other programs see a spot light of 180\u{b0}"
            ));
        }
        let rig = entity.animator.and_then(|a| scene.rig(a.rig));
        let is_size = |p| matches!(p, Property::LightWidth | Property::LightHeight);
        let clips = rig.iter().flat_map(|r| &r.rig.clips);
        for clip in clips.filter(|c| c.channels().iter().any(|c| is_size(c.property))) {
            warnings.push(format!("{}: glTF has no keys for the size of lights", clip.name));
        }
    }
    warnings
}

/// A scene laid out as nodes with triangles, ready to be written to a file.
pub struct ShownScene<'a> {
    pub file: GlbFile<Triangles<'a>>,
    pub motion: Motion,
    /// What could not be laid out.
    pub warnings: Vec<String>,
    /// The entities, parents first.
    pub records: &'a [EntityRecord],
    /// The node of each entity that has one of its own.
    pub node_of: HashMap<EntityId, usize>,
    /// The entity whose mesh a node has.
    pub mesh_of: BTreeMap<usize, EntityId>,
    /// For each vertex of the entity's triangles, the number of its point.
    pub points_of: HashMap<EntityId, &'a [u32]>,
}

/// Lays out the entity with its descendants, or the whole scene, and hands that to `write`.
/// `None` if there is nothing.
pub fn with_shown<R>(
    scene: &Scene,
    root: Option<EntityId>,
    write: impl FnOnce(ShownScene<'_>) -> R,
) -> Option<R> {
    let records = root.map_or_else(|| scene.records(), |id| scene.subtree(id));
    if records.is_empty() {
        return None;
    }
    let shown: Vec<Option<(Arc<TriangleMesh>, Vec<u32>)>> =
        records.iter().map(|r| r.entity.mesh.as_ref().map(MeshSource::triangulate)).collect();
    let mut warnings = Vec::new();
    let mut images: Vec<ImageId> = Vec::new();
    let mut materials: BTreeMap<GraphId, GlbMaterial> = BTreeMap::new();
    for id in records.iter().filter_map(|r| r.entity.material_graph) {
        let Some(asset) = scene.graph(id).filter(|_| !materials.contains_key(&id)) else {
            continue;
        };
        let (material, lost) = aether_dcc::graph_to_glb(&asset.graph, |image| {
            images.iter().position(|&i| i == image).unwrap_or_else(|| {
                images.push(image);
                images.len() - 1
            })
        });
        if !lost.is_empty() {
            warnings.push(format!(
                "material {}: procedural nodes cannot be exported; plain values were used for {}",
                asset.name,
                lost.join(", ").replace('_', " "),
            ));
        }
        materials.insert(id, material);
    }
    let mut writer = NodeWriter::new(scene);
    for (record, shown) in records.iter().zip(&shown) {
        let graph = record.entity.material_graph.and_then(|g| materials.get(&g)).cloned();
        let material = || record.entity.material.unwrap_or_default().into();
        let mesh = shown.as_ref().map(|(m, point_of)| {
            let triangles = Triangles {
                positions: &m.positions,
                normals: &m.normals,
                uvs: &m.uvs,
                more_uvs: &m.more_uvs,
                colors: &m.colors,
                indices: &m.indices,
            };
            ((triangles, graph.unwrap_or_else(material)), point_of.as_slice())
        });
        writer.add(record, mesh, &mut warnings);
    }
    writer.add_clips();
    let NodeWriter { nodes, motion, node_of, mesh_of, .. } = writer;
    let images = images
        .into_iter()
        .filter_map(|id| scene.image(id))
        .map(|i| GlbImage { name: i.name.clone(), file: i.file.clone() })
        .collect();
    let points_of = records
        .iter()
        .zip(&shown)
        .filter_map(|(r, shown)| Some((r.id, shown.as_ref()?.1.as_slice())))
        .collect();
    let file = GlbFile { nodes, images, rig: None, warnings: Vec::new() };
    let records = &records;
    Some(write(ShownScene { file, motion, warnings, records, node_of, mesh_of, points_of }))
}

/// How soft bodies move, for programs that cannot simulate them.
pub struct SoftRecording {
    /// The scene as it starts, with meshes that have enough points to bend. IDs are the same.
    pub scene: Scene,
    /// Pictures per second. The first comes after the start.
    pub rate: f32,
    /// What the rate would be with smaller meshes.
    pub best_rate: f32,
    /// For each soft body the places of its points in its own space, one list for each picture.
    pub shapes: BTreeMap<EntityId, Vec<Vec<Vec3>>>,
    /// Soft bodies that are not recorded since they have this many vertices.
    pub too_large: Vec<(EntityId, usize)>,
}

/// What to record.
#[derive(Clone, Copy, Debug)]
pub struct WantedRecording<'a> {
    pub bodies: &'a [EntityId],
    /// For how many places of vertices there is room, in all pictures together.
    pub places: usize,
}

/// Whoever waited for something does not want it any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stopped;

/// Movement that files have no words for.
pub fn lost_motion(records: &[EntityRecord]) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut warn = |has: fn(&EntityDesc) -> bool, what: &str| {
        let names: Vec<&str> =
            records.iter().map(|r| &r.entity).filter(|e| has(e)).map(|e| &*e.name).collect();
        if !names.is_empty() {
            warnings.push(format!("{what} cannot be exported: {}", names.join(", ")));
        }
    };
    warn(|e| e.blend_tree.is_some(), "blend trees");
    warn(|e| e.ik.is_some(), "inverse kinematics");
    warn(|e| e.animator.is_some_and(|a| a.root_motion.is_some()), "root motion settings");
    warnings
}

type Shown<'a> = (Triangles<'a>, GlbMaterial);

/// Lays entities out as nodes, with the bones of each animator below it.
struct NodeWriter<'a> {
    scene: &'a Scene,
    nodes: Vec<GlbNode<Triangles<'a>>>,
    motion: Motion,
    node_of: HashMap<EntityId, usize>,
    /// The first bone of each animator.
    bones_of: BTreeMap<EntityId, usize>,
    /// Skins that were written, by animator and number.
    skins: HashMap<(EntityId, u32), u32>,
    mesh_of: BTreeMap<usize, EntityId>,
    /// Shapes of each mesh node, by animator.
    shapes: Vec<(EntityId, usize, Vec<u16>)>,
}

impl<'a> NodeWriter<'a> {
    fn new(scene: &'a Scene) -> Self {
        Self {
            scene,
            nodes: Vec::new(),
            motion: Motion::default(),
            node_of: HashMap::new(),
            bones_of: BTreeMap::new(),
            skins: HashMap::new(),
            mesh_of: BTreeMap::new(),
            shapes: Vec::new(),
        }
    }

    fn push(&mut self, name: &str, parent: Option<usize>, t: Transform) -> usize {
        self.nodes.push(GlbNode {
            name: name.to_owned(),
            parent,
            translation: t.translation,
            rotation: t.rotation,
            scale: t.scale,
            mesh: None,
            skin: None,
            light: None,
            camera: None,
            bone: None,
        });
        self.nodes.len() - 1
    }

    /// The entity that an attached one hangs on, if it is exported, too.
    fn bone_node(&self, record: &EntityRecord) -> Option<usize> {
        let attachment = record.entity.attachment?;
        let holder = self.scene.holder_of(record.id, attachment)?;
        Some(self.bones_of.get(&holder)? + usize::from(attachment.bone))
    }

    fn add(
        &mut self,
        record: &EntityRecord,
        mesh: Option<(Shown<'a>, &[u32])>,
        warnings: &mut Vec<String>,
    ) {
        let entity = &record.entity;
        let skin = entity.skin.and_then(|skinned| {
            let animator = self.scene.animator_of(record.id, skinned)?;
            let rig = &self.scene.rig(skinned.rig)?.rig;
            let skin = rig.skins.get(skinned.skin as usize)?;
            Some((animator, skinned.skin, rig, skin))
        });
        let parent = self
            .bone_node(record)
            .or_else(|| record.parent.and_then(|p| self.node_of.get(&p).copied()));
        let children = self.scene.children(record.id).is_some_and(|c| !c.is_empty());
        let ties = mesh.as_ref().zip(skin).and_then(|((_, point_of), (_, _, rig, skin))| {
            let ties = entity.mesh.as_ref()?.ties().unwrap_or_else(|| skin.ties.clone());
            let points = point_of.iter().max().map_or(0, |&p| p as usize + 1);
            ties.fits(points, skin.bones.len(), rig.morphs.len()).then_some(ties)
        });
        let bones = skin.and_then(|(animator, ..)| self.bones_of.get(&animator).copied());
        // An animator may move its own mesh, whose bones are only written below.
        let own = skin.is_some_and(|(animator, ..)| animator == record.id);
        let moved = ties.zip(skin).filter(|_| bones.is_some() || own);
        if entity.skin.is_some() && moved.is_none() {
            let name = &entity.name;
            warnings.push(format!("{name} is exported without the bones that it does not reach"));
        }
        let Some((ties, (animator, number, rig, skin))) = moved else {
            let node = self.push(&entity.name, parent, entity.transform);
            if let Some((shown, _)) = mesh {
                self.nodes[node].mesh = Some(shown);
                self.mesh_of.insert(node, record.id);
            }
            self.finish(record, node);
            return;
        };
        let is_rigid = ties.weights.is_empty();
        // A mesh on a single bone becomes a part of that bone.
        let is_lamp = entity.light.is_some() || entity.camera.is_some();
        if !is_rigid || children || own || is_lamp {
            let node = self.push(&entity.name, parent, entity.transform);
            self.finish(record, node);
        }
        let (Some(&bones), Some((shown, point_of))) = (self.bones_of.get(&animator), mesh) else {
            return;
        };
        let world = |id| self.scene.world_transform(id).unwrap_or(Affine3A::IDENTITY);
        let away = world(animator).inverse() * world(record.id) * skin.to_mesh;
        if !away.abs_diff_eq(Affine3A::IDENTITY, 1e-3) {
            let name = &entity.name;
            warnings.push(format!("{name} was moved away from its bones; the file puts it back"));
        }
        let node = if is_rigid {
            let bone = bones + usize::from(skin.bones[0]);
            if self.nodes[bone].mesh.is_none() && skin.binds[0] == Affine3A::IDENTITY {
                bone
            } else {
                self.push(&entity.name, Some(bone), Transform::from_affine(&skin.binds[0]))
            }
        } else {
            self.node_of[&record.id]
        };
        self.nodes[node].mesh = Some(shown);
        self.mesh_of.insert(node, record.id);
        if !is_rigid {
            let written = self.skins.get(&(animator, number)).copied();
            self.nodes[node].skin = Some(written.unwrap_or_else(|| {
                self.motion.skins.push(GlbSkin {
                    name: skin.name.clone(),
                    joints: skin.bones.iter().map(|&b| bones + usize::from(b)).collect(),
                    binds: skin.binds.clone(),
                });
                let new = self.motion.skins.len() as u32 - 1;
                self.skins.insert((animator, number), new);
                new
            }));
        }
        let morphs = self.scene.morphs(animator).unwrap_or_default();
        let weight = |i: u16| {
            let morph = &rig.morphs[usize::from(i)];
            morphs.0.get(&morph.name).copied().unwrap_or(morph.rest)
        };
        let moved = moved_mesh(rig, &ties, point_of, weight);
        self.motion.meshes.insert(node, moved);
        self.shapes.push((animator, node, ties.shifts.iter().map(|s| s.morph).collect()));
    }

    /// Notes the node of an entity and adds the bones of its animator.
    fn finish(&mut self, record: &EntityRecord, node: usize) {
        self.node_of.insert(record.id, node);
        self.nodes[node].light = record.entity.light.map(Into::into);
        self.nodes[node].camera = record.entity.camera.map(Into::into);
        let rig = record.entity.animator.and_then(|a| self.scene.rig(a.rig));
        let Some(rig) = rig.map(|asset| &asset.rig) else { return };
        let first = self.nodes.len();
        for bone in &rig.bones {
            let parent = bone.parent.map_or(node, |p| first + usize::from(p));
            let aether_asset::rig::BonePose { translation, rotation, scale } = bone.rest;
            self.push(&bone.name, Some(parent), Transform { translation, rotation, scale });
        }
        self.bones_of.insert(record.id, first);
    }

    /// Clips move all models with the same rig at once.
    fn add_clips(&mut self) {
        let mut animators: BTreeMap<RigId, Vec<EntityId>> = BTreeMap::new();
        for &id in self.bones_of.keys() {
            if let Some(animator) = self.scene.animator(id) {
                animators.entry(animator.rig).or_default().push(id);
            }
        }
        for (rig, animators) in animators {
            let Some(asset) = self.scene.rig(rig) else { continue };
            for clip in &asset.rig.clips {
                let mut out =
                    GlbClip { name: clip.name.clone(), channels: vec![], weights: vec![] };
                for id in &animators {
                    let bones = self.bones_of[id];
                    let moving = clip.channels().iter().filter(|c| c.property != Property::Weight);
                    out.channels.extend(moving.map(|c| (bones + usize::from(c.bone), c.clone())));
                    for (_, node, shapes) in self.shapes.iter().filter(|(a, ..)| a == id) {
                        let keys = shapes.iter().map(|&shape| {
                            let is_it = |c: &&aether_asset::rig::Channel| {
                                c.property == Property::Weight && c.bone == shape
                            };
                            let rest = asset.rig.morphs[usize::from(shape)].rest;
                            clip.channels().iter().find(is_it).cloned().ok_or(rest)
                        });
                        out.weights.push((*node, keys.collect()));
                    }
                }
                self.motion.clips.push(out);
            }
        }
    }
}

fn moved_mesh(rig: &Rig, ties: &Ties, point_of: &[u32], weight: impl Fn(u16) -> f32) -> MovedMesh {
    let weights = if ties.weights.is_empty() {
        Vec::new()
    } else {
        point_of.iter().map(|&p| tidy(ties.weights[p as usize])).collect()
    };
    let shapes = ties.shifts.iter().map(|shift| {
        let by: HashMap<u32, Vec3> =
            shift.points.iter().copied().zip(shift.by.iter().copied()).collect();
        let moved = (0..).zip(point_of).filter_map(|(i, p)| Some((i, *by.get(p)?)));
        GlbShape {
            name: rig.morphs[usize::from(shift.morph)].name.clone(),
            weight: weight(shift.morph),
            moved: moved.collect(),
        }
    });
    MovedMesh { weights, shapes: shapes.collect() }
}

/// Joints without weight have to be 0.
fn tidy(mut w: PointWeights) -> PointWeights {
    for (bone, weight) in w.bones.iter_mut().zip(w.weights) {
        *bone = if weight == 0 { 0 } else { *bone };
    }
    w
}

/// Reads a `.glb` file and returns the command that adds its contents to the scene, below one
/// new entity called `name`.
pub fn import_glb(scene: &Scene, data: &[u8], name: &str) -> Result<EngineCommand, GlbError> {
    Ok(add_file(scene, glb::import(data)?, name))
}

/// Returns the command that adds the content of a file to the scene, below one new entity called
/// `name`. Its last part restores that entity and then one for each node, in their order.
pub fn add_file<M: Into<MeshSource>>(scene: &Scene, file: GlbFile<M>, name: &str) -> EngineCommand {
    let GlbFile { nodes, images, rig, .. } = file;
    // Images, the rig and graphs share one number range.
    let first_image = scene.next_asset_id();
    let rig_id = RigId(first_image + images.len() as u64);
    let first_graph = rig_id.0 + u64::from(rig.is_some());
    let mut commands: Vec<EngineCommand> = images
        .into_iter()
        .zip(first_image..)
        .map(|(image, id)| EngineCommand::AddImage {
            id: Some(ImageId(id)),
            name: clean_name(&image.name),
            file: image.file,
        })
        .collect();
    let mut graphs: Vec<GlbMaterial> = Vec::new();
    let first = scene.next_id().0;
    // Whatever moves does so right away when the scene plays.
    let animator = rig.as_ref().map(|rig| Animator {
        clip: (!rig.clips.is_empty()).then_some(0),
        ..Animator::new(rig_id)
    });
    commands.extend(rig.map(|rig| EngineCommand::AddRig {
        id: Some(rig_id),
        name: clean_name(name),
        rig: Arc::new(rig),
    }));
    let root = EntityRecord {
        id: EntityId(first),
        parent: None,
        index: scene.roots().len(),
        entity: EntityDesc { animator, ..EntityDesc::empty(clean_name(name)) },
    };
    let mut child_counts = vec![0; nodes.len() + 1];
    let mut entities = vec![root];
    for (i, node) in nodes.into_iter().enumerate() {
        let parent = node.parent.map_or(0, |p| p + 1);
        let transform =
            Transform { translation: node.translation, rotation: node.rotation, scale: node.scale };
        let (mesh, material, material_graph) = node.mesh.map_or((None, None, None), |(mesh, m)| {
            // Entities with equal textured materials share one graph.
            let graph = (!m.textures.is_empty()).then(|| {
                let known = graphs.iter().position(|g| *g == m).unwrap_or_else(|| {
                    let graph =
                        aether_dcc::graph_from_glb(&m, |i| Some(ImageId(first_image + i as u64)));
                    let id = first_graph + graphs.len() as u64;
                    commands.push(EngineCommand::CreateGraph {
                        id: Some(GraphId(id)),
                        name: clean_name(&format!("{} material", node.name)),
                        graph: Arc::new(graph),
                    });
                    graphs.push(m.clone());
                    graphs.len() - 1
                });
                GraphId(first_graph + known as u64)
            });
            let material = Material {
                base_color: m.base_color,
                metallic: m.metallic,
                roughness: m.roughness,
                emissive: m.emissive,
                emissive_strength: m.emissive_strength,
                opacity: m.opacity,
                surface: m.surface,
                vertex_colors: m.vertex_colors,
            };
            (Some(mesh.into()), Some(material), graph)
        });
        entities.push(EntityRecord {
            id: EntityId(first + 1 + i as u64),
            parent: Some(EntityId(first + parent as u64)),
            index: child_counts[parent],
            entity: EntityDesc {
                mesh,
                material,
                material_graph,
                skin: node.skin.map(|skin| Skinned { rig: rig_id, skin }),
                attachment: node.bone.map(|bone| Attachment { rig: rig_id, bone }),
                light: node.light.map(Into::into),
                camera: node.camera.map(Into::into),
                ..EntityDesc::empty(clean_name(&node.name)).at(transform)
            },
        });
        child_counts[parent] += 1;
    }
    let label = format!("Import {name}");
    commands.push(EngineCommand::Restore { entities });
    EngineCommand::Batch { label, commands }
}

/// A name that entities and assets can have.
pub fn clean_name(name: &str) -> String {
    let name: String = name.trim().chars().take(128).collect();
    if name.is_empty() { "Imported".to_owned() } else { name }
}

impl From<Light> for GlbLight {
    fn from(l: Light) -> Self {
        let kind = match l.kind {
            LightKind::Directional => GlbLightKind::Directional,
            LightKind::Point { range } => GlbLightKind::Point { range },
            LightKind::Spot { range, angle_degrees, blend } => {
                GlbLightKind::Spot { range, angle_degrees, blend }
            }
            LightKind::Area { range, width, height, round } => {
                GlbLightKind::Area { range, width, height, round }
            }
        };
        let (casts_shadow, radius) = (l.casts_shadow, l.radius);
        Self { color: l.color, intensity: l.intensity, kind, casts_shadow, radius }
    }
}

impl From<GlbLight> for Light {
    fn from(l: GlbLight) -> Self {
        let kind = match l.kind {
            GlbLightKind::Directional => LightKind::Directional,
            GlbLightKind::Point { range } => LightKind::Point { range },
            GlbLightKind::Spot { range, angle_degrees, blend } => {
                LightKind::Spot { range, angle_degrees, blend }
            }
            GlbLightKind::Area { range, width, height, round } => {
                LightKind::Area { range, width, height, round }
            }
        };
        let (casts_shadow, radius) = (l.casts_shadow, l.radius);
        Self { kind, color: l.color, intensity: l.intensity, casts_shadow, radius }
    }
}

impl From<Camera> for GlbCamera {
    fn from(c: Camera) -> Self {
        let Camera { fov_y_degrees, near, far, ortho_height } = c;
        let far = far.or(ortho_height.map(|_| Camera::FLAT_FAR));
        Self { fov_y_degrees, near, far, ortho_height }
    }
}

impl From<GlbCamera> for Camera {
    fn from(c: GlbCamera) -> Self {
        let GlbCamera { fov_y_degrees, near, far, ortho_height } = c;
        Self { fov_y_degrees, near, far, ortho_height }
    }
}

impl From<Material> for GlbMaterial {
    fn from(m: Material) -> Self {
        Self {
            base_color: m.base_color.clamp(Vec3::ZERO, Vec3::ONE),
            metallic: m.metallic,
            roughness: m.roughness,
            emissive: m.emissive,
            emissive_strength: m.emissive_strength,
            opacity: m.opacity,
            surface: m.surface,
            vertex_colors: m.vertex_colors,
            ..Self::default()
        }
    }
}
