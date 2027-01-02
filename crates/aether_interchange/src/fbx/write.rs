//! Models as FBX files.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use aether_asset::SurfaceMode;
use aether_asset::rig::{BonePose, Channel, Interpolation, Property};
use aether_core::LightKind;
use glam::{Affine3A, EulerRot, Mat4, Quat, Vec3};

use super::SECOND;
use super::tree::{Element, Value, write as write_tree};
use crate::model::{Mesh, ModelClip, Node};
use crate::obj::ImageFiles;
use crate::textures::encode_srgb;
use crate::{Error, Model};

/// Keys per second, where turns are not simply from key to key.
const RATE: f32 = 30.0;

fn text(v: &str) -> Value {
    Value::Text(v.to_owned())
}

fn one(name: &str, value: Value) -> Element {
    Element::new(name, vec![value])
}

fn property(name: &str, kinds: [&str; 3], values: impl IntoIterator<Item = Value>) -> Element {
    let head = [name, kinds[0], kinds[1], kinds[2]].map(text);
    Element::new("P", head.into_iter().chain(values).collect())
}

fn vector(name: &str, kind: &str, v: Vec3) -> Element {
    property(name, [kind, "", "A"], v.to_array().map(|v| Value::Float(v.into())))
}

fn number(name: &str, v: f32) -> Element {
    property(name, ["Number", "", "A"], [Value::Float(v.into())])
}

fn whole(name: &str, kind: &str, v: i64) -> Element {
    // Other programs refuse the file if the second name is missing.
    let second = if kind == "int" { "Integer" } else { "" };
    property(name, [kind, second, ""], [Value::Int(v)])
}

fn properties(all: impl IntoIterator<Item = Element>) -> Element {
    Element::new("Properties70", Vec::new()).with(all)
}

/// Degrees around X, Y and Z, in this order, nearest to the last ones.
fn degrees(turn: Quat, last: Vec3) -> Vec3 {
    let (z, y, x) = turn.normalize().to_euler(EulerRot::ZYX);
    let new = Vec3::new(x, y, z).map(f32::to_degrees);
    let near = |v: Vec3| v - ((v - last) / 360.0).round() * 360.0;
    // Every turn can be written in two ways.
    let other = near(Vec3::new(new.x + 180.0, 180.0 - new.y, new.z + 180.0));
    let new = near(new);
    if new.distance_squared(last) <= other.distance_squared(last) { new } else { other }
}

struct Writer {
    objects: Vec<Element>,
    links: Vec<Element>,
    next: i64,
}

impl Writer {
    fn id(&mut self) -> i64 {
        self.next += 1;
        self.next
    }
    /// Adds an object and gives its number.
    fn add(
        &mut self,
        kind: &str,
        name: &str,
        class: &str,
        detail: &str,
        children: impl IntoIterator<Item = Element>,
    ) -> i64 {
        let id = self.id();
        let name = name.replace('\0', "");
        let values =
            vec![Value::Int(id), Value::Text(format!("{name}\0\x01{class}")), text(detail)];
        self.objects.push(Element::new(kind, values).with(children));
        id
    }
    fn link(&mut self, child: i64, parent: i64) {
        self.links.push(Element::new("C", vec![text("OO"), Value::Int(child), Value::Int(parent)]));
    }
    fn link_to(&mut self, child: i64, parent: i64, name: &str) {
        let values = vec![text("OP"), Value::Int(child), Value::Int(parent), text(name)];
        self.links.push(Element::new("C", values));
    }
}

fn layer(name: &str, mapping: &str, data: Vec<Element>, is_direct: bool) -> Element {
    numbered_layer(name, 0, "", mapping, data, is_direct)
}

/// One of several layers of a kind.
fn numbered_layer(
    name: &str,
    number: usize,
    label: &str,
    mapping: &str,
    data: Vec<Element>,
    is_direct: bool,
) -> Element {
    let reference = if is_direct { "Direct" } else { "IndexToDirect" };
    Element::new(name, vec![Value::Int(number as i64)])
        .with([
            one("Version", Value::Int(101)),
            one("Name", text(label)),
            one("MappingInformationType", text(mapping)),
            one("ReferenceInformationType", text(reference)),
        ])
        .with(data)
}

/// What a set of UVs is called, so that textures can name it.
fn uv_name(set: usize) -> String {
    format!("UVSet{set}")
}

