//! Models as text of an OpenUSD layer. Binary files are made from that text.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::io::Cursor;
use std::sync::Arc;

use aether_asset::SurfaceMode;
use aether_asset::rig::{BonePose, Channel, Interpolation, PointWeights, Property};
use aether_core::{Camera, Light, LightKind, SplatCloud};
use glam::{Affine3A, Mat4, Quat, Vec3};
use openusd::{sdf, usdz};
use roxmltree::Document;

use super::quoted;
use crate::materialx::{self, identifier};
use crate::model::{Mesh, ModelSkin, Node};
use crate::obj::ImageFiles;
use crate::text::Names;
use crate::textures::decode_srgb;
use crate::{Error, Format, Model};

/// Time codes in each second.
const RATE: f64 = 30.0;

pub(super) struct Written {
    /// Definitions of prims.
    pub text: String,
    pub images: Vec<(String, Vec<u8>)>,
    /// The last moment of all clips, as a time code.
    pub end: f64,
    pub warnings: Vec<String>,
}

/// The parts of prims: names of schemas they have and other facts, and what is inside.
#[derive(Default)]
struct Prim {
    schemas: Vec<&'static str>,
    meta: Vec<String>,
    body: String,
}

impl Prim {
    fn named(name: &str, id: &str) -> Self {
        let mut out = Self::default();
        if name != id {
            out.meta.push(format!("displayName = {}", quoted(name)));
        }
        out
    }

    fn write(&self, kind: &str, id: &str, out: &mut String) {
        let mut meta = self.meta.clone();
        if !self.schemas.is_empty() {
            let schemas: Vec<String> = self.schemas.iter().map(|s| format!("\"{s}\"")).collect();
            meta.push(format!("prepend apiSchemas = [{}]", schemas.join(", ")));
        }
        let space = if kind.is_empty() { "" } else { " " };
        let _ = write!(out, "def{space}{kind} \"{id}\"");
        if !meta.is_empty() {
            let _ = write!(out, " (\n{}\n)", meta.join("\n"));
        }
        let _ = write!(out, "\n{{\n{}}}\n", self.body);
    }
}

fn vec3(v: Vec3) -> String {
    format!("({}, {}, {})", v.x, v.y, v.z)
}

fn quat(q: Quat) -> String {
    format!("({}, {}, {}, {})", q.w, q.x, q.y, q.z)
}

fn array<T>(all: impl IntoIterator<Item = T>, mut write: impl FnMut(T) -> String) -> String {
    let mut out = String::from("[");
    for (i, v) in all.into_iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&write(v));
    }
    out.push(']');
    out
}

fn matrix(m: Affine3A) -> String {
    let rows = Mat4::from(m).to_cols_array_2d();
    let row = |r: [f32; 4]| format!("({}, {}, {}, {})", r[0], r[1], r[2], r[3]);
    format!("({})", rows.map(row).join(", "))
}

/// The transform as three steps. `suffix` keeps them apart from others in weaker layers.
pub(super) fn transform(pose: BonePose, suffix: &str) -> String {
    let t = pose.translation.as_dvec3();
    format!(
        "double3 xformOp:translate{suffix} = ({}, {}, {})\nquatf xformOp:orient{suffix} = {}\n\
         float3 xformOp:scale{suffix} = {}\nuniform token[] xformOpOrder = \
         [\"xformOp:translate{suffix}\", \"xformOp:orient{suffix}\", \"xformOp:scale{suffix}\"]\n",
        t.x,
        t.y,
        t.z,
        quat(pose.rotation),
        vec3(pose.scale)
    )
}

/// Which joints move each point. `joint` translates numbers of the skin.
pub(super) fn weight_fields(mesh: &Mesh, joint: impl Fn(u16) -> usize) -> String {
    let width = PointWeights::width(&mesh.weights);
    let joints = mesh.weights.iter().flat_map(|w| w.bones.into_iter().take(width)).map(joint);
    let shares = mesh.weights.iter().flat_map(|w| w.weights.into_iter().take(width));
    format!(
        "int[] primvars:skel:jointIndices = {} (\nelementSize = {width}\ninterpolation = \
         \"vertex\"\n)\nfloat[] primvars:skel:jointWeights = {} (\nelementSize = \
         {width}\ninterpolation = \"vertex\"\n)\n",
        array(joints, |j| j.to_string()),
        array(shares, |w| (f32::from(w) / 65535.0).to_string())
    )
}

/// The shapes of the mesh at `path`, which clips know by `names`.
pub(super) fn shape_fields(mesh: &Mesh, path: &str, names: &[String]) -> String {
    let mut free = Names::default();
    let ids: Vec<String> = mesh.shapes.iter().map(|s| free.free(identifier(&s.name))).collect();
    let mut out = format!(
        "uniform token[] skel:blendShapes = {}\nrel skel:blendShapeTargets = {}\n",
        array(names, |s| quoted(s)),
        array(&ids, |id| format!("<{path}/{id}>"))
    );
    for (shape, id) in mesh.shapes.iter().zip(&ids) {
        let _ = writeln!(
            out,
            "def BlendShape \"{id}\"\n{{\nuniform vector3f[] offsets = {}\nuniform int[] \
             pointIndices = {}\n}}",
            array(&shape.moved, |(_, by)| vec3(*by)),
            array(&shape.moved, |(p, _)| p.to_string())
        );
    }
    out
}

