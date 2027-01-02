//! Hands changes of the scene to another program, and notes when they arrived.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use aether_core::interchange::clean_name;
use aether_core::{
    Agreed, CommandBus, CommandSource, Driven, EngineCommand, EntityId, GraphId, Link, LinkId,
    LinkSource, LinkedItem, LinkedKind, LinkedPart, RigId, Scene, SceneDocument,
};

use super::gameplay;
use super::package::*;
use super::receive::{Conflict, link_of, names};
use super::shape::{self, Part};
use super::state::{
    BODY, CLIP, CORNERS, DRIVEN, Fields, Index, STILL, SURFACE, Theirs, channel_of, is_movement,
    leader, led_object, material_of, mesh_of, rest_of, to_rig,
};
use crate::Error;

/// What to hand over.
#[derive(Clone, Debug, Default)]
pub enum Wanted {
    /// Only what both sides know already.
    #[default]
    Shared,
    /// Also everything else in the scene.
    All,
    /// Also these entities with what is below them.
    Below(Vec<EntityId>),
}

pub struct Sent {
    /// With a receipt for each thing in it.
    pub package: Package,
    /// What the other program changed as well, so that it is not in the package.
    pub conflicts: Vec<Conflict>,
}

/// Begins the ID of a material that is no asset here yet.
const PLAIN: &str = "aether-plain-";

/// `knows` says which fields the other program knows. It hears nothing of others.
fn changed(item: &LinkedItem, ours: &Fields, knows: impl Fn(&str) -> bool) -> Vec<String> {
    let new = |(f, o): &(&String, &String)| {
        let is_new = match item.agreed.get(*f) {
            Some(agreed) => agreed.ours != **o,
            // That there is nothing is no news in fields that came later.
            None => since(f) <= since(BODY) || !o.is_empty() || item.agreed.is_empty(),
        };
        knows(f) && is_new
    };
    ours.iter().filter(new).map(|(f, _)| f.clone()).collect()
}

/// Whether the scene has news for the other program: how many things changed.
pub fn count_changes(scene: &Scene, link: &Link) -> usize {
    let index = Index::new(link);
    let has_news = |item: &&LinkedItem| match index.ours(scene, item) {
        Some(ours) => {
            // What was agreed on before tells what the other program knows.
            let knows = |f: &str| since(f) == OLDEST_FORMAT || item.agreed.contains_key(f);
            !changed(item, &ours, knows).is_empty()
        }
        None => !item.agreed.is_empty(),
    };
    link.items.values().filter(has_news).count()
}

/// Collects what changed here since both sides agreed. `state` is what the other program has
/// now; whatever changed there, too, is left out and becomes a conflict.
pub fn send(scene: &Scene, state: &Package, wanted: &Wanted) -> Result<Sent, Error> {
    let known = link_of(scene, &state.file.id).and_then(|id| scene.link(id));
    let empty = Link::default();
    collect(scene, known.map_or(&empty, |l| &*l.link), state, wanted)
}