fn geometry(w: &mut Writer, name: &str, mesh: &Mesh) -> i64 {
    let mut corners: Vec<i32> = mesh.corners.iter().map(|&c| c as i32).collect();
    let mut end = 0;
    for &size in &mesh.sizes {
        end += size as usize;
        corners[end - 1] = !corners[end - 1];
    }
    let doubles = |v: &mut dyn Iterator<Item = f32>| Value::Floats(v.map(f64::from).collect());
    let mut children = vec![
        one("Vertices", doubles(&mut mesh.points.iter().flat_map(|p| p.to_array()))),
        one("PolygonVertexIndex", Value::Shorts(corners)),
        one("GeometryVersion", Value::Int(124)),
    ];
    let mut kinds = Vec::new();
    if !mesh.normals.is_empty() {
        let normals = doubles(&mut mesh.normals.iter().flat_map(|n| n.to_array()));
        let data = vec![one("Normals", normals)];
        children.push(layer("LayerElementNormal", "ByPolygonVertex", data, true));
        kinds.push("LayerElementNormal");
    }
    for (set, all) in std::iter::once(&mesh.uvs).chain(&mesh.more_uvs).enumerate() {
        if all.is_empty() {
            continue;
        }
        let mut known: HashMap<[u32; 2], i32> = HashMap::new();
        let (mut uvs, mut indices) = (Vec::new(), Vec::new());
        for uv in all {
            let next = known.len() as i32;
            let i = *known.entry(uv.to_array().map(f32::to_bits)).or_insert(next);
            if i == next {
                uvs.extend(uv.to_array().map(f64::from));
            }
            indices.push(i);
        }
        let data = vec![one("UV", Value::Floats(uvs)), one("UVIndex", Value::Shorts(indices))];
        let label = uv_name(set);
        let name = "LayerElementUV";
        children.push(numbered_layer(name, set, &label, "ByPolygonVertex", data, false));
        if set == 0 {
            kinds.push(name);
        }
    }
    if !mesh.colors.is_empty() {
        let mut known: HashMap<[u32; 4], i32> = HashMap::new();
        let (mut colors, mut indices) = (Vec::new(), Vec::new());
        for color in &mesh.colors {
            let next = known.len() as i32;
            let i = *known.entry(color.to_array().map(f32::to_bits)).or_insert(next);
            if i == next {
                let [r, g, b, a] = color.to_array();
                let all = [encode_srgb(r), encode_srgb(g), encode_srgb(b), a];
                colors.extend(all.map(f64::from));
            }
            indices.push(i);
        }
        let data =
            vec![one("Colors", Value::Floats(colors)), one("ColorIndex", Value::Shorts(indices))];
        children.push(layer("LayerElementColor", "ByPolygonVertex", data, false));
        kinds.push("LayerElementColor");
    }
    let (mapping, slots) = if mesh.slots.iter().all(|&s| s == 0) {
        ("AllSame", vec![0])
    } else {
        ("ByPolygon", mesh.slots.iter().map(|&s| s as i32).collect())
    };
    let data = vec![one("Materials", Value::Shorts(slots))];
    children.push(layer("LayerElementMaterial", mapping, data, false));
    kinds.push("LayerElementMaterial");
    let elements = kinds.into_iter().map(|kind| {
        Element::new("LayerElement", Vec::new())
            .with([one("Type", text(kind)), one("TypedIndex", Value::Int(0))])
    });
    let all = Element::new("Layer", vec![Value::Int(0)]).with([one("Version", Value::Int(100))]);
    children.push(all.with(elements));
    // Each further set of UVs is a layer of its own.
    for set in 1..=mesh.more_uvs.len() {
        let part = Element::new("LayerElement", Vec::new())
            .with([one("Type", text("LayerElementUV")), one("TypedIndex", Value::Int(set as i64))]);
        let layer = Element::new("Layer", vec![Value::Int(set as i64)]);
        children.push(layer.with([one("Version", Value::Int(100)), part]));
    }
    w.add("Geometry", name, "Geometry", "Mesh", children)
}

fn placed(pose: BonePose) -> Vec<Element> {
    vec![
        vector("Lcl Translation", "Lcl Translation", pose.translation),
        vector("Lcl Rotation", "Lcl Rotation", degrees(pose.rotation, Vec3::ZERO)),
        vector("Lcl Scaling", "Lcl Scaling", pose.scale),
        whole("DefaultAttributeIndex", "int", 0),
        // Sizes of parents reach their children, as in engines.
        whole("InheritType", "enum", 1),
    ]
}

