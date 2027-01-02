//! What Unreal Engine needs beyond a `.glb` file, so that the connector in `integrations/unreal`
//! can bring a new version of a scene into a level without losing what was changed there: names
//! that stay the same, checksums of meshes, materials and images, and the parts of a game that
//! glTF has no words for. They go into `<name>.aether.json`, beside the file.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use aether_asset::rig::{BonePose, Channel, Interpolation, PointWeights, Property};
use aether_core::interchange::{ShownScene, SoftRecording, Stopped, WantedRecording, with_shown};
use aether_core::{AudioListener, Body, Character, EntityDesc, EntityId, Scene, SoftBody};
use aether_dcc::glb::{GlbError, GlbNode, export_animated};
use aether_dcc::glb_motion::{GlbClip, GlbShape, GlbSkin, MovedMesh};
use glam::{Affine3A, Vec3};
use serde::Serialize;
use serde_json::{Value, json};

use crate::link::{JointInfo, RenderSound, ScriptInfo, SoundInfo, SourceInfo, sum, to_package};
use crate::{Error, Exported, gltf_files};

const FORMAT: u32 = 1;
/// Each picture of a recording holds the places of all vertices, so files would grow very large.
const MAX_RECORDED_BYTES: usize = 128 << 20;

/// Records how the soft bodies of a scene move, as `aether_physics::record_soft_bodies` does.
pub type RecordSoft<'a> =
    &'a dyn Fn(&Scene, &WantedRecording<'_>) -> Result<Option<SoftRecording>, Stopped>;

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
    /// IDs of the assets that it shows. They need not have changed with it.
    uses: BTreeSet<String>,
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
    /// The clip that shows how the soft body moves.
    recording: Option<&'a str>,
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
fn with_image_names(value: &mut Value, images: &[String], used: &mut BTreeSet<String>) {
    let Some(map) = value.as_object_mut() else { return };
    if let Some(number) = map.get("index").and_then(Value::as_u64) {
        let name = images.get(number as usize);
        used.extend(name.map(|name| format!("image:{name}")));
        map.insert("index".into(), json!(name));
    }
    map.values_mut().for_each(|v| with_image_names(v, images, used));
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
        assets.insert(name.clone(), Asset { id, sum, uses: BTreeSet::new() });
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
            let mut uses = BTreeSet::new();
            with_image_names(&mut values, &images, &mut uses);
            values["name"].take();
            let asset = Asset { id: material_id.clone(), sum: sum(values.to_string()), uses };
            assets.insert(material.clone(), asset);
            materials.len() - 1
        });
        root["meshes"][mesh]["name"] = json!(name);
        root["meshes"][mesh]["primitives"][0]["material"] = json!(new);
        let sum = mesh_sum(root, bin, &root["meshes"][mesh], &material_id);
        let uses = BTreeSet::from([material_id]);
        assets.insert(name, Asset { id: format!("mesh:{}", id.0), sum, uses });
    }
    if !materials.is_empty() {
        root["materials"] = Value::Array(materials);
    }
    assets
}

/// Writes recordings as shapes that follow each other, and returns the clips by their entities.
/// Meshes with a bone are sure to be ones that can move in Unreal, which cannot be said of those
/// with shapes alone.
fn add_recordings(
    shown: &mut ShownScene<'_>,
    recording: &SoftRecording,
    warnings: &mut Vec<String>,
) -> HashMap<EntityId, String> {
    let mut clips = HashMap::new();
    for record in shown.records {
        let Some(pictures) = recording.shapes.get(&record.id) else { continue };
        let (Some(&node), Some(point_of)) =
            (shown.node_of.get(&record.id), shown.points_of.get(&record.id))
        else {
            continue;
        };
        let name = &record.entity.name;
        let Some((mesh, _)) = &shown.file.nodes[node].mesh else { continue };
        if shown.motion.meshes.contains_key(&node) {
            warnings.push(format!("{name}: bones move it, so its soft body was not recorded"));
            continue;
        }
        let rest = mesh.positions;
        let moves = |picture: &Vec<Vec3>| -> Vec<(u32, Vec3)> {
            let by = point_of.iter().zip(rest).map(|(&p, &at)| picture[p as usize] - at);
            (0..).zip(by).filter(|(_, by)| by.length_squared() > 1e-10).collect()
        };
        let count = point_of.iter().max().map_or(0, |&p| p as usize + 1);
        if pictures.iter().any(|p| p.len() < count) {
            continue;
        }
        let shapes = pictures.iter().enumerate().map(|(number, picture)| GlbShape {
            name: format!("Picture_{number}"),
            weight: 0.0,
            moved: moves(picture),
        });
        let shapes: Vec<GlbShape> = shapes.collect();
        if shapes.iter().all(|s| s.moved.is_empty()) {
            continue;
        }
        let key = key(name, record.id);
        let clip = format!("{key}_Soft");
        let time = |picture: usize| picture as f32 / recording.rate;
        let keys = (0..shapes.len()).map(|number| {
            let is_last = number + 1 == shapes.len();
            let mut times = vec![time(number), time(number + 1), time(number + 2)];
            let mut values = vec![0.0, 1.0, 0.0];
            if is_last {
                // It stays as it is at the end.
                times.pop();
                values.pop();
            }
            let bone = u16::try_from(number).unwrap_or(u16::MAX);
            let interpolation = Interpolation::Linear;
            Ok(Channel { bone, property: Property::Weight, interpolation, times, values })
        });
        let weights = vec![(node, keys.collect())];
        shown.motion.clips.push(GlbClip { name: clip.clone(), channels: Vec::new(), weights });
        let weights = vec![PointWeights::FIRST; rest.len()];
        shown.motion.meshes.insert(node, MovedMesh { weights, shapes });
        let bone = GlbNode::at(format!("{key}_Bone"), Some(node), BonePose::IDENTITY);
        shown.file.nodes.push(bone);
        shown.motion.skins.push(GlbSkin {
            name: format!("{key}_Skin"),
            joints: vec![shown.file.nodes.len() - 1],
            binds: vec![Affine3A::IDENTITY],
        });
        shown.file.nodes[node].skin = Some(shown.motion.skins.len() as u32 - 1);
        clips.insert(record.id, clip);
    }
    clips
}

