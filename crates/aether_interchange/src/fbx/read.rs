//! FBX files as models.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use aether_asset::SurfaceMode;
use aether_asset::rig::{BonePose, Channel, Interpolation, PointWeights, Property};
use aether_core::{Camera, Light, LightKind};
use aether_dcc::MAX_UV_SETS;
use aether_dcc::glb::GlbMaterial;
use glam::{Affine3A, DVec3, EulerRot, Mat3, Mat4, Quat, Vec2, Vec3, Vec4};

use super::SECOND;
use super::tree::{Element, Value, parse};
use crate::model::{Mesh, MeshShape, ModelClip, ModelSkin, Node, Surface};
use crate::textures::decode_srgb;
use crate::{Error, Images, Model, Source};

/// Keys between those of the file, where the way between them is curved.
const RATE: f64 = 30.0;
const MAX_KEYS: usize = 200_000;

/// Values of an object, by name.
#[derive(Default)]
struct Properties<'a> {
    own: HashMap<&'a str, &'a Element>,
    /// What the file says about all objects of this kind.
    usual: Option<&'a HashMap<&'a str, &'a Element>>,
}

fn values_of(object: &Element) -> HashMap<&str, &Element> {
    let all = object.child("Properties70").into_iter().flat_map(|p| p.all("P"));
    all.filter_map(|p| Some((p.text(0)?, p))).collect()
}

impl<'a> Properties<'a> {
    fn of(object: &'a Element) -> Self {
        Self { own: values_of(object), usual: None }
    }
    fn get(&self, name: &str) -> Option<&'a Element> {
        self.own.get(name).or_else(|| self.usual?.get(name)).copied()
    }
    /// Only what the object says itself.
    fn own_number(&self, name: &str) -> Option<f64> {
        self.own.get(name)?.float(4)
    }
    fn number(&self, name: &str) -> Option<f64> {
        self.get(name)?.float(4)
    }
    fn vector(&self, name: &str) -> Option<DVec3> {
        let p = self.get(name)?;
        Some(DVec3::new(p.float(4)?, p.float(5)?, p.float(6)?))
    }
    fn first_vector(&self, names: &[&str]) -> Option<Vec3> {
        names.iter().find_map(|n| self.vector(n)).map(|v| v.as_vec3())
    }
    fn first_number(&self, names: &[&str]) -> Option<f32> {
        names.iter().find_map(|n| self.number(n)).map(|v| v as f32)
    }
}

/// How an object is placed. FBX has turning points and more on top of what engines have.
#[derive(Clone, Copy)]
struct Placement {
    t: DVec3,
    r: DVec3,
    s: DVec3,
    order: EulerRot,
    before: Quat,
    after: Quat,
    turn_offset: DVec3,
    turn_pivot: DVec3,
    scale_offset: DVec3,
    scale_pivot: DVec3,
}

/// Turns around X first, then Y, then Z.
fn euler(degrees: DVec3, order: EulerRot) -> Quat {
    let [x, y, z] = degrees.to_array().map(|d| d.to_radians() as f32);
    match order {
        EulerRot::YZX => Quat::from_euler(order, y, z, x),
        EulerRot::ZYX => Quat::from_euler(order, z, y, x),
        EulerRot::XZY => Quat::from_euler(order, x, z, y),
        EulerRot::ZXY => Quat::from_euler(order, z, x, y),
        EulerRot::YXZ => Quat::from_euler(order, y, x, z),
        _ => Quat::from_euler(EulerRot::XYZ, x, y, z),
    }
}

impl Placement {
    fn of(p: &Properties<'_>) -> Self {
        let zero = |name| p.vector(name).unwrap_or(DVec3::ZERO);
        // The names say what is applied first; glam's say what is written first.
        let order = match p.number("RotationOrder").map_or(0, |v| v as i64) {
            1 => EulerRot::YZX,
            2 => EulerRot::XZY,
            3 => EulerRot::ZXY,
            4 => EulerRot::YXZ,
            5 => EulerRot::XYZ,
            _ => EulerRot::ZYX,
        };
        let is_active = p.own_number("RotationActive").is_none_or(|v| v != 0.0);
        let turn = |name| euler(if is_active { zero(name) } else { DVec3::ZERO }, EulerRot::ZYX);
        Self {
            t: zero("Lcl Translation"),
            r: zero("Lcl Rotation"),
            s: p.vector("Lcl Scaling").unwrap_or(DVec3::ONE),
            order: if is_active { order } else { EulerRot::ZYX },
            before: turn("PreRotation"),
            after: turn("PostRotation"),
            turn_offset: zero("RotationOffset"),
            turn_pivot: zero("RotationPivot"),
            scale_offset: zero("ScalingOffset"),
            scale_pivot: zero("ScalingPivot"),
        }
    }

    fn pose(&self) -> BonePose {
        let rotation = self.before * euler(self.r, self.order) * self.after.inverse();
        let inner =
            self.scale_offset + self.scale_pivot - self.turn_pivot - self.s * self.scale_pivot;
        let translation = self.t + self.turn_offset + self.turn_pivot + rotation.as_dquat() * inner;
        BonePose { translation: translation.as_vec3(), rotation, scale: self.s.as_vec3() }
    }

    fn has_pivots(&self) -> bool {
        self.turn_pivot != DVec3::ZERO
            || self.scale_pivot != DVec3::ZERO
            || self.scale_offset != DVec3::ZERO
    }
}

