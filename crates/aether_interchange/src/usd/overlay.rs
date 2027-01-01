//! Writes the edits of an imported file as a layer over it. The old files stay as they are.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use aether_asset::rig::BonePose;
use aether_core::{EntityId, Scene};
use openusd::sdf::{self, AbstractData};
use openusd::vt::Value;

use super::write::{self, Writer};
use super::{edits, files};
use crate::model::Surface;
use crate::text::Names;
use crate::{Error, Format, Model};

/// Where new materials go.
const MATERIALS: &str = "AetherMaterials";

/// Changes of a prim, and of those below it.
#[derive(Default)]
struct Over {
    kind: Option<&'static str>,
    schemas: BTreeSet<&'static str>,
    meta: Vec<String>,
    body: String,
    children: BTreeMap<String, Over>,
}

impl Over {
    fn at(&mut self, path: &str) -> &mut Self {
        path.split('/')
            .filter(|n| !n.is_empty())
            .fold(self, |at, name| at.children.entry(name.to_owned()).or_default())
    }

    fn write(&self, out: &mut String) {
        out.push_str(&self.body);
        for (name, child) in &self.children {
            let kind = child.kind.map_or(String::new(), |k| format!(" {k}"));
            let mut meta = child.meta.clone();
            if !child.schemas.is_empty() {
                let all: Vec<String> = child.schemas.iter().map(|s| format!("\"{s}\"")).collect();
                meta.push(format!("prepend apiSchemas = [{}]", all.join(", ")));
            }
            let _ = write!(out, "over{kind} \"{name}\"");
            if !meta.is_empty() {
                let _ = write!(out, " (\n{}\n)", meta.join("\n"));
            }
            out.push_str("\n{\n");
            child.write(out);
            out.push_str("}\n");
        }
    }
}

/// Whether a layer can say something about this. Copies that a prim makes have no path.
fn is_real(prim: &str) -> bool {
    !prim.contains('[')
}