/// The polygons. If the mesh replaces another one, what that may have had is taken away.
pub(super) fn mesh_fields(mesh: &Mesh, replaces: bool) -> String {
    let mut out = String::new();
    let min = mesh.points.iter().fold(Vec3::INFINITY, |m, p| m.min(*p));
    let max = mesh.points.iter().fold(Vec3::NEG_INFINITY, |m, p| m.max(*p));
    if min.is_finite() && max.is_finite() {
        let _ = writeln!(out, "float3[] extent = [{}, {}]", vec3(min), vec3(max));
    }
    let _ = writeln!(out, "int[] faceVertexCounts = {}", array(&mesh.sizes, u32::to_string));
    let _ = writeln!(out, "int[] faceVertexIndices = {}", array(&mesh.corners, u32::to_string));
    let _ = writeln!(out, "point3f[] points = {}", array(&mesh.points, |p| vec3(*p)));
    if !mesh.normals.is_empty() {
        // The primvar wins over the plain attribute, which weaker layers may have.
        let name = if replaces { "primvars:normals" } else { "normals" };
        let _ = writeln!(
            out,
            "normal3f[] {name} = {} (\ninterpolation = \"faceVarying\"\n)",
            array(&mesh.normals, |n| vec3(*n))
        );
    }
    if !mesh.uvs.is_empty() {
        let _ = writeln!(
            out,
            "texCoord2f[] primvars:st = {} (\ninterpolation = \"faceVarying\"\n)",
            array(&mesh.uvs, |uv| format!("({}, {})", uv.x, uv.y))
        );
    }
    for (set, uvs) in (1..).zip(&mesh.more_uvs) {
        let _ = writeln!(
            out,
            "texCoord2f[] primvars:st{set} = {} (\ninterpolation = \"faceVarying\"\n)",
            array(uvs, |uv| format!("({}, {})", uv.x, uv.y))
        );
    }
    if !mesh.colors.is_empty() {
        let _ = writeln!(
            out,
            "color3f[] primvars:displayColor = {} (\ninterpolation = \"faceVarying\"\n)\nfloat[] \
             primvars:displayOpacity = {} (\ninterpolation = \"faceVarying\"\n)",
            array(&mesh.colors, |c| vec3(c.truncate())),
            array(&mesh.colors, |c| c.w.to_string())
        );
    }
    out.push_str("uniform token subdivisionScheme = \"none\"\n");
    if replaces {
        for set in 1 + mesh.more_uvs.len()..aether_dcc::MAX_UV_SETS {
            let _ = writeln!(out, "texCoord2f[] primvars:st{set} = None");
        }
        for (set, _) in (1..).zip(&mesh.more_uvs) {
            let _ = writeln!(out, "int[] primvars:st{set}:indices = None");
        }
        if mesh.colors.is_empty() {
            out.push_str(
                "color3f[] primvars:displayColor = None\nfloat[] primvars:displayOpacity = None\n",
            );
        }
        out.push_str(
            "int[] primvars:displayColor:indices = None\nint[] \
             primvars:displayOpacity:indices = None\n",
        );
        out.push_str(
            "int[] primvars:st:indices = None\nint[] primvars:normals:indices = None\n\
             uniform token orientation = \"rightHanded\"\n",
        );
    }
    out
}

/// The type of prim that holds a light, and the schema that it needs besides.
pub(super) fn light_type(light: &Light) -> (&'static str, Option<&'static str>) {
    match light.kind {
        LightKind::Directional => ("DistantLight", None),
        LightKind::Point { .. } => ("SphereLight", None),
        LightKind::Spot { .. } => ("SphereLight", Some("ShapingAPI")),
        LightKind::Area { round: false, .. } => ("RectLight", None),
        LightKind::Area { round: true, .. } => ("DiskLight", None),
    }
}

/// `replaces` takes back what another kind of light may have said before.
pub(super) fn light_fields(light: &Light, replaces: bool) -> String {
    let mut out = format!(
        "color3f inputs:color = {}\nfloat inputs:exposure = 0\nfloat inputs:intensity = {}\n",
        vec3(light.color),
        light.intensity
    );
    if let LightKind::Point { range }
    | LightKind::Spot { range, .. }
    | LightKind::Area { range, .. } = light.kind
    {
        let _ = writeln!(out, "custom float aether:range = {range}");
    }
    // Overlays also have to take back what was said before.
    if !light.casts_shadow || replaces {
        let _ = writeln!(out, "bool inputs:shadow:enable = {}", light.casts_shadow);
    }
    // For other programs, the size of a sphere would change how bright it is.
    if light.radius != 0.0 || replaces {
        let _ = writeln!(out, "custom float aether:radius = {}", light.radius);
    }
    match light.kind {
        LightKind::Spot { angle_degrees, blend, .. } => {
            let _ = writeln!(
                out,
                "float inputs:shaping:cone:angle = {}\nfloat inputs:shaping:cone:softness = {blend}",
                angle_degrees * 0.5
            );
        }
        // Its light does not depend on its size then, as here.
        LightKind::Area { width, height, round: false, .. } => {
            let _ = writeln!(
                out,
                "float inputs:height = {height}\nbool inputs:normalize = true\nfloat \
                 inputs:width = {width}"
            );
        }
        // The format only has circles.
        LightKind::Area { width, height, round: true, .. } => {
            let _ = writeln!(
                out,
                "custom float aether:height = {height}\ncustom float aether:width = {width}\nbool \
                 inputs:normalize = true\nfloat inputs:radius = {}",
                (width * height).sqrt() * 0.5
            );
        }
        LightKind::Point { .. } if replaces => {
            out.push_str("float inputs:shaping:cone:angle = None\n");
        }
        _ => {}
    }
    out
}

/// Cameras without an end get this one, in units of the file.
pub(super) const ENDLESS: f64 = 100_000.0;