struct Curve {
    times: Vec<f64>,
    values: Vec<f64>,
    /// For each key: 2 holds it, 4 goes straight on, 8 is curved. With the slopes at both ends.
    kinds: Vec<(i64, [f64; 2])>,
}

impl Curve {
    fn read(e: &Element) -> Option<Self> {
        let times: Vec<f64> = e.ints("KeyTime").iter().map(|t| *t as f64 / SECOND).collect();
        let values = e.floats("KeyValueFloat");
        let is_usable = !times.is_empty()
            && times.len() == values.len()
            && times.windows(2).all(|t| t[0] < t[1])
            && values.iter().all(|v| v.is_finite());
        if !is_usable {
            return None;
        }
        let (flags, data) = (e.ints("KeyAttrFlags"), e.floats("KeyAttrDataFloat"));
        let mut kinds = Vec::with_capacity(times.len());
        for (i, count) in e.ints("KeyAttrRefCount").into_iter().enumerate() {
            let kind = flags.get(i).copied().unwrap_or(4);
            let slope = |k: usize| data.get(i * 4 + k).copied().filter(|v| v.is_finite());
            let slopes = [slope(0).unwrap_or(0.0), slope(1).unwrap_or(0.0)];
            let count = usize::try_from(count).unwrap_or(0).min(times.len() - kinds.len());
            kinds.extend(std::iter::repeat_n((kind & 0xe, slopes), count));
        }
        kinds.resize(times.len(), (4, [0.0; 2]));
        Some(Self { times, values, kinds })
    }

    fn at(&self, time: f64) -> f64 {
        let next = self.times.partition_point(|t| *t <= time);
        if next == 0 {
            return self.values[0];
        }
        let i = next - 1;
        if next == self.times.len() {
            return self.values[i];
        }
        let (a, b) = (self.values[i], self.values[next]);
        let length = self.times[next] - self.times[i];
        let t = (time - self.times[i]) / length;
        match self.kinds[i] {
            (2, _) => a,
            (8, [leave, arrive]) => {
                let (t2, t3) = (t * t, t * t * t);
                (2.0 * t3 - 3.0 * t2 + 1.0) * a
                    + (t3 - 2.0 * t2 + t) * length * leave
                    + (3.0 * t2 - 2.0 * t3) * b
                    + (t3 - t2) * length * arrive
            }
            _ => a + (b - a) * t,
        }
    }
}

/// Which object hangs on which, by what name.
struct Links {
    children: HashMap<i64, Vec<(i64, String)>>,
    parents: HashMap<i64, Vec<(i64, String)>>,
}

struct Reader<'a> {
    objects: HashMap<i64, &'a Element>,
    links: Links,
    /// Values that objects leave out because they are the usual ones, by the kind of object, with
    /// the class that they are meant for.
    usual: HashMap<&'a str, (&'a str, HashMap<&'a str, &'a Element>)>,
}

/// The values that the file declares for each kind of object.
fn usual_values(root: &Element) -> HashMap<&str, (&str, HashMap<&str, &Element>)> {
    let kinds = root.child("Definitions").into_iter().flat_map(|d| d.all("ObjectType"));
    kinds
        .filter_map(|kind| {
            let template = kind.child("PropertyTemplate")?;
            Some((kind.text(0)?, (template.text(0).unwrap_or(""), values_of(template))))
        })
        .collect()
}

impl<'a> Reader<'a> {
    fn properties<'b>(&'b self, object: &'b Element) -> Properties<'b> {
        let usual = self.usual.get(object.name.as_str());
        // Lights, cameras and bones are of one kind, but there is only one list of values.
        let fits = |class: &str| {
            object.name != "NodeAttribute" || class.strip_prefix("Fbx") == object.text(2)
        };
        let usual = usual.filter(|(class, _)| fits(class)).map(|(_, values)| values);
        Properties { usual, ..Properties::of(object) }
    }

    /// Whether the second set of UVs of any mesh has this name.
    fn is_second_set(&self, name: &str) -> bool {
        self.objects.values().filter(|e| e.name == "Geometry").any(|e| {
            let second = e.all("LayerElementUV").nth(1).and_then(|l| l.child("Name"));
            !name.is_empty() && second.and_then(|n| n.text(0)) == Some(name)
        })
    }

    /// Objects that hang on another one, in the order of the file.
    fn below<'b>(
        &'b self,
        id: i64,
        kind: &'b str,
    ) -> impl Iterator<Item = (i64, &'a Element, &'b str)> + 'b {
        let list = self.links.children.get(&id).into_iter().flatten();
        list.filter_map(|(c, name)| Some((*c, *self.objects.get(c)?, name.as_str())))
            .filter(move |(_, e, _)| e.name == kind)
    }
}

fn name_of(object: &Element) -> &str {
    let name = object.text(1).unwrap_or("");
    name.split_once('\0').map_or(name, |(name, _)| name)
}

