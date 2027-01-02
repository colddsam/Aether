//! OpenUSD stages as models. Prims become nodes; what only describes others, such as materials,
//! does not.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use aether_asset::SurfaceMode;
use aether_asset::rig::{BonePose, Channel, Interpolation, PointWeights, Property};
use aether_core::{Camera, Layers, Light, LightKind};
use aether_dcc::glb::GlbMaterial;
use aether_dcc::{MAX_UV_SETS, Shape};
use glam::{Affine3A, DMat4, DQuat, DVec3, EulerRot, Quat, Vec2, Vec3, Vec4};
use openusd::usd::{Attribute, Prim, PrimPredicate, Stage};
use openusd::vt::Value;

use super::files;
use crate::fbx::move_mesh;
use crate::model::{Mesh, MeshShape, ModelClip, ModelSkin, Node, Surface, polygons};
use crate::points::{self, Dot};
use crate::shading::{Input, Network, ShaderNode, kind_of};
use crate::{Error, Images, Model, Source, materialx};

const MAX_NODES: usize = 100_000;
const MAX_KEYS: usize = 100_000;

/// A choice that a file offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariantSet {
    /// Path of the prim.
    pub prim: String,
    pub name: String,
    pub options: Vec<String>,
    pub selected: Option<String>,
}

pub(super) struct Scene {
    /// Without the direction and unit of the file.
    pub model: Model,
    /// Turns and scales the content to metres with Y up.
    pub placement: BonePose,
    pub variants: Vec<VariantSet>,
    /// Meshes that are a child of their node, by the paths of both.
    pub mesh_prims: HashMap<String, String>,
    /// Paths of prims whose content is shared.
    pub instances: Vec<String>,
    /// Paths of prims that are parts of meshes.
    pub subsets: HashSet<String>,
    /// Paths of prims that are parts of the one above them.
    pub parts: HashSet<String>,
}

// Values of any precision.

pub(super) fn numbers(value: &Value) -> Vec<f64> {
    fn all<T: Clone + Into<[f32; N]>, const N: usize>(v: &[T]) -> Vec<f64> {
        v.iter().cloned().flat_map(|v| v.into().map(f64::from)).collect()
    }
    fn half<T: Clone, const N: usize>(v: &[T], read: fn(&T) -> [f64; N]) -> Vec<f64> {
        v.iter().flat_map(read).collect()
    }
    use openusd::vt::Value as V;
    match value {
        V::Bool(v) => vec![f64::from(u8::from(*v))],
        V::Int(v) => vec![(*v).into()],
        V::Uint(v) => vec![(*v).into()],
        V::Int64(v) => vec![*v as f64],
        V::IntVec(v) => v.iter().map(|v| (*v).into()).collect(),
        V::UintVec(v) => v.iter().map(|v| (*v).into()).collect(),
        V::Int64Vec(v) => v.iter().map(|v| *v as f64).collect(),
        V::Half(v) => vec![f64::from(*v)],
        V::HalfVec(v) => v.iter().map(|v| f64::from(*v)).collect(),
        V::Float(v) => vec![(*v).into()],
        V::FloatVec(v) => v.iter().map(|v| (*v).into()).collect(),
        V::Double(v) => vec![*v],
        V::DoubleVec(v) => v.clone(),
        V::Vec2f(v) => all(std::slice::from_ref(v)),
        V::Vec3f(v) => all(std::slice::from_ref(v)),
        V::Vec4f(v) => all(std::slice::from_ref(v)),
        V::Vec2fVec(v) => all(v),
        V::Vec3fVec(v) => all(v),
        V::Vec4fVec(v) => all(v),
        V::Vec2d(v) => vec![v.x, v.y],
        V::Vec3d(v) => vec![v.x, v.y, v.z],
        V::Vec4d(v) => vec![v.x, v.y, v.z, v.w],
        V::Vec2dVec(v) => half(v, |v| [v.x, v.y]),
        V::Vec3dVec(v) => half(v, |v| [v.x, v.y, v.z]),
        V::Vec2h(v) => vec![v.x.into(), v.y.into()],
        V::Vec3h(v) => vec![v.x.into(), v.y.into(), v.z.into()],
        V::Vec4h(v) => vec![v.x.into(), v.y.into(), v.z.into(), v.w.into()],
        V::Vec2hVec(v) => half(v, |v| [v.x.into(), v.y.into()]),
        V::Vec3hVec(v) => half(v, |v| [v.x.into(), v.y.into(), v.z.into()]),
        // Quaternions with the real part last.
        V::Quatf(q) => vec![q.x.into(), q.y.into(), q.z.into(), q.w.into()],
        V::Quatd(q) => vec![q.x, q.y, q.z, q.w],
        V::Quath(q) => vec![q.x.into(), q.y.into(), q.z.into(), q.w.into()],
        V::QuatfVec(v) => half(v, |q| [q.x.into(), q.y.into(), q.z.into(), q.w.into()]),
        V::QuatdVec(v) => half(v, |q| [q.x, q.y, q.z, q.w]),
        V::QuathVec(v) => half(v, |q| [q.x.into(), q.y.into(), q.z.into(), q.w.into()]),
        V::Matrix4d(m) => m.0.to_vec(),
        V::Matrix4dVec(v) => v.iter().flat_map(|m| m.0).collect(),
        _ => Vec::new(),
    }
}

fn texts(value: &Value) -> Vec<String> {
    match value {
        Value::Token(t) => vec![t.to_string()],
        Value::TokenVec(v) => v.iter().map(ToString::to_string).collect(),
        Value::String(t) => vec![t.clone()],
        Value::StringVec(v) => v.clone(),
        Value::AssetPath(p) => vec![p.resolved_path().unwrap_or(p.as_str()).replace('\\', "/")],
        _ => Vec::new(),
    }
}

/// The value while nothing plays: the usual one, or else the first of the animation.
fn value(attribute: &Attribute) -> Option<Value> {
    if let Ok(Some(value)) = attribute.get::<Value>() {
        return Some(value);
    }
    let first = *attribute.time_sample_times().ok()?.first()?;
    value_at(attribute, first)
}

fn value_at(attribute: &Attribute, time: f64) -> Option<Value> {
    attribute.get_at::<Value>(openusd::usd::TimeCode::new(time)).ok()?
}

fn list(prim: &Prim, name: &str) -> Vec<f64> {
    value(&prim.attribute(name)).map(|v| numbers(&v)).unwrap_or_default()
}

fn number(prim: &Prim, name: &str) -> Option<f64> {
    list(prim, name).first().copied().filter(|v| v.is_finite())
}

fn names(prim: &Prim, name: &str) -> Vec<String> {
    value(&prim.attribute(name)).map(|v| texts(&v)).unwrap_or_default()
}

fn vec3s(numbers: &[f64]) -> Vec<Vec3> {
    numbers.as_chunks::<3>().0.iter().map(|v| DVec3::from(*v).as_vec3()).collect()
}

fn type_of(prim: &Prim) -> String {
    prim.type_name().ok().flatten().map(|t| t.to_string()).unwrap_or_default()
}

fn targets(prim: &Prim, name: &str) -> Vec<String> {
    let found = prim.relationship(name).targets().unwrap_or_default();
    found.iter().map(ToString::to_string).collect()
}

/// The nearest prim from here up that says something about a relationship.
fn inherited(prim: &Prim, name: &str) -> Vec<String> {
    let mut at = Some(prim.clone());
    while let Some(prim) = at {
        let found = targets(&prim, name);
        if !found.is_empty() {
            return found;
        }
        at = prim.parent();
    }
    Vec::new()
}

