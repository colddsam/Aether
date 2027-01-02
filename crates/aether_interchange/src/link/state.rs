//! What each side has, as one checksum for each part of each thing. Both sides are brought into
//! the same form first, so equal content has equal checksums.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use aether_asset::SurfaceMode;
use aether_asset::pak::hash;
use aether_asset::rig::{Channel, Rig};
use aether_core::{
    Attachment, Body, Camera, Collider, Driven, EntityId, GraphId, Light, LightKind, Link,
    LinkedItem, LinkedKind, LinkedPart, RigId, Scene, Transform,
};
use aether_dcc::MeshDocument;
use glam::{Quat, Vec3};

use super::gameplay;
use super::package::*;
use super::shape::{self, Part};
use crate::Error;

/// Checksums by the name of the part, such as `transform` or `clip:Walk`.
pub(super) type Fields = BTreeMap<String, String>;

pub(super) const CLIP: &str = "clip:";
/// A bone for points that no bone moves. Other programs never see it.
pub(super) const STILL: &str = "(still)";

/// Half of a SHA-256 is plenty to tell versions apart.
pub(crate) fn sum(data: impl AsRef<[u8]>) -> String {
    let mut text = hash(data.as_ref());
    text.truncate(32);
    text
}

pub(super) fn near(v: f32) -> i64 {
    // Hundredths of a millimetre, so that rounding on the way does not look like an edit.
    (f64::from(v) * 1e5).round() as i64
}

fn place(t: &Transform) -> String {
    // A rotation and its negative are the same.
    let r = t.rotation.to_array();
    let is_negative = [r[3], r[0], r[1], r[2]].iter().find(|v| v.abs() > 1e-4) < Some(&0.0);
    let sign = if is_negative { -1.0 } else { 1.0 };
    let numbers = t.translation.to_array().into_iter().chain(t.scale.to_array());
    format!("{:?}", numbers.chain(r.map(|v| v * sign)).map(near).collect::<Vec<_>>())
}

pub(super) fn unit(t: Transform) -> Transform {
    let is_fine = t.rotation.is_finite() && t.rotation.length_squared() > 1e-12;
    let fix = |v: Vec3, other: Vec3| if v.is_finite() { v } else { other };
    Transform {
        translation: fix(t.translation, Vec3::ZERO),
        rotation: if is_fine { t.rotation.normalize() } else { Quat::IDENTITY },
        scale: fix(t.scale, Vec3::ONE),
    }
}

// Materials.

/// `image` gives the content of an image by its number.
fn material_sum(m: &Material, image: impl Fn(usize) -> Option<String>) -> String {
    let colors = [m.base_color, m.emissive].map(|c| c.to_array().map(near));
    let numbers = [m.metallic, m.roughness, m.emissive_strength, m.normal_scale].map(near);
    // Without a map, its strength means nothing.
    let has_normal = m.textures.contains_key("normal");
    let numbers = if has_normal { &numbers[..] } else { &numbers[..3] };
    let textures: Vec<_> = m.textures.iter().map(|(k, i)| (k, image(*i))).collect();
    sum(format!("{colors:?}{numbers:?}{textures:?}"))
}

/// How see-through a material is, and what of its mesh it uses. Empty if that is nothing special.
pub(super) const SURFACE: &str = "surface";

fn surface_sum(m: &Material) -> String {
    let mut second: Vec<&String> =
        m.second_uvs.iter().filter(|t| m.textures.contains_key(*t)).collect();
    second.sort();
    // Nothing shines through what is opaque, whatever the number says.
    let opacity = if m.surface.is_opaque() { near(1.0) } else { near(m.opacity) };
    let mode = match m.surface {
        SurfaceMode::Opaque => String::new(),
        SurfaceMode::Mask { cutoff } => format!("mask{}", near(cutoff)),
        SurfaceMode::Blend => "blend".to_owned(),
    };
    if mode.is_empty() && !m.vertex_colors && second.is_empty() {
        return String::new();
    }
    sum(format!("{mode}{opacity}{}{second:?}", m.vertex_colors))
}

pub(super) fn theirs_of_material(m: &Material, images: &[Image]) -> Fields {
    let image = |i: usize| images.get(i).map(|i| sum(i.file.data()));
    [
        ("name".into(), sum(&m.name)),
        ("values".into(), material_sum(m, image)),
        (SURFACE.into(), surface_sum(m)),
    ]
    .into()
}