pub(crate) fn read(source: &Source<'_>) -> Result<Model, Error> {
    let root = parse(source.data)?;
    let objects = root.child("Objects").ok_or_else(|| Error::damaged("it has no objects"))?;
    let objects: HashMap<i64, &Element> =
        objects.children.iter().filter_map(|o| Some((o.int(0)?, o))).collect();
    let mut links = Links { children: HashMap::new(), parents: HashMap::new() };
    for c in root.child("Connections").into_iter().flat_map(|c| c.all("C")) {
        if let (Some(child), Some(parent)) = (c.int(1), c.int(2)) {
            let name = c.text(3).unwrap_or("").to_owned();
            links.children.entry(parent).or_default().push((child, name.clone()));
            links.parents.entry(child).or_default().push((parent, name));
        }
    }
    let reader = Reader { objects, links, usual: usual_values(&root) };
    let mut model = Model::default();
    let mut images = Images::new(source);

    // Objects, parents first. Their order in the file is kept.
    let mut node_of: HashMap<i64, usize> = HashMap::new();
    let mut placements: Vec<(i64, Placement)> = Vec::new();
    let mut stack = vec![(0, None)];
    let mut materials: HashMap<i64, usize> = HashMap::new();
    let mut meshes: HashMap<i64, Option<Arc<Mesh>>> = HashMap::new();
    let mut skins: Vec<(usize, i64)> = Vec::new();
    let mut lamps: Vec<(usize, Quat, Option<Light>, Option<Camera>)> = Vec::new();
    let unit = unit_of(&global_settings(&root));
    while let Some((id, parent)) = stack.pop() {
        let mut here = parent;
        if let Some(object) = reader.objects.get(&id) {
            if node_of.contains_key(&id) {
                continue;
            }
            let i = model.nodes.len();
            here = Some(i);
            node_of.insert(id, i);
            let properties = reader.properties(object);
            let placement = Placement::of(&properties);
            let mut node = Node::new(name_of(object), parent);
            node.pose = placement.pose();
            node.visible = properties.number("Visibility").is_none_or(|v| v != 0.0);
            placements.push((id, placement));
            for (material, element, _) in reader.below(id, "Material") {
                let known = materials.get(&material).copied();
                let number = known.unwrap_or_else(|| {
                    read_material(&reader, material, element, &mut images, &mut model)
                });
                materials.insert(material, number);
                node.materials.push(Some(number));
            }
            if let Some((geometry, element, _)) = reader.below(id, "Geometry").next() {
                if let std::collections::hash_map::Entry::Vacant(e) = meshes.entry(geometry) {
                    e.insert(read_mesh(&reader, geometry, element, &mut model)?.map(Arc::new));
                }
                node.mesh = meshes[&geometry].clone();
                let inner = geometric(&properties);
                if let (Some(mesh), true) = (&mut node.mesh, inner != Affine3A::IDENTITY) {
                    move_mesh(Arc::make_mut(mesh), inner);
                }
                let has_skin =
                    reader.below(geometry, "Deformer").any(|(_, d, _)| d.text(2) == Some("Skin"));
                if node.mesh.is_some() && has_skin {
                    skins.push((i, geometry));
                }
            }
            for (_, attribute, _) in reader.below(id, "NodeAttribute") {
                let (light, camera) = read_lamp(attribute, &reader.properties(attribute), unit);
                // Lamps of FBX shine along -Y, and its cameras look along X.
                let quarter = std::f32::consts::FRAC_PI_2;
                let turn = if light.is_some() {
                    Quat::from_rotation_x(-quarter)
                } else {
                    Quat::from_rotation_y(-quarter)
                };
                if light.is_some() || camera.is_some() {
                    lamps.push((i, turn, light, camera));
                }
            }
            model.nodes.push(node);
        }
        let below: Vec<i64> = reader.below(id, "Model").map(|(c, ..)| c).collect();
        stack.extend(below.into_iter().rev().map(|c| (c, here)));
    }
    if model.nodes.is_empty() {
        return Err(Error::damaged("it has no objects"));
    }
    for (node, geometry) in skins {
        read_skin(&reader, node, geometry, &node_of, &mut model);
    }
    read_clips(&reader, &node_of, &placements, &mut model)?;
    let is_moved: HashSet<usize> =
        model.clips.iter().flat_map(|c| &c.channels).map(|c| c.0).collect();
    for (i, turn, light, camera) in lamps {
        let is_leaf = model.nodes.iter().all(|n| n.parent != Some(i))
            && model.nodes[i].mesh.is_none()
            && !is_moved.contains(&i);
        let at = if is_leaf {
            model.nodes[i].pose.rotation *= turn;
            i
        } else {
            let mut node = Node::new(format!("{} lens", model.nodes[i].name), Some(i));
            node.pose.rotation = turn;
            model.nodes.push(node);
            model.nodes.len() - 1
        };
        (model.nodes[at].light, model.nodes[at].camera) = (light, camera);
    }
    place(&root, source.stem(), &mut model);
    Ok(model)
}

/// Turns and scales everything to metres with Y up.
fn place(root: &Element, name: &str, model: &mut Model) {
    let settings = global_settings(root);
    let axis = |name: &str, other: usize| {
        let number = settings.number(name).filter(|v| (0.0..3.0).contains(v));
        let sign = settings.number(&format!("{name}Sign")).unwrap_or(1.0);
        let mut row = Vec3::ZERO;
        row[number.map_or(other, |n| n as usize)] = if sign < 0.0 { -1.0 } else { 1.0 };
        row
    };
    let (x, y, z) = (axis("CoordAxis", 0), axis("UpAxis", 1), axis("FrontAxis", 2));
    let turn = Mat3::from_cols(x, y, z).transpose();
    let turn = if turn.determinant() > 0.5 {
        Quat::from_mat3(&turn)
    } else {
        model.warnings.push("the axes of the file are not usable; Y was taken as up".to_owned());
        Quat::IDENTITY
    };
    let scale = unit_of(&settings);
    if turn.abs_diff_eq(Quat::IDENTITY, 1e-6) && (scale - 1.0).abs() < 1e-6 {
        return;
    }
    let pose = BonePose { rotation: turn, scale: Vec3::splat(scale), ..BonePose::IDENTITY };
    model.wrap(name, pose);
}