struct Reader<'a> {
    stage: Stage,
    model: Model,
    images: Images<'a>,
    materials: HashMap<String, Option<usize>>,
    /// Meshes by the prim that all instances share.
    meshes: HashMap<String, Arc<Mesh>>,
    /// Names of primvars with further sets of UVs, and which set each is.
    uv_sets: HashMap<String, usize>,
    /// Joints of each skeleton: their names, nodes, and places when meshes were bound.
    skeletons: HashMap<String, Skeleton>,
    /// Nodes with skinned meshes, and their prims.
    skinned: Vec<(usize, Prim)>,
    clip: ModelClip,
    variants: Vec<VariantSet>,
    mesh_prims: HashMap<String, String>,
    instances: Vec<String>,
    subsets: HashSet<String>,
    parts: HashSet<String>,
    /// Kinds of prims that were left out.
    skipped: BTreeMap<String, usize>,
    start: f64,
    rate: f64,
    /// Metres of one unit.
    unit: f64,
}

struct Skeleton {
    joints: Vec<String>,
    nodes: Vec<usize>,
    binds: Vec<Affine3A>,
    prim: Prim,
}

pub(super) fn read(layers: &Layers, variants: &BTreeMap<String, String>) -> Result<Scene, Error> {
    let stage = files::open(layers, variants)?;
    let find = |path: &str| files::content(layers, path);
    let source = Source { name: &layers.root, data: &[], files: &find };
    let rate = stage.time_codes_per_second();
    let start = if stage.has_authored_time_code_range() { stage.start_time_code() } else { 0.0 };
    let unit = stage.stage_metadata("metersPerUnit").ok().flatten().map(|v| numbers(&v));
    let unit = unit.and_then(|v| v.first().copied()).filter(|v| v.is_finite() && *v > 0.0);
    // The standard says that a unit is a centimetre if nothing else is written.
    let unit = unit.unwrap_or(0.01);
    let mut reader = Reader {
        stage: stage.clone(),
        model: Model::default(),
        images: Images::new(&source),
        materials: HashMap::new(),
        meshes: HashMap::new(),
        uv_sets: HashMap::new(),
        skeletons: HashMap::new(),
        skinned: Vec::new(),
        clip: ModelClip { name: "Timeline".to_owned(), ..ModelClip::default() },
        variants: Vec::new(),
        mesh_prims: HashMap::new(),
        instances: Vec::new(),
        subsets: HashSet::new(),
        parts: HashSet::new(),
        skipped: BTreeMap::new(),
        start,
        rate: if rate.is_finite() && rate > 0.0 { rate } else { 24.0 },
        unit,
    };
    let root = stage.prim("/").map_err(Error::damaged)?;
    reader.children(&root, None, "/", 0)?;
    reader.finish()?;
    // Names of layers that were not found are known from collecting the files.
    let errors = stage.composition_errors();
    for error in errors.iter().take(20) {
        reader.model.warnings.push(format!("the layers do not fit together: {error}"));
    }
    if !reader.skipped.is_empty() {
        let kinds: Vec<String> =
            reader.skipped.iter().map(|(kind, count)| format!("{count} {kind}")).collect();
        reader
            .model
            .warnings
            .push(format!("these prims have no counterpart: {}", kinds.join(", ")));
    }
    let up = stage.stage_metadata("upAxis").ok().flatten().map(|v| texts(&v)).unwrap_or_default();
    let is_z_up = up.first().is_some_and(|u| u == "Z");
    let placement = BonePose {
        rotation: if is_z_up { crate::stl::upright() } else { Quat::IDENTITY },
        scale: Vec3::splat(unit as f32),
        ..BonePose::IDENTITY
    };
    let Reader { mut model, clip, variants, mesh_prims, instances, subsets, parts, .. } = reader;
    if !clip.channels.is_empty() || !clip.shapes.is_empty() {
        model.clips.push(clip);
    }
    Ok(Scene { model, placement, variants, mesh_prims, instances, subsets, parts })
}

/// A matrix as position, turn and size. The last value says whether something was lost.
fn pose_of(m: DMat4) -> (BonePose, bool) {
    let (scale, rotation, translation) = m.to_scale_rotation_translation();
    let is_usable = scale.is_finite() && rotation.is_finite() && scale.abs().min_element() > 1e-12;
    if !is_usable {
        let translation = m.w_axis.truncate();
        let translation = if translation.is_finite() { translation } else { DVec3::ZERO };
        return (
            BonePose { translation: translation.as_vec3(), ..BonePose::IDENTITY },
            m != DMat4::from_translation(translation),
        );
    }
    let back = DMat4::from_scale_rotation_translation(scale, rotation, translation);
    let size = m.to_cols_array().iter().fold(0.0f64, |a, b| a.max(b.abs()));
    let pose = BonePose {
        translation: translation.as_vec3(),
        rotation: rotation.as_quat().normalize(),
        scale: scale.as_vec3(),
    };
    (pose, !back.abs_diff_eq(m, size * 1e-4))
}

/// One step of a transform.
fn step(op: &str, v: &[f64]) -> Option<DMat4> {
    let kind = op.strip_prefix("xformOp:")?.split(':').next()?;
    let angle = |i: usize| v.get(i).map(|a| a.to_radians());
    let xyz = || Some(DVec3::new(*v.first()?, *v.get(1)?, *v.get(2)?));
    Some(match kind {
        "translate" => DMat4::from_translation(xyz()?),
        "scale" => DMat4::from_scale(xyz()?),
        "translateX" => DMat4::from_translation(DVec3::X * *v.first()?),
        "translateY" => DMat4::from_translation(DVec3::Y * *v.first()?),
        "translateZ" => DMat4::from_translation(DVec3::Z * *v.first()?),
        "scaleX" => DMat4::from_scale(DVec3::new(*v.first()?, 1.0, 1.0)),
        "scaleY" => DMat4::from_scale(DVec3::new(1.0, *v.first()?, 1.0)),
        "scaleZ" => DMat4::from_scale(DVec3::new(1.0, 1.0, *v.first()?)),
        "rotateX" => DMat4::from_rotation_x(angle(0)?),
        "rotateY" => DMat4::from_rotation_y(angle(0)?),
        "rotateZ" => DMat4::from_rotation_z(angle(0)?),
        "orient" => {
            let q = DQuat::from_array(*v.first_chunk::<4>()?);
            DMat4::from_quat(if q.length_squared() > 1e-12 {
                q.normalize()
            } else {
                DQuat::IDENTITY
            })
        }
        "transform" => DMat4::from_cols_array(v.first_chunk::<16>()?),
        _ => {
            let (x, y, z) = (angle(0)?, angle(1)?, angle(2)?);
            // The first letter is applied first, and glam wants the last one first.
            DMat4::from_quat(match kind {
                "rotateXYZ" => DQuat::from_euler(EulerRot::ZYX, z, y, x),
                "rotateXZY" => DQuat::from_euler(EulerRot::YZX, y, z, x),
                "rotateYXZ" => DQuat::from_euler(EulerRot::ZXY, z, x, y),
                "rotateYZX" => DQuat::from_euler(EulerRot::XZY, x, z, y),
                "rotateZXY" => DQuat::from_euler(EulerRot::YXZ, y, x, z),
                "rotateZYX" => DQuat::from_euler(EulerRot::XYZ, x, y, z),
                _ => return None,
            })
        }
    })
}

struct Transform {
    ops: Vec<(String, bool, Attribute)>,
    resets: bool,
}