pub(super) fn collect(
    scene: &Scene,
    link: &Link,
    state: &Package,
    wanted: &Wanted,
) -> Result<Sent, Error> {
    let theirs = Theirs::new(state, link)?;
    let names = names(state);
    let mut package = Package {
        format: state.format.clamp(OLDEST_FORMAT, FORMAT),
        app: format!("Aether {}", env!("CARGO_PKG_VERSION")),
        file: state.file.clone(),
        silent: state.silent.clone(),
        ..Package::default()
    };
    let mut conflicts = Vec::new();

    // New things get an ID that says what they are here.
    let mut link = link.clone();
    let first = Index::new(&link);
    let mut new_objects: HashSet<String> = HashSet::new();
    let roots: Vec<EntityId> = match wanted {
        Wanted::Shared => Vec::new(),
        Wanted::All => scene.roots().to_vec(),
        Wanted::Below(ids) => ids.clone(),
    };
    let mut added: BTreeMap<String, LinkedItem> = BTreeMap::new();
    for record in roots.iter().flat_map(|r| scene.subtree(*r)) {
        let id = record.id;
        if first.entity(id).is_some() || Some(id) == link.root || !scene.contains(id) {
            continue;
        }
        let parts = record.entity.mesh.iter().map(|_| LinkedPart { slot: 0, entity: id });
        let item = LinkedItem {
            entity: Some(id),
            parts: parts.collect(),
            ..LinkedItem::new(LinkedKind::Object)
        };
        let name = format!("aether-{}", id.0);
        new_objects.insert(name.clone());
        added.insert(name, item);
    }
    // They bring their materials and bones along.
    let graphs: HashSet<u64> = added
        .values()
        .flat_map(|i| &i.parts)
        .chain(link.items.values().flat_map(|i| &i.parts))
        .filter_map(|p| Some(scene.material_graph(p.entity)?.0))
        .collect();
    for graph in graphs.into_iter().filter(|g| first.material(GraphId(*g)).is_none()) {
        let item = LinkedItem { asset: Some(graph), ..LinkedItem::new(LinkedKind::Material) };
        added.insert(format!("aether-material-{graph}"), item);
    }
    let known_rigs: HashSet<u64> =
        link.items.values().filter(|i| i.kind == LinkedKind::Rig).filter_map(|i| i.asset).collect();
    let animated: Vec<(String, u64)> = added
        .iter()
        .chain(&link.items)
        .filter(|(_, i)| i.kind == LinkedKind::Object)
        .filter_map(|(id, i)| Some((id.clone(), scene.animator(i.holder.or(i.entity)?)?.rig.0)))
        .filter(|(_, rig)| !known_rigs.contains(rig))
        .collect();
    for (id, rig) in animated {
        let item = LinkedItem { asset: Some(rig), ..LinkedItem::new(LinkedKind::Rig) };
        added.entry(format!("{id}/rig")).or_insert(item);
    }
    drop(first);
    link.items.extend(added);

    let index = Index::new(&link);
    let mut plain: HashMap<String, String> = HashMap::new();
    let rig_ids: HashMap<u64, &str> = (link.items.iter())
        .filter(|(_, i)| i.kind == LinkedKind::Rig)
        .filter_map(|(id, i)| Some((i.asset?, id.as_str())))
        .collect();
    // What moves an object there, as both sides know it now.
    let is_led_there = |id: &str| {
        let item = link.items.get(id);
        let known = item.and_then(|i| i.driven.as_ref());
        if known.is_some_and(|d| d.muted) {
            return false;
        }
        match state.objects.iter().find(|o| o.id == id) {
            Some(o) => o.driven.as_ref().is_some_and(Driven::is_led_there),
            None => known.is_some(),
        }
    };
    let led: HashSet<&str> = (link.items.iter())
        .filter(|(id, i)| i.kind == LinkedKind::Object && is_led_there(id))
        .map(|(id, _)| id.as_str())
        .collect();
    for (id, item) in &link.items {
        let Some(ours) = index.ours(scene, item) else {
            // What was never confirmed is nothing to delete.
            if item.agreed.is_empty() {
                continue;
            }
            let is_changed = theirs.fields.get(id).is_some_and(|t| {
                t.iter().any(|(f, new)| item.agreed.get(f).is_none_or(|a| a.theirs != *new))
            });
            if is_changed {
                let name = names.get(id.as_str()).copied().unwrap_or(id).to_owned();
                conflicts.push(Conflict {
                    id: id.clone(),
                    name,
                    field: "deleted".into(),
                    driven: false,
                });
            } else {
                package.removed.push(id.clone());
                let receipt = Receipt { removed: true, ..Receipt::default() };
                package.receipts.insert(id.clone(), receipt);
            }
            continue;
        };
        let mut fields = changed(item, &ours, |f| state.knows(f));
        // A mesh and the colours on it go together.
        let pair = ["mesh", CORNERS];
        let is_pair = |fields: &[String]| pair.map(|p| fields.iter().any(|f| f == p));
        if state.knows(CORNERS) && is_pair(&fields) != [false; 2] {
            fields.retain(|f| !pair.contains(&f.as_str()));
            fields.extend(pair.map(str::to_owned));
        }
        let owner = led_object(&link, id, item).filter(|o| led.contains(o));
        if let Some(owner) = owner {
            // It would not arrive, which should not go unnoticed.
            fields.retain(|f| {
                let is_free = !is_movement(item.kind, f);
                // A new rig also brings its bone, which says nothing that the user did.
                if !is_free && f != "bones" {
                    let name = names.get(owner).copied().unwrap_or(owner).to_owned();
                    let (id, field) = (owner.to_owned(), f.clone());
                    conflicts.push(Conflict { id, name, field, driven: true });
                }
                is_free
            });
        }
        if let Some(theirs) = theirs.fields.get(id) {
            fields.retain(|f| {
                let new = theirs.get(f);
                let known = item.agreed.get(f).map(|a| &a.theirs);
                let is_free = new.is_none() || new == known || new == ours.get(f);
                if !is_free {
                    let name = names.get(id.as_str()).copied().unwrap_or(id).to_owned();
                    let (id, field) = (id.clone(), f.clone());
                    conflicts.push(Conflict { id, name, field, driven: false });
                }
                is_free
            });
        }
        if state.knows(CORNERS) && is_pair(&fields) != [true; 2] {
            fields.retain(|f| !pair.contains(&f.as_str()));
        }
        if fields.is_empty() {
            continue;
        }
        let has = |f: &str| fields.iter().any(|x| x == f);
        match item.kind {
            LinkedKind::Collection => {
                let Some(entity) = item.entity else { continue };
                let parent = scene.parent(entity).and_then(|p| index.entity(p));
                package.collections.push(Collection {
                    id: id.clone(),
                    name: scene.name(entity).map(|n| n.to_string()).unwrap_or_default(),
                    parent: parent.filter(|(k, _)| *k == 'c').map(|(_, id)| id.to_owned()),
                    fields: fields.clone(),
                });
            }
            LinkedKind::Material => {
                let Some(graph) = item.asset.map(GraphId) else { continue };
                let Some((mut material, lost)) = material_of(scene, graph, &mut package.images)
                else {
                    continue;
                };
                plain_for(state, &mut material, &mut package.warnings);
                if !lost.is_empty() {
                    package.warnings.push(format!(
                        "material {}: plain values were used for {}, which nodes make here",
                        material.name,
                        lost.join(", ").replace('_', " ")
                    ));
                }
                let (id, fields) = (id.clone(), fields.clone());
                package.materials.push(Material { id, fields, ..material });
            }
            LinkedKind::Rig => {
                let Some(rig) = item.asset.and_then(|r| scene.rig(RigId(r))) else { continue };
                let rig = &rig.rig;
                let clips = rig.clips.iter().filter(|c| has(&format!("{CLIP}{}", c.name)));
                // The extra bone comes last, so no other number changes.
                let bones = rig.bones.iter().filter(|b| b.name != STILL);
                package.rigs.push(Skeleton {
                    id: id.clone(),
                    object: id.strip_suffix("/rig").unwrap_or(id).to_owned(),
                    bones: bones
                        .map(|b| BoneInfo {
                            name: b.name.clone(),
                            parent: b.parent,
                            rest: rest_of(b),
                        })
                        .collect(),
                    clips: clips
                        .map(|c| ClipInfo {
                            name: c.name.clone(),
                            channels: c
                                .channels()
                                .iter()
                                .filter_map(|c| channel_of(rig, c))
                                .collect(),
                        })
                        .collect(),
                    active: None,
                    fields: fields.clone(),
                });
            }
            LinkedKind::Object => {
                let Some(entity) = item.entity else { continue };
                let Some(desc) = scene.describe(entity) else { continue };
                let place = index.place(scene, entity);
                let parent = place.parent.and_then(|p| index.entity(p));
                let (mut collections, mut above) = (item.collections.clone(), None);
                match parent {
                    Some(('o', id)) => above = Some(id.to_owned()),
                    Some((_, id)) if collections.first().is_none_or(|c| c != id) => {
                        // It left the group that it was in, but not its other collections.
                        collections.retain(|c| c != id);
                        if collections.is_empty() {
                            collections.push(id.to_owned());
                        } else {
                            id.clone_into(&mut collections[0]);
                        }
                    }
                    Some(_) => {}
                    None => collections.clear(),
                }
                let bone = place.attachment.filter(|_| above.is_some()).and_then(|a| {
                    Some(scene.rig(a.rig)?.rig.bones.get(usize::from(a.bone))?.name.clone())
                });
                let mut materials = item.materials.clone();
                for part in &item.parts {
                    let slot = part.slot as usize;
                    if materials.len() <= slot {
                        materials.resize(slot + 1, String::new());
                    }
                    let graph = scene.material_graph(part.entity);
                    let known = graph.and_then(|g| index.material(g));
                    known.unwrap_or("").clone_into(&mut materials[slot]);
                    let has_plain = graph.is_none()
                        && scene.material(part.entity).is_some_and(|m| m != Default::default());
                    if has("materials")
                        && has_plain
                        && let Some(m) = scene.material(part.entity)
                    {
                        // Plain values are no asset. They become one when they have arrived.
                        if let Some(known) = plain.get(&format!("{m:?}")) {
                            known.clone_into(&mut materials[slot]);
                            continue;
                        }
                        let own = format!("{PLAIN}{}", part.entity.0);
                        own.clone_into(&mut materials[slot]);
                        plain.insert(format!("{m:?}"), own.clone());
                        package.receipts.insert(own.clone(), Receipt::default());
                        let mut material = Material {
                            id: own,
                            name: desc.name.clone(),
                            base_color: m.base_color,
                            metallic: m.metallic,
                            roughness: m.roughness,
                            emissive: m.emissive,
                            emissive_strength: m.emissive_strength,
                            opacity: m.opacity,
                            surface: m.surface,
                            vertex_colors: m.vertex_colors,
                            ..Material::default()
                        };
                        plain_for(state, &mut material, &mut package.warnings);
                        package.materials.push(material);
                    }
                }
                let mut mesh = if has("mesh") { shape_of(scene, &item.parts) } else { None };
                if let Some(mesh) = mesh.as_mut().filter(|_| !state.knows(CORNERS)) {
                    let data = &mut mesh.data;
                    if !(data.more_uvs.is_empty() && data.colors.is_empty()) {
                        package.warnings.push(format!(
                            "{}: colours of vertices and further UVs stayed here, since the other \
                             program has an older connector",
                            desc.name
                        ));
                    }
                    (data.more_uvs, data.colors) = (Vec::new(), Vec::new());
                }
                let ties = mesh.as_mut().and_then(|m| m.data.ties.as_mut());
                if let Some(ties) = ties.filter(|_| !state.has_many_bones()) {
                    let (few, is_less) = ties.with_four();
                    *ties = few;
                    if is_less {
                        package.warnings.push(format!(
                            "{}: only the four strongest bones of each point were sent, since the \
                             other program has an older connector",
                            desc.name
                        ));
                    }
                }
                let skin = item.parts.first().and_then(|p| scene.skin(p.entity));
                let mut object = Object {
                    id: id.clone(),
                    name: desc.name.clone(),
                    parent: above,
                    bone,
                    transform: place.transform,
                    visible: desc.visible,
                    collections,
                    materials,
                    mesh,
                    same_mesh: !has("mesh"),
                    rig: skin.and_then(|s| rig_ids.get(&s.rig.0)).map(|r| (*r).to_owned()),
                    light: desc.light,
                    camera: desc.camera,
                    body: desc.body.filter(|_| state.knows(BODY)),
                    driven: item.driven.clone(),
                    fields: fields.clone(),
                    ..Object::default()
                };
                let sent = gameplay::Sent { scene, index: &index, state, desc: &desc };
                sent.put(&mut package, &mut object);
                package.objects.push(object);
            }
        }
        let ours = ours.into_iter().filter(|(f, _)| has(f)).collect();
        let receipt = Receipt {
            entity: item.entity,
            parts: item.parts.clone(),
            asset: item.asset,
            ours,
            removed: false,
        };
        package.receipts.insert(id.clone(), receipt);
    }
    sort_objects(&mut package);
    package.warnings.dedup();
    Ok(Sent { package, conflicts })
}