/// A material graph as other programs see it, and what they cannot see.
pub(super) fn material_of(
    scene: &Scene,
    graph: GraphId,
    images: &mut Vec<Image>,
) -> Option<(Material, Vec<&'static str>)> {
    let asset = scene.graph(graph)?;
    let (m, lost) = aether_dcc::graph_to_glb(&asset.graph, |id| {
        let Some(asset) = scene.image(id) else { return usize::MAX };
        let known = images.iter().position(|i| i.file.data() == asset.file.data());
        known.unwrap_or_else(|| {
            images.push(Image { name: asset.name.clone(), file: asset.file.clone() });
            images.len() - 1
        })
    });
    let t = &m.textures;
    let textures = [
        ("base_color", t.base_color),
        ("metallic_roughness", t.metallic_roughness),
        ("normal", t.normal),
        ("occlusion", t.occlusion),
        ("emissive", t.emissive),
    ];
    let on = t.on_second;
    let second = [
        ("base_color", on.base_color),
        ("metallic_roughness", on.metallic_roughness),
        ("normal", on.normal),
        ("occlusion", on.occlusion),
        ("emissive", on.emissive),
    ];
    let textures = textures
        .into_iter()
        .filter_map(|(name, image)| Some((name.to_owned(), image.filter(|&i| i != usize::MAX)?)));
    let material = Material {
        name: asset.name.clone(),
        base_color: m.base_color,
        metallic: m.metallic,
        roughness: m.roughness,
        emissive: m.emissive,
        emissive_strength: m.emissive_strength,
        normal_scale: m.normal_scale,
        textures: textures.collect(),
        opacity: m.opacity,
        surface: m.surface,
        vertex_colors: m.vertex_colors,
        second_uvs: second.iter().filter(|s| s.1).map(|s| s.0.to_owned()).collect(),
        ..Material::default()
    };
    Some((material, lost))
}

fn ours_of_material(scene: &Scene, graph: GraphId) -> Option<Fields> {
    let mut images = Vec::new();
    let (m, lost) = material_of(scene, graph, &mut images)?;
    let mut fields = theirs_of_material(&m, &images);
    if !lost.is_empty() {
        // Edits of procedural nodes have to count as well.
        let graph = serde_json::to_string(&scene.graph(graph)?.graph).ok()?;
        fields.insert("values".into(), sum(graph));
    }
    Some(fields)
}

// Bones and clips.

fn bones_sum<'a>(bones: impl Iterator<Item = (&'a str, &'a str, Transform)>) -> String {
    let bones: Vec<_> = bones
        .filter(|(name, ..)| *name != STILL)
        .map(|(name, parent, rest)| (name, parent, place(&unit(rest))))
        .collect();
    sum(format!("{bones:?}"))
}

fn clip_sum(channels: impl Iterator<Item = ChannelInfo>) -> String {
    let mut channels: Vec<_> = channels
        .map(|c| {
            let numbers = |v: &[f32]| v.iter().map(|v| near(*v)).collect::<Vec<_>>();
            let curve = format!("{:?}", c.curve);
            (c.target, c.property, curve, numbers(&c.times), numbers(&c.values))
        })
        .collect();
    channels.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    sum(format!("{channels:?}"))
}

fn theirs_of_rig(rig: &Skeleton) -> Fields {
    let parent = |b: &BoneInfo| {
        b.parent.and_then(|p| rig.bones.get(usize::from(p))).map_or("", |p| p.name.as_str())
    };
    let bones = rig.bones.iter().map(|b| (b.name.as_str(), parent(b), b.rest));
    let mut fields: Fields = [("bones".into(), bones_sum(bones))].into();
    for clip in &rig.clips {
        fields.insert(format!("{CLIP}{}", clip.name), clip_sum(clip.channels.iter().cloned()));
    }
    fields
}

pub(super) fn channel_of(rig: &Rig, c: &Channel) -> Option<ChannelInfo> {
    let target = match Moved::from(c.property) {
        Moved::Weight => rig.morphs.get(usize::from(c.bone)).map(|m| &m.name),
        _ => rig.bones.get(usize::from(c.bone)).map(|b| &b.name),
    };
    Some(ChannelInfo {
        target: target?.clone(),
        property: c.property.into(),
        curve: c.interpolation.into(),
        times: c.times.clone(),
        values: c.values.clone(),
    })
}