fn global_settings(root: &Element) -> Properties<'_> {
    root.child("GlobalSettings").map_or_else(Properties::default, Properties::of)
}

/// How many metres a unit of the file has.
fn unit_of(settings: &Properties<'_>) -> f32 {
    // In the file these are centimetres.
    let scale = settings.number("UnitScaleFactor").filter(|s| s.is_finite() && *s > 0.0);
    (scale.unwrap_or(1.0) / 100.0) as f32
}

/// Where a mesh is relative to its object. What hangs on the object does not follow this.
fn geometric(p: &Properties<'_>) -> Affine3A {
    let vector = |name, other| p.vector(name).unwrap_or(other).as_vec3();
    let turn = p.vector("GeometricRotation").unwrap_or(DVec3::ZERO);
    Affine3A::from_scale_rotation_translation(
        vector("GeometricScaling", DVec3::ONE),
        euler(turn, EulerRot::ZYX),
        vector("GeometricTranslation", DVec3::ZERO),
    )
}

pub(crate) fn move_mesh(mesh: &mut Mesh, by: Affine3A) {
    let turn = by.matrix3.inverse().transpose();
    mesh.points.iter_mut().for_each(|p| *p = by.transform_point3(*p));
    mesh.normals.iter_mut().for_each(|n| *n = (turn * *n).try_normalize().unwrap_or(*n));
    let moves = mesh.shapes.iter_mut().flat_map(|s| &mut s.moved);
    moves.for_each(|(_, m)| *m = by.transform_vector3(*m));
    if by.matrix3.determinant() < 0.0 {
        mesh.flip();
    }
}

/// Spreads the values of a layer over all corners.
fn layer<const N: usize>(
    layer: &Element,
    values: &str,
    indices: &str,
    mesh: &Mesh,
) -> Option<Vec<[f32; N]>> {
    let numbers = layer.floats(values);
    let numbers = numbers.as_chunks::<N>().0;
    let is_indexed = layer.child("ReferenceInformationType")?.text(0) != Some("Direct");
    let indices = if is_indexed { layer.ints(indices) } else { Vec::new() };
    let at = |i: usize| {
        let i = if is_indexed && !indices.is_empty() {
            usize::try_from(*indices.get(i)?).ok()?
        } else {
            i
        };
        Some(numbers.get(i)?.map(|v| v as f32))
    };
    match layer.child("MappingInformationType")?.text(0)? {
        "ByPolygonVertex" => (0..mesh.corners.len()).map(at).collect(),
        "ByVertice" | "ByVertex" => mesh.corners.iter().map(|&c| at(c as usize)).collect(),
        "ByPolygon" => {
            let faces = mesh.sizes.iter().enumerate();
            faces.flat_map(|(f, &n)| std::iter::repeat_n(f, n as usize)).map(at).collect()
        }
        "AllSame" => (0..mesh.corners.len()).map(|_| at(0)).collect(),
        _ => None,
    }
}