pub(super) fn camera_fields(camera: &Camera) -> String {
    // Apertures are in tenths of a metre, and that of orthographic views is what they see.
    let film = camera.ortho_height.map_or(15.2908, |h| f64::from(h) * 10.0);
    let focal = match camera.ortho_height {
        Some(_) => 50.0,
        None => film / 2.0 / (f64::from(camera.fov_y_degrees).to_radians() / 2.0).tan(),
    };
    let projection = if camera.ortho_height.is_some() { "orthographic" } else { "perspective" };
    format!(
        "float2 clippingRange = ({}, {})\nfloat focalLength = {focal}\nfloat \
         horizontalAperture = {}\nfloat verticalAperture = {film}\ntoken projection = \
         \"{projection}\"\n",
        camera.near,
        camera.far.unwrap_or(ENDLESS as f32),
        film * 16.0 / 9.0
    )
}

pub(super) fn points_fields(cloud: &SplatCloud) -> String {
    let splats = cloud.splats();
    let width = |r: Vec3| r.element_sum() / 3.0 * 4.0;
    let color = |c: [u8; 4]| {
        vec3(Vec3::from_array([0, 1, 2].map(|i| decode_srgb(f32::from(c[i]) / 255.0))))
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "point3f[] points = {}\nfloat[] widths = {} (\ninterpolation = \"vertex\"\n)",
        array(splats, |s| vec3(Vec3::from(s.position))),
        array(splats, |s| width(Vec3::from(s.scale)).to_string())
    );
    let _ = writeln!(
        out,
        "color3f[] primvars:displayColor = {} (\ninterpolation = \"vertex\"\n)\nfloat[] \
         primvars:displayOpacity = {} (\ninterpolation = \"vertex\"\n)",
        array(splats, |s| color(s.color)),
        array(splats, |s| (f32::from(s.color[3]) / 255.0).to_string())
    );
    out
}

/// Where the skeleton of some bones goes, and what follows it.
struct Skeleton {
    /// The node that it is below. `None` is the prim around everything.
    holder: Option<usize>,
    id: String,
    joints: Vec<usize>,
    /// Places when meshes were bound, for joints that have been asked for.
    binds: Vec<Option<Affine3A>>,
    shapes: Vec<SharedShape>,
}

/// The name of a shape for clips, how much shows at rest, and the node and number of each.
type SharedShape = (String, f32, Vec<(usize, usize)>);

/// How a mesh follows a skeleton.
struct Binding {
    skeleton: usize,
    /// The place of the mesh when it was bound.
    place: Affine3A,
    /// Joints of the skin as joints of the skeleton. A mesh with one and no weights is stiff.
    joints: Vec<usize>,
    /// Names of its shapes for clips.
    shapes: Vec<String>,
}

pub(super) struct Writer<'a> {
    model: &'a Model,
    base: String,
    places: Vec<Affine3A>,
    /// What each node is below, with bones left out.
    parents: Vec<Option<usize>>,
    children: HashMap<Option<usize>, Vec<usize>>,
    paths: Vec<String>,
    materials: Vec<String>,
    skeletons: Vec<Skeleton>,
    bindings: HashMap<usize, Binding>,
    /// Meshes that several nodes show, by address.
    prototypes: HashMap<*const Mesh, String>,
    images: ImageFiles<'a>,
    warnings: Vec<String>,
    end: f64,
}

impl<'a> Writer<'a> {
    /// `path` is what the prim around everything will have.
    pub fn new(model: &'a Model, path: &str, images: &str) -> Self {
        let places = model.places();
        let mut parents: Vec<Option<usize>> = Vec::new();
        for node in &model.nodes {
            parents.push(match node.parent {
                Some(p) if model.nodes[p].is_bone => parents[p],
                other => other,
            });
        }
        let mut children: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        for (i, node) in model.nodes.iter().enumerate() {
            if !node.is_bone || node.mesh.is_some() {
                children.entry(parents[i]).or_default().push(i);
            }
        }
        let mut names: HashMap<Option<usize>, Names> = HashMap::new();
        let mut paths: Vec<String> = Vec::new();
        for (i, node) in model.nodes.iter().enumerate() {
            let names = names.entry(parents[i]).or_insert_with(|| {
                let mut names = Names::default();
                // These are used for other things.
                for name in
                    ["Materials", "Prototypes", "Geometry", "Light", "Camera", "Points", "Skeleton"]
                {
                    names.free(name.to_owned());
                }
                names
            });
            let above = parents[i].map_or(path, |p| &paths[p]);
            let is_shown = !node.is_bone || node.mesh.is_some();
            paths.push(if is_shown {
                format!("{above}/{}", names.free(identifier(&node.name)))
            } else {
                String::new()
            });
        }
        let mut names = Names::default();
        let materials = model.materials.iter();
        let materials = materials
            .map(|m| format!("{path}/Materials/{}", names.free(identifier(&m.name))))
            .collect();
        let mut out = Self {
            model,
            base: path.to_owned(),
            places,
            parents,
            children,
            paths,
            materials,
            skeletons: Vec::new(),
            bindings: HashMap::new(),
            prototypes: HashMap::new(),
            images: ImageFiles::new(model, images),
            warnings: Vec::new(),
            end: 0.0,
        };
        out.bind();
        out.share();
        out
    }