pub(super) fn rest_of(bone: &aether_asset::rig::Bone) -> Transform {
    let r = bone.rest;
    Transform { translation: r.translation, rotation: r.rotation, scale: r.scale }
}

fn ours_of_rig(scene: &Scene, id: RigId) -> Option<Fields> {
    let rig = &scene.rig(id)?.rig;
    let parent = |b: &aether_asset::rig::Bone| {
        b.parent.and_then(|p| rig.bones.get(usize::from(p))).map_or("", |p| p.name.as_str())
    };
    let bones = rig.bones.iter().map(|b| (b.name.as_str(), parent(b), rest_of(b)));
    let mut fields: Fields = [("bones".into(), bones_sum(bones))].into();
    for clip in &rig.clips {
        let channels = clip.channels().iter().filter_map(|c| channel_of(rig, c));
        fields.insert(format!("{CLIP}{}", clip.name), clip_sum(channels));
    }
    Some(fields)
}

// Objects.

/// Checksums of meshes by their stamp: a stamp never means another shape.
static KNOWN: Mutex<BTreeMap<u64, [String; 2]>> = Mutex::new(BTreeMap::new());
const MOST_KNOWN: usize = 20_000;

/// Colours and further sets of UVs of a mesh. Empty if it has none.
pub(super) const CORNERS: &str = "corners";

fn corner_sum(mesh: &MeshDocument) -> String {
    if mesh.more_uvs.is_empty() && mesh.colors.is_empty() {
        return String::new();
    }
    let numbers = |v: &[f32]| v.iter().map(|v| near(*v)).collect::<Vec<_>>();
    sum(format!("{:?}{:?}", numbers(&mesh.more_uvs), numbers(&mesh.colors)))
}

/// The same for all parts of an object.
fn corners_sum(parts: impl Iterator<Item = (u32, String)>) -> String {
    let parts: Vec<_> = parts.filter(|(_, sum)| !sum.is_empty()).collect();
    if parts.is_empty() { String::new() } else { sum(format!("{parts:?}")) }
}

fn part_sum(mesh: &MeshDocument, joints: &[&str], shapes: &[&str]) -> String {
    let ties = mesh.ties.clone().unwrap_or_default();
    let (more_uvs, colors) = (Vec::new(), Vec::new());
    let body = MeshDocument { ties: None, more_uvs, colors, ..mesh.clone() };
    let body = serde_json::to_string(&body).unwrap_or_default();
    let has_weights = !ties.weights.is_empty();
    // Which number a bone has does not matter, only which one it is.
    let name = |b: u32| joints.get(b as usize).copied().unwrap_or("");
    let weights: Vec<_> = ties
        .rows()
        .filter(|_| has_weights)
        .map(|(b, w)| {
            let mut tie: Vec<_> =
                b.iter().zip(w).filter(|(_, w)| **w > 0).map(|(&b, &w)| (name(b), w)).collect();
            tie.sort_unstable();
            tie
        })
        .collect();
    let mut moved: Vec<_> = (ties.shapes.iter())
        .filter(|s| !s.verts.is_empty())
        .map(|s| {
            let by: Vec<i64> = s.shifts.iter().map(|v| near(*v)).collect();
            (shapes.get(usize::from(s.morph)).copied().unwrap_or(""), &s.verts, by)
        })
        .collect();
    moved.sort();
    sum(format!("{body}{weights:?}{moved:?}"))
}

fn mesh_sum(parts: impl Iterator<Item = (u32, String)>, to_rig: Option<glam::Affine3A>) -> String {
    let parts: Vec<_> = parts.collect();
    let to_rig = to_rig.map(|m| m.to_cols_array().map(near));
    sum(format!("{parts:?}{to_rig:?}"))
}

/// Which material each used slot has.
fn materials_sum<'a>(slots: impl Iterator<Item = (u32, &'a str)>) -> String {
    sum(format!("{:?}", slots.collect::<Vec<_>>()))
}