fn matrix(m: Affine3A) -> Value {
    Value::Floats(Mat4::from(m).to_cols_array().map(f64::from).to_vec())
}

/// Adds the light or camera of a node to an object.
fn lamp(w: &mut Writer, node: &Node, object: i64) {
    if let Some(light) = node.light {
        let mut all = vec![
            vector("Color", "Color", light.color),
            number("Intensity", light.intensity * 100.0),
            whole("CastShadows", "bool", light.casts_shadow.into()),
        ];
        if light.radius != 0.0 {
            all.push(number("AetherRadius", light.radius));
        }
        match light.kind {
            LightKind::Directional => all.push(whole("LightType", "enum", 1)),
            LightKind::Point { .. } => all.push(whole("LightType", "enum", 0)),
            LightKind::Spot { angle_degrees, blend, .. } => {
                all.push(whole("LightType", "enum", 2));
                all.push(number("InnerAngle", angle_degrees * (1.0 - blend)));
                all.push(number("OuterAngle", angle_degrees));
            }
            LightKind::Area { width, height, round, .. } => {
                all.push(whole("LightType", "enum", 3));
                all.push(number("AetherWidth", width));
                all.push(number("AetherHeight", height));
                all.push(whole("AetherRound", "bool", round.into()));
            }
        }
        if let LightKind::Point { range }
        | LightKind::Spot { range, .. }
        | LightKind::Area { range, .. } = light.kind
        {
            all.push(whole("EnableFarAttenuation", "bool", 1));
            all.push(number("FarAttenuationEnd", range));
        }
        let children = [properties(all), one("TypeFlags", text("Light"))];
        let id = w.add("NodeAttribute", &node.name, "NodeAttribute", "Light", children);
        w.link(id, object);
    }
    if let Some(camera) = node.camera {
        let mut all = vec![
            whole("ApertureMode", "enum", 2),
            number("FieldOfView", camera.fov_y_degrees),
            number("NearPlane", camera.near),
        ];
        all.extend(camera.far.map(|far| number("FarPlane", far)));
        if let Some(height) = camera.ortho_height {
            all.push(whole("CameraProjectionType", "enum", 1));
            all.push(number("OrthoZoom", height));
        }
        let children = [properties(all), one("TypeFlags", text("Camera"))];
        let id = w.add("NodeAttribute", &node.name, "NodeAttribute", "Camera", children);
        w.link(id, object);
    }
}