    /// Finds the skeletons and what follows them.
    fn bind(&mut self) {
        let mut groups: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
        for (i, node) in self.model.nodes.iter().enumerate() {
            if node.is_bone {
                groups.entry(self.parents[i]).or_default().push(i);
            }
        }
        for (holder, joints) in groups {
            let binds = vec![None; joints.len()];
            let (id, shapes) = ("Skeleton".to_owned(), Vec::new());
            self.skeletons.push(Skeleton { holder, id, joints, binds, shapes });
        }
        for (i, node) in self.model.nodes.iter().enumerate() {
            let Some(mesh) = &node.mesh else { continue };
            let stiff =
                ModelSkin { name: String::new(), joints: vec![i], binds: vec![Affine3A::IDENTITY] };
            let skin = match node.skin.map(|s| &self.model.skins[s]) {
                Some(skin) => Some(skin),
                None => node.is_bone.then_some(&stiff),
            };
            let (skeleton, place, joints) = match skin {
                Some(skin) => {
                    let Some(found) = self.fit(skin) else {
                        self.warnings.push(format!("{} was written without its bones", node.name));
                        continue;
                    };
                    found
                }
                None if !mesh.shapes.is_empty() => {
                    // Shapes without bones move by the animation of a skeleton, too.
                    let above = self.parents[i];
                    let known = self.skeletons.iter().position(|s| s.holder == above);
                    let known = known.unwrap_or_else(|| {
                        self.skeletons.push(Skeleton {
                            holder: above,
                            id: "Skeleton".to_owned(),
                            joints: Vec::new(),
                            binds: Vec::new(),
                            shapes: Vec::new(),
                        });
                        self.skeletons.len() - 1
                    });
                    (known, Affine3A::IDENTITY, Vec::new())
                }
                None => continue,
            };
            let shapes = (0..mesh.shapes.len()).map(|s| self.name_shape(skeleton, i, s)).collect();
            self.bindings.insert(i, Binding { skeleton, place, joints, shapes });
        }
    }

    /// Finds a skeleton that has all joints where the skin wants them, or adds one.
    fn fit(&mut self, skin: &ModelSkin) -> Option<(usize, Affine3A, Vec<usize>)> {
        let holder = self.parents[*skin.joints.first()?];
        let groups: Vec<usize> =
            (0..self.skeletons.len()).filter(|&s| self.skeletons[s].holder == holder).collect();
        let first = *groups.first()?;
        let joints: Vec<usize> = skin
            .joints
            .iter()
            .map(|j| self.skeletons[first].joints.iter().position(|k| k == j))
            .collect::<Option<_>>()?;
        for s in groups {
            let binds = &self.skeletons[s].binds;
            let known = joints.iter().zip(&skin.binds).find_map(|(&j, b)| Some(binds[j]? * *b));
            let place = known.unwrap_or(Affine3A::IDENTITY);
            let fits = joints
                .iter()
                .zip(&skin.binds)
                .all(|(&j, b)| binds[j].is_none_or(|bind| (bind * *b).abs_diff_eq(place, 1e-4)));
            if fits {
                for (&j, b) in joints.iter().zip(&skin.binds) {
                    self.skeletons[s].binds[j].get_or_insert(place * b.inverse());
                }
                return Some((s, place, joints));
            }
        }
        let all = self.skeletons[first].joints.clone();
        let mut binds = vec![None; all.len()];
        for (&j, b) in joints.iter().zip(&skin.binds) {
            binds[j] = Some(b.inverse());
        }
        let count = self.skeletons.iter().filter(|s| s.holder == holder).count();
        let id = format!("Skeleton_{}", count + 1);
        self.skeletons.push(Skeleton { holder, id, joints: all, binds, shapes: Vec::new() });
        Some((self.skeletons.len() - 1, Affine3A::IDENTITY, joints))
    }

