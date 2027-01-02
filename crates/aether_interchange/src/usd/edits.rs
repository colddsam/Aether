//! What was changed in the scene since a file was imported. The file is read again and compared,
//! so nothing has to be noted while editing.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use aether_core::{CommandBus, CommandSource, EntityDesc, EntityId, EntityRecord, Layers, Scene};
use aether_dcc::glb::GlbTextures;

use super::{fresh, read};
use crate::model::{Mesh, Node};
use crate::{Error, Model};

/// The parts of an entity that differ from the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Changes {
    pub name: bool,
    pub transform: bool,
    pub visible: bool,
    pub mesh: bool,
    pub material: bool,
    pub light: bool,
    pub camera: bool,
    pub splats: bool,
}

/// An entity that is still what a prim describes.
pub(super) struct Pair {
    pub prim: String,
    pub id: EntityId,
    pub before: EntityDesc,
    pub now: EntityDesc,
    pub changes: Changes,
}

pub(super) struct Edits {
    /// The file as it was imported, in a scene of its own.
    pub file: CommandBus,
    pub read: read::Scene,
    pub pairs: Vec<Pair>,
    /// Prims whose entity is gone. Those above them are not.
    pub gone: Vec<String>,
    /// Entities that are new, with the prim that they are below.
    pub added: Vec<(EntityId, String)>,
    /// The scene as a model.
    pub now: Model,
    pub before: Model,
    /// Whether bones, shapes or clips were edited.
    pub is_rig_changed: bool,
}

pub(super) fn mesh_nodes(model: &Model) -> impl Iterator<Item = (EntityId, &Node)> {
    model.nodes.iter().filter(|n| n.mesh.is_some()).filter_map(|n| Some((n.entity?, n)))
}

/// The node with the mesh of an entity.
pub(super) fn mesh_node(model: &Model, id: EntityId) -> Option<&Node> {
    model.nodes.iter().find(|n| n.entity == Some(id) && n.mesh.is_some())
}

pub(super) fn mesh_of(model: &Model, id: EntityId) -> Option<&Arc<Mesh>> {
    mesh_node(model, id)?.mesh.as_ref()
}

/// Compares how two meshes look. Images are compared by content.
pub(super) fn is_same_surface(a: (&Model, Option<&Node>), b: (&Model, Option<&Node>)) -> bool {
    let surface = |(model, node): (&Model, Option<&Node>)| {
        let material = node?.materials.first().copied().flatten()?;
        let mut values = model.materials[material].values.clone();
        let t = std::mem::take(&mut values.textures);
        let GlbTextures { base_color, metallic_roughness, normal, occlusion, emissive, on_second } =
            t;
        let files = [base_color, metallic_roughness, normal, occlusion, emissive]
            .map(|i| i.and_then(|i| model.images.get(i)).map(|i| i.file.clone()));
        Some((values, files, on_second))
    };
    surface(a) == surface(b)
}

/// Entities by the prim they were made from, with the prim of their parent.
fn by_prim(records: &[EntityRecord]) -> HashMap<&str, (&EntityRecord, &str)> {
    let prims: HashMap<EntityId, &str> =
        records.iter().filter_map(|r| Some((r.id, r.entity.usd.as_ref()?.prim.as_str()))).collect();
    let of = |r: &EntityRecord| r.parent.and_then(|p| prims.get(&p).copied()).unwrap_or("");
    let mut out = HashMap::new();
    for r in records {
        if let Some(&prim) = prims.get(&r.id) {
            out.entry(prim).or_insert((r, of(r)));
        }
    }
    out
}

pub(super) fn find(
    scene: &Scene,
    root: EntityId,
    layers: &Arc<Layers>,
    variants: &BTreeMap<String, String>,
) -> Result<Edits, Error> {
    let source = scene.usd_prim(root).map(|u| u.layers);
    let mut read = read::read(layers, variants)?;
    let mut file = CommandBus::default();
    let command = fresh(file.scene(), &mut read, "file", layers, variants)?.command;
    file.dispatch(CommandSource::Editor, command).map_err(Error::damaged)?;
    let before = Model::of_scene(file.scene(), None)?;
    let now = Model::of_scene(scene, Some(root))?;
    let old_records = file.scene().records();
    let old = by_prim(&old_records);
    let records = scene.subtree(root);

    let shown = |model| -> HashMap<EntityId, &Node> { mesh_nodes(model).collect() };
    let (shown_before, shown_now) = (shown(&before), shown(&now));
    let mut matched: HashMap<EntityId, String> = HashMap::new();
    let mut used: HashSet<&str> = HashSet::new();
    let (mut pairs, mut added) = (Vec::new(), Vec::new());
    for r in &records {
        let above = r.parent.and_then(|p| matched.get(&p)).cloned();
        let is_top = r.id == root;
        let Some(above) = above.or_else(|| is_top.then(String::new)) else { continue };
        let link = r.entity.usd.as_ref().filter(|u| Some(u.layers) == source);
        let known = link.and_then(|u| old.get_key_value(u.prim.as_str()));
        let known = known.filter(|(prim, (_, parent))| *parent == above && !used.contains(**prim));
        let Some((&prim, &(was, _))) = known else {
            added.push((r.id, above));
            continue;
        };
        used.insert(prim);
        matched.insert(r.id, prim.to_owned());
        let (a, b) = (&was.entity, &r.entity);
        let cloud = |scene: &Scene, e: &EntityDesc| {
            let id = e.splats?;
            scene.splats().find(|(i, _)| *i == id).map(|(_, asset)| asset.cloud.clone())
        };
        let changes = Changes {
            name: !is_top && a.name != b.name,
            transform: a.transform != b.transform,
            visible: a.visible != b.visible,
            mesh: a.mesh != b.mesh,
            material: b.mesh.is_some()
                && a.mesh.is_some()
                && !is_same_surface(
                    (&before, shown_before.get(&was.id).copied()),
                    (&now, shown_now.get(&r.id).copied()),
                ),
            light: a.light != b.light,
            camera: a.camera != b.camera,
            splats: a.splats.is_some() != b.splats.is_some()
                || cloud(file.scene(), a).map(|c| c.splats().to_vec())
                    != cloud(scene, b).map(|c| c.splats().to_vec()),
        };
        pairs.push(Pair {
            prim: prim.to_owned(),
            id: r.id,
            before: a.clone(),
            now: b.clone(),
            changes,
        });
    }
    let mut gone: Vec<String> = old
        .iter()
        .filter(|(prim, (_, above))| {
            !used.contains(**prim) && (above.is_empty() || used.contains(above))
        })
        .map(|(prim, _)| (*prim).to_owned())
        .collect();
    gone.sort();
    let rig = |scene: &Scene, id: EntityId| {
        let animator = scene.describe(id)?.animator?;
        Some(scene.rig(animator.rig)?.rig.clone())
    };
    let is_rig_changed = rig(scene, root) != rig(file.scene(), old_records[0].id);
    Ok(Edits { file, read, pairs, gone, added, now, before, is_rig_changed })
}