pub(crate) fn write(
    model: &Model,
    stem: &str,
    warnings: &mut Vec<String>,
) -> Result<Vec<(String, Vec<u8>)>, Error> {
    if model.nodes.is_empty() {
        return Err(Error::Empty);
    }
    if model.nodes.iter().any(|n| n.splats.is_some()) {
        warnings.push("FBX has no splats".to_owned());
    }
    let mut w = Writer { objects: Vec::new(), links: Vec::new(), next: 1_000_000 };
    let mut images = ImageFiles::new(model, stem);
    let materials: Vec<i64> =
        (0..model.materials.len()).map(|i| material(&mut w, model, i, &mut images)).collect();
    let mut is_joint = vec![false; model.nodes.len()];
    for &j in model.skins.iter().flat_map(|s| &s.joints) {
        is_joint[j] = true;
    }
    let is_moved = |i: usize| model.clips.iter().any(|c| c.channels.iter().any(|c| c.0 == i));
    let places = model.places();
    let mut objects = Vec::with_capacity(model.nodes.len());
    for (i, node) in model.nodes.iter().enumerate() {
        let is_lamp = node.light.is_some() || node.camera.is_some();
        // Lamps of FBX shine along -Y, and its cameras look along X.
        let quarter = std::f32::consts::FRAC_PI_2;
        let turn = if node.light.is_some() {
            Quat::from_rotation_x(quarter)
        } else {
            Quat::from_rotation_y(quarter)
        };
        let is_plain_lamp = is_lamp
            && node.mesh.is_none()
            && !(node.light.is_some() && node.camera.is_some())
            && !is_moved(i)
            && model.nodes.iter().all(|n| n.parent != Some(i));
        let mut pose = node.pose;
        if is_plain_lamp {
            pose.rotation *= turn;
        }
        let detail = match (&node.mesh, is_joint[i]) {
            (Some(_), _) => "Mesh",
            _ if is_plain_lamp && node.light.is_some() => "Light",
            _ if is_plain_lamp => "Camera",
            (_, true) => "LimbNode",
            _ => "Null",
        };
        let mut all = placed(pose);
        if !node.visible {
            all.push(property("Visibility", ["Visibility", "", "A"], [Value::Float(0.0)]));
        }
        let children =
            [one("Version", Value::Int(232)), properties(all), one("Shading", Value::Bool(true))];
        let object = w.add("Model", &node.name, "Model", detail, children);
        w.link(object, node.parent.map_or(0, |p| objects[p]));
        objects.push(object);
        if is_plain_lamp {
            lamp(&mut w, node, object);
        } else if is_lamp {
            for (light, camera, turn) in [
                (node.light, None, Quat::from_rotation_x(quarter)),
                (None, node.camera, Quat::from_rotation_y(quarter)),
            ] {
                if light.is_none() && camera.is_none() {
                    continue;
                }
                let part = Node { light, camera, ..Node::new(format!("{} lens", node.name), None) };
                let detail = if light.is_some() { "Light" } else { "Camera" };
                let pose = BonePose { rotation: turn, ..BonePose::IDENTITY };
                let children = [one("Version", Value::Int(232)), properties(placed(pose))];
                let inner = w.add("Model", &part.name, "Model", detail, children);
                w.link(inner, object);
                lamp(&mut w, &part, inner);
            }
        }
        if detail == "LimbNode" {
            let children = [one("TypeFlags", text("Skeleton"))];
            let id = w.add("NodeAttribute", &node.name, "NodeAttribute", "LimbNode", children);
            w.link(id, object);
        }
    }
    let mut shared: HashMap<*const Mesh, i64> = HashMap::new();
    // The channel of each shape, by node and number.
    let mut shapes: HashMap<(usize, usize), i64> = HashMap::new();
    // Where skinned meshes and their bones were when they were tied together.
    let mut bound: BTreeMap<usize, Affine3A> = BTreeMap::new();
    for (i, node) in model.nodes.iter().enumerate() {
        let Some(mesh) = &node.mesh else { continue };
        let is_still = node.skin.is_none() && mesh.shapes.is_empty();
        let known = shared.get(&Arc::as_ptr(mesh)).copied().filter(|_| is_still);
        let id = known.unwrap_or_else(|| geometry(&mut w, &node.name, mesh));
        shared.insert(Arc::as_ptr(mesh), id);
        w.link(id, objects[i]);
        for slot in 0..mesh.slot_count() {
            let material = node.materials.get(slot).copied().flatten();
            // Slots are counted by their links, so none may be missing.
            let material = material.map(|m| materials[m]).unwrap_or_else(|| {
                w.add("Material", "Material", "Material", "", [one("Version", Value::Int(102))])
            });
            w.link(material, objects[i]);
        }
        if let Some(skin) = node.skin.and_then(|s| model.skins.get(s)) {
            let children =
                [one("Version", Value::Int(101)), one("Link_DeformAcuracy", Value::Float(50.0))];
            let deformer = w.add("Deformer", &skin.name, "Deformer", "Skin", children);
            w.link(deformer, id);
            // Where the skeleton as a whole was when the mesh was tied to it.
            let above = |j: usize| model.nodes[j].parent;
            let mut top = skin.joints.first().and_then(|&j| above(j));
            while let Some(joint) = top.filter(|&j| is_joint[j]) {
                top = above(joint);
            }
            let skeleton = top.map_or(Affine3A::IDENTITY, |j| places[j]);
            bound.entry(i).or_insert(places[i]);
            for (number, (&joint, bind)) in skin.joints.iter().zip(&skin.binds).enumerate() {
                let (mut points, mut weights) = (Vec::new(), Vec::new());
                for (p, w) in mesh.weights.iter().enumerate() {
                    let share =
                        w.bones.iter().zip(w.weights).filter(|(b, _)| **b as usize == number);
                    let share: u32 = share.map(|(_, w)| u32::from(w)).sum();
                    if share > 0 {
                        points.push(p as i32);
                        weights.push(f64::from(share) / 65535.0);
                    }
                }
                if mesh.weights.is_empty() && number == 0 {
                    points = (0..mesh.points.len() as i32).collect();
                    weights = vec![1.0; points.len()];
                }
                let at = places[i] * bind.inverse();
                bound.entry(joint).or_insert(at);
                let children = [
                    one("Version", Value::Int(100)),
                    Element::new("UserData", vec![text(""), text("")]),
                    one("Indexes", Value::Shorts(points)),
                    one("Weights", Value::Floats(weights)),
                    one("Transform", matrix(*bind)),
                    one("TransformLink", matrix(at)),
                    one("TransformAssociateModel", matrix(skeleton)),
                ];
                let name = &model.nodes[joint].name;
                let cluster = w.add("Deformer", name, "SubDeformer", "Cluster", children);
                w.link(cluster, deformer);
                w.link(objects[joint], cluster);
            }
        }
        if !mesh.shapes.is_empty() {
            let version = || one("Version", Value::Int(100));
            let blend = w.add("Deformer", &node.name, "Deformer", "BlendShape", [version()]);
            w.link(blend, id);
            for (number, shape) in mesh.shapes.iter().enumerate() {
                let percent = f64::from(shape.rest) * 100.0;
                let children = [
                    version(),
                    one("DeformPercent", Value::Float(percent)),
                    one("FullWeights", Value::Floats(vec![100.0])),
                ];
                let channel =
                    w.add("Deformer", &shape.name, "SubDeformer", "BlendShapeChannel", children);
                w.link(channel, blend);
                shapes.insert((i, number), channel);
                let by = shape.moved.iter().flat_map(|(_, by)| by.to_array()).map(f64::from);
                let children = [
                    version(),
                    one("Indexes", Value::Shorts(shape.moved.iter().map(|m| m.0 as i32).collect())),
                    one("Vertices", Value::Floats(by.collect())),
                    one("Normals", Value::Floats(vec![0.0; shape.moved.len() * 3])),
                ];
                let target = w.add("Geometry", &shape.name, "Geometry", "Shape", children);
                w.link(target, channel);
            }
        }
    }
    if !bound.is_empty() {
        let count = bound.len() as i64;
        let all = bound.into_iter().map(|(i, place)| {
            let children = [one("Node", Value::Int(objects[i])), one("Matrix", matrix(place))];
            Element::new("PoseNode", Vec::new()).with(children)
        });
        let head = [
            one("Type", text("BindPose")),
            one("Version", Value::Int(100)),
            one("NbPoseNodes", Value::Int(count)),
        ];
        w.add("Pose", "BindPose", "Pose", "BindPose", head.into_iter().chain(all));
    }
    for clip in &model.clips {
        write_clip(&mut w, model, clip, &objects, &shapes);
    }
    let data = write_tree(&document(w, stem))?;
    let mut files = vec![(format!("{stem}.fbx"), data)];
    files.extend(images.files);
    Ok(files)
}