fn read_mesh(
    reader: &Reader<'_>,
    id: i64,
    e: &Element,
    model: &mut Model,
) -> Result<Option<Mesh>, Error> {
    let points = e.floats("Vertices");
    let points = points.as_chunks::<3>().0;
    let indices = e.ints("PolygonVertexIndex");
    if points.is_empty() || indices.is_empty() {
        return Ok(None);
    }
    let mut mesh = Mesh {
        points: points.iter().map(|p| DVec3::from(*p).as_vec3()).collect(),
        ..Mesh::default()
    };
    let mut start = 0;
    for (i, &c) in indices.iter().enumerate() {
        // The last corner of each face is stored as a negative number.
        let corner = u32::try_from(if c < 0 { !c } else { c }).map_err(Error::damaged)?;
        mesh.corners.push(corner);
        if c < 0 {
            mesh.sizes.push((i + 1 - start) as u32);
            start = i + 1;
        }
    }
    mesh.corners.truncate(start);
    if mesh.corners.iter().any(|&c| c as usize >= points.len()) {
        return Err(Error::damaged("a face points nowhere"));
    }
    let normals = e.child("LayerElementNormal");
    let normals = normals.and_then(|l| layer::<3>(l, "Normals", "NormalsIndex", &mesh));
    mesh.normals = normals.unwrap_or_default().into_iter().map(Vec3::from).collect();
    let mut sets = Vec::new();
    for l in e.all("LayerElementUV") {
        let Some(uvs) = layer::<2>(l, "UV", "UVIndex", &mesh) else { continue };
        sets.push(uvs.into_iter().map(Vec2::from).collect::<Vec<_>>());
    }
    if sets.len() > MAX_UV_SETS {
        let name = name_of(e);
        model.warnings.push(format!("{name}: only {MAX_UV_SETS} sets of UVs were kept"));
        sets.truncate(MAX_UV_SETS);
    }
    let mut sets = sets.into_iter();
    mesh.uvs = sets.next().unwrap_or_default();
    mesh.more_uvs = sets.collect();
    if let Some(colors) = e.child("LayerElementColor") {
        let colors = layer::<4>(colors, "Colors", "ColorIndex", &mesh).unwrap_or_default();
        // They are stored the way screens show them.
        let linear = |[r, g, b, a]: [f32; 4]| {
            let color = Vec4::from([decode_srgb(r), decode_srgb(g), decode_srgb(b), a]);
            if color.is_finite() { color.max(Vec4::ZERO) } else { Vec4::ONE }
        };
        mesh.colors = colors.into_iter().map(linear).collect();
    }
    if e.all("LayerElementColor").count() > 1 {
        model.warnings.push(format!("{}: only one layer of colours was kept", name_of(e)));
    }
    if let Some(layer) = e.child("LayerElementMaterial") {
        let slots = layer.ints("Materials");
        let is_by_face =
            layer.child("MappingInformationType").and_then(|m| m.text(0)) == Some("ByPolygon");
        if is_by_face && slots.len() == mesh.sizes.len() {
            // Negative numbers mean no material. No object has this many.
            mesh.slots = slots.iter().map(|&s| s.clamp(0, 4095) as u32).collect();
        }
    }
    for (deformer, element, _) in reader.below(id, "Deformer") {
        match element.text(2) {
            Some("BlendShape") => {
                for (channel, element, _) in reader.below(deformer, "Deformer") {
                    let shapes: Vec<_> = reader.below(channel, "Geometry").collect();
                    if shapes.len() > 1 {
                        model.warnings.push(format!(
                            "{}: only the last of {} steps of a shape was kept",
                            name_of(element),
                            shapes.len()
                        ));
                    }
                    let percent = element.child("DeformPercent").and_then(|p| p.float(0));
                    let percent =
                        percent.or_else(|| Properties::of(element).number("DeformPercent"));
                    let mut shape = MeshShape {
                        name: name_of(element).to_owned(),
                        rest: percent.unwrap_or(0.0) as f32 / 100.0,
                        moved: Vec::new(),
                    };
                    if let Some((_, element, _)) = shapes.last() {
                        let by = element.floats("Vertices");
                        let by = by.as_chunks::<3>().0.iter().map(|v| DVec3::from(*v).as_vec3());
                        let points = element.ints("Indexes").into_iter();
                        let points = points.map(|p| u32::try_from(p).unwrap_or(u32::MAX));
                        shape.moved = points.zip(by).collect();
                        shape.moved.retain(|(p, _)| (*p as usize) < mesh.points.len());
                    }
                    mesh.shapes.push(shape);
                }
            }
            Some("Skin") => {
                let mut weights: Vec<Vec<(u16, f32)>> = vec![Vec::new(); mesh.points.len()];
                for (joint, (_, cluster, _)) in reader.below(deformer, "Deformer").enumerate() {
                    let numbers =
                        cluster.ints("Indexes").into_iter().zip(cluster.floats("Weights"));
                    for (point, weight) in numbers {
                        let point = usize::try_from(point).ok().and_then(|p| weights.get_mut(p));
                        point.into_iter().for_each(|p| p.push((joint as u16, weight as f32)));
                    }
                }
                weights.iter_mut().for_each(|w| w.retain(|(_, share)| *share > 0.0));
                let cut = weights.iter().filter(|w| w.len() > PointWeights::MOST).count();
                if cut > 0 {
                    model.warnings.push(PointWeights::warning(name_of(e), cut));
                }
                mesh.weights = weights.iter_mut().map(|w| PointWeights::new(w)).collect();
            }
            _ => {}
        }
    }
    Ok(Some(mesh))
}

fn read_skin(
    reader: &Reader<'_>,
    node: usize,
    geometry: i64,
    node_of: &HashMap<i64, usize>,
    model: &mut Model,
) {
    let skin = reader.below(geometry, "Deformer").find(|(_, d, _)| d.text(2) == Some("Skin"));
    let Some((skin, element, _)) = skin else { return };
    let mut new =
        ModelSkin { name: name_of(element).to_owned(), joints: Vec::new(), binds: Vec::new() };
    for (cluster, element, _) in reader.below(skin, "Deformer") {
        let joint = reader.below(cluster, "Model").find_map(|(id, ..)| node_of.get(&id));
        // The number must stay, since weights count on it.
        new.joints.push(joint.copied().unwrap_or(node));
        let matrix = |name: &str| {
            let numbers = element.floats(name);
            let numbers = <[f64; 16]>::try_from(numbers).ok()?;
            Some(Affine3A::from_mat4(Mat4::from_cols_array(&numbers.map(|v| v as f32))))
        };
        let bind = matrix("Transform").filter(|_| joint.is_some()).unwrap_or(Affine3A::IDENTITY);
        new.binds.push(bind);
    }
    if !new.joints.is_empty() {
        model.nodes[node].skin = Some(model.skins.len());
        model.skins.push(new);
    }
}

fn reflection_color(p: &Properties<'_>) -> Vec3 {
    p.first_vector(&["ReflectionColor"]).unwrap_or(Vec3::ZERO)
}

