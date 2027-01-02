//! What Unreal Engine needs beyond a `.glb` file, so that the connector in `integrations/unreal`
//! can bring a new version of a scene into a level without losing what was changed there: names
//! that stay the same, checksums of meshes, materials and images, and the parts of a game that
//! glTF has no words for. They go into `<name>.aether.json`, beside the file.

use std::collections::{BTreeMap, HashMap, HashSet};

use aether_core::interchange::with_shown;
use aether_core::{AudioListener, Body, Character, EntityDesc, EntityId, Scene, SoftBody};
use aether_dcc::glb::{GlbError, export_animated};
use serde::Serialize;
use serde_json::{Value, json};

use crate::link::{JointInfo, RenderSound, ScriptInfo, SoundInfo, SourceInfo, sum, to_package};
use crate::{Error, Exported, gltf_files};

const FORMAT: u32 = 1;

#[derive(Serialize)]
struct Notes<'a> {
    format: u32,
    /// Files with the same name are versions of each other.
    name: &'a str,
    things: Vec<Thing<'a>>,
    /// Meshes, materials and images, by their names in the file.
    assets: BTreeMap<String, Asset>,
    /// One for all bones and clips.
    others: String,
    sounds: &'a [SoundInfo],
    scripts: &'a [ScriptInfo],
}

#[derive(Serialize)]
struct Asset {
    /// Stays the same when its thing gets another name.
    id: String,
    /// Changes with the content.
    sum: String,
}

#[derive(Serialize)]
struct Thing<'a> {
    id: &'a str,
    /// Its name in the file, which no other thing has.
    node: String,
    label: &'a str,
    visible: bool,
    body: Option<&'a Body>,
    joint: Option<&'a JointInfo>,
    soft_body: Option<&'a SoftBody>,
    character: Option<&'a Character>,
    audio_source: Option<&'a SourceInfo>,
    audio_listener: Option<&'a AudioListener>,
    script: Option<usize>,
}

/// A name that Unreal takes as it is.
fn plain(name: &str) -> String {
    let clean: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(40).collect();
    // These stand for shapes that only collide.
    let is_taken = ["UCX_", "UBX_", "USP_", "UCP_"].iter().any(|p| clean.starts_with(p));
    if is_taken { format!("A_{clean}") } else { clean }
}

fn key(name: &str, id: EntityId) -> String {
    format!("{}_{}", plain(name), id.0)
}

fn list<'a>(root: &'a mut Value, name: &str) -> &'a mut [Value] {
    root.get_mut(name).and_then(Value::as_array_mut).map_or(&mut [], Vec::as_mut_slice)
}

/// The numbers of an accessor, as they lie in the file.
fn bytes_of<'a>(root: &Value, bin: &'a [u8], accessor: &Value) -> &'a [u8] {
    let accessor = accessor.as_u64().map(|i| &root["accessors"][i as usize]);
    let view = accessor.and_then(|a| a["bufferView"].as_u64());
    view.map_or(&[], |v| bytes_of_view(root, bin, v))
}

fn bytes_of_view<'a>(root: &Value, bin: &'a [u8], view: u64) -> &'a [u8] {
    let view = &root["bufferViews"][view as usize];
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let length = view["byteLength"].as_u64().unwrap_or(0) as usize;
    bin.get(start..start.saturating_add(length)).unwrap_or_default()
}

fn mesh_sum(root: &Value, bin: &[u8], mesh: &Value, material: &str) -> String {
    let primitive = &mesh["primitives"][0];
    let mut text = format!("{material}{}", mesh["weights"]);
    let targets = primitive["targets"].as_array().into_iter().flatten();
    for values in std::iter::once(&primitive["attributes"]).chain(targets) {
        for (name, accessor) in values.as_object().into_iter().flatten() {
            text += &format!("{name}{}", sum(bytes_of(root, bin, accessor)));
        }
    }
    text += &sum(bytes_of(root, bin, &primitive["indices"]));
    sum(text)
}

/// Says which images a material has by name, since numbers change when others come or go.
fn with_image_names(value: &mut Value, images: &[String]) {
    let Some(map) = value.as_object_mut() else { return };
    if let Some(name) = map.get("index").and_then(Value::as_u64) {
        map.insert("index".into(), json!(images.get(name as usize)));
    }
    map.values_mut().for_each(|v| with_image_names(v, images));
}

/// The entity of each node, and that of each mesh. Meshes can lie on nodes of bones.
struct Origins {
    nodes: HashMap<usize, EntityId>,
    meshes: HashMap<usize, EntityId>,
}