fn material(w: &mut Writer, model: &Model, i: usize, images: &mut ImageFiles<'_>) -> i64 {
    let surface = &model.materials[i];
    let m = &surface.values;
    let shine = ((1.0 - m.roughness) * 10.0).powi(2);
    let mut all = vec![
        vector("DiffuseColor", "Color", m.base_color),
        number("DiffuseFactor", 1.0),
        vector("EmissiveColor", "Color", m.emissive),
        number("EmissiveFactor", m.emissive_strength),
        number("Shininess", shine),
        number("ShininessExponent", shine),
        number("ReflectionFactor", m.metallic),
        // The same for programs that know physical materials.
        number("Maya|roughness", m.roughness),
        number("Maya|metalness", m.metallic),
    ];
    if !m.surface.is_opaque() {
        all.push(vector("TransparentColor", "Color", Vec3::ONE));
        all.push(number("TransparencyFactor", 1.0 - m.opacity));
        all.push(number("Opacity", m.opacity));
    }
    if let SurfaceMode::Mask { cutoff } = m.surface {
        all.push(number("AetherCutoff", cutoff));
    }
    if m.vertex_colors {
        all.push(whole("AetherVertexColors", "bool", 1));
    }
    let children = [
        one("Version", Value::Int(102)),
        one("ShadingModel", text("Phong")),
        one("MultiLayer", Value::Int(0)),
        properties(all),
    ];
    let id = w.add("Material", &surface.name, "Material", "", children);
    let t = &m.textures;
    let on = t.on_second;
    let alpha = t.base_color.filter(|_| !m.surface.is_opaque());
    for (image, channel, slot, is_second) in [
        (t.base_color, None, "DiffuseColor", on.base_color),
        (alpha, None, "TransparentColor", on.base_color),
        (t.normal, None, "NormalMap", on.normal),
        (t.emissive, None, "EmissiveColor", on.emissive),
        (t.metallic_roughness, Some(1), "ShininessExponent", on.metallic_roughness),
        (t.metallic_roughness, Some(2), "ReflectionFactor", on.metallic_roughness),
    ] {
        let Some(file) = image.and_then(|i| images.add(i, channel)) else { continue };
        let names = || [one("FileName", text(&file)), one("RelativeFilename", text(&file))];
        let video = w.add(
            "Video",
            &file,
            "Video",
            "Clip",
            [one("Type", text("Clip"))].into_iter().chain(names()),
        );
        let set = property("UVSet", ["KString", "", ""], [text(&uv_name(is_second.into()))]);
        let children = [
            one("Type", text("TextureVideoClip")),
            one("Version", Value::Int(202)),
            properties([set]),
        ];
        let texture = w.add("Texture", &file, "Texture", "", children.into_iter().chain(names()));
        w.link(video, texture);
        w.link_to(texture, id, slot);
    }
    id
}