fn read_material(
    reader: &Reader<'_>,
    id: i64,
    element: &Element,
    images: &mut Images<'_>,
    model: &mut Model,
) -> usize {
    let p = reader.properties(element);
    let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let mut m = GlbMaterial::default();
    let color = ["Maya|baseColor", "3dsMax|Parameters|base_color", "DiffuseColor", "Diffuse"];
    if let Some(color) = p.first_vector(&color) {
        m.base_color = (color * p.first_number(&["DiffuseFactor"]).unwrap_or(1.0)).map(unit);
    }
    let glow = ["Maya|emissionColor", "3dsMax|Parameters|emit_color", "EmissiveColor", "Emissive"];
    if let Some(color) = p.first_vector(&glow) {
        let color = color.max(Vec3::ZERO);
        let peak = color.max_element().max(1.0);
        let factor = p.first_number(&["Maya|emission", "EmissiveFactor"]).unwrap_or(1.0).max(0.0);
        (m.emissive, m.emissive_strength) = (color / peak, peak * factor);
    }
    // Files of Autodesk's own library declare full reflection of black, which is none.
    let reflects =
        || p.own_number("ReflectionFactor").is_some() || reflection_color(&p) != Vec3::ZERO;
    if let Some(v) = p.first_number(&["Maya|metalness", "3dsMax|Parameters|metalness"]) {
        m.metallic = unit(v);
    } else if let Some(v) = p.first_number(&["ReflectionFactor"]).filter(|_| reflects()) {
        m.metallic = unit(v);
    }
    if let Some(v) =
        p.first_number(&["Maya|specularRoughness", "Maya|roughness", "3dsMax|Parameters|roughness"])
    {
        m.roughness = unit(v);
    } else if let Some(shine) = p.first_number(&["Shininess", "ShininessExponent"]) {
        // As in Blender, whose files are the most common ones with such materials.
        m.roughness = unit(1.0 - shine.max(0.0).sqrt() / 10.0);
    }
    // What is see-through is stored twice, and older files only have the second.
    let clear = || {
        let factor = p.first_number(&["TransparencyFactor"])?;
        let color = p.first_vector(&["TransparentColor"]).unwrap_or(Vec3::ONE);
        Some(1.0 - factor * color.element_sum() / 3.0)
    };
    let opacity = p.own_number("Opacity").map(|v| v as f32).or_else(clear);
    m.opacity = opacity.map_or(1.0, unit);
    if let Some(cutoff) = p.own_number("AetherCutoff") {
        m.surface = SurfaceMode::Mask { cutoff: unit(cutoff as f32) };
    } else if m.opacity < 1.0 {
        m.surface = SurfaceMode::Blend;
    }
    m.vertex_colors = p.own_number("AetherVertexColors").is_some_and(|v| v != 0.0);
    let number = model.materials.len();
    model.materials.push(Surface { name: name_of(element).to_owned(), values: m });
    let (mut roughness, mut metallic, mut mask) = (None, None, None);
    for (texture, element, slot) in reader.below(id, "Texture") {
        let slot = slot.rsplit('|').next().unwrap_or(slot).to_ascii_lowercase();
        let place = |names: &[&str]| names.contains(&slot.as_str());
        let set = Properties::of(element).own.get("UVSet").and_then(|p| p.text(4));
        let is_second = set.is_some_and(|set| reader.is_second_set(set));
        let mut load = |model: &mut Model| {
            let path =
                |e: &Element, name: &str| e.child(name).and_then(|c| c.text(0)).map(str::to_owned);
            let paths = ["RelativeFilename", "FileName", "Filename"];
            let path = paths.iter().filter_map(|n| path(element, n)).find(|p| !p.is_empty())?;
            let inner = reader.below(texture, "Video").find_map(|(_, video, _)| {
                match video.child("Content")?.values.first()? {
                    Value::Raw(data) if !data.is_empty() => Some(data),
                    _ => None,
                }
            });
            match inner {
                Some(data) => images.embed(model, texture, &path, data),
                None => images.load(model, &path),
            }
        };
        if place(&["diffusecolor", "diffuse", "basecolor", "base_color", "base_color_map"]) {
            let image = load(model);
            let textures = &mut model.materials[number].values.textures;
            (textures.base_color, textures.on_second.base_color) = (image, is_second);
        } else if place(&["normalmap", "bump", "normalcamera", "bump_map", "norm_map"]) {
            let image = load(model);
            let textures = &mut model.materials[number].values.textures;
            (textures.normal, textures.on_second.normal) = (image, is_second);
        } else if place(&["emissivecolor", "emissive", "emissioncolor", "emit_color_map"]) {
            let image = load(model);
            let values = &mut model.materials[number].values;
            values.textures.emissive = image;
            values.textures.on_second.emissive = is_second;
            if values.emissive == Vec3::ZERO {
                values.emissive = Vec3::ONE;
            }
        } else if place(&[
            "shininessexponent",
            "shininess",
            "specularroughness",
            "roughness",
            "roughness_map",
        ]) {
            roughness = load(model);
            model.materials[number].values.textures.on_second.metallic_roughness = is_second;
        } else if place(&["reflectionfactor", "metalness", "metalness_map"]) {
            metallic = load(model);
            model.materials[number].values.textures.on_second.metallic_roughness = is_second;
        } else if place(&["transparentcolor", "transparencyfactor", "opacity", "opacity_map"]) {
            mask = load(model).map(|image| (image, is_second));
        }
    }
    model.join_maps(number, roughness, metallic);
    let values = &mut model.materials[number].values;
    if values.surface.is_opaque() && mask.is_some() {
        values.surface = SurfaceMode::Blend;
    }
    let textures = &mut values.textures;
    if textures.base_color.is_none() {
        textures.on_second.base_color = mask.is_some_and(|m| m.1);
    }
    // Files do not say which channel counts. An image that has alpha has it for this.
    let mask = mask.map(|(image, _)| {
        let pixels = model.images.get(image).and_then(|i| i.file.decode().ok());
        let has_alpha = pixels.is_some_and(|p| p.iter().skip(3).step_by(4).any(|a| *a != 255));
        (image, if has_alpha { 3 } else { 0 })
    });
    model.join_opacity(number, mask);
    number
}