pub(super) fn write(
    scene: &Scene,
    root: EntityId,
    format: Format,
    name: &str,
    stem: &str,
    warnings: &mut Vec<String>,
) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let link = scene.usd_prim(root).ok_or(Error::Empty)?;
    let asset = scene.layers_of(link.layers).ok_or(Error::Empty)?;
    let layers = &asset.layers;
    let found = edits::find(scene, root, layers, &link.variants)?;
    let mut top = Over::default();
    let mut touched: BTreeSet<String> = BTreeSet::new();
    let mut lost: Vec<String> = Vec::new();
    let mut materials = Model { images: found.now.images.clone(), ..Model::default() };
    let mut material_names = Names::default();

    let own_sets: BTreeSet<&str> =
        link.variants.keys().filter_map(|k| files::split_set(k)).map(|(p, _)| p).collect();
    for prim in own_sets {
        top.at(prim).meta.push(files::selections(&link.variants, prim));
    }
    for pair in &found.pairs {
        let (prim, changes) = (&pair.prim, pair.changes);
        if prim == "/" {
            if changes.transform {
                warnings.push(
                    "the place of the whole file in the scene was not written, since files have \
                     none"
                        .to_owned(),
                );
            }
            continue;
        }
        if changes == edits::Changes::default() {
            continue;
        }
        let title = &pair.now.name;
        // The part of a mesh that has no subset belongs to the mesh itself.
        let whole = prim.strip_suffix("[rest]");
        if !is_real(whole.unwrap_or(prim)) {
            lost.push(title.clone());
            continue;
        }
        let is_part = whole.is_some() || {
            let above = prim.rsplit_once('/').map_or("", |(above, _)| above);
            found.read.subsets.contains(prim) && !above.is_empty()
        };
        let mesh_prim = found.read.mesh_prims.get(prim).map_or(prim.as_str(), String::as_str);
        let mesh_prim = whole.unwrap_or(mesh_prim);
        if changes.name && !is_part {
            top.at(prim).meta.push(format!("displayName = {}", files::quoted(title)));
            touched.insert(prim.clone());
        }
        if changes.visible && !is_part {
            let value = if pair.now.visible { "inherited" } else { "invisible" };
            let _ = writeln!(top.at(prim).body, "token visibility = \"{value}\"");
            touched.insert(prim.clone());
        }
        if changes.transform {
            if is_part || pair.now.skin.is_some() {
                lost.push(format!("the place of {title}"));
            } else {
                let t = pair.now.transform;
                let pose =
                    BonePose { translation: t.translation, rotation: t.rotation, scale: t.scale };
                top.at(prim).body.push_str(&write::transform(pose, ":aether"));
                touched.insert(prim.clone());
            }
        }
        if changes.light || changes.camera || changes.splats {
            // `is_other` if the prim had another type before.
            let mut change =
                |had: bool,
                 now: Option<String>,
                 (ty, schema, is_other): (&'static str, Option<&'static str>, bool),
                 name: &str| match now {
                    Some(fields) if had => {
                        // It may be a part of the prim, which only files of Aether have.
                        let part = format!("{prim}/{name}");
                        let to = if found.read.parts.contains(&part) { &part } else { prim };
                        let over = top.at(to);
                        over.body.push_str(&fields);
                        over.schemas.extend(schema);
                        over.kind = over.kind.or(is_other.then_some(ty));
                        touched.insert(to.clone());
                    }
                    Some(fields) => {
                        let schemas = schema.map_or(String::new(), |s| {
                            format!(" (\nprepend apiSchemas = [\"{s}\"]\n)")
                        });
                        let _ = write!(
                            top.at(prim).body,
                            "def {ty} \"{name}\"{schemas}\n{{\ncustom uniform token aether:part = \
                         \"other\"\n{fields}}}\n"
                        );
                        touched.insert(prim.clone());
                    }
                    None => {
                        let part = format!("{prim}/{name}");
                        if found.read.parts.contains(&part) {
                            top.at(&part).meta.push("active = false".to_owned());
                            touched.insert(part);
                        } else {
                            lost.push(format!("that {title} lost its {}", name.to_lowercase()));
                        }
                    }
                };
            let (a, b) = (&pair.before, &pair.now);
            if changes.light {
                let had = a.light.is_some();
                let fields = b.light.as_ref().map(|l| write::light_fields(l, had));
                let (ty, schema) = b.light.as_ref().map_or(("", None), write::light_type);
                let is_other = a.light.is_some_and(|l| write::light_type(&l).0 != ty);
                change(had, fields, (ty, schema, is_other), "Light");
            }
            if changes.camera {
                let now = b.camera.as_ref().map(write::camera_fields);
                change(a.camera.is_some(), now, ("Camera", None, false), "Camera");
            }
            if changes.splats {
                let node = found.now.nodes.iter().find(|n| n.entity == Some(pair.id));
                let now = node.and_then(|n| n.splats.as_ref()).map(write::points_fields);
                change(a.splats.is_some(), now, ("Points", None, false), "Points");
            }
        }
        let now = edits::mesh_of(&found.now, pair.id);
        if changes.mesh {
            match now {
                _ if is_part => lost.push(format!("the new shape of {title}")),
                Some(mesh) if pair.before.mesh.is_some() => {
                    let over = top.at(mesh_prim);
                    over.kind = Some("Mesh");
                    over.body.push_str(&write::mesh_fields(mesh, true));
                    if !mesh.weights.is_empty() {
                        over.body.push_str(&write::weight_fields(mesh, usize::from));
                    }
                    if !mesh.shapes.is_empty() {
                        let names: Vec<String> =
                            mesh.shapes.iter().map(|s| s.name.clone()).collect();
                        over.body.push_str(&write::shape_fields(mesh, mesh_prim, &names));
                    }
                    touched.insert(mesh_prim.to_owned());
                }
                Some(mesh) => {
                    let _ = write!(
                        top.at(prim).body,
                        "def Mesh \"Geometry\"\n{{\ncustom uniform token aether:part = \
                         \"mesh\"\n{}}}\n",
                        write::mesh_fields(mesh, false)
                    );
                    touched.insert(prim.clone());
                }
                None if mesh_prim != prim => {
                    top.at(mesh_prim).meta.push("active = false".to_owned());
                    touched.insert(mesh_prim.to_owned());
                }
                None => lost.push(format!("that {title} lost its mesh")),
            }
        }
        let is_new = changes.mesh && pair.before.mesh.is_none();
        let surface = edits::mesh_node(&found.now, pair.id)
            .and_then(|n| n.materials.first().copied().flatten())
            .map(|m| &found.now.materials[m])
            .filter(|_| changes.material || is_new);
        if let Some(surface) = surface {
            let known = materials.materials.iter().position(|m| m.values == surface.values);
            let known = known.unwrap_or_else(|| {
                let name = material_names.free(surface.name.clone());
                materials.materials.push(Surface { name, values: surface.values.clone() });
                materials.materials.len() - 1
            });
            let id = crate::materialx::identifier(&materials.materials[known].name);
            let target = if is_new { format!("{prim}/Geometry") } else { mesh_prim.to_owned() };
            let over = top.at(&target);
            over.schemas.insert("MaterialBindingAPI");
            let _ = writeln!(over.body, "rel material:binding = </{MATERIALS}/Materials/{id}>");
            touched.insert(target);
        }
    }
    for prim in &found.gone {
        if is_real(prim) && !found.read.subsets.contains(prim) {
            top.at(prim).meta.push("active = false".to_owned());
            touched.insert(prim.clone());
        } else {
            lost.push(format!("that {prim} was deleted"));
        }
    }
    let mut end: f64 = 0.0;
    let mut images = Vec::new();
    let mut names: BTreeMap<String, Names> = BTreeMap::new();
    for (number, (id, above)) in found.added.iter().enumerate() {
        let title = scene.describe(*id).map(|e| e.name).unwrap_or_default();
        if !is_real(above) || found.read.subsets.contains(above) {
            lost.push(title);
            continue;
        }
        let above = above.trim_end_matches('/');
        let mut model = Model::of_scene(scene, Some(*id))?;
        warnings.append(&mut model.warnings);
        // The prefix keeps it apart from what the file has.
        let name = format!("Aether_{}", crate::materialx::identifier(&title));
        let name = names.entry(above.to_owned()).or_default().free(name);
        let written =
            Writer::new(&model, &format!("{above}/{name}"), &format!("{stem}_{}", number + 1))
                .write(&title);
        top.at(above).body.push_str(&written.text);
        touched.insert(format!("{above}/{name}"));
        end = end.max(written.end);
        images.extend(written.images);
        warnings.extend(written.warnings);
    }
    if !materials.materials.is_empty() {
        let written = Writer::new(&materials, &format!("/{MATERIALS}"), stem).write(MATERIALS);
        top.body.push_str(&written.text);
        images.extend(written.images);
    }
    // Prims inside of instances are shared, so one with changes has to stop being an instance.
    for instance in &found.read.instances {
        let inside = format!("{instance}/");
        if touched.iter().any(|t| t.starts_with(&inside)) {
            top.at(instance).meta.push("instanceable = false".to_owned());
        }
    }
    if found.is_rig_changed {
        lost.push("changes of bones, shapes and clips".to_owned());
    }
    if !lost.is_empty() {
        warnings.push(format!("layers cannot say this, so it was left out: {}", lost.join(", ")));
    }

    let folder = format!("{}_layers", crate::text::plain(stem));
    let below = format!("./{folder}/{}", layers.root);
    let mut text = format!("#usda 1.0\n(\nsubLayers = [\n@{below}@\n]\n)\n\n");
    top.write(&mut text);
    let old = &layers.files.get(&layers.root).ok_or(Error::Empty)?.0;
    let old = sdf::Layer::from_bytes("root", old.to_vec()).map_err(Error::damaged)?;
    let data = write::encode(text, format, |data| {
        // These are only read from the first layer.
        let path = sdf::Path::abs_root();
        let old = old.data();
        for field in old.list_fields(&path).unwrap_or_default() {
            if matches!(&*field, "subLayers" | "subLayerOffsets" | "primChildren" | "primOrder") {
                continue;
            }
            let Some(value) = old.try_field(&path, &field).map_err(Error::damaged)? else {
                continue;
            };
            data.set_field(&path, &field, value.into_owned());
        }
        if end > 0.0 && !data.has_field(&path, "endTimeCode") {
            data.set_field(&path, "startTimeCode", Value::Double(0.0));
            data.set_field(&path, "endTimeCode", Value::Double(end));
        }
        Ok(())
    })?;
    let mut out = vec![(name.to_owned(), data)];
    out.extend(images);
    for (path, data) in &layers.files {
        out.push((format!("{folder}/{path}"), data.0.to_vec()));
    }
    Ok(out)
}