/// Empty if there is none, so that lights can come and go.
fn light_sum(light: Option<&Light>) -> String {
    let Some(light) = light else { return String::new() };
    // Suns and points give the same text as before there were others.
    let (range, shape) = match light.kind {
        LightKind::Directional => (None, String::new()),
        LightKind::Point { range } => (Some(range), String::new()),
        LightKind::Spot { range, angle_degrees, blend } => {
            (Some(range), format!("spot{:?}", [angle_degrees, blend].map(near)))
        }
        LightKind::Area { range, width, height, round } => {
            (Some(range), format!("area{:?}{round}", [width, height].map(near)))
        }
    };
    let (range, color) = (range.map(near), light.color.to_array().map(near));
    // Only what is not as usual, so that links from before shadows still agree.
    let shadow = if light.casts_shadow { "" } else { "unshadowed" };
    let radius = Some(light.radius).filter(|r| *r != 0.0).map(near);
    let radius = radius.map_or(String::new(), |r| format!("radius{r:?}"));
    sum(format!("{range:?}{color:?}{}{shape}{shadow}{radius}", near(light.intensity)))
}

fn camera_sum(camera: Option<&Camera>) -> String {
    let Some(c) = camera else { return String::new() };
    let mut text = format!("{:?}", [c.fov_y_degrees, c.near].map(near));
    if c.far.is_some() || c.ortho_height.is_some() {
        // The angle of orthographic cameras has no effect, and not every program keeps it.
        let angle = if c.ortho_height.is_some() { 0.0 } else { c.fov_y_degrees };
        let end = c.far.or(c.ortho_height.map(|_| Camera::FLAT_FAR));
        text = format!(
            "{:?}{:?}",
            [angle, c.near].map(near),
            [end, c.ortho_height].map(|v| v.map(near))
        );
    }
    sum(text)
}

/// The object whose movement a thing belongs to: itself, or for the clips of a light or camera
/// that.
pub(super) fn led_object<'a>(link: &Link, id: &'a str, item: &LinkedItem) -> Option<&'a str> {
    match item.kind {
        LinkedKind::Object => Some(id),
        LinkedKind::Rig => {
            let object = id.strip_suffix("/rig")?;
            link.items.get(object)?.holder.map(|_| object)
        }
        _ => None,
    }
}

/// Whether a part says where something is in the course of time.
pub(super) fn is_movement(kind: LinkedKind, field: &str) -> bool {
    kind == LinkedKind::Rig || field == "transform"
}

/// How an object takes part in the physics simulation. Only programs that know bodies share it.
pub(super) const BODY: &str = "body";

/// Empty if there is none, so that bodies can come and go.
fn body_sum(body: Option<&Body>) -> String {
    let Some(b) = body else { return String::new() };
    let shape = match b.collider {
        Collider::Sphere { radius } => vec![radius],
        Collider::Box { half_size } => half_size.to_array().to_vec(),
        Collider::Capsule { radius, half_height } => vec![radius, half_height],
        Collider::Decomposed { max_pieces } => vec![max_pieces as f32],
        Collider::Auto | Collider::ConvexHull | Collider::Mesh => Vec::new(),
    };
    let values = [
        b.friction,
        b.static_friction,
        b.restitution,
        b.linear_damping,
        b.angular_damping,
        b.gravity_scale,
    ];
    let shape: Vec<i64> = shape.into_iter().map(near).collect();
    let (kind, name, mass) = (b.kind.name(), b.collider.name(), b.mass.map(near));
    sum(format!("{kind}{name}{shape:?}{mass:?}{:?}{}", values.map(near), b.sensor))
}

/// Who moves an object that more than its clips can move.
pub(super) const DRIVEN: &str = "driven";

pub(super) fn leader(driven: &Driven) -> String {
    if driven.muted { "aether" } else { "other" }.to_owned()
}

fn parent_text(kind: char, id: &str, bone: &str) -> String {
    sum(format!("{kind}:{id}:{bone}"))
}