/// `unit` is the length of one in the file, in metres.
fn read_lamp(
    attribute: &Element,
    p: &Properties<'_>,
    unit: f32,
) -> (Option<Light>, Option<Camera>) {
    match attribute.text(2) {
        Some("Light") => {
            let intensity = p.number("Intensity").unwrap_or(100.0) as f32 / 100.0;
            let color = p.first_vector(&["Color"]).unwrap_or(Vec3::ONE);
            let range = p.number("FarAttenuationEnd").filter(|r| *r > 0.0).unwrap_or(10.0) as f32;
            let angle = |name: &str| p.number(name).filter(|v| v.is_finite()).map(|v| v as f32);
            // Our own, since the format has no sizes of lights. The scale of the file's root also
            // applies to them.
            let size = |name: &str| angle(name).unwrap_or(1.0 / unit).clamp(1e-4, 1e4);
            let kind = match p.number("LightType").map(|kind| kind as i64) {
                Some(1) => LightKind::Directional,
                Some(2) => {
                    let outer = angle("OuterAngle").unwrap_or(45.0).clamp(1.0, 180.0);
                    let inner = angle("InnerAngle").unwrap_or(0.0).clamp(0.0, outer);
                    LightKind::Spot { range, angle_degrees: outer, blend: 1.0 - inner / outer }
                }
                Some(3) => LightKind::Area {
                    range,
                    width: size("AetherWidth"),
                    height: size("AetherHeight"),
                    round: p.number("AetherRound") == Some(1.0),
                },
                _ => LightKind::Point { range },
            };
            let color = color.clamp(Vec3::ZERO, Vec3::ONE);
            let radius = angle("AetherRadius").unwrap_or(0.0).clamp(0.0, Light::MAX_RADIUS);
            // The format's own default is off, but programs that mean it write it.
            let casts_shadow = p.own_number("CastShadows") != Some(0.0);
            (Some(Light { kind, color, intensity: intensity.max(0.0), casts_shadow, radius }), None)
        }
        Some("Camera") => {
            let get = |name: &str, other: f64| p.number(name).unwrap_or(other);
            let aspect = get("AspectWidth", 16.0) / get("AspectHeight", 9.0).max(1e-3);
            let half = |v: f64| (v.to_radians() / 2.0).tan();
            let fov = match p.number("ApertureMode").map(|m| m as i64) {
                Some(0) => get("FieldOfViewY", 40.0),
                Some(1) => 2.0 * (half(get("FieldOfView", 40.0)) / aspect).atan().to_degrees(),
                Some(3) => {
                    let film = get("FilmHeight", 0.816) * 25.4;
                    2.0 * (film / 2.0 / get("FocalLength", 35.0).max(1e-3)).atan().to_degrees()
                }
                _ => get("FieldOfView", 40.0),
            };
            // The near plane is in units of the file, and stays the usual one.
            let fov_y_degrees = fov.clamp(1.0, 170.0) as f32;
            let near = Camera::default().near;
            let far = p.number("FarPlane").map(|v| v as f32 * unit);
            let far = far.filter(|far| far.is_finite() && *far > near);
            // Programs disagree about what the zoom is relative to. Here it is the height.
            let is_flat = p.number("CameraProjectionType") == Some(1.0);
            let height = p.number("OrthoZoom").filter(|v| v.is_finite()).unwrap_or(5.0) as f32;
            let ortho_height = is_flat.then(|| (height * unit).clamp(1e-3, 1e6));
            (None, Some(Camera { fov_y_degrees, near, far, ortho_height }))
        }
        _ => (None, None),
    }
}