/// Takes out what the other program does not know, and says so.
fn plain_for(state: &Package, m: &mut Material, warnings: &mut Vec<String>) {
    if state.knows(SURFACE) {
        return;
    }
    let is_special = !m.surface.is_opaque() || m.vertex_colors || !m.second_uvs.is_empty();
    if is_special {
        warnings.push(format!(
            "material {}: transparency, colours of vertices and further UVs stayed here, since the \
             other program has an older connector",
            m.name
        ));
    }
    *m = Material {
        opacity: 1.0,
        surface: Default::default(),
        vertex_colors: false,
        second_uvs: Vec::new(),
        ..std::mem::take(m)
    };
}

/// Parents first, as they are in the scene.
fn sort_objects(package: &mut Package) {
    let parents: HashMap<String, Option<String>> =
        package.objects.iter().map(|o| (o.id.clone(), o.parent.clone())).collect();
    let above = |id: &str| {
        let up = |id: &String| parents.get(id)?.clone();
        std::iter::successors(Some(id.to_owned()), up).take(parents.len() + 1).count()
    };
    package.objects.sort_by_cached_key(|o| above(&o.id));
    let parents: HashMap<String, Option<String>> =
        package.collections.iter().map(|c| (c.id.clone(), c.parent.clone())).collect();
    let above = |id: &str| {
        let up = |id: &String| parents.get(id)?.clone();
        std::iter::successors(Some(id.to_owned()), up).take(parents.len() + 1).count()
    };
    package.collections.sort_by_cached_key(|c| above(&c.id));
}