fn write_clip(
    w: &mut Writer,
    model: &Model,
    clip: &ModelClip,
    objects: &[i64],
    shapes: &HashMap<(usize, usize), i64>,
) {
    let time = |t: f32| (f64::from(t) * SECOND).round() as i64;
    let all = clip.channels.iter().map(|c| &c.1).chain(clip.shapes.iter().map(|c| &c.2));
    let end = all.filter_map(|c| c.times.last()).fold(0.0f32, |a, &b| a.max(b));
    let span = ["LocalStart", "LocalStop", "ReferenceStart", "ReferenceStop"];
    let span = span.map(|name| {
        let v = if name.ends_with("Stop") { time(end) } else { 0 };
        property(name, ["KTime", "Time", ""], [Value::Int(v)])
    });
    let stack = w.add("AnimationStack", &clip.name, "AnimStack", "", [properties(span)]);
    let layer = w.add("AnimationLayer", "BaseLayer", "AnimLayer", "", []);
    w.link(layer, stack);
    let curves = |w: &mut Writer,
                  target: i64,
                  name: &str,
                  times: &[f32],
                  axes: &[(&str, Vec<f32>)],
                  is_step: bool| {
        let short = match name {
            "Lcl Translation" => "T",
            "Lcl Rotation" => "R",
            "Lcl Scaling" => "S",
            other => other,
        };
        let first = axes.iter().map(|(axis, values)| number(axis, values[0]));
        let node = w.add("AnimationCurveNode", short, "AnimCurveNode", "", [properties(first)]);
        w.link(node, layer);
        w.link_to(node, target, name);
        for (axis, values) in axes {
            let children = [
                one("Default", Value::Float(values[0].into())),
                one("KeyVer", Value::Int(4008)),
                one("KeyTime", Value::Ints(times.iter().map(|t| time(*t)).collect())),
                one("KeyValueFloat", Value::Singles(values.clone())),
                one("KeyAttrFlags", Value::Shorts(vec![if is_step { 2 } else { 4 }])),
                one("KeyAttrDataFloat", Value::Singles(vec![0.0; 4])),
                one("KeyAttrRefCount", Value::Shorts(vec![times.len() as i32])),
            ];
            let curve = w.add("AnimationCurve", "", "AnimCurve", "", children);
            w.link_to(curve, node, axis);
        }
    };
    for (node, channel) in &clip.channels {
        let (times, is_step) = key_times(channel);
        let mut axes = [("d|X", Vec::new()), ("d|Y", Vec::new()), ("d|Z", Vec::new())];
        let mut last = degrees(model.nodes[*node].pose.rotation, Vec3::ZERO);
        for &t in &times {
            let mut pose = BonePose::IDENTITY;
            channel.apply(t, &mut pose);
            let v = match channel.property {
                Property::Translation => pose.translation,
                Property::Scale => pose.scale,
                _ => {
                    last = degrees(pose.rotation, last);
                    last
                }
            };
            axes.iter_mut().zip(v.to_array()).for_each(|((_, all), v)| all.push(v));
        }
        let name = match channel.property {
            Property::Translation => "Lcl Translation",
            Property::Rotation => "Lcl Rotation",
            Property::Scale => "Lcl Scaling",
            _ => continue,
        };
        curves(w, objects[*node], name, &times, &axes, is_step);
    }
    let by_shape: BTreeMap<_, _> = clip.shapes.iter().map(|(n, s, c)| ((*n, *s), c)).collect();
    for (place, channel) in by_shape {
        let Some(&target) = shapes.get(&place) else { continue };
        let (times, is_step) = key_times(channel);
        let values = times.iter().map(|t| channel.value(*t)[0] * 100.0).collect();
        curves(w, target, "DeformPercent", &times, &[("d|DeformPercent", values)], is_step);
    }
}