/// What a package says about an object. `parts` are those of its mesh, if it brought one, and
/// `slots` those that are known otherwise.
fn theirs_of_object(o: &Object, parts: Option<&[Part]>, slots: &[u32]) -> Fields {
    let parent = match (&o.parent, o.collections.first()) {
        (Some(parent), _) => parent_text('o', parent, o.bone.as_deref().unwrap_or("")),
        (None, Some(collection)) => parent_text('c', collection, ""),
        (None, None) => parent_text('-', "", ""),
    };
    let mut fields: Fields = [
        ("name".into(), sum(&o.name)),
        ("parent".into(), parent),
        ("transform".into(), sum(place(&unit(o.transform)))),
        ("visible".into(), sum([u8::from(o.visible)])),
        ("light".into(), light_sum(o.light.as_ref())),
        ("camera".into(), camera_sum(o.camera.as_ref())),
    ]
    .into();
    fields.extend(o.driven.as_ref().map(|d| (DRIVEN.into(), leader(d))));
    let used: Vec<u32> = parts.map_or(slots.to_vec(), |p| p.iter().map(|p| p.slot).collect());
    if !used.is_empty() {
        let material = |s: &u32| (*s, o.materials.get(*s as usize).map_or("", String::as_str));
        fields.insert("materials".into(), materials_sum(used.iter().map(material)));
    }
    if let (Some(shape), Some(parts)) = (&o.mesh, parts) {
        let joints: Vec<&str> = shape.joints.iter().map(String::as_str).collect();
        let shapes: Vec<&str> = shape.shapes.iter().map(|s| s.name.as_str()).collect();
        let corners = corners_sum(parts.iter().map(|p| (p.slot, corner_sum(&p.mesh))));
        fields.insert(CORNERS.into(), corners);
        let parts = parts.iter().map(|p| (p.slot, part_sum(&p.mesh, &joints, &shapes)));
        let to_rig = shape.to_rig.filter(|_| o.rig.is_some());
        let to_rig = to_rig.map(|m| glam::Affine3A::from_cols_array(&m));
        fields.insert("mesh".into(), mesh_sum(parts, to_rig));
    } else if !o.same_mesh {
        fields.insert(CORNERS.into(), String::new());
        fields.insert("mesh".into(), String::new());
    }
    fields
}

/// The name that a bone of a skin has in packages.
pub(super) fn joint_name(name: &str) -> &str {
    if name == STILL { "" } else { name }
}

/// The way from the mesh of an entity to its skeleton at rest.
pub(super) fn to_rig(scene: &Scene, entity: EntityId) -> Option<glam::Affine3A> {
    let skin = scene.skin(entity)?;
    Some(scene.rig(skin.rig)?.rig.skins.get(skin.skin as usize)?.to_mesh.inverse())
}

/// The mesh of an entity with its weights and shapes. Bones and shapes have the numbers of the
/// returned names.
pub(super) fn mesh_of(
    scene: &Scene,
    entity: EntityId,
) -> Option<(MeshDocument, Vec<String>, Vec<ShapeInfo>)> {
    let source = scene.mesh(entity)?;
    let mut doc = shape::document(&source)?;
    let skin = scene.skin(entity).and_then(|s| {
        let rig = &scene.rig(s.rig)?.rig;
        Some((rig, rig.skins.get(s.skin as usize)?))
    });
    let Some((rig, skin)) = skin else {
        doc.ties = None;
        return Some((doc, Vec::new(), Vec::new()));
    };
    if doc.ties.is_none()
        && let Some(mesh) = source.custom()
    {
        // The points of a skin leave out those without a face.
        let mut mesh = (**mesh).clone();
        if mesh.set_ties(&skin.ties) {
            doc = shape::document(&mesh.into())?;
        }
    }
    let joints = skin.bones.iter().filter_map(|&b| rig.bones.get(usize::from(b)));
    let joints = joints.map(|b| joint_name(&b.name).to_owned()).collect();
    let mut shapes = Vec::new();
    if let Some(ties) = &mut doc.ties {
        ties.shapes.retain(|s| usize::from(s.morph) < rig.morphs.len());
        for s in &mut ties.shapes {
            let morph = &rig.morphs[usize::from(s.morph)];
            s.morph = shapes.len() as u16;
            shapes.push(ShapeInfo { name: morph.name.clone(), rest: morph.rest });
        }
    }
    Some((doc, joints, shapes))
}