impl Transform {
    fn of(prim: &Prim) -> Self {
        let mut out = Self { ops: Vec::new(), resets: false };
        for op in names(prim, "xformOpOrder") {
            if op == "!resetXformStack!" {
                out.ops.clear();
                out.resets = true;
                continue;
            }
            let (name, is_inverse) =
                op.strip_prefix("!invert!").map_or((op.as_str(), false), |name| (name, true));
            out.ops.push((name.to_owned(), is_inverse, prim.attribute(name)));
        }
        out
    }

    fn at(&self, time: Option<f64>) -> DMat4 {
        self.ops.iter().fold(DMat4::IDENTITY, |all, (name, is_inverse, attribute)| {
            let value = match time {
                Some(time) => value_at(attribute, time),
                None => value(attribute),
            };
            let step = value.and_then(|v| step(name, &numbers(&v)));
            let step = step.unwrap_or(DMat4::IDENTITY);
            all * if *is_inverse { step.inverse() } else { step }
        })
    }

    fn times(&self) -> Vec<f64> {
        let mut out = Vec::new();
        for (name, _, attribute) in &self.ops {
            let times = attribute.time_sample_times().unwrap_or_default();
            let turns = name.contains(":rotate") || name.contains(":orient");
            for pair in times.windows(2).filter(|_| turns) {
                // Angles change evenly, which turns do not, so there are keys in between.
                let count = ((pair[1] - pair[0]).abs()).ceil().clamp(1.0, 1000.0);
                let step = (pair[1] - pair[0]) / count;
                out.extend((1..count as usize).map(|i| pair[0] + step * i as f64));
            }
            out.extend(times);
        }
        out.retain(|t| t.is_finite());
        out.sort_by(f64::total_cmp);
        out.dedup();
        out.truncate(MAX_KEYS);
        out
    }
}

/// What a child is called in the scene.
fn below(label: &str, prim: &Prim) -> String {
    let path = prim.path().to_string();
    let name = path.rsplit('/').next().unwrap_or("");
    if label == "/" { format!("/{name}") } else { format!("{label}/{name}") }
}

/// Kinds of prims that describe others.
fn is_description(kind: &str) -> bool {
    matches!(
        kind,
        "Material"
            | "Shader"
            | "NodeGraph"
            | "GeomSubset"
            | "SkelAnimation"
            | "BlendShape"
            | "Backdrop"
            | "RenderSettings"
            | "RenderProduct"
            | "RenderVar"
            | "PhysicsScene"
            | "PhysicsCollisionGroup"
            | "Volume"
            | "OpenVDBAsset"
            | "Field3DAsset"
            | "GenericPrim"
    )
}