    /// Keys of a shape in each clip.
    fn shape_keys(&self, node: usize, shape: usize) -> Vec<Option<&'a Channel>> {
        let clips = self.model.clips.iter();
        clips
            .map(|c| c.shapes.iter().find(|(n, s, _)| (*n, *s) == (node, shape)).map(|(.., c)| c))
            .collect()
    }

    /// Shapes with one name have one weight, so those that move differently get other names.
    fn name_shape(&mut self, skeleton: usize, node: usize, shape: usize) -> String {
        let Some(mesh) = &self.model.nodes[node].mesh else { return String::new() };
        let of = &mesh.shapes[shape];
        let keys = self.shape_keys(node, shape);
        let mut name = of.name.clone();
        for i in 2.. {
            let known = self.skeletons[skeleton].shapes.iter().position(|(n, ..)| *n == name);
            let Some(known) = known else { break };
            let (_, rest, users) = &self.skeletons[skeleton].shapes[known];
            let is_same = *rest == of.rest
                && users[0].0 != node
                && self.shape_keys(users[0].0, users[0].1) == keys;
            if is_same {
                self.skeletons[skeleton].shapes[known].2.push((node, shape));
                return name;
            }
            name = format!("{} {i}", of.name);
        }
        self.skeletons[skeleton].shapes.push((name.clone(), of.rest, vec![(node, shape)]));
        name
    }

    /// Finds meshes that several nodes show.
    fn share(&mut self) {
        let mut users: Vec<(*const Mesh, usize)> = Vec::new();
        for (i, node) in self.model.nodes.iter().enumerate() {
            let Some(mesh) = node.mesh.as_ref().filter(|_| !self.bindings.contains_key(&i)) else {
                continue;
            };
            match users.iter_mut().find(|(m, _)| *m == Arc::as_ptr(mesh)) {
                Some(known) => known.1 += 1,
                None => users.push((Arc::as_ptr(mesh), 1)),
            }
        }
        for (mesh, _) in users.into_iter().filter(|(_, count)| *count > 1) {
            let name = format!("Mesh_{}", self.prototypes.len() + 1);
            self.prototypes.insert(mesh, name);
        }
    }

    /// Writes everything into one prim. Its name is the last part of the path.
    pub fn write(mut self, name: &str) -> Written {
        let id = self.base.rsplit('/').next().unwrap_or("Root").to_owned();
        let mut root = Prim::named(name, &id);
        root.meta.push("customData = {\nbool aetherRoot = 1\n}".to_owned());
        let mut body = String::new();
        self.write_shared(&mut body);
        self.write_skeletons(None, &mut body);
        for i in self.children.get(&None).cloned().unwrap_or_default() {
            self.node(i, &mut body);
        }
        self.write_materials(&mut body);
        root.body = body;
        let mut text = String::new();
        // Whatever has bones needs this kind of prim above it.
        let kind = if self.skeletons.is_empty() { "Xform" } else { "SkelRoot" };
        root.write(kind, &id, &mut text);
        self.warnings.dedup();
        Written { text, images: self.images.files, end: self.end, warnings: self.warnings }
    }

    fn write_shared(&self, out: &mut String) {
        if self.prototypes.is_empty() {
            return;
        }
        let mut all: Vec<(&String, &Mesh)> = Vec::new();
        for node in &self.model.nodes {
            let Some(mesh) = &node.mesh else { continue };
            if let Some(name) = self.prototypes.get(&Arc::as_ptr(mesh))
                && all.iter().all(|(n, _)| *n != name)
            {
                all.push((name, mesh));
            }
        }
        // A class is not shown itself.
        out.push_str("class \"Prototypes\"\n{\n");
        for (name, mesh) in all {
            let _ = write!(
                out,
                "def Xform \"{name}\"\n{{\ndef Mesh \"Mesh\"\n{{\n{}}}\n}}\n",
                mesh_fields(mesh, false)
            );
        }
        out.push_str("}\n");
    }

    fn bind_material(&self, node: &Node, prim: &mut Prim) {
        if let Some(material) = node.materials.first().copied().flatten() {
            prim.schemas.push("MaterialBindingAPI");
            let _ = writeln!(prim.body, "rel material:binding = <{}>", self.materials[material]);
        }
    }

    fn node(&mut self, i: usize, out: &mut String) {
        let node = &self.model.nodes[i];
        let path = self.paths[i].clone();
        let id = path.rsplit('/').next().unwrap_or("").to_owned();
        let mut prim = Prim::named(&node.name, &id);
        if !node.is_bone {
            let mut pose = node.pose;
            if node.parent != self.parents[i] {
                let above = self.parents[i].map_or(Affine3A::IDENTITY, |p| self.places[p]);
                let (scale, rotation, translation) =
                    (above.inverse() * self.places[i]).to_scale_rotation_translation();
                pose = BonePose { translation, rotation, scale };
                self.warnings.push(format!("{} no longer follows the bone it hangs on", node.name));
            }
            prim.body.push_str(&transform(pose, ""));
        }
        if !node.visible {
            prim.body.push_str("token visibility = \"invisible\"\n");
        }
        let children = self.children.get(&Some(i)).cloned().unwrap_or_default();
        let shared = node.mesh.as_ref().filter(|_| !self.bindings.contains_key(&i));
        let shared = shared.and_then(|m| self.prototypes.get(&Arc::as_ptr(m))).cloned();
        let has_skeleton = self.skeletons.iter().any(|s| s.holder == Some(i));
        let parts = [
            node.mesh.is_some(),
            node.light.is_some(),
            node.camera.is_some(),
            node.splats.is_some(),
        ];
        let count = parts.iter().filter(|p| **p).count();
        // A prim is one thing. If a node is more, each gets a child.
        let is_plain = count == 1 && children.is_empty() && shared.is_none() && !has_skeleton;
        let mut kind = "Xform";
        let mut below = String::new();
        if let Some(mesh) = &node.mesh {
            if is_plain {
                kind = "Mesh";
                self.mesh(i, mesh, &path, &mut prim);
            } else {
                let mut part = Prim::default();
                part.body.push_str("custom uniform token aether:part = \"mesh\"\n");
                let kind = if let Some(name) = shared {
                    part.meta.push(format!(
                        "instanceable = true\nprepend references = <{}/Prototypes/{name}>",
                        self.base
                    ));
                    self.bind_material(node, &mut part);
                    "Xform"
                } else {
                    self.mesh(i, mesh, &format!("{path}/Geometry"), &mut part);
                    "Mesh"
                };
                part.write(kind, "Geometry", &mut below);
            }
        }
        let mut other =
            |(ty, schema): (&'static str, Option<&'static str>), name, fields: String| {
                if is_plain {
                    kind = ty;
                    prim.schemas.extend(schema);
                    prim.body.push_str(&fields);
                } else {
                    let body = format!("custom uniform token aether:part = \"other\"\n{fields}");
                    let schemas = schema.into_iter().collect();
                    let part = Prim { body, schemas, ..Prim::default() };
                    part.write(ty, name, &mut below);
                }
            };
        if let Some(light) = &node.light {
            other(light_type(light), "Light", light_fields(light, false));
        }
        if let Some(camera) = &node.camera {
            other(("Camera", None), "Camera", camera_fields(camera));
        }
        if let Some(cloud) = &node.splats {
            other(("Points", None), "Points", points_fields(cloud));
            self.warnings.push(format!("{}: the splats became round points", node.name));
        }
        prim.body.push_str(&below);
        let mut body = std::mem::take(&mut prim.body);
        self.write_skeletons(Some(i), &mut body);
        for child in children {
            self.node(child, &mut body);
        }
        prim.body = body;
        prim.write(kind, &id, out);
    }

    fn mesh(&mut self, i: usize, mesh: &Mesh, path: &str, prim: &mut Prim) {
        prim.body.push_str(&mesh_fields(mesh, false));
        self.bind_material(&self.model.nodes[i], prim);
        let Some(binding) = self.bindings.get(&i) else { return };
        let body = &mut prim.body;
        prim.schemas.push("SkelBindingAPI");
        let _ = writeln!(body, "rel skel:skeleton = <{}>", self.skeleton_path(binding.skeleton));
        if !binding.joints.is_empty() {
            let _ = writeln!(
                body,
                "matrix4d primvars:skel:geomBindTransform = {}",
                matrix(binding.place)
            );
            if mesh.weights.is_empty() {
                let _ = writeln!(
                    body,
                    "int[] primvars:skel:jointIndices = [{}] (\nelementSize = 1\ninterpolation = \
                     \"constant\"\n)\nfloat[] primvars:skel:jointWeights = [1] (\nelementSize = \
                     1\ninterpolation = \"constant\"\n)",
                    binding.joints[0]
                );
            } else {
                let joint = |b: u16| binding.joints.get(usize::from(b)).copied().unwrap_or(0);
                body.push_str(&weight_fields(mesh, joint));
            }
        }
        if !mesh.shapes.is_empty() {
            body.push_str(&shape_fields(mesh, path, &binding.shapes));
        }
    }

    fn skeleton_path(&self, number: usize) -> String {
        let skeleton = &self.skeletons[number];
        let above = skeleton.holder.map_or(&self.base, |h| &self.paths[h]);
        format!("{above}/{}", skeleton.id)
    }

    fn write_skeletons(&mut self, holder: Option<usize>, out: &mut String) {
        for number in 0..self.skeletons.len() {
            if self.skeletons[number].holder == holder {
                self.skeleton(number, out);
            }
        }
    }

    fn skeleton(&mut self, number: usize, out: &mut String) {
        let path = self.skeleton_path(number);
        let skeleton = &self.skeletons[number];
        let nodes = &self.model.nodes;
        let above = skeleton.holder.map_or(Affine3A::IDENTITY, |h| self.places[h]).inverse();
        // Joints are named by paths.
        let mut names: HashMap<Option<usize>, Names> = HashMap::new();
        let mut joints: Vec<String> = Vec::new();
        for &j in &skeleton.joints {
            let parent = nodes[j].parent.and_then(|p| skeleton.joints.iter().position(|&k| k == p));
            let name = names.entry(parent).or_default().free(identifier(&nodes[j].name));
            joints.push(parent.map_or(name.clone(), |p| format!("{}/{name}", joints[p])));
        }
        let mut poses: Vec<BonePose> = skeleton.joints.iter().map(|&j| nodes[j].pose).collect();
        let mut titles: Vec<&str> = skeleton.joints.iter().map(|&j| &*nodes[j].name).collect();
        let mut binds: Vec<Affine3A> = skeleton
            .binds
            .iter()
            .zip(&skeleton.joints)
            .map(|(b, &j)| b.unwrap_or(above * self.places[j]))
            .collect();
        if joints.is_empty() {
            // Skeletons without joints are not valid.
            joints.push("Root".to_owned());
            titles.push("Root");
            poses.push(BonePose::IDENTITY);
            binds.push(Affine3A::IDENTITY);
        }
        let mut prim = Prim::default();
        prim.schemas.push("SkelBindingAPI");
        let tokens = array(&joints, |j| quoted(j));
        let _ = writeln!(
            prim.body,
            "uniform token[] joints = {tokens}\nuniform token[] jointNames = {}\nuniform \
             matrix4d[] bindTransforms = {}\nuniform matrix4d[] restTransforms = {}",
            array(&titles, |t| quoted(t)),
            array(&binds, |b| matrix(*b)),
            array(&poses, |p| matrix(p.affine()))
        );
        let mut clips = Names::default();
        let mut below = String::new();
        let mut end = self.end;
        for (c, clip) in self.model.clips.iter().enumerate() {
            let keys: Vec<Vec<&Channel>> = skeleton
                .joints
                .iter()
                .map(|j| clip.channels.iter().filter(|(n, _)| n == j).map(|(_, c)| c).collect())
                .collect();
            let shapes: Vec<Option<&Channel>> = skeleton
                .shapes
                .iter()
                .map(|(_, _, users)| self.shape_keys(users[0].0, users[0].1)[c])
                .collect();
            if keys.iter().all(Vec::is_empty) && shapes.iter().all(Option::is_none) {
                continue;
            }
            let id = clips.free(identifier(&clip.name));
            if below.is_empty() {
                let _ = writeln!(prim.body, "rel skel:animationSource = <{path}/{id}>");
            }
            let mut animation = Prim::named(&clip.name, &id);
            let body = &mut animation.body;
            let _ = writeln!(body, "uniform token[] joints = {tokens}");
            let pose_at = |j: usize, time: f32| {
                let mut pose = poses[j];
                keys.get(j).into_iter().flatten().for_each(|c| c.apply(time, &mut pose));
                pose
            };
            for (property, ty, name) in [
                (Property::Translation, "float3[]", "translations"),
                (Property::Rotation, "quatf[]", "rotations"),
                (Property::Scale, "half3[]", "scales"),
            ] {
                let all = keys.iter().flatten().filter(|c| c.property == property);
                let times = moments(all.copied());
                let value = |time: f32| {
                    array(0..joints.len(), |j| {
                        let pose = pose_at(j, time);
                        match property {
                            Property::Translation => vec3(pose.translation),
                            Property::Rotation => quat(pose.rotation),
                            _ => vec3(pose.scale),
                        }
                    })
                };
                end = end.max(samples(body, ty, name, &times, value));
            }
            if !skeleton.shapes.is_empty() {
                let _ = writeln!(
                    body,
                    "uniform token[] blendShapes = {}",
                    array(&skeleton.shapes, |s| quoted(&s.0))
                );
                let times = moments(shapes.iter().flatten().copied());
                let value = |time: f32| {
                    array(skeleton.shapes.iter().zip(&shapes), |((_, rest, _), c)| {
                        c.map_or(*rest, |c| c.value(time)[0]).to_string()
                    })
                };
                // What shows at rest stays known next to the keys.
                let rest = array(&skeleton.shapes, |s| s.1.to_string());
                if !times.is_empty() {
                    let _ = writeln!(body, "float[] blendShapeWeights = {rest}");
                }
                end = end.max(samples(body, "float[]", "blendShapeWeights", &times, value));
            }
            animation.write("SkelAnimation", &id, &mut below);
        }
        if below.is_empty() && !skeleton.shapes.is_empty() {
            let _ = writeln!(
                below,
                "def SkelAnimation \"Rest\"\n{{\nuniform token[] blendShapes = {}\nfloat[] \
                 blendShapeWeights = {}\n}}",
                array(&skeleton.shapes, |s| quoted(&s.0)),
                array(&skeleton.shapes, |s| s.1.to_string())
            );
            let _ = writeln!(prim.body, "rel skel:animationSource = <{path}/Rest>");
        }
        prim.body.push_str(&below);
        prim.write("Skeleton", &skeleton.id.clone(), out);
        self.end = end;
    }

    fn write_materials(&mut self, out: &mut String) {
        if self.model.materials.is_empty() {
            return;
        }
        out.push_str("def Scope \"Materials\"\n{\n");
        for number in 0..self.model.materials.len() {
            let text = self.material(number);
            out.push_str(&text);
        }
        out.push_str("}\n");
    }

    /// Both as preview surface, which all programs know, and as OpenPBR in MaterialX.
    fn material(&mut self, number: usize) -> String {
        let surface = &self.model.materials[number];
        let path = self.materials[number].clone();
        let id = path.rsplit('/').next().unwrap_or("").to_owned();
        let mut prim = Prim::named(&surface.name, &id);
        let m = &surface.values;
        let t = &m.textures;
        let glow = m.emissive * m.emissive_strength;
        let _ =
            writeln!(prim.body, "token outputs:surface.connect = <{path}/Preview.outputs:surface>");
        let mut shader = "def Shader \"Preview\"\n{\nuniform token info:id = \
                          \"UsdPreviewSurface\"\ntoken outputs:surface\n"
            .to_owned();
        // The preview takes colours of the mesh only as they are.
        let is_shown = m.vertex_colors && m.base_color == Vec3::ONE && t.base_color.is_none();
        if m.vertex_colors {
            prim.body.push_str("custom bool aether:vertexColors = 1\n");
            if !is_shown {
                self.warnings.push(format!(
                    "{}: previews show it without the colours of vertices",
                    surface.name
                ));
            }
        }
        let on = t.on_second;
        let mut textures = String::new();
        let mut has_images = false;
        let rough = [m.metallic, m.roughness, m.metallic, 1.0];
        let (color, light) =
            (m.base_color.extend(m.opacity).to_array(), glow.extend(1.0).to_array());
        let bumps = [2.0 * m.normal_scale, 2.0 * m.normal_scale, 2.0, 1.0];
        let alpha = t.base_color.filter(|_| !m.surface.is_opaque());
        // Input, its type and value, the image with its name, channel, colour space, scale, and
        // whether it lies on the second set of UVs.
        let inputs = [
            (
                "diffuseColor",
                "color3f",
                vec3(m.base_color),
                t.base_color,
                "Color",
                "rgb",
                "sRGB",
                color,
                on.base_color,
            ),
            (
                "opacity",
                "float",
                if m.surface.is_opaque() { String::new() } else { m.opacity.to_string() },
                alpha,
                "Color",
                "a",
                "sRGB",
                color,
                on.base_color,
            ),
            (
                "emissiveColor",
                "color3f",
                vec3(glow),
                t.emissive,
                "Glow",
                "rgb",
                "sRGB",
                light,
                on.emissive,
            ),
            (
                "metallic",
                "float",
                m.metallic.to_string(),
                t.metallic_roughness,
                "Surface",
                "b",
                "raw",
                rough,
                on.metallic_roughness,
            ),
            (
                "roughness",
                "float",
                m.roughness.to_string(),
                t.metallic_roughness,
                "Surface",
                "g",
                "raw",
                rough,
                on.metallic_roughness,
            ),
            (
                "normal",
                "normal3f",
                String::new(),
                t.normal,
                "Bumps",
                "rgb",
                "raw",
                bumps,
                on.normal,
            ),
            (
                "occlusion",
                "float",
                String::new(),
                t.occlusion,
                "Shade",
                "r",
                "raw",
                [1.0; 4],
                on.occlusion,
            ),
        ];
        let mut written: Vec<&str> = Vec::new();
        for (input, ty, value, image, name, channel, space, scale, is_second) in inputs {
            if is_shown && matches!(input, "diffuseColor" | "opacity") && !value.is_empty() {
                let _ = match input {
                    "opacity" => writeln!(
                        shader,
                        "float inputs:opacity.connect = <{path}/MeshOpacity.outputs:result>"
                    ),
                    _ => writeln!(
                        shader,
                        "color3f inputs:diffuseColor.connect = <{path}/MeshColor.outputs:result>"
                    ),
                };
                continue;
            }
            let Some(file) = image.and_then(|i| self.images.add(i, None)) else {
                if !value.is_empty() {
                    let _ = writeln!(shader, "{ty} inputs:{input} = {value}");
                }
                continue;
            };
            has_images = true;
            let places = if is_second { "Places2" } else { "Places" };
            let _ =
                writeln!(shader, "{ty} inputs:{input}.connect = <{path}/{name}.outputs:{channel}>");
            if written.contains(&name) {
                continue;
            }
            written.push(name);
            let _ = write!(
                textures,
                "def Shader \"{name}\"\n{{\nuniform token info:id = \"UsdUVTexture\"\nasset \
                 inputs:file = @./{file}@\ntoken inputs:sourceColorSpace = \"{space}\"\nfloat2 \
                 inputs:st.connect = <{path}/{places}.outputs:result>\ntoken inputs:wrapS = \
                 \"repeat\"\ntoken inputs:wrapT = \"repeat\"\nfloat4 inputs:scale = ({}, {}, {}, \
                 {})\n",
                scale[0], scale[1], scale[2], scale[3]
            );
            if input == "normal" {
                let _ =
                    writeln!(textures, "float4 inputs:bias = ({0}, {0}, -1, 0)", -m.normal_scale);
            }
            textures.push_str(
                "float3 outputs:rgb\nfloat outputs:r\nfloat outputs:g\nfloat outputs:b\nfloat outputs:a\n}\n",
            );
        }
        if let SurfaceMode::Mask { cutoff } = m.surface {
            let _ = writeln!(shader, "float inputs:opacityThreshold = {cutoff}");
        }
        shader.push_str("}\n");
        if is_shown {
            for (name, width, primvar, usual) in [
                ("MeshColor", "3", "displayColor", "(1, 1, 1)"),
                ("MeshOpacity", "", "displayOpacity", "1"),
            ] {
                let _ = write!(
                    textures,
                    "def Shader \"{name}\"\n{{\nuniform token info:id = \
                     \"UsdPrimvarReader_float{width}\"\nstring inputs:varname = \
                     \"{primvar}\"\nfloat{width} inputs:fallback = {usual}\nfloat{width} \
                     outputs:result\n}}\n"
                );
            }
        }
        if textures.contains("Places2") {
            textures.push_str(
                "def Shader \"Places2\"\n{\nuniform token info:id = \"UsdPrimvarReader_float2\"\n\
                 string inputs:varname = \"st1\"\nfloat2 outputs:result\n}\n",
            );
        }
        if has_images {
            textures.push_str(
                "def Shader \"Places\"\n{\nuniform token info:id = \"UsdPrimvarReader_float2\"\n\
                 string inputs:varname = \"st\"\nfloat2 outputs:result\n}\n",
            );
        }
        // The same names of files as above come from the same collection of images.
        let text = materialx::write(&[(&id, surface)], &mut self.images);
        if let Ok(document) = Document::parse(&text) {
            let _ = writeln!(
                prim.body,
                "token outputs:mtlx:surface.connect = <{path}/{id}_shader.outputs:out>"
            );
            materialx::write_nodes(document.root_element(), &path, &path, "./", &mut textures);
        }
        prim.body.push_str(&shader);
        prim.body.push_str(&textures);
        let mut out = String::new();
        prim.write("Material", &id, &mut out);
        out
    }
}

