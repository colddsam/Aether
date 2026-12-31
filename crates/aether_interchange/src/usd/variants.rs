//! Choosing variants of files that are in the scene.

use std::collections::{BTreeMap, HashMap, HashSet};

use aether_core::{EngineCommand, EntityId, EntityRecord, GraphId, RigId, Scene, SplatId};
use aether_dcc::ImageId;

use super::edits::{self, Edits};
use super::{VariantSet, place, read};
use crate::model::{Node, Surface};
use crate::{Error, Imported, Model};
use aether_dcc::glb::GlbMaterial;

/// The choices of a file that is in the scene. `file` is the entity that stands for it.
pub fn variants(scene: &Scene, file: EntityId) -> Result<Vec<VariantSet>, Error> {
    let (link, layers) = source(scene, file)?;
    Ok(read::read(&layers, &link.variants)?.variants)
}

fn source(
    scene: &Scene,
    file: EntityId,
) -> Result<(aether_core::UsdPrim, std::sync::Arc<aether_core::Layers>), Error> {
    let link = scene.usd_prim(file).filter(|u| u.prim == "/");
    link.and_then(|u| Some((u.clone(), scene.layers_of(u.layers)?.layers.clone())))
        .ok_or_else(|| Error::unsupported("the entity does not stand for an OpenUSD file"))
}

/// Returns the command that shows another variant. What was edited, added or deleted since the
/// import stays that way, and entities keep their numbers.
pub fn set_variant(
    scene: &Scene,
    file: EntityId,
    prim: &str,
    set: &str,
    variant: &str,
) -> Result<Imported, Error> {
    let (link, layers) = source(scene, file)?;
    let edits = edits::find(scene, file, &layers, &link.variants)?;
    let known = edits.read.variants.iter().find(|v| v.prim == prim && v.name == set);
    let known = known
        .ok_or_else(|| Error::unsupported(format!("{prim} has no variant set called {set}")))?;
    if !known.options.iter().any(|o| o == variant) {
        let options = known.options.join(", ");
        return Err(Error::unsupported(format!("{set} has no variant {variant}, only: {options}")));
    }
    let mut chosen = link.variants.clone();
    chosen.insert(format!("{prim}{{{set}}}"), variant.to_owned());
    let mut read = read::read(&layers, &chosen)?;
    let id = link.layers;
    let name = scene.describe(file).map(|e| e.name).unwrap_or_default();
    // The model is needed twice: as entities, and for comparing materials.
    let new = Model { warnings: Vec::new(), ..read.model.clone() };
    let (added, _) = place(scene, &mut read, &name, |_| id, &chosen)?;
    let merged = merge(scene, file, &edits, &new, added.entities, &added.assets);
    let (entities, mut warnings) = merged;
    warnings.splice(0..0, added.warnings);
    let mut commands = vec![EngineCommand::Delete { id: file }];
    commands.extend(cleanup(scene, file, &entities));
    commands.extend(needed(added.assets, &entities));
    commands.push(EngineCommand::Restore { entities });
    let label = format!("Choose {variant} for {set}");
    Ok(Imported { command: EngineCommand::Batch { label, commands }, warnings })
}

/// The surface of the mesh that a prim has, by the names that entities get.
fn surfaces(model: &Model) -> HashMap<&str, (usize, usize)> {
    let mut out = HashMap::new();
    for (i, node) in model.nodes.iter().enumerate().filter(|(_, n)| n.mesh.is_some()) {
        if let Some(prim) = &node.prim {
            out.insert(prim.as_str(), (i, 0));
        }
        for (slot, part) in node.part_prims.iter().enumerate() {
            out.insert(part.as_str(), (i, slot));
        }
    }
    out
}