/// The mesh, and its colours and further UVs.
fn ours_of_part(scene: &Scene, part: &LinkedPart) -> Option<[String; 2]> {
    let source = scene.mesh(part.entity)?;
    let compute = || {
        let (doc, joints, shapes) = mesh_of(scene, part.entity)?;
        let joints: Vec<&str> = joints.iter().map(String::as_str).collect();
        let shapes: Vec<&str> = shapes.iter().map(|s| s.name.as_str()).collect();
        Some([part_sum(&doc, &joints, &shapes), corner_sum(&doc)])
    };
    // What a skin adds is not in the stamp.
    let Some(stamp) = source.stamp().filter(|_| scene.skin(part.entity).is_none()) else {
        return compute();
    };
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = known().get(&stamp) {
        return Some(found.clone());
    }
    let new = compute()?;
    let mut known = known();
    if known.len() >= MOST_KNOWN {
        known.pop_first();
    }
    known.insert(stamp, new.clone());
    Some(new)
}

/// How an entity hangs on another one.
pub(super) struct Place {
    pub parent: Option<EntityId>,
    pub attachment: Option<Attachment>,
    pub transform: Transform,
}

/// Finds things of a link by what they are here.
pub(super) struct Index<'a> {
    of_entity: HashMap<EntityId, (char, &'a str)>,
    of_graph: HashMap<u64, &'a str>,
    holders: HashSet<EntityId>,
    root: Option<EntityId>,
}

impl<'a> Index<'a> {
    pub fn new(link: &'a Link) -> Self {
        let mut index = Self {
            of_entity: HashMap::new(),
            of_graph: HashMap::new(),
            holders: link.items.values().filter_map(|i| i.holder).collect(),
            root: link.root,
        };
        for (id, item) in &link.items {
            let kind = match item.kind {
                LinkedKind::Object => 'o',
                LinkedKind::Collection => 'c',
                LinkedKind::Material => {
                    index.of_graph.extend(item.asset.map(|a| (a, id.as_str())));
                    continue;
                }
                LinkedKind::Rig => continue,
            };
            let parts = item.parts.iter().map(|p| p.entity);
            index.of_entity.extend(
                parts.chain(item.entity).chain(item.holder).map(|e| (e, (kind, id.as_str()))),
            );
        }
        index
    }

    /// The kind and ID of what an entity belongs to.
    pub fn entity(&self, id: EntityId) -> Option<(char, &'a str)> {
        self.of_entity.get(&id).copied()
    }