impl Reader<'_> {
    fn children(
        &mut self,
        prim: &Prim,
        parent: Option<usize>,
        label: &str,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > 256 {
            return Err(Error::Limit("the objects of the file are nested too deeply"));
        }
        let children = prim.filtered_children(PrimPredicate::DEFAULT_PROXIES);
        for child in children.map_err(Error::damaged)? {
            if names(&child, "aether:part").is_empty() {
                self.prim(&child, parent, &below(label, &child), depth + 1)?;
            } else if let Some(parent) = parent {
                self.part(&child, parent, &below(label, &child));
            }
        }
        Ok(())
    }

    /// Whether a scope only holds descriptions.
    fn is_shelf(&self, prim: &Prim) -> bool {
        let children = prim.filtered_children(PrimPredicate::DEFAULT_PROXIES).unwrap_or_default();
        !children.is_empty()
            && children.iter().all(|c| {
                let kind = type_of(c);
                is_description(&kind) || (matches!(&*kind, "Scope" | "") && self.is_shelf(c))
            })
    }

    fn prim(
        &mut self,
        prim: &Prim,
        parent: Option<usize>,
        label: &str,
        depth: usize,
    ) -> Result<(), Error> {
        let path = prim.path().to_string();
        // Copies that a prim makes of others have no path of their own.
        let has_path = path == label;
        if has_path {
            self.note_variants(prim, &path)?;
        }
        let kind = type_of(prim);
        if is_description(&kind) {
            return Ok(());
        }
        // The prim that our own files have around everything means nothing.
        let is_ours = prim
            .metadata::<Value>("customData")
            .is_ok_and(|v| matches!(v, Some(Value::Dictionary(d)) if d.contains_key("aetherRoot")));
        if is_ours {
            return self.children(prim, parent, label, depth);
        }
        if (kind == "Scope" || kind.is_empty()) && self.is_shelf(prim) {
            return Ok(());
        }
        if self.model.nodes.len() >= MAX_NODES {
            return Err(Error::Limit("the file has too many objects (at most 100000)"));
        }
        let title = prim.metadata::<Value>("displayName").ok().flatten().map(|v| texts(&v));
        let title = title.and_then(|t| t.into_iter().next()).filter(|t| !t.is_empty());
        let name = title.unwrap_or_else(|| path.rsplit('/').next().unwrap_or("Prim").to_owned());
        let i = self.model.nodes.len();
        let transform = Transform::of(prim);
        let mut node = Node::new(name, parent);
        let (pose, is_lost) = pose_of(transform.at(None));
        node.pose = pose;
        if is_lost {
            let warning = format!("{path}: its shear was left out");
            self.model.warnings.push(warning);
        }
        if transform.resets && parent.is_some() {
            self.model.warnings.push(format!("{path}: it follows its parent, unlike in the file"));
        }
        let purpose = names(prim, "purpose");
        let is_shown = !matches!(purpose.first().map(String::as_str), Some("guide" | "proxy"));
        node.visible =
            is_shown && names(prim, "visibility").first().is_none_or(|v| v != "invisible");
        node.prim = Some(label.to_owned());
        self.model.nodes.push(node);
        self.move_node(i, &transform);
        if has_path && prim.is_instance().unwrap_or(false) {
            self.instances.push(path.clone());
        }

        let mut is_open = true;
        match kind.as_str() {
            "Mesh" => self.mesh(prim, i, label),
            "Cube" | "Sphere" | "Cylinder" | "Cylinder_1" | "Cone" | "Capsule" | "Capsule_1"
            | "Plane" => self.shape(prim, i, &kind),
            "Points" => self.points(prim, i),
            "PointInstancer" => {
                self.instancer(prim, i, label, depth)?;
                is_open = false;
            }
            "Camera" => self.camera(prim, i),
            "DistantLight" | "SphereLight" | "RectLight" | "DiskLight" | "CylinderLight" => {
                self.light(prim, i, &kind);
            }
            "Skeleton" => self.skeleton(prim, i, label),
            "" | "Xform" | "Scope" | "SkelRoot" => {}
            _ => *self.skipped.entry(kind.clone()).or_default() += 1,
        }
        if is_open {
            self.children(prim, Some(i), label, depth)?;
        }
        Ok(())
    }

    /// Our own files put what an object shows into children if it has several things to show, or
    /// shares them.
    fn part(&mut self, prim: &Prim, i: usize, label: &str) {
        self.parts.insert(label.to_owned());
        match type_of(prim).as_str() {
            "Mesh" => self.mesh(prim, i, label),
            "Points" => self.points(prim, i),
            "Camera" => self.camera(prim, i),
            kind if kind.ends_with("Light") => self.light(prim, i, kind),
            _ => {
                if prim.path().to_string() == label && prim.is_instance().unwrap_or(false) {
                    self.instances.push(label.to_owned());
                }
                let inner = prim.filtered_children(PrimPredicate::DEFAULT_PROXIES);
                for child in inner.unwrap_or_default() {
                    if type_of(&child) == "Mesh" {
                        self.mesh(&child, i, &below(label, &child));
                    }
                }
            }
        }
    }

    fn note_variants(&mut self, prim: &Prim, path: &str) -> Result<(), Error> {
        let sets = prim.variant_sets();
        for name in sets.names().map_err(Error::damaged)? {
            let set = sets.get(name.clone());
            self.variants.push(VariantSet {
                prim: path.to_owned(),
                name,
                options: set.names().map_err(Error::damaged)?,
                selected: set.selection().map_err(Error::damaged)?,
            });
        }
        Ok(())
    }

    fn seconds(&self, time: f64) -> f32 {
        ((time - self.start) / self.rate).max(0.0) as f32
    }

    fn move_node(&mut self, i: usize, transform: &Transform) {
        let times = transform.times();
        if times.len() < 2 {
            return;
        }
        let poses: Vec<BonePose> =
            times.iter().map(|t| pose_of(transform.at(Some(*t))).0).collect();
        let seconds: Vec<f32> = times.iter().map(|t| self.seconds(*t)).collect();
        for channel in channels(&seconds, &poses, Some(self.model.nodes[i].pose)) {
            self.clip.channels.push((i, channel));
        }
    }

    /// Reads a primvar for each corner of the mesh.
    fn primvar<const N: usize>(
        &self,
        prim: &Prim,
        name: &str,
        mesh: &Mesh,
    ) -> Option<Vec<[f32; N]>> {
        let attribute = prim.attribute(name);
        let values = numbers(&value(&attribute)?);
        let values: Vec<[f32; N]> =
            values.as_chunks::<N>().0.iter().map(|v| v.map(|v| v as f32)).collect();
        let indices = list(prim, &format!("{name}:indices"));
        let at = |i: usize| {
            let i = if indices.is_empty() { i } else { *indices.get(i)? as usize };
            values.get(i).copied()
        };
        let count = if indices.is_empty() { values.len() } else { indices.len() };
        let kind = attribute.metadata::<Value>("interpolation").ok().flatten().map(|v| texts(&v));
        let kind = kind.and_then(|k| k.into_iter().next()).unwrap_or_else(|| {
            // What the number of values suggests.
            if count == mesh.corners.len() {
                "faceVarying".to_owned()
            } else if count == mesh.points.len() {
                "vertex".to_owned()
            } else {
                "constant".to_owned()
            }
        });
        match kind.as_str() {
            "faceVarying" => (0..mesh.corners.len()).map(at).collect(),
            "vertex" | "varying" => mesh.corners.iter().map(|&c| at(c as usize)).collect(),
            "uniform" => {
                let faces = mesh.sizes.iter().enumerate();
                faces.flat_map(|(f, &n)| std::iter::repeat_n(f, n as usize)).map(at).collect()
            }
            _ => (0..mesh.corners.len()).map(|_| at(0)).collect(),
        }
    }

    fn mesh(&mut self, prim: &Prim, i: usize, label: &str) {
        let path = prim.path().to_string();
        let shared = prim.prim_in_prototype().ok().flatten();
        let key = shared.map_or_else(|| path.clone(), |p| p.path().to_string());
        let subsets: Vec<Prim> = prim
            .filtered_children(PrimPredicate::DEFAULT_PROXIES)
            .unwrap_or_default()
            .into_iter()
            .filter(|c| type_of(c) == "GeomSubset")
            .filter(|c| names(c, "familyName").first().is_none_or(|f| f == "materialBind"))
            .collect();
        let mesh = match self.meshes.get(&key) {
            Some(mesh) => mesh.clone(),
            None => {
                let Some(mesh) = self.read_mesh(prim, &subsets, &path) else { return };
                let mesh = Arc::new(mesh);
                self.meshes.insert(key, mesh.clone());
                mesh
            }
        };
        let own = self.material(prim, Some(&mesh));
        let mut materials = vec![own];
        materials.extend(subsets.iter().map(|s| self.material(s, None).or(own)));
        let node = &mut self.model.nodes[i];
        if !mesh.weights.is_empty() {
            self.skinned.push((i, prim.clone()));
        }
        (node.mesh, node.materials) = (Some(mesh), materials);
        // What no subset has is a part, too.
        node.part_prims = vec![format!("{label}[rest]")];
        node.part_prims.extend(subsets.iter().map(|s| below(label, s)));
        self.subsets.extend(node.part_prims[1..].iter().cloned());
        if let Some(own) = node.prim.clone().filter(|own| own != label) {
            self.mesh_prims.insert(own, label.to_owned());
        }
    }

    fn read_mesh(&mut self, prim: &Prim, subsets: &[Prim], path: &str) -> Option<Mesh> {
        let mut mesh = Mesh { points: vec3s(&list(prim, "points")), ..Mesh::default() };
        let whole = |v: f64| if v >= 0.0 && v < f64::from(u32::MAX) { v as u32 } else { u32::MAX };
        mesh.sizes = list(prim, "faceVertexCounts").into_iter().map(whole).collect();
        mesh.corners = list(prim, "faceVertexIndices").into_iter().map(whole).collect();
        if mesh.points.is_empty() || mesh.sizes.is_empty() {
            return None;
        }
        let total: u64 = mesh.sizes.iter().map(|&s| u64::from(s)).sum();
        if total != mesh.corners.len() as u64
            || mesh.corners.iter().any(|&c| c as usize >= mesh.points.len())
        {
            self.model.warnings.push(format!("{path}: its faces are damaged, so it was left out"));
            return None;
        }
        if prim.attribute("points").num_time_samples().unwrap_or(0) > 1 {
            self.model.warnings.push(format!("{path}: the movement of single points was left out"));
        }
        let normals = ["primvars:normals", "normals"];
        let normals = normals.iter().find_map(|n| self.primvar::<3>(prim, n, &mesh));
        mesh.normals = normals.unwrap_or_default().into_iter().map(Vec3::from).collect();
        // `st` is the usual name of the first set. Others are possible; the type says what it is.
        let all = prim.authored_attributes_in_namespace("primvars").unwrap_or_default();
        let mut named: Vec<(String, bool)> = Vec::new();
        for a in &all {
            let ty = a.type_name().ok().flatten().map_or(String::new(), |t| t.to_string());
            if ty.starts_with("texCoord2") || ty.starts_with("float2") || a.name() == "primvars:st"
            {
                named.push((a.name().to_owned(), ty.starts_with("texCoord2")));
            }
        }
        named.sort_by(|(a, _), (b, _)| {
            (a != "primvars:st", a.len(), a).cmp(&(b != "primvars:st", b.len(), b))
        });
        let mut sets: Vec<Vec<Vec2>> = Vec::new();
        let mut is_cut = false;
        for (name, is_place) in named {
            // Pairs of plain numbers can be anything once there are UVs.
            if !is_place && !sets.is_empty() {
                continue;
            }
            let Some(uvs) = self.primvar::<2>(prim, &name, &mesh) else { continue };
            if sets.len() == MAX_UV_SETS {
                is_cut = true;
                break;
            }
            if !sets.is_empty() {
                let short = name.trim_start_matches("primvars:").to_owned();
                self.uv_sets.insert(short, sets.len());
            }
            sets.push(uvs.into_iter().map(Vec2::from).collect());
        }
        if is_cut {
            self.model.warnings.push(format!("{path}: only {MAX_UV_SETS} sets of UVs were kept"));
        }
        let mut sets = sets.into_iter();
        mesh.uvs = sets.next().unwrap_or_default();
        mesh.more_uvs = sets.collect();
        let (colors, opacity) = ("primvars:displayColor", "primvars:displayOpacity");
        // One colour for everything belongs to the material.
        let varies = |name: &str, width: usize| {
            let kind = prim.attribute(name).metadata::<Value>("interpolation").ok().flatten();
            list(prim, name).len() > width
                && kind.is_none_or(|k| texts(&k).first().is_none_or(|k| k != "constant"))
        };
        if varies(colors, 3) || varies(opacity, 1) {
            let colors = self.primvar::<3>(prim, colors, &mesh);
            let opacity = self.primvar::<1>(prim, opacity, &mesh);
            mesh.colors = (0..mesh.corners.len())
                .map(|i| {
                    let color = colors.as_ref().map_or(Vec3::ONE, |c| Vec3::from(c[i]));
                    let color = color.extend(opacity.as_ref().map_or(1.0, |o| o[i][0]));
                    if color.is_finite() { color.max(Vec4::ZERO) } else { Vec4::ONE }
                })
                .collect();
        }
        let is_round = names(prim, "subdivisionScheme").first().is_none_or(|s| s != "none");
        if mesh.normals.is_empty() && is_round {
            mesh.smooth();
        }
        if !subsets.is_empty() {
            mesh.slots = vec![0; mesh.sizes.len()];
            for (slot, subset) in (1..).zip(subsets) {
                for face in list(subset, "indices") {
                    if let Some(s) = mesh.slots.get_mut(face as usize) {
                        *s = slot;
                    }
                }
            }
        }
        for (name, target) in
            names(prim, "skel:blendShapes").into_iter().zip(targets(prim, "skel:blendShapeTargets"))
        {
            let Ok(target) = self.stage.prim(target.as_str()) else { continue };
            let by = vec3s(&list(&target, "offsets"));
            let points = list(&target, "pointIndices");
            let count = mesh.points.len();
            let numbers: Vec<u32> = if points.is_empty() {
                (0..by.len() as u32).collect()
            } else {
                points.into_iter().map(whole).collect()
            };
            let moved = numbers.into_iter().zip(by).filter(|(p, _)| (*p as usize) < count);
            mesh.shapes.push(MeshShape { name, rest: 0.0, moved: moved.collect() });
        }
        let (joints, shares) =
            (list(prim, "primvars:skel:jointIndices"), list(prim, "primvars:skel:jointWeights"));
        if !joints.is_empty() && joints.len() == shares.len() {
            let points = mesh.points.len();
            let attribute = prim.attribute("primvars:skel:jointIndices");
            let of_meta = |name: &str| attribute.metadata::<Value>(name).ok().flatten();
            let is_constant = of_meta("interpolation").is_some_and(|v| texts(&v) == ["constant"]);
            let width = if is_constant { joints.len() } else { joints.len() / points };
            if width > 0 {
                let mut cut = 0;
                mesh.weights = (0..points)
                    .map(|p| {
                        let at = if is_constant { 0 } else { p * width };
                        let mut all: Vec<(u16, f32)> = (at..at + width)
                            .map(|k| (joints[k].clamp(0.0, 65535.0) as u16, shares[k] as f32))
                            .filter(|(_, share)| *share > 0.0)
                            .collect();
                        cut += usize::from(all.len() > PointWeights::MOST);
                        PointWeights::new(&mut all)
                    })
                    .collect();
                if cut > 0 {
                    self.model.warnings.push(PointWeights::warning(path, cut));
                }
            }
        }
        if names(prim, "orientation").first().is_some_and(|o| o == "leftHanded") {
            mesh.flip();
        }
        Some(mesh)
    }

    /// Cubes, balls and the like. The file says along which axis they stand.
    fn shape(&mut self, prim: &Prim, i: usize, kind: &str) {
        let get = |name: &str, other: f64| number(prim, name).unwrap_or(other).max(0.0) as f32;
        let axis = names(prim, "axis").into_iter().next().unwrap_or_else(|| "Z".to_owned());
        let round = |radius: f32, height: f32| Vec3::new(radius * 2.0, height, radius * 2.0);
        // The usual shape, and its size.
        let (shape, size) = match kind {
            "Cube" => (Shape::CUBE, Vec3::splat(get("size", 2.0))),
            "Sphere" => (Shape::UV_SPHERE, Vec3::splat(get("radius", 1.0) * 2.0)),
            "Cone" => (Shape::CONE, round(get("radius", 1.0), get("height", 2.0))),
            "Plane" => (Shape::PLANE, Vec3::new(get("width", 2.0), 1.0, get("length", 2.0))),
            "Capsule" | "Capsule_1" => {
                let radius = get("radius", get("radiusTop", 0.5) as f64);
                // Here the height includes both caps.
                let height = get("height", 1.0) + 2.0 * radius;
                (Shape::Capsule { radius, height, segments: 32 }, Vec3::ONE)
            }
            _ => {
                let radius = get("radius", get("radiusTop", 1.0) as f64);
                (Shape::CYLINDER, round(radius, get("height", 2.0)))
            }
        };
        let Ok(built) = shape.build() else { return };
        let turn = match (kind, axis.as_str()) {
            ("Cube" | "Sphere", _) | (_, "Y") => Quat::IDENTITY,
            (_, "X") => Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2),
            _ => Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
        };
        let mut mesh = polygons(&built.into());
        move_mesh(&mut mesh, Affine3A::from_scale_rotation_translation(size, turn, Vec3::ZERO));
        let material = self.material(prim, None);
        let node = &mut self.model.nodes[i];
        (node.mesh, node.materials) = (Some(Arc::new(mesh)), vec![material]);
    }

    fn points(&mut self, prim: &Prim, i: usize) {
        let places = list(prim, "points");
        let colors = list(prim, "primvars:displayColor");
        let opacity = list(prim, "primvars:displayOpacity");
        let of = |list: &[f64], i: usize, width: usize, k: usize, other: f64| {
            let i = if list.len() <= width { 0 } else { i };
            let v = list.get(i * width + k).copied().unwrap_or(other);
            // Colours are linear, except for opacity.
            let v = v.clamp(0.0, 1.0) as f32;
            let v = if width == 3 { crate::textures::encode_srgb(v) } else { v };
            (v * 255.0).round() as u8
        };
        let dots = places.as_chunks::<3>().0.iter().enumerate().map(|(i, p)| Dot {
            position: *p,
            color: [
                of(&colors, i, 3, 0, 0.6),
                of(&colors, i, 3, 1, 0.6),
                of(&colors, i, 3, 2, 0.6),
                of(&opacity, i, 1, 0, 1.0),
            ],
        });
        match points::cloud(&dots.collect::<Vec<_>>(), number(prim, "widths")) {
            Ok(cloud) => self.model.nodes[i].splats = Some(cloud),
            Err(error) => self.model.warnings.push(format!("{}: {error}", prim.path())),
        }
    }

    fn instancer(&mut self, prim: &Prim, i: usize, label: &str, depth: usize) -> Result<(), Error> {
        let prototypes = targets(prim, "prototypes");
        let places = vec3s(&list(prim, "positions"));
        let turns = list(prim, "orientations");
        let sizes = vec3s(&list(prim, "scales"));
        let hidden = list(prim, "invisibleIds");
        let ids = list(prim, "ids");
        for (k, which) in list(prim, "protoIndices").into_iter().enumerate() {
            let id = ids.get(k).copied().unwrap_or(k as f64);
            let Some(prototype) = prototypes.get(which as usize).filter(|_| !hidden.contains(&id))
            else {
                continue;
            };
            let prototype = self.stage.prim(prototype.as_str()).map_err(Error::damaged)?;
            let turn = turns.as_chunks::<4>().0.get(k);
            let turn = turn.map_or(Quat::IDENTITY, |q| DQuat::from_array(*q).as_quat());
            let mut node = Node::new(format!("Instance {}", k + 1), Some(i));
            node.pose = BonePose {
                translation: places.get(k).copied().unwrap_or(Vec3::ZERO),
                rotation: if turn.length_squared() > 1e-12 {
                    turn.normalize()
                } else {
                    Quat::IDENTITY
                },
                scale: sizes.get(k).copied().unwrap_or(Vec3::ONE),
            };
            let label = format!("{label}[{k}]");
            node.prim = Some(label.clone());
            let at = self.model.nodes.len();
            if at >= MAX_NODES {
                return Err(Error::Limit("the file has too many objects (at most 100000)"));
            }
            self.model.nodes.push(node);
            self.prim(&prototype, Some(at), &below(&label, &prototype), depth + 1)?;
        }
        Ok(())
    }

    fn camera(&mut self, prim: &Prim, i: usize) {
        let focal = number(prim, "focalLength").filter(|v| *v > 0.0).unwrap_or(50.0);
        let film = number(prim, "verticalAperture").filter(|v| *v > 0.0).unwrap_or(15.2908);
        let fov = 2.0 * (film / 2.0 / focal).atan().to_degrees();
        let range = list(prim, "clippingRange");
        let near = range.first().copied().filter(|v| *v > 0.0);
        let near =
            near.map_or(Camera::default().near, |v| (v * self.unit).clamp(1e-3, 10.0) as f32);
        // What is farther than anything means no end at all.
        let far = range.get(1).copied().filter(|v| *v < super::write::ENDLESS);
        let far = far.map(|v| (v * self.unit) as f32).filter(|far| *far > near);
        let is_flat = names(prim, "projection").first().is_some_and(|p| p == "orthographic");
        self.model.nodes[i].camera = Some(Camera {
            fov_y_degrees: if is_flat { 50.0 } else { fov.clamp(1.0, 170.0) as f32 },
            near,
            far,
            ortho_height: is_flat.then(|| (film * 0.1 * self.unit).clamp(1e-3, 1e6) as f32),
        });
    }

    fn light(&mut self, prim: &Prim, i: usize, kind: &str) {
        // Files from before 2021 have no prefix.
        let get = |name: &str| {
            let found = list(prim, &format!("inputs:{name}"));
            if found.is_empty() { list(prim, name) } else { found }
        };
        let first = |name: &str, other: f64| get(name).first().copied().unwrap_or(other);
        let mut intensity = first("intensity", 1.0) * first("exposure", 0.0).exp2();
        let color = vec3s(&get("color")).first().copied().unwrap_or(Vec3::ONE);
        let range = number(prim, "aether:range").unwrap_or(10.0) as f32;
        let kind = match kind {
            "DistantLight" => LightKind::Directional,
            "SphereLight" => match get("shaping:cone:angle").first() {
                Some(&half) if half.is_finite() => LightKind::Spot {
                    range,
                    angle_degrees: (half * 2.0).clamp(1.0, 180.0) as f32,
                    blend: first("shaping:cone:softness", 0.0).clamp(0.0, 1.0) as f32,
                },
                _ => LightKind::Point { range },
            },
            "RectLight" | "DiskLight" => {
                let round = kind == "DiskLight";
                let across = first("radius", 0.5) * 2.0;
                let size = |own: &str, other: f64| {
                    let size = if round {
                        number(prim, &format!("aether:{own}")).unwrap_or(other)
                    } else {
                        first(own, 1.0)
                    };
                    // The scale of the file's root also applies to this.
                    size.clamp(1e-4, 1e4) as f32
                };
                let (width, height) = (size("width", across), size("height", across));
                // Otherwise larger lights are brighter.
                if first("normalize", 0.0) == 0.0 {
                    let share = if round { std::f64::consts::FRAC_PI_4 } else { 1.0 };
                    intensity *=
                        f64::from(width) * f64::from(height) * share * self.unit * self.unit;
                }
                LightKind::Area { range, width, height, round }
            }
            _ => {
                let warning = format!("{}: the {kind} became a point light", prim.path());
                self.model.warnings.push(warning);
                LightKind::Point { range }
            }
        };
        let is_sphere = matches!(kind, LightKind::Point { .. } | LightKind::Spot { .. });
        let size = get("radius").first().map(|r| r * self.unit).filter(|_| is_sphere);
        let size = size.filter(|_| first("treatAsPoint", 0.0) == 0.0);
        let radius = number(prim, "aether:radius").or(size).filter(|r| r.is_finite());
        let radius = radius.unwrap_or(0.0).clamp(0.0, Light::MAX_RADIUS.into()) as f32;
        let casts_shadow = first("shadow:enable", 1.0) != 0.0;
        let intensity = if intensity.is_finite() { intensity.clamp(0.0, 1e6) as f32 } else { 1.0 };
        self.model.nodes[i].light = Some(Light {
            kind,
            color: color.clamp(Vec3::ZERO, Vec3::ONE),
            intensity,
            casts_shadow,
            radius,
        });
    }

    /// The material that is bound to a prim or to one above it.
    fn material(&mut self, prim: &Prim, mesh: Option<&Mesh>) -> Option<usize> {
        let mut at = Some(prim.clone());
        while let Some(p) = at {
            let names = ["material:binding", "material:binding:preview", "material:binding:full"];
            if let Some(path) = names.iter().find_map(|n| targets(&p, n).into_iter().next()) {
                if let Some(known) = self.materials.get(&path) {
                    return *known;
                }
                let found = self.read_material(&path);
                self.materials.insert(path, found);
                return found;
            }
            at = p.parent();
        }
        // Colours for simple viewers are better than nothing.
        let color = list(prim, "primvars:displayColor");
        let color = vec3s(&color).first().copied().filter(|c| c.is_finite());
        let opacity = list(prim, "primvars:displayOpacity");
        let values = if let Some(mesh) = mesh.filter(|m| !m.colors.is_empty()) {
            let is_clear = mesh.colors.iter().any(|c| c.w < 1.0);
            GlbMaterial {
                base_color: Vec3::ONE,
                vertex_colors: true,
                surface: if is_clear { SurfaceMode::Blend } else { SurfaceMode::Opaque },
                ..GlbMaterial::default()
            }
        } else {
            let base_color = color?.clamp(Vec3::ZERO, Vec3::ONE);
            let opacity = opacity.first().map_or(1.0, |v| v.clamp(0.0, 1.0) as f32);
            let surface = if opacity < 1.0 { SurfaceMode::Blend } else { SurfaceMode::Opaque };
            GlbMaterial { base_color, opacity, surface, ..GlbMaterial::default() }
        };
        let name = prim.path().to_string();
        self.model.materials.push(Surface { name, values });
        Some(self.model.materials.len() - 1)
    }

    fn read_material(&mut self, path: &str) -> Option<usize> {
        let prim = self.stage.prim(path).ok()?;
        let uv_sets = self.uv_sets.clone();
        let mut network = Network { uv_sets, ..Network::default() };
        for set in 1..MAX_UV_SETS {
            network.uv_sets.entry(format!("st{set}")).or_insert(set);
        }
        self.collect(&prim, &mut network, 0);
        let find = |output: &str| {
            let attribute = prim.attribute(output);
            let to = attribute.connections().ok()?.into_iter().next()?.to_string();
            Some(to.split_once('.')?.0.to_owned())
        };
        let label = prim.metadata::<Value>("displayName").ok().flatten().map(|v| texts(&v));
        let name = label.and_then(|l| l.into_iter().next());
        let name = name.unwrap_or_else(|| path.rsplit('/').next().unwrap_or("Material").to_owned());
        let surface = ["outputs:surface", "outputs:mtlx:surface"].iter().find_map(|o| find(o));
        let Some(surface) = surface else {
            self.model.warnings.push(format!("the material {path} has no surface"));
            return None;
        };
        let number = network.surface(&surface, &name, &mut self.images, &mut self.model);
        // Preview surfaces cannot multiply by colours of the mesh, so Aether says it besides.
        if list(&prim, "aether:vertexColors").first().is_some_and(|v| *v != 0.0) {
            self.model.materials[number].values.vertex_colors = true;
        }
        materialx::warn_lost(&mut network, &mut self.model);
        Some(number)
    }

    /// Puts a prim and what is below it into the network.
    fn collect(&self, prim: &Prim, network: &mut Network, depth: usize) {
        if depth > 32 {
            return;
        }
        let id = names(prim, "info:id").into_iter().next().unwrap_or_default();
        let mut node = ShaderNode {
            kind: if type_of(prim) == "Shader" { kind_of(&id) } else { String::new() },
            ..ShaderNode::default()
        };
        for attribute in prim.authored_attributes().unwrap_or_default() {
            let name = attribute.name().to_owned();
            let Some((space, name)) = name.split_once(':') else { continue };
            let is_group = node.kind.is_empty();
            if space != "inputs" && !(space == "outputs" && is_group) {
                continue;
            }
            let link = attribute.connections().ok().and_then(|c| c.into_iter().next());
            let link = link.and_then(|to| {
                let to = to.to_string();
                let (prim, property) = to.split_once('.')?;
                let output = property.split_once(':').map_or(property, |(_, name)| name);
                Some(Input::Link(prim.to_owned(), output.to_owned()))
            });
            let input = link.or_else(|| {
                let value = value(&attribute)?;
                if let Some(text) = texts(&value).into_iter().next() {
                    return Some(Input::Text(text));
                }
                Some(Input::Value(match *numbers(&value) {
                    [v] => [v as f32; 4],
                    [x, y] => [x as f32, y as f32, 0.0, 1.0],
                    [x, y, z] => [x as f32, y as f32, z as f32, 1.0],
                    [x, y, z, w] => [x as f32, y as f32, z as f32, w as f32],
                    _ => return None,
                }))
            });
            if let Some(input) = input {
                node.inputs.insert(name.to_owned(), input);
            }
        }
        network.nodes.insert(prim.path().to_string(), node);
        for child in prim.filtered_children(PrimPredicate::DEFAULT_PROXIES).unwrap_or_default() {
            self.collect(&child, network, depth + 1);
        }
    }

    fn skeleton(&mut self, prim: &Prim, i: usize, label: &str) {
        let path = prim.path().to_string();
        let joints = names(prim, "joints");
        let matrices = |name: &str| -> Vec<DMat4> {
            let numbers = list(prim, name);
            numbers.as_chunks::<16>().0.iter().map(DMat4::from_cols_array).collect()
        };
        let (binds, rests) = (matrices("bindTransforms"), matrices("restTransforms"));
        let bind = |k: usize| binds.get(k).copied().unwrap_or(DMat4::IDENTITY);
        let place: HashMap<&str, usize> =
            joints.iter().enumerate().map(|(k, j)| (j.as_str(), k)).collect();
        let labels = names(prim, "jointNames");
        let mut nodes: Vec<usize> = Vec::new();
        for (k, joint) in joints.iter().enumerate() {
            // The nearest joint above, which must come first.
            let mut above = joint.as_str();
            let parent = loop {
                let Some((shorter, _)) = above.rsplit_once('/') else { break None };
                above = shorter;
                if let Some(&p) = place.get(above).filter(|&&p| p < k) {
                    break Some(p);
                }
            };
            let rest = rests
                .get(k)
                .copied()
                .unwrap_or_else(|| parent.map_or(bind(k), |p| bind(p).inverse() * bind(k)));
            let name = labels
                .get(k)
                .map_or_else(|| joint.rsplit('/').next().unwrap_or("Joint"), String::as_str);
            let mut node = Node::new(name, Some(parent.map_or(i, |p| nodes[p])));
            node.pose = pose_of(rest).0;
            node.prim = Some(format!("{label}[{joint}]"));
            nodes.push(self.model.nodes.len());
            self.model.nodes.push(node);
        }
        let binds = (0..joints.len()).map(|k| Affine3A::from_mat4(bind(k).as_mat4())).collect();
        self.skeletons.insert(path, Skeleton { joints, nodes, binds, prim: prim.clone() });
    }

    fn finish(&mut self) -> Result<(), Error> {
        // Which meshes follow each skeleton, for the shapes that its animation moves.
        let mut followers: HashMap<String, Vec<(usize, Prim)>> = HashMap::new();
        for (i, prim) in std::mem::take(&mut self.skinned) {
            let path = inherited(&prim, "skel:skeleton").into_iter().next();
            // Some files leave the relationship out if there is only one skeleton.
            let only =
                || self.skeletons.keys().next().filter(|_| self.skeletons.len() == 1).cloned();
            let Some((path, skeleton)) =
                path.or_else(only).and_then(|p| Some((p.clone(), self.skeletons.get(&p)?)))
            else {
                self.model.warnings.push(format!("{}: its skeleton is missing", prim.path()));
                continue;
            };
            let own = names(&prim, "skel:joints");
            let order: Vec<Option<usize>> = if own.is_empty() {
                (0..skeleton.joints.len()).map(Some).collect()
            } else {
                own.iter().map(|j| skeleton.joints.iter().position(|k| k == j)).collect()
            };
            let place = list(&prim, "primvars:skel:geomBindTransform");
            let place = place.first_chunk::<16>().map_or(DMat4::IDENTITY, DMat4::from_cols_array);
            let place = Affine3A::from_mat4(place.as_mat4());
            let joints = order.iter().map(|k| k.map_or(i, |k| skeleton.nodes[k]));
            let binds = order
                .iter()
                .map(|k| k.map_or(Affine3A::IDENTITY, |k| skeleton.binds[k].inverse() * place));
            let skin = ModelSkin {
                name: self.model.nodes[i].name.clone(),
                joints: joints.collect(),
                binds: binds.collect(),
            };
            self.model.nodes[i].skin = Some(self.model.skins.len());
            self.model.skins.push(skin);
            followers.entry(path).or_default().push((i, prim));
        }
        // Meshes with shapes but no joints can have an animation, too.
        for (i, node) in self.model.nodes.iter().enumerate() {
            let has_shapes = node.mesh.as_ref().is_some_and(|m| !m.shapes.is_empty());
            let Some(path) = node.prim.as_ref().filter(|_| has_shapes && node.skin.is_none())
            else {
                continue;
            };
            let path = self.mesh_prims.get(path).unwrap_or(path);
            let Ok(prim) = self.stage.prim(path.as_str()) else { continue };
            if let Some(skeleton) = inherited(&prim, "skel:skeleton").into_iter().next() {
                followers.entry(skeleton).or_default().push((i, prim));
            }
        }
        let mut paths: Vec<String> = self.skeletons.keys().cloned().collect();
        paths.sort();
        for path in paths {
            let skeleton = self.skeletons.remove(&path);
            let Some(skeleton) = skeleton else { continue };
            let mut sources = inherited(&skeleton.prim, "skel:animationSource");
            for (_, prim) in followers.get(&path).into_iter().flatten() {
                if sources.is_empty() {
                    sources = inherited(prim, "skel:animationSource");
                }
            }
            sources.truncate(1);
            // More of them next to the first are clips that can be chosen.
            for child in skeleton.prim.filtered_children(PrimPredicate::DEFAULT).unwrap_or_default()
            {
                let path = child.path().to_string();
                if type_of(&child) == "SkelAnimation" && !sources.contains(&path) {
                    sources.push(path);
                }
            }
            let meshes = followers.remove(&path).unwrap_or_default();
            for source in sources {
                if let Ok(prim) = self.stage.prim(source.as_str()) {
                    self.animation(&prim, &skeleton, &meshes);
                }
            }
        }
        Ok(())
    }

    fn animation(&mut self, prim: &Prim, skeleton: &Skeleton, meshes: &[(usize, Prim)]) {
        let path = prim.path().to_string();
        let label = prim.metadata::<Value>("displayName").ok().flatten().map(|v| texts(&v));
        let name = label.and_then(|l| l.into_iter().next());
        let name = name.unwrap_or_else(|| path.rsplit('/').next().unwrap_or("Clip").to_owned());
        let mut clip = ModelClip { name, ..ModelClip::default() };
        let joints = names(prim, "joints");
        let attribute = ["translations", "rotations", "scales"].map(|n| prim.attribute(n));
        let nodes: Vec<Option<usize>> = joints
            .iter()
            .map(|j| skeleton.joints.iter().position(|k| k == j).map(|k| skeleton.nodes[k]))
            .collect();
        for (attribute, (property, width)) in attribute.iter().zip([
            (Property::Translation, 3),
            (Property::Rotation, 4),
            (Property::Scale, 3),
        ]) {
            let mut times = attribute.time_sample_times().unwrap_or_default();
            times.truncate(MAX_KEYS);
            let samples: Vec<(f32, Vec<f64>)> = times
                .iter()
                .filter_map(|t| Some((self.seconds(*t), numbers(&value_at(attribute, *t)?))))
                .collect();
            if samples.len() < 2 {
                // Without movement, this says how the joints rest.
                let still = value(attribute).map(|v| numbers(&v)).unwrap_or_default();
                for (node, v) in nodes.iter().zip(still.chunks_exact(width)) {
                    let Some(node) = node else { continue };
                    let pose = &mut self.model.nodes[*node].pose;
                    let v: Vec<f32> = v.iter().map(|v| *v as f32).collect();
                    match property {
                        Property::Translation => pose.translation = Vec3::from_slice(&v),
                        Property::Rotation => {
                            pose.rotation = Quat::from_slice(&v).normalize();
                        }
                        _ => pose.scale = Vec3::from_slice(&v),
                    }
                }
                continue;
            }
            for (k, node) in nodes.iter().enumerate() {
                let Some(node) = node else { continue };
                let (mut keys, mut values): (Vec<f32>, Vec<f32>) = (Vec::new(), Vec::new());
                for (time, all) in &samples {
                    let Some(v) = all.get(k * width..(k + 1) * width) else { continue };
                    if keys.last().is_some_and(|last| last >= time) {
                        continue;
                    }
                    keys.push(*time);
                    values.extend(v.iter().map(|v| *v as f32));
                }
                // Joints that rest do not need keys.
                let rest = self.model.nodes[*node].pose;
                let rest = match property {
                    Property::Translation => rest.translation.extend(0.0),
                    Property::Rotation => rest.rotation.into(),
                    _ => rest.scale.extend(0.0),
                };
                let rest = rest.to_array();
                let is_still = values
                    .chunks_exact(width)
                    .all(|v| v.iter().zip(rest).all(|(a, b)| (a - b).abs() < 1e-6));
                if !is_still && !keys.is_empty() {
                    let interpolation = Interpolation::Linear;
                    let channel = Channel { bone: 0, property, interpolation, times: keys, values };
                    clip.channels.push((*node, channel));
                }
            }
        }
        let shapes = names(prim, "blendShapes");
        let attribute = prim.attribute("blendShapeWeights");
        let mut times = attribute.time_sample_times().unwrap_or_default();
        times.truncate(MAX_KEYS);
        let samples: Vec<(f32, Vec<f64>)> = times
            .iter()
            .filter_map(|t| Some((self.seconds(*t), numbers(&value_at(&attribute, *t)?))))
            .collect();
        let still =
            attribute.get::<Value>().ok().flatten().map(|v| numbers(&v)).unwrap_or_default();
        for (node, mesh_prim) in meshes {
            for (number, name) in names(mesh_prim, "skel:blendShapes").iter().enumerate() {
                let Some(k) = shapes.iter().position(|s| s == name) else { continue };
                if let (Some(rest), Some(mesh)) = (still.get(k), &mut self.model.nodes[*node].mesh)
                    && *rest != 0.0
                    && let Some(shape) = Arc::make_mut(mesh).shapes.get_mut(number)
                {
                    shape.rest = *rest as f32;
                }
                let mut keys: Vec<(f32, f32)> =
                    samples.iter().filter_map(|(t, all)| Some((*t, *all.get(k)? as f32))).collect();
                keys.dedup_by(|b, a| b.0 <= a.0);
                if keys.len() > 1 {
                    let (times, values) = keys.into_iter().unzip();
                    let (property, interpolation) = (Property::Weight, Interpolation::Linear);
                    let channel = Channel { bone: 0, property, interpolation, times, values };
                    clip.shapes.push((*node, number, channel));
                }
            }
        }
        if !clip.channels.is_empty() || !clip.shapes.is_empty() {
            self.model.clips.push(clip);
        }
    }
}