fn merge(
    scene: &Scene,
    file: EntityId,
    edits: &Edits,
    new: &Model,
    records: Vec<EntityRecord>,
    assets: &[EngineCommand],
) -> (Vec<EntityRecord>, Vec<String>) {
    let mut warnings = Vec::new();
    let pairs: HashMap<&str, &edits::Pair> =
        edits.pairs.iter().map(|p| (p.prim.as_str(), p)).collect();
    let gone: HashSet<&str> = edits.gone.iter().map(String::as_str).collect();
    let new_rig = assets.iter().find_map(|a| match a {
        EngineCommand::AddRig { rig, .. } => Some(rig),
        _ => None,
    });
    let old_rig = edits.file.scene().rigs().next().map(|(_, asset)| &asset.rig);
    let is_rig_same = new_rig == old_rig;
    if !is_rig_same && edits.is_rig_changed {
        warnings.push("the variant has other bones or clips, so edits of the old are gone".into());
    }
    let looks = surfaces(new);
    let by_entity: HashMap<EntityId, &Node> = edits::mesh_nodes(&edits.before).collect();
    let old_records = edits.file.scene().records();
    let old_nodes: HashMap<&str, &Node> = old_records
        .iter()
        .filter_map(|r| Some((r.entity.usd.as_ref()?.prim.as_str(), *by_entity.get(&r.id)?)))
        .collect();
    let clouds: HashMap<SplatId, &aether_core::SplatCloud> = assets
        .iter()
        .filter_map(|a| match a {
            EngineCommand::AddSplats { id, cloud, .. } => Some(((*id)?, cloud)),
            _ => None,
        })
        .collect();

    let mut ids: HashMap<EntityId, EntityId> = HashMap::new();
    let mut by_prim: HashMap<String, EntityId> = HashMap::new();
    let mut out: Vec<EntityRecord> = Vec::new();
    for mut record in records {
        let prim = record.entity.usd.as_ref().map(|u| u.prim.clone()).unwrap_or_default();
        let parent = record.parent.map(|p| ids.get(&p).copied());
        // What is below a deleted entity is deleted, too.
        if gone.contains(prim.as_str()) || parent == Some(None) {
            continue;
        }
        let pair = pairs.get(prim.as_str());
        let id = pair.map_or(record.id, |p| p.id);
        ids.insert(record.id, id);
        by_prim.insert(prim.clone(), id);
        (record.id, record.parent) = (id, parent.flatten());
        if let Some(pair) = pair {
            let (now, e) = (&pair.now, &mut record.entity);
            let changes = pair.changes;
            if changes.name || prim == "/" {
                e.name.clone_from(&now.name);
            }
            if changes.transform {
                e.transform = now.transform;
            }
            if changes.visible {
                e.visible = now.visible;
            }
            if changes.light {
                e.light = now.light;
            }
            if changes.camera {
                e.camera = now.camera;
            }
            if changes.mesh || e.mesh == now.mesh {
                e.mesh.clone_from(&now.mesh);
            }
            let is_cloud_same = || {
                let old = now.splats.and_then(|s| scene.splats().find(|(id, _)| *id == s));
                let new = e.splats.and_then(|s| clouds.get(&s));
                old.zip(new).is_some_and(|((_, a), b)| a.cloud.splats() == b.splats())
            };
            if changes.splats || is_cloud_same() {
                e.splats = now.splats;
            }
            // Materials that the variant leaves alone stay the ones that may have been edited.
            let is_look_same = || {
                let Some(&(node, slot)) = looks.get(prim.as_str()) else { return true };
                let mut node = new.nodes[node].clone();
                node.materials = vec![node.materials.get(slot).copied().flatten()];
                // Without a material, meshes get the usual one.
                let usual = || Model {
                    materials: vec![Surface {
                        name: String::new(),
                        values: GlbMaterial::default(),
                    }],
                    ..Model::default()
                };
                let usual = node.materials[0].is_none().then(usual);
                if usual.is_some() {
                    node.materials = vec![Some(0)];
                }
                let old = old_nodes.get(prim.as_str()).copied();
                edits::is_same_surface(
                    (usual.as_ref().unwrap_or(new), Some(&node)),
                    (&edits.before, old),
                )
            };
            if changes.material || is_look_same() {
                (e.material, e.material_graph) = (now.material, now.material_graph);
            }
            if is_rig_same {
                (e.animator, e.skin) = (now.animator, now.skin);
                e.morphs.clone_from(&now.morphs);
                e.blend_tree.clone_from(&now.blend_tree);
                (e.attachment, e.ik) = (now.attachment, now.ik);
            } else if now.morphs.is_some() || now.blend_tree.is_some() || now.ik.is_some() {
                warnings.push(format!("{} lost what it did with the old bones", now.name));
            }
            // Files have no words for these.
            (e.body, e.joint, e.soft_body) = (now.body, now.joint, now.soft_body);
            (e.character, e.script) = (now.character, now.script);
            e.audio_source.clone_from(&now.audio_source);
            e.audio_listener.clone_from(&now.audio_listener);
        }
        out.push(record);
    }
    for (id, above) in &edits.added {
        let parent = by_prim.get(above).copied().unwrap_or(file);
        if !by_prim.contains_key(above) {
            warnings.push(format!("{above} is not in the variant, so what was below it moved up"));
        }
        for mut record in scene.subtree(*id) {
            if record.id == *id {
                record.parent = Some(parent);
            }
            if !is_rig_same && (record.entity.attachment.is_some() || record.entity.ik.is_some()) {
                let holds = |rig: RigId| edits.pairs[0].now.animator.is_some_and(|a| a.rig == rig);
                if record.entity.attachment.is_some_and(|a| holds(a.rig)) {
                    record.entity.attachment = None;
                    warnings.push(format!("{} hangs on no bone any more", record.entity.name));
                }
            }
            out.push(record);
        }
    }
    let place = scene.subtree(file).first().map(|r| (r.parent, r.index));
    let mut counts: HashMap<Option<EntityId>, usize> = HashMap::new();
    for record in &mut out {
        if record.id == file {
            (record.parent, record.index) = place.unwrap_or((None, 0));
            continue;
        }
        let count = counts.entry(record.parent).or_default();
        record.index = *count;
        *count += 1;
    }
    (out, warnings)
}