fn read_clips(
    reader: &Reader<'_>,
    node_of: &HashMap<i64, usize>,
    placements: &[(i64, Placement)],
    model: &mut Model,
) -> Result<(), Error> {
    let mut stacks: Vec<(i64, &Element)> = reader
        .objects
        .iter()
        .filter(|(_, o)| o.name == "AnimationStack")
        .map(|(id, o)| (*id, *o))
        .collect();
    stacks.sort_by_key(|(id, _)| *id);
    let placement_of: HashMap<i64, Placement> = placements.iter().copied().collect();
    for (stack, element) in stacks {
        let layers: Vec<i64> = reader.below(stack, "AnimationLayer").map(|(id, ..)| id).collect();
        if layers.len() > 1 {
            model.warnings.push(format!("{}: only the first layer was kept", name_of(element)));
        }
        let Some(&layer) = layers.first() else { continue };
        let start = Properties::of(element).number("LocalStart").unwrap_or(0.0) / SECOND;
        let mut clip = ModelClip { name: name_of(element).to_owned(), ..ModelClip::default() };
        // Curves of each object: where it is, how it is turned and its size, for three axes.
        let mut moved: BTreeMap<(usize, i64), [[Option<Curve>; 3]; 3]> = BTreeMap::new();
        for (curve_node, _, _) in reader.below(layer, "AnimationCurveNode") {
            for (target, name) in reader.links.parents.get(&curve_node).into_iter().flatten() {
                let curves = || {
                    reader
                        .below(curve_node, "AnimationCurve")
                        .filter_map(|(_, c, axis)| Some((axis, Curve::read(c)?)))
                };
                let kinds = ["Lcl Translation", "Lcl Rotation", "Lcl Scaling"];
                if let (Some(&node), Some(kind)) =
                    (node_of.get(target), kinds.iter().position(|k| k == name))
                {
                    let all = moved.entry((node, *target)).or_default();
                    for (axis, curve) in curves() {
                        let axis = ["d|X", "d|Y", "d|Z"].iter().position(|a| *a == axis);
                        axis.into_iter().for_each(|a| all[kind][a] = None);
                        if let Some(a) = axis {
                            all[kind][a] = Some(curve);
                        }
                    }
                } else if name == "DeformPercent" {
                    for (_, curve) in curves() {
                        let times = sample_times(&[&curve], start, false)?;
                        let channel = Channel {
                            bone: 0,
                            property: Property::Weight,
                            interpolation: interpolation(&[&curve]),
                            values: times
                                .iter()
                                .map(|t| (curve.at(t + start) / 100.0) as f32)
                                .collect(),
                            times: times.iter().map(|t| *t as f32).collect(),
                        };
                        for (node, shape) in shape_places(reader, *target, node_of) {
                            clip.shapes.push((node, shape, channel.clone()));
                        }
                    }
                }
            }
        }
        for ((node, id), curves) in moved {
            let placement = placement_of[&id];
            let has = curves.each_ref().map(|c| c.iter().any(Option::is_some));
            let all = |kinds: &[usize]| -> Vec<&Curve> {
                kinds.iter().flat_map(|&k| curves[k].iter().flatten()).collect()
            };
            // Turning points make turns and sizes move the object, too.
            let mixes = placement.has_pivots();
            for (kind, property) in
                [Property::Translation, Property::Rotation, Property::Scale].into_iter().enumerate()
            {
                if !(has[kind] || (kind == 0 && mixes && (has[1] || has[2]))) {
                    continue;
                }
                let sources = if kind == 0 && mixes { all(&[0, 1, 2]) } else { all(&[kind]) };
                let is_curved = kind == 1 || (kind == 0 && mixes);
                let times = sample_times(&sources, start, is_curved)?;
                let mut values = Vec::with_capacity(times.len() * 4);
                let mut last = Quat::IDENTITY;
                for time in &times {
                    let mut p = placement;
                    for (value, curves) in [&mut p.t, &mut p.r, &mut p.s].into_iter().zip(&curves) {
                        for (axis, curve) in curves.iter().enumerate() {
                            if let Some(curve) = curve {
                                value[axis] = curve.at(time + start);
                            }
                        }
                    }
                    let pose = p.pose();
                    match kind {
                        0 => values.extend(pose.translation.to_array()),
                        1 => {
                            // Neighbours stay on the same side, so nothing takes the long way.
                            let turn = pose.rotation;
                            last = if last.dot(turn) < 0.0 { -turn } else { turn };
                            values.extend(last.to_array());
                        }
                        _ => values.extend(pose.scale.to_array()),
                    }
                }
                let interpolation = interpolation(&sources);
                let times = times.iter().map(|t| *t as f32).collect();
                clip.channels
                    .push((node, Channel { bone: 0, property, interpolation, times, values }));
            }
        }
        if !clip.channels.is_empty() || !clip.shapes.is_empty() {
            model.clips.push(clip);
        }
    }
    Ok(())
}

fn interpolation(curves: &[&Curve]) -> Interpolation {
    let mut kinds = curves.iter().flat_map(|c| &c.kinds);
    if kinds.all(|k| k.0 == 2) { Interpolation::Step } else { Interpolation::Linear }
}

/// Moments at which the curves are read, counted from `start`.
fn sample_times(curves: &[&Curve], start: f64, is_curved: bool) -> Result<Vec<f64>, Error> {
    let mut times: Vec<f64> =
        curves.iter().flat_map(|c| &c.times).map(|t| (t - start).max(0.0)).collect();
    let kinds = || curves.iter().flat_map(|c| &c.kinds);
    let holds = kinds().any(|k| k.0 == 2) && !kinds().all(|k| k.0 == 2);
    let is_curved = is_curved && !kinds().all(|k| k.0 == 2);
    if is_curved || holds || kinds().any(|k| k.0 == 8) {
        let end = times.iter().copied().fold(0.0, f64::max);
        let first = times.iter().copied().fold(end, f64::min);
        let count = ((end - first) * RATE).ceil();
        if count > MAX_KEYS as f64 {
            return Err(Error::Limit("a clip in the file is too long"));
        }
        times.extend((0..count as usize).map(|i| first + i as f64 / RATE));
    }
    times.sort_by(f64::total_cmp);
    // Keys must differ after they are stored with 32 bits.
    times.dedup_by(|b, a| *b as f32 - *a as f32 <= 1e-5);
    Ok(times)
}

/// The nodes and shape numbers that a channel of shapes moves.
fn shape_places(
    reader: &Reader<'_>,
    channel: i64,
    node_of: &HashMap<i64, usize>,
) -> Vec<(usize, usize)> {
    let parents = |id: i64| reader.links.parents.get(&id).into_iter().flatten().map(|p| p.0);
    let mut out = Vec::new();
    for shape in parents(channel) {
        for geometry in parents(shape) {
            let blend = reader
                .below(geometry, "Deformer")
                .filter(|(_, d, _)| d.text(2) == Some("BlendShape"));
            let all = blend.flat_map(|(b, ..)| reader.below(b, "Deformer").map(|(c, ..)| c));
            let Some(number) = all.into_iter().position(|c| c == channel) else { continue };
            out.extend(parents(geometry).filter_map(|m| Some((*node_of.get(&m)?, number))));
        }
    }
    out
}