/// What large meshes cost the recording.
fn about_size(shown: &ShownScene<'_>, recording: &SoftRecording) -> Vec<String> {
    let name = |id: EntityId| {
        let record = shown.records.iter().find(|r| r.id == id);
        record.map_or("", |r| &*r.entity.name)
    };
    let mut warnings = Vec::new();
    for &(id, vertices) in &recording.too_large {
        warnings.push(format!(
            "{}: its mesh has {vertices} vertices, which are too many to record its soft body",
            name(id)
        ));
    }
    if !recording.shapes.is_empty() && recording.rate < recording.best_rate {
        let names: Vec<&str> = recording.shapes.keys().map(|id| name(*id)).collect();
        warnings.push(format!(
            "large soft bodies were recorded with {} pictures per second instead of {}: {}",
            recording.rate,
            recording.best_rate,
            names.join(", ")
        ));
    }
    warnings
}

/// Writes the entity with its descendants, or the whole scene, as `<name>.glb` and
/// `<name>.aether.json`. `render` makes files of synthesized sounds, and `record` lets soft bodies
/// move, or ends the export with [`Error::Stopped`].
pub fn export_for_unreal(
    scene: &Scene,
    root: Option<EntityId>,
    name: &str,
    render: RenderSound<'_>,
    record: RecordSoft<'_>,
) -> Result<Exported, Error> {
    let records = root.map_or_else(|| scene.records(), |id| scene.subtree(id));
    let bodies: Vec<EntityId> =
        records.iter().filter(|r| r.entity.soft_body.is_some()).map(|r| r.id).collect();
    let wanted =
        WantedRecording { bodies: &bodies, places: MAX_RECORDED_BYTES / (3 * size_of::<f32>()) };
    let recording = if bodies.is_empty() {
        None
    } else {
        record(scene, &wanted).map_err(|Stopped| Error::Stopped)?
    };
    // Soft bodies may have got meshes with more points.
    let scene = recording.as_ref().map_or(scene, |r| &r.scene);
    let (_, mut warnings) = aether_core::interchange::export_glb(scene, root)?;
    let mut package = to_package(scene, root, name)?;
    package.render_sounds(render);
    let mut clips = HashMap::new();
    let written = with_shown(scene, root, |mut shown| {
        if let Some(recording) = &recording {
            clips = add_recordings(&mut shown, recording, &mut warnings);
            warnings.extend(about_size(&shown, recording));
        }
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
            recording: ids.get(&o.id).and_then(|id| clips.get(id)).map(String::as_str),
            character: o.character.as_ref(),
            audio_source: o.audio_source.as_ref(),
            audio_listener: o.audio_listener.as_ref(),
            script: o.script,
        })
    });
    // Clips of recordings have no checksums of their own, and neither have their bones.
    let mut others = serde_json::to_vec(&package.rigs).map_err(Error::damaged)?;
    for (id, pictures) in recording.iter().flat_map(|r| &r.shapes) {
        if clips.contains_key(id) {
            let places = pictures.iter().flatten().flat_map(|p| p.to_array());
            others.extend(sum(places.flat_map(f32::to_le_bytes).collect::<Vec<u8>>()).bytes());
        }
    }
    let others = sum(others);
    let notes = Notes {
        format: FORMAT,
        name,
        things: things.collect(),
        assets,
        others,
        sounds: &package.sounds,
        scripts: &package.scripts,
    };
    let notes = serde_json::to_vec_pretty(&notes).map_err(Error::damaged)?;
    let has = |what: &str, names: Vec<&str>| {
        (!names.is_empty()).then(|| format!("{what}: {}", names.join(", ")))
    };
    let is_recorded =
        |o: &crate::link::Object| ids.get(&o.id).is_some_and(|i| clips.contains_key(i));
    let names = |has: &dyn Fn(&crate::link::Object) -> bool| {
        package.objects.iter().filter(|o| has(o)).map(|o| &*o.name).collect()
    };
    warnings.extend(has(
        "soft bodies play a recording in Unreal, and do not react to anything there",
        names(&|o| is_recorded(o)),
    ));
    warnings.extend(has(
        "soft bodies stay stiff in Unreal",
        names(&|o| o.soft_body.is_some() && !is_recorded(o)),
    ));
    warnings.extend(has(
        "scripts go along as text, and run in Aether only",
        names(&|o| o.script.is_some()),
    ));
    let files = vec![
        (format!("{name}.glb"), gltf_files::pack(&json, bin.to_vec())?),
        (format!("{name}.aether.json"), notes),
    ];
    Ok(Exported { files, warnings })
}