#[derive(Default)]
struct Used {
    graphs: HashSet<GraphId>,
    splats: HashSet<SplatId>,
    rigs: HashSet<RigId>,
}

fn used<'a>(records: impl Iterator<Item = &'a EntityRecord>) -> Used {
    let mut out = Used::default();
    for r in records {
        out.graphs.extend(r.entity.material_graph);
        out.splats.extend(r.entity.splats);
        out.rigs.extend(r.entity.animator.map(|a| a.rig));
        out.rigs.extend(r.entity.skin.map(|s| s.rig));
        out.rigs.extend(r.entity.attachment.map(|a| a.rig));
    }
    out
}

/// Leaves out assets that nothing uses, since what was there before is used again.
fn needed(assets: Vec<EngineCommand>, entities: &[EntityRecord]) -> Vec<EngineCommand> {
    let used = used(entities.iter());
    let images: HashSet<ImageId> = assets
        .iter()
        .filter_map(|a| match a {
            EngineCommand::CreateGraph { id: Some(id), graph, .. } if used.graphs.contains(id) => {
                Some(graph.images())
            }
            _ => None,
        })
        .flatten()
        .collect();
    let mut assets = assets;
    assets.retain(|a| match a {
        EngineCommand::CreateGraph { id: Some(id), .. } => used.graphs.contains(id),
        EngineCommand::AddImage { id: Some(id), .. } => images.contains(id),
        EngineCommand::AddSplats { id: Some(id), .. } => used.splats.contains(id),
        EngineCommand::AddRig { id: Some(id), .. } => used.rigs.contains(id),
        _ => true,
    });
    assets
}

/// Removes assets that only the old variant used.
fn cleanup(scene: &Scene, file: EntityId, entities: &[EntityRecord]) -> Vec<EngineCommand> {
    let old = scene.subtree(file);
    let inside: HashSet<EntityId> = old.iter().map(|r| r.id).collect();
    let before = used(old.iter());
    let all = scene.records();
    let after = used(all.iter().filter(|r| !inside.contains(&r.id)).chain(entities));
    let mut out = Vec::new();
    let graphs: BTreeMap<GraphId, _> = scene.graphs().collect();
    let is_unused = |id: &GraphId| before.graphs.contains(id) && !after.graphs.contains(id);
    let mut images: HashSet<ImageId> = HashSet::new();
    for (id, asset) in graphs.iter().filter(|(id, _)| is_unused(id)) {
        out.push(EngineCommand::DeleteGraph { id: *id });
        images.extend(asset.graph.images());
    }
    for (_, asset) in graphs.iter().filter(|(id, _)| !is_unused(id)) {
        for image in asset.graph.images() {
            images.remove(&image);
        }
    }
    let mut images: Vec<ImageId> = images.into_iter().collect();
    images.sort_unstable();
    out.extend(images.into_iter().map(|id| EngineCommand::RemoveImage { id }));
    let mut splats: Vec<SplatId> = before.splats.difference(&after.splats).copied().collect();
    splats.sort_unstable();
    out.extend(splats.into_iter().map(|id| EngineCommand::RemoveSplats { id }));
    let mut rigs: Vec<RigId> = before.rigs.difference(&after.rigs).copied().collect();
    rigs.sort_unstable();
    out.extend(rigs.into_iter().map(|id| EngineCommand::RemoveRig { id }));
    out
}