/// Keys for whatever differs from the pose at rest.
fn channels(times: &[f32], poses: &[BonePose], rest: Option<BonePose>) -> Vec<Channel> {
    let mut keep: Vec<usize> = Vec::new();
    for (i, t) in times.iter().enumerate() {
        if keep.last().is_none_or(|&last| times[last] < *t) {
            keep.push(i);
        }
    }
    let rest = rest.unwrap_or(poses[0]);
    let mut out = Vec::new();
    type Read = fn(&BonePose) -> Vec<f32>;
    let kinds: [(Property, Read); 3] = [
        (Property::Translation, |p| p.translation.to_array().to_vec()),
        (Property::Rotation, |p| p.rotation.to_array().to_vec()),
        (Property::Scale, |p| p.scale.to_array().to_vec()),
    ];
    for (property, read) in kinds {
        let mut values: Vec<f32> = Vec::new();
        let first = read(&rest);
        let mut is_moved = false;
        for &i in &keep {
            let mut v = read(&poses[i]);
            if property == Property::Rotation {
                // The same turn has two signs; neighbours keep theirs.
                let last = values.last_chunk::<4>().copied();
                let last = last.unwrap_or([first[0], first[1], first[2], first[3]]);
                if last.iter().zip(&v).map(|(a, b)| a * b).sum::<f32>() < 0.0 {
                    v.iter_mut().for_each(|v| *v = -*v);
                }
            }
            is_moved |= v.iter().zip(&first).any(|(a, b)| (a - b).abs() > 1e-6);
            values.extend(v);
        }
        if is_moved {
            let times = keep.iter().map(|&i| times[i]).collect();
            let interpolation = Interpolation::Linear;
            out.push(Channel { bone: 0, property, interpolation, times, values });
        }
    }
    out
}