/// The parts of an object as one mesh.
fn shape_of(scene: &Scene, parts: &[LinkedPart]) -> Option<Shape> {
    let mut out = Shape::default();
    let mut all = Vec::new();
    for part in parts {
        let Some((mut mesh, joints, shapes)) = mesh_of(scene, part.entity) else { continue };
        let place = |known: &mut Vec<String>, name: &String| {
            known.iter().position(|k| k == name).unwrap_or_else(|| {
                known.push(name.clone());
                known.len() - 1
            })
        };
        let joint: Vec<u32> = joints.iter().map(|j| place(&mut out.joints, j) as u32).collect();
        let shape: Vec<u16> = shapes
            .iter()
            .map(|s| {
                let known = out.shapes.iter().position(|k| k.name == s.name);
                known.unwrap_or_else(|| {
                    out.shapes.push(s.clone());
                    out.shapes.len() - 1
                }) as u16
            })
            .collect();
        if let Some(ties) = &mut mesh.ties {
            for (b, w) in ties.bones.iter_mut().zip(&ties.weights) {
                *b = if *w > 0 { joint.get(*b as usize).copied().unwrap_or(0) } else { 0 };
            }
            for s in &mut ties.shapes {
                s.morph = shape.get(usize::from(s.morph)).copied().unwrap_or(0);
            }
        }
        out.to_rig = out.to_rig.or(to_rig(scene, part.entity).map(|m| m.to_cols_array()));
        all.push(Part { slot: part.slot, mesh });
    }
    if all.is_empty() {
        return None;
    }
    (out.data, out.slots) = shape::join(all);
    Some(out)
}