/// Moments at which the values have to be written, so that a straight way between them is right.
fn moments<'a>(channels: impl Iterator<Item = &'a Channel>) -> Vec<f32> {
    let mut out: Vec<f32> = Vec::new();
    for c in channels {
        out.extend(&c.times);
        match c.interpolation {
            Interpolation::Linear => {}
            // The old value stays until just before the next.
            Interpolation::Step => out.extend(c.times[1..].iter().map(|t| t - 1e-4)),
            Interpolation::Cubic => {
                let (first, last) = (c.times[0], c.times[c.times.len() - 1]);
                let steps = ((last - first) * RATE as f32).ceil().clamp(0.0, 100_000.0) as usize;
                out.extend((1..steps).map(|i| first + i as f32 / RATE as f32));
            }
        }
    }
    out.retain(|t| *t >= 0.0);
    out.sort_by(f32::total_cmp);
    out.dedup();
    // One moment would not be movement, but may still differ from the rest.
    if let [only] = *out {
        out.push(only + 1.0 / RATE as f32);
    }
    out
}

/// Writes an attribute with keys, or as it always is. Returns the last time code.
fn samples(
    out: &mut String,
    ty: &str,
    name: &str,
    times: &[f32],
    value: impl Fn(f32) -> String,
) -> f64 {
    if times.is_empty() {
        let _ = writeln!(out, "{ty} {name} = {}", value(0.0));
        return 0.0;
    }
    let _ = writeln!(out, "{ty} {name}.timeSamples = {{");
    let code = |t: f32| f64::from(t) * RATE;
    for &t in times {
        let _ = writeln!(out, "{}: {},", code(t), value(t));
    }
    out.push_str("}\n");
    times.last().map_or(0.0, |t| code(*t))
}