    pub fn material(&self, id: GraphId) -> Option<&'a str> {
        self.of_graph.get(&id.0).copied()
    }

    /// How an entity hangs in the other program, which does not know what holds moving lights and
    /// cameras.
    pub fn place(&self, scene: &Scene, id: EntityId) -> Place {
        let mut place = Place {
            parent: scene.parent(id),
            attachment: scene.attachment(id),
            transform: scene.transform(id).unwrap_or(Transform::IDENTITY),
        };
        while let Some(holder) = place.parent.filter(|p| self.holders.contains(p)) {
            let rest = place.attachment.and_then(|a| scene.resting_place(a)).unwrap_or_default();
            let above = scene.transform(holder).unwrap_or(Transform::IDENTITY);
            place = Place {
                parent: scene.parent(holder),
                attachment: scene.attachment(holder),
                transform: Transform::from_affine(
                    &(above.affine() * rest * place.transform.affine()),
                ),
            };
        }
        place
    }

    fn parent(&self, scene: &Scene, id: EntityId) -> String {
        let place = self.place(scene, id);
        let parent = place.parent.filter(|p| Some(*p) != self.root);
        let Some(parent) = parent else { return parent_text('-', "", "") };
        let bone = place
            .attachment
            .and_then(|a| Some(scene.rig(a.rig)?.rig.bones.get(usize::from(a.bone))?.name.clone()));
        match self.entity(parent) {
            Some((kind, id)) => parent_text(kind, id, bone.as_deref().unwrap_or("")),
            None => parent_text('e', &parent.to_string(), ""),
        }
    }

    /// What the scene has for a thing, or `None` if it was deleted.
    pub fn ours(&self, scene: &Scene, item: &LinkedItem) -> Option<Fields> {
        match item.kind {
            LinkedKind::Material => ours_of_material(scene, GraphId(item.asset?)),
            LinkedKind::Rig => ours_of_rig(scene, RigId(item.asset?)),
            LinkedKind::Collection => {
                let id = item.entity.filter(|e| scene.contains(*e))?;
                let name = sum(scene.name(id)?.to_string());
                Some([("name".into(), name), ("parent".into(), self.parent(scene, id))].into())
            }
            LinkedKind::Object => {
                let id = item.entity.filter(|e| scene.contains(*e))?;
                let desc = scene.describe(id)?;
                let mut fields: Fields = [
                    ("name".into(), sum(&desc.name)),
                    ("parent".into(), self.parent(scene, id)),
                    ("transform".into(), sum(place(&unit(self.place(scene, id).transform)))),
                    ("visible".into(), sum([u8::from(desc.visible)])),
                    ("light".into(), light_sum(desc.light.as_ref())),
                    ("camera".into(), camera_sum(desc.camera.as_ref())),
                    (BODY.into(), body_sum(desc.body.as_ref())),
                ]
                .into();
                fields.extend(gameplay::ours(scene, self, &desc));
                fields.extend(item.driven.as_ref().map(|d| (DRIVEN.into(), leader(d))));
                let shown = || item.parts.iter().filter(|p| scene.has_mesh(p.entity));
                let materials: Vec<(u32, String)> =
                    shown().map(|p| (p.slot, self.material_name(scene, p.entity))).collect();
                if materials.is_empty() {
                    fields.insert("mesh".into(), String::new());
                    fields.insert(CORNERS.into(), String::new());
                    return Some(fields);
                }
                let texts = materials.iter().map(|(slot, id)| (*slot, id.as_str()));
                fields.insert("materials".into(), materials_sum(texts));
                let parts: Vec<(u32, [String; 2])> =
                    shown().filter_map(|p| Some((p.slot, ours_of_part(scene, p)?))).collect();
                let of = |i: usize| parts.iter().map(move |(slot, s)| (*slot, s[i].clone()));
                fields.insert(CORNERS.into(), corners_sum(of(1)));
                let to_rig = shown().next().and_then(|p| to_rig(scene, p.entity));
                fields.insert("mesh".into(), mesh_sum(of(0), to_rig));
                Some(fields)
            }
        }
    }

    /// The ID of the material that an entity shows, or a text for one that is not shared.
    fn material_name(&self, scene: &Scene, id: EntityId) -> String {
        match (scene.material_graph(id), scene.material(id)) {
            (Some(graph), _) => {
                self.material(graph).map_or_else(|| format!("graph {graph}"), str::to_owned)
            }
            (None, Some(m)) if m != aether_core::Material::default() => format!("{m:?}"),
            _ => String::new(),
        }
    }
}

/// A package with all that is worked out from it once.
pub(super) struct Theirs {
    pub fields: BTreeMap<String, Fields>,
    /// Meshes by the ID of their object.
    pub parts: HashMap<String, Vec<Part>>,
}

impl Theirs {
    pub fn new(package: &Package, link: &Link) -> Result<Self, Error> {
        let mut fields = BTreeMap::new();
        for c in &package.collections {
            let parent = match &c.parent {
                Some(parent) => parent_text('c', parent, ""),
                None => parent_text('-', "", ""),
            };
            let of = [("name".into(), sum(&c.name)), ("parent".into(), parent)];
            fields.insert(c.id.clone(), of.into());
        }
        for m in &package.materials {
            let mut of = theirs_of_material(m, &package.images);
            of.retain(|f, _| package.knows(f));
            fields.insert(m.id.clone(), of);
        }
        for r in &package.rigs {
            fields.insert(r.id.clone(), theirs_of_rig(r));
        }
        let mut parts = HashMap::new();
        for o in &package.objects {
            let own = o.mesh.as_ref().map(shape::split).transpose()?;
            let known = link.items.get(&o.id).filter(|_| o.same_mesh);
            let slots: Vec<u32> =
                known.map(|i| i.parts.iter().map(|p| p.slot).collect()).unwrap_or_default();
            let mut of = theirs_of_object(o, own.as_deref(), &slots);
            of.insert(BODY.into(), body_sum(o.body.as_ref()));
            of.extend(gameplay::theirs(package, o));
            let agreed = link.items.get(&o.id).map(|i| &i.agreed);
            let is_news = |f: &String, sum: &String| {
                !(sum.is_empty() && package.shy.contains(f))
                    || agreed.is_some_and(|a| a.contains_key(f))
            };
            of.retain(|f, sum| package.knows(f) && is_news(f, sum));
            fields.insert(o.id.clone(), of);
            parts.extend(own.map(|own| (o.id.clone(), own)));
        }
        Ok(Self { fields, parts })
    }
}