/// Notes that the other program has what was sent. `package` holds those things as they are over
/// there now, and the receipts that came with them.
pub fn confirm(
    scene: &Scene,
    package: &Package,
    source: Option<LinkSource>,
) -> Result<Option<EngineCommand>, Error> {
    let known = link_of(scene, &package.file.id);
    let old = known.and_then(|id| scene.link(id)).map(|l| l.link.clone());
    let mut link = old.as_deref().cloned().unwrap_or_default();
    link.file.clone_from(&package.file.id);
    let things = |id: &str| -> Option<(LinkedKind, Option<&Object>)> {
        if let Some(o) = package.objects.iter().find(|o| o.id == id) {
            return Some((LinkedKind::Object, Some(o)));
        }
        let kinds = [
            (LinkedKind::Collection, package.collections.iter().any(|c| c.id == id)),
            (LinkedKind::Material, package.materials.iter().any(|m| m.id == id)),
            (LinkedKind::Rig, package.rigs.iter().any(|r| r.id == id)),
        ];
        kinds.into_iter().find(|(_, is_it)| *is_it).map(|(kind, _)| (kind, None))
    };
    let theirs = Theirs::new(package, &link)?;
    let mut commands = Vec::new();
    let mut next_asset = scene.next_asset_id();
    let mut new_graphs: HashMap<&str, GraphId> = HashMap::new();
    for m in package.materials.iter().filter(|m| m.id.starts_with(PLAIN)) {
        if link.items.contains_key(&m.id) || !package.receipts.contains_key(&m.id) {
            continue;
        }
        // The values of the entity itself, which are more exact than those that came back.
        let entity = m.id[PLAIN.len()..].parse().ok().map(EntityId);
        let Some(values) = entity.and_then(|e| scene.material(e)) else { continue };
        let graph = Arc::new(aether_dcc::graph_from_glb(&values.into(), |_| None));
        let id = GraphId(next_asset);
        next_asset += 1;
        commands.push(EngineCommand::CreateGraph {
            id: Some(id),
            name: clean_name(&m.name),
            graph,
        });
        new_graphs.insert(&m.id, id);
    }
    for (id, receipt) in &package.receipts {
        if receipt.removed {
            link.items.remove(id);
            continue;
        }
        let (Some((kind, object)), Some(theirs)) = (things(id), theirs.fields.get(id)) else {
            continue;
        };
        let item = link.items.entry(id.clone()).or_insert_with(|| LinkedItem::new(kind));
        if item.kind != kind {
            return Err(Error::damaged(format!("{id} was something else before")));
        }
        item.entity = receipt.entity.or(item.entity);
        item.asset = receipt.asset.or(item.asset);
        if !receipt.parts.is_empty() {
            item.parts.clone_from(&receipt.parts);
        }
        if let Some(o) = object {
            let asked = receipt.ours.get(DRIVEN);
            if asked.is_some() && asked == item.driven.as_ref().map(leader).as_ref() {
                // Whether it worked or not, this is how it is there now.
                item.driven.clone_from(&o.driven);
            }
            item.collections.clone_from(&o.collections);
            item.materials.clone_from(&o.materials);
        }
        for (field, ours) in &receipt.ours {
            let Some(theirs) = theirs.get(field) else { continue };
            let ours = if field == DRIVEN { theirs } else { ours };
            let agreed = Agreed { ours: ours.clone(), theirs: theirs.clone() };
            item.agreed.insert(field.clone(), agreed);
        }
        for part in &item.parts {
            let material = item.materials.get(part.slot as usize).map_or("", String::as_str);
            let is_plain = scene.material_graph(part.entity).is_none();
            if let Some(&graph) = new_graphs.get(material).filter(|_| is_plain) {
                let graph = Some(graph);
                commands.push(EngineCommand::AssignGraph { id: part.entity, graph });
            }
        }
        if let Some(graph) = new_graphs.get(id.as_str()) {
            item.asset = Some(graph.0);
        }
    }
    if !commands.is_empty() {
        // What both agree on now has another form here.
        let copy = SceneDocument::capture(scene).build().map_err(Error::damaged)?;
        let mut bus = CommandBus::new(copy);
        let batch = EngineCommand::Batch { label: String::new(), commands: commands.clone() };
        bus.dispatch(CommandSource::Editor, batch).map_err(Error::damaged)?;
        let before = link.clone();
        let index = Index::new(&before);
        for id in package.receipts.keys() {
            let Some(item) = link.items.get_mut(id) else { continue };
            let Some(ours) = index.ours(bus.scene(), item) else { continue };
            let is_new = new_graphs.contains_key(id.as_str());
            for (field, theirs) in theirs.fields.get(id).into_iter().flatten() {
                if let Some(ours) = ours.get(field)
                    && (is_new || (field == "materials" && item.agreed.contains_key(field)))
                {
                    let agreed = Agreed { ours: ours.clone(), theirs: theirs.clone() };
                    item.agreed.insert(field.clone(), agreed);
                }
            }
        }
    }
    if source.is_some() {
        link.source = source;
    }
    if old.as_deref() == Some(&link) {
        return Ok(None);
    }
    let link = Arc::new(link);
    commands.push(match known {
        Some(id) => EngineCommand::SetLink { id, link },
        None => EngineCommand::AddLink {
            id: Some(LinkId(next_asset)),
            name: clean_name(&package.file.name),
            link,
        },
    });
    let label = format!("Link {}", clean_name(&package.file.name));
    Ok(Some(EngineCommand::Batch { label, commands }))
}