/// The moments to write, and whether values hold until the next one.
fn key_times(channel: &Channel) -> (Vec<f32>, bool) {
    let is_step = channel.interpolation == Interpolation::Step;
    let is_straight =
        channel.interpolation == Interpolation::Linear && channel.property != Property::Rotation;
    let mut times = channel.times.clone();
    if is_step || is_straight {
        return (times, is_step);
    }
    // Angles do not change evenly between two turns, so keys are added in between.
    for pair in channel.times.windows(2) {
        let count = ((pair[1] - pair[0]) * RATE).ceil().min(10_000.0);
        let steps = 1..count as usize;
        times.extend(steps.map(|i| pair[0] + (pair[1] - pair[0]) * i as f32 / count));
    }
    times.sort_by(f32::total_cmp);
    times.dedup();
    (times, false)
}

fn document(w: Writer, stem: &str) -> Vec<Element> {
    let date = ["Year", "Month", "Day", "Hour", "Minute", "Second", "Millisecond"];
    let date = date.iter().zip([1970, 1, 1, 10, 0, 0, 0]).map(|(n, v)| one(n, Value::Int(v)));
    let header = Element::new("FBXHeaderExtension", Vec::new()).with([
        one("FBXHeaderVersion", Value::Int(1003)),
        one("FBXVersion", Value::Int(7400)),
        one("EncryptionType", Value::Int(0)),
        Element::new("CreationTimeStamp", Vec::new())
            .with([one("Version", Value::Int(1000))])
            .with(date),
        one("Creator", text("Aether Engine")),
    ]);
    let settings = Element::new("GlobalSettings", Vec::new()).with([
        one("Version", Value::Int(1000)),
        properties([
            whole("UpAxis", "int", 1),
            whole("UpAxisSign", "int", 1),
            whole("FrontAxis", "int", 2),
            whole("FrontAxisSign", "int", 1),
            whole("CoordAxis", "int", 0),
            whole("CoordAxisSign", "int", 1),
            whole("OriginalUpAxis", "int", 1),
            whole("OriginalUpAxisSign", "int", 1),
            // Metres, as centimetres.
            property("UnitScaleFactor", ["double", "Number", ""], [Value::Float(100.0)]),
            property("OriginalUnitScaleFactor", ["double", "Number", ""], [Value::Float(100.0)]),
        ]),
    ]);
    let mut counts: BTreeMap<&str, i64> = BTreeMap::new();
    for object in &w.objects {
        *counts.entry(&object.name).or_default() += 1;
    }
    let total = counts.values().sum::<i64>() + 1;
    let kinds: Vec<Element> = std::iter::once(("GlobalSettings", 1))
        .chain(counts)
        .map(|(kind, count)| one("ObjectType", text(kind)).with([one("Count", Value::Int(count))]))
        .collect();
    let definitions = Element::new("Definitions", Vec::new())
        .with([one("Version", Value::Int(100)), one("Count", Value::Int(total))])
        .with(kinds);
    let scene = Element::new("Document", vec![Value::Int(999_999), text(stem), text("Scene")])
        .with([one("RootNode", Value::Int(0))]);
    vec![
        header,
        one(
            "FileId",
            Value::Raw(
                b"\x28\xb3\x2a\xeb\xb6\x24\xcc\xc2\xbf\xc8\xb0\x2a\xa9\x2b\xfc\xf1".to_vec(),
            ),
        ),
        one("CreationTime", text("1970-01-01 10:00:00:000")),
        one("Creator", text("Aether Engine")),
        settings,
        Element::new("Documents", Vec::new()).with([one("Count", Value::Int(1)), scene]),
        Element::new("References", Vec::new()),
        definitions,
        Element::new("Objects", Vec::new()).with(w.objects),
        Element::new("Connections", Vec::new()).with(w.links),
        Element::new("Takes", Vec::new()).with([one("Current", text(""))]),
    ]
}