/// The beginning of a layer in metres with Y up.
pub(super) fn header(default_prim: &str, end: f64) -> String {
    let mut out = format!(
        "#usda 1.0\n(\ndefaultPrim = {}\ndoc = \"Aether Engine\"\nmetersPerUnit = 1\nupAxis = \
         \"Y\"\ntimeCodesPerSecond = {RATE}\n",
        quoted(default_prim)
    );
    if end > 0.0 {
        let _ = writeln!(out, "startTimeCode = 0\nendTimeCode = {end}");
    }
    out.push_str(")\n\n");
    out
}

/// Text of a layer in the wanted format, which is read once to make sure that it is right.
pub(super) fn encode(
    text: String,
    format: Format,
    change: impl FnOnce(&mut sdf::Data) -> Result<(), Error>,
) -> Result<Vec<u8>, Error> {
    let layer = sdf::Layer::from_bytes("export", text.into_bytes()).map_err(Error::damaged)?;
    let mut data = sdf::Data::from_abstract(layer.data()).map_err(Error::damaged)?;
    change(&mut data)?;
    let id = if format == Format::Usda { "usda" } else { "usdc" };
    let writer = sdf::LayerRegistry::find_by_id(id)
        .ok_or_else(|| Error::unsupported("the OpenUSD library lacks a format"))?;
    let mut out = Cursor::new(Vec::new());
    writer.write(&data, &mut out).map_err(Error::damaged)?;
    Ok(out.into_inner())
}

/// Puts files into one package. The first has to be the layer.
pub(super) fn pack(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, Error> {
    let mut archive = usdz::ArchiveWriter::new(Cursor::new(Vec::new()));
    for (name, data) in files {
        archive.add_layer(name, data).map_err(Error::damaged)?;
    }
    Ok(archive.finish().map_err(Error::damaged)?.into_inner())
}