/// Gives everything in the file a name that stays the same, and returns the checksums.
fn rename(
    root: &mut Value,
    bin: &[u8],
    from: &Origins,
    entity: impl Fn(EntityId) -> Option<EntityDesc>,
    graph_of: impl Fn(&EntityDesc) -> Option<(String, String)>,
) -> BTreeMap<String, Asset> {
    let mut assets = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut images = Vec::new();
    let views: Vec<u64> =
        list(root, "images").iter().map(|i| i["bufferView"].as_u64().unwrap_or(0)).collect();
    for (number, view) in views.into_iter().enumerate() {
        let name = plain(root["images"][number]["name"].as_str().unwrap_or("Image"));
        let mut names = (1..).map(|n| if n == 1 { name.clone() } else { format!("{name}_{n}") });
        let name = names.find(|n| seen.insert(n.to_lowercase())).unwrap_or_default();
        let name = format!("T_{name}");
        let (id, sum) = (format!("image:{name}"), sum(bytes_of_view(root, bin, view)));
        assets.insert(name.clone(), Asset { id, sum });
        root["images"][number]["name"] = json!(name);
        images.push(name);
    }
    let mut materials: Vec<Value> = Vec::new();
    for node in 0..list(root, "nodes").len() {
        if let Some((id, e)) = from.nodes.get(&node).and_then(|id| Some((*id, entity(*id)?))) {
            let name = key(&e.name, id);
            for (kind, number) in
                [("cameras", root["nodes"][node]["camera"].as_u64()), ("nodes", Some(node as u64))]
            {
                if let Some(number) = number {
                    root[kind][number as usize]["name"] = json!(name);
                }
            }
        }
        let mesh = root["nodes"][node]["mesh"].as_u64().map(|m| m as usize);
        let owner = from.meshes.get(&node).and_then(|id| Some((*id, entity(*id)?)));
        let (Some(mesh), Some((id, e))) = (mesh, owner) else { continue };
        let name = key(&e.name, id);
        // Things that share a material in Aether also share it in Unreal.
        let own = || (format!("material:{}", id.0), format!("M_{name}"));
        let (material_id, material) = graph_of(&e).unwrap_or_else(own);
        let old = root["meshes"][mesh]["primitives"][0]["material"].as_u64().unwrap_or(0);
        let new = materials.iter().position(|m| m["name"] == *material).unwrap_or_else(|| {
            let mut values = root["materials"][old as usize].take();
            values["name"] = json!(material);
            materials.push(values.clone());
            with_image_names(&mut values, &images);
            values["name"].take();
            let asset = Asset { id: material_id.clone(), sum: sum(values.to_string()) };
            assets.insert(material.clone(), asset);
            materials.len() - 1
        });
        root["meshes"][mesh]["name"] = json!(name);
        root["meshes"][mesh]["primitives"][0]["material"] = json!(new);
        let sum = mesh_sum(root, bin, &root["meshes"][mesh], &material_id);
        assets.insert(name, Asset { id: format!("mesh:{}", id.0), sum });
    }
    if !materials.is_empty() {
        root["materials"] = Value::Array(materials);
    }
    assets
}

/// Writes the entity with its descendants, or the whole scene, as `<name>.glb` and
/// `<name>.aether.json`. `render` makes files of synthesized sounds.
pub fn export_for_unreal(
    scene: &Scene,
    root: Option<EntityId>,
    name: &str,
    render: RenderSound<'_>,
) -> Result<Exported, Error> {
    let (_, mut warnings) = aether_core::interchange::export_glb(scene, root)?;
    let mut package = to_package(scene, root, name)?;
    package.render_sounds(render);
    let written = with_shown(scene, root, |shown| {
        let nodes = shown.node_of.iter().map(|(id, node)| (*node, *id)).collect();
        let meshes = shown.mesh_of.iter().map(|(node, id)| (*node, *id)).collect();
        (export_animated(&shown.file, &shown.motion), Origins { nodes, meshes })
    });
    let (data, from) = written.ok_or(GlbError::Unsupported("there is nothing to export"))?;
    let data = data?;
    let (mut json, bin) = gltf_files::chunks(&data)?;
    let records = root.map_or_else(|| scene.records(), |id| scene.subtree(id));
    let entities: HashMap<EntityId, EntityDesc> =
        records.into_iter().map(|r| (r.id, r.entity)).collect();
    let entity = |id: EntityId| entities.get(&id).cloned();
    let graph_of = |e: &EntityDesc| {
        let id = e.material_graph?;
        let name = format!("M_{}_g{}", plain(&scene.graph(id)?.name), id.0);
        Some((format!("material:g{}", id.0), name))
    };
    let assets = rename(&mut json, bin, &from, entity, graph_of);
    let ids: HashMap<String, EntityId> =
        from.nodes.values().map(|id| (format!("aether-{}", id.0), *id)).collect();
    let things = package.objects.iter().filter_map(|o| {
        Some(Thing {
            id: &o.id,
            node: key(&o.name, *ids.get(&o.id)?),
            label: &o.name,
            visible: o.visible,
            body: o.body.as_ref(),
            joint: o.joint.as_ref(),
            soft_body: o.soft_body.as_ref(),
            character: o.character.as_ref(),
            audio_source: o.audio_source.as_ref(),
            audio_listener: o.audio_listener.as_ref(),
            script: o.script,
        })
    });
    let notes = Notes {
        format: FORMAT,
        name,
        things: things.collect(),
        assets,
        others: sum(serde_json::to_vec(&package.rigs).map_err(Error::damaged)?),
        sounds: &package.sounds,
        scripts: &package.scripts,
    };
    let notes = serde_json::to_vec_pretty(&notes).map_err(Error::damaged)?;
    let has = |what: &str, names: Vec<&str>| {
        (!names.is_empty()).then(|| format!("{what}: {}", names.join(", ")))
    };
    let names = |has: fn(&crate::link::Object) -> bool| {
        package.objects.iter().filter(|o| has(o)).map(|o| &*o.name).collect()
    };
    warnings.extend(has(
        "soft bodies stay stiff in Unreal, and come back unchanged",
        names(|o| o.soft_body.is_some()),
    ));
    warnings.extend(has(
        "scripts go along as text, and run in Aether only",
        names(|o| o.script.is_some()),
    ));
    let files = vec![
        (format!("{name}.glb"), gltf_files::pack(&json, bin.to_vec())?),
        (format!("{name}.aether.json"), notes),
    ];
    Ok(Exported { files, warnings })
}
