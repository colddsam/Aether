//! Takes over what changed in another program, as one command.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use aether_asset::rig::{Bone, BonePose, Channel, Clip, Morph, Rig, Skin, Ties};
use aether_core::interchange::clean_name;
use aether_core::{
    Agreed, Animator, Attachment, BlendNode, BlendTree, CommandBus, CommandSource, Driven,
    EngineCommand, EntityDesc, EntityId, GraphId, Link, LinkId, LinkSource, LinkedItem, LinkedKind,
    LinkedPart, MeshSource, RigId, Scene, SceneDocument, Skinned, Transform,
};
use aether_dcc::glb::{GlbMaterial, GlbTextures, SecondUvs};
use aether_dcc::material_graph::{SocketId, SocketValue};
use aether_dcc::{BMesh, GraphEdit, ImageId, MeshDocument};
use glam::Affine3A;
use serde::{Deserialize, Serialize};

use super::gameplay;
use super::package::*;
use super::shape::{self, Part};
use super::state::{
    BODY, CLIP, CORNERS, DRIVEN, Fields, Index, STILL, SURFACE, Theirs, is_movement, joint_name,
    leader, led_object, mesh_of, unit,
};
use crate::Error;

/// Whose version stays if both sides changed the same thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// That of the scene.
    Aether,
    /// That of the other program.
    Other,
}

/// Decisions by the ID of the thing, or `*` for all others.
pub type Choices = BTreeMap<String, Side>;

/// Something that both sides changed. Nothing happened to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub id: String,
    pub name: String,
    /// What was changed, such as `transform` or `clip:Walk`.
    pub field: String,
    /// Constraints, drivers or parents move it in the other program. Keeping this side's version
    /// takes over the movement, which switches them off there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub driven: bool,
}

/// What an exchange did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    pub conflicts: Vec<Conflict>,
    pub warnings: Vec<String>,
}

pub struct Received {
    /// Does everything in one step. `None` if there is nothing to do.
    pub command: Option<EngineCommand>,
    pub link: LinkId,
    pub report: Report,
}

/// The link of a file, by the ID that the other program gave it.
pub fn link_of(scene: &Scene, file: &str) -> Option<LinkId> {
    scene.links().find(|(_, l)| l.link.file == file).map(|(id, _)| id)
}

/// What to do with the parts of one thing.
#[derive(Default)]
struct Decision {
    is_new: bool,
    take: BTreeSet<String>,
    /// Clips that the other side deleted.
    gone: BTreeSet<String>,
}

impl Decision {
    fn takes(&self, field: &str) -> bool {
        self.take.contains(field)
    }
}

/// Works on a copy of the scene, and remembers the commands that it ran there.
struct Work<'a> {
    bus: CommandBus,
    done: Vec<EngineCommand>,
    package: &'a Package,
    theirs: Theirs,
    link: Link,
    next_entity: u64,
    next_asset: u64,
    report: Report,
    /// Objects whose movement was made here and is not wanted.
    dropped: HashSet<String>,
}

/// Compares a package with the scene and with what both agreed on, and returns the command that
/// takes over the changes.
pub fn receive(
    scene: &Scene,
    package: &Package,
    source: Option<LinkSource>,
    choices: &Choices,
) -> Result<Received, Error> {
    let known = link_of(scene, &package.file.id);
    let old = known.and_then(|id| scene.link(id)).map(|l| l.link.clone());
    let link = old.as_deref().cloned();
    let link = link.unwrap_or_else(|| Link { file: package.file.id.clone(), ..Link::default() });
    let copy = SceneDocument::capture(scene).build().map_err(Error::damaged)?;
    let mut work = Work {
        bus: CommandBus::new(copy),
        done: Vec::new(),
        package,
        theirs: Theirs::new(package, &link)?,
        next_entity: scene.next_id().0,
        next_asset: scene.next_asset_id(),
        link,
        report: Report { warnings: package.warnings.clone(), ..Report::default() },
        dropped: HashSet::new(),
    };
    let id = known.unwrap_or_else(|| LinkId(work.new_asset()));
    let decisions = work.decide(choices);
    work.carry(&decisions);
    if known.is_none() && !package.objects.is_empty() {
        let root = work.new_entity();
        let name = clean_name(&package.file.name);
        let root_entity =
            spawn(root, None, work.bus.scene().roots().len(), EntityDesc::empty(name));
        work.run("root", vec![root_entity])?;
        work.link.root = Some(root);
    }
    work.materials(&decisions)?;
    work.entities(&decisions)?;
    work.shapes(&decisions)?;
    work.gameplay(&decisions)?;
    work.deletions()?;
    work.remember(&decisions);
    if let Some(source) = source {
        work.link.source = Some(source);
    }
    let link = Arc::new(work.link);
    let mut commands = work.done;
    match old {
        Some(old) if old == link => {}
        Some(_) => commands.push(EngineCommand::SetLink { id, link }),
        None => commands.push(EngineCommand::AddLink {
            id: Some(id),
            name: clean_name(&package.file.name),
            link,
        }),
    }
    let app = package.app.split(' ').next().unwrap_or("");
    let label = format!("Update from {}", if app.is_empty() { "another program" } else { app });
    let command = (!commands.is_empty()).then_some(EngineCommand::Batch { label, commands });
    let mut report = work.report;
    report.warnings.dedup();
    Ok(Received { command, link: id, report })
}

fn spawn(
    id: EntityId,
    parent: Option<EntityId>,
    index: usize,
    entity: EntityDesc,
) -> EngineCommand {
    EngineCommand::Spawn { id: Some(id), parent, index: Some(index), entity }
}

/// Compares what both sides have with what they agreed on. Returns what to take over. `seen` is
/// called for what the other side changed but does not win.
fn compare(
    agreed: &mut BTreeMap<String, Agreed>,
    ours: &Fields,
    theirs: &Fields,
    choice: Option<Side>,
    conflict: &mut impl FnMut(&str),
) -> Decision {
    let mut out = Decision::default();
    for (field, new) in theirs {
        let known = agreed.get(field);
        if known.is_some_and(|a| a.theirs == *new) {
            continue;
        }
        let own = ours.get(field);
        if own == Some(new) {
            agreed.insert(field.clone(), Agreed { ours: new.clone(), theirs: new.clone() });
            continue;
        }
        let is_ours_new = match known {
            Some(a) => own != Some(&a.ours),
            // Nothing here is nothing to lose, as in links from before a field was shared.
            None => own.is_some_and(|o| !o.is_empty()),
        };
        match (is_ours_new, choice) {
            (false, _) | (true, Some(Side::Other)) => {
                out.take.insert(field.clone());
            }
            (true, Some(Side::Aether)) => {
                // Now only this side differs, so the other one gets its version.
                agreed.entry(field.clone()).or_default().theirs = new.clone();
            }
            (true, None) => conflict(field),
        }
    }
    let clips: Vec<String> = agreed
        .keys()
        .filter(|f| f.starts_with(CLIP) && !theirs.contains_key(*f))
        .cloned()
        .collect();
    for field in clips {
        let is_ours_new = ours.get(&field) != agreed.get(&field).map(|a| &a.ours);
        match (is_ours_new, choice) {
            (true, None) if ours.contains_key(&field) => conflict(&field),
            (true, Some(Side::Aether)) => {
                agreed.remove(&field);
            }
            _ => {
                out.gone.insert(field);
            }
        }
    }
    out
}

/// The mesh that an entity shows for a slot.
fn own_document(scene: &Scene, parts: &[LinkedPart], slot: u32) -> Option<MeshDocument> {
    let part = parts.iter().find(|p| p.slot == slot)?;
    shape::document(&scene.mesh(part.entity)?)
}

/// Whether what corners have here can stay on new meshes.
fn fits(scene: &Scene, parts: &[LinkedPart], new: &[Part]) -> bool {
    parts.iter().filter(|p| scene.has_mesh(p.entity)).all(|old| {
        let Some(own) = own_document(scene, parts, old.slot) else { return false };
        let has_nothing = own.more_uvs.is_empty() && own.colors.is_empty();
        let new = new.iter().find(|n| n.slot == old.slot);
        has_nothing || new.is_some_and(|n| shape::carry(&own, &mut n.mesh.clone()))
    })
}

impl Work<'_> {
    fn scene(&self) -> &Scene {
        self.bus.scene()
    }

    fn new_entity(&mut self) -> EntityId {
        self.next_entity += 1;
        EntityId(self.next_entity - 1)
    }

    fn new_asset(&mut self) -> u64 {
        self.next_asset += 1;
        self.next_asset - 1
    }

    fn run(&mut self, label: &str, commands: Vec<EngineCommand>) -> Result<(), Error> {
        if commands.is_empty() {
            return Ok(());
        }
        let batch = EngineCommand::Batch { label: label.to_owned(), commands: commands.clone() };
        self.bus.dispatch(CommandSource::Editor, batch).map_err(Error::damaged)?;
        self.done.extend(commands);
        Ok(())
    }

    /// Keeps what meshes have here and the other program knows nothing about: colours, further
    /// UVs, and more than four bones for each point.
    fn carry(&mut self, decisions: &BTreeMap<String, Decision>) {
        for (id, parts) in &mut self.theirs.parts {
            let Some(decision) = decisions.get(id).filter(|d| !d.is_new) else { continue };
            let Some(item) = self.link.items.get(id) else { continue };
            if !decision.takes("mesh") {
                continue;
            }
            let object = self.package.objects.iter().find(|o| o.id == *id);
            let names = object.and_then(|o| o.mesh.as_ref()).map_or(&[][..], |m| &m.joints);
            let mut is_all = true;
            for part in parts {
                let old = item.parts.iter().find(|p| p.slot == part.slot);
                let own = old.and_then(|p| mesh_of(self.bus.scene(), p.entity));
                let Some((own, own_names, _)) = own else { continue };
                if !decision.takes(CORNERS) {
                    shape::carry(&own, &mut part.mesh);
                }
                let ties = own.ties.as_ref().zip(part.mesh.ties.as_mut());
                if let Some((own, new)) = ties.filter(|_| !self.package.has_many_bones()) {
                    is_all &= shape::carry_bones((own, &own_names), (new, names));
                }
            }
            if !is_all {
                let name = object.map_or("", |o| &o.name);
                self.report.warnings.push(format!(
                    "{name}: the other program knows only four bones for each point, so points \
                     with new weights have no more than those"
                ));
            }
        }
    }

    fn decide(&mut self, choices: &Choices) -> BTreeMap<String, Decision> {
        let choice = |id: &str| {
            let own = choices.get(id).or_else(|| choices.get(id.strip_suffix("/rig")?));
            own.or_else(|| choices.get("*")).copied()
        };
        let mut out = BTreeMap::new();
        let before = self.link.clone();
        let index = Index::new(&before);
        let names = names(self.package);
        for (id, theirs) in &self.theirs.fields {
            let all = || Decision {
                is_new: true,
                take: theirs.keys().cloned().collect(),
                gone: BTreeSet::new(),
            };
            let Some(item) = self.link.items.get_mut(id) else {
                out.insert(id.clone(), all());
                continue;
            };
            let name = names.get(id.as_str()).copied().unwrap_or(id);
            let mut conflict = |field: &str| {
                self.report.conflicts.push(Conflict {
                    id: id.clone(),
                    name: name.to_owned(),
                    field: field.to_owned(),
                    driven: false,
                });
            };
            let Some(ours) = index.ours(self.bus.scene(), item) else {
                // Deleted here. That only matters if it changed over there.
                let is_changed = theirs
                    .iter()
                    .any(|(f, new)| item.agreed.get(f).is_none_or(|a| a.theirs != *new));
                match choice(id) {
                    Some(Side::Other) if is_changed => {
                        self.link.items.remove(id);
                        out.insert(id.clone(), all());
                    }
                    None if is_changed => conflict("deleted"),
                    _ => {
                        for (f, new) in theirs {
                            item.agreed.entry(f.clone()).or_default().theirs = new.clone();
                        }
                    }
                }
                continue;
            };
            let choice = choice(id);
            let mut decision = compare(&mut item.agreed, &ours, theirs, choice, &mut conflict);
            // A mesh and the colours on it come as one. Where only one of them is taken, the
            // other has to fit.
            let other = match (decision.takes("mesh"), decision.takes(CORNERS)) {
                (false, true) if ours.get("mesh") == theirs.get("mesh") => {
                    decision.take.insert("mesh".to_owned());
                    None
                }
                (false, true) => Some(CORNERS),
                (true, false) => {
                    let own = self.theirs.parts.get(id);
                    let is_kept = ours.get(CORNERS).is_none_or(String::is_empty)
                        || own.is_some_and(|own| fits(self.bus.scene(), &item.parts, own));
                    (!is_kept).then_some("mesh")
                }
                _ => None,
            };
            if let Some(field) = other {
                match choice {
                    Some(Side::Other) => {
                        decision.take.insert("mesh".to_owned());
                        if field == "mesh" {
                            self.report.warnings.push(format!(
                                "{name}: its new faces have no colours of vertices and further UVs"
                            ));
                        }
                    }
                    Some(Side::Aether) => {
                        decision.take.remove(field);
                        let new = theirs.get(field).cloned().unwrap_or_default();
                        item.agreed.entry(field.to_owned()).or_default().theirs = new;
                    }
                    None => {
                        decision.take.remove(field);
                        conflict(field);
                    }
                }
            }
            out.insert(id.clone(), decision);
        }
        for o in &self.package.objects {
            if let Some(driven) = o.driven.as_ref().filter(|d| d.is_led_there()) {
                self.decide_movement(o, driven, &index, choice(&o.id), &mut out);
            }
        }
        out
    }

    /// Movement that was changed here, although something else than clips makes it over there.
    /// One side has to win as a whole.
    fn decide_movement(
        &mut self,
        object: &Object,
        driven: &Driven,
        index: &Index<'_>,
        choice: Option<Side>,
        out: &mut BTreeMap<String, Decision>,
    ) {
        let Some(item) = self.link.items.get(&object.id) else { return };
        let takes_lead = out.get(&object.id).is_some_and(|d| d.is_new || d.takes(DRIVEN));
        if item.driven.as_ref().is_some_and(|d| d.muted) && !takes_lead {
            // This side takes over at the next exchange.
            return;
        }
        let rig = format!("{}/rig", object.id);
        let mut edited: Vec<(String, String)> = Vec::new();
        for id in [&object.id, &rig] {
            let Some(item) = self.link.items.get(id) else { continue };
            if led_object(&self.link, id, item).is_none() {
                continue;
            }
            let Some(ours) = index.ours(self.scene(), item) else { continue };
            let taken = out.get(id);
            let is_new = |(f, o): &(&String, &String)| {
                is_movement(item.kind, f)
                    && item.agreed.get(*f).is_none_or(|a| a.ours != **o)
                    && !taken.is_some_and(|d| d.takes(f) || d.gone.contains(*f))
            };
            edited.extend(ours.iter().filter(is_new).map(|(f, _)| (id.clone(), f.clone())));
        }
        // Said again below, in one place for the object and its clips.
        self.report.conflicts.retain(|c| {
            let kind = if c.id == rig { LinkedKind::Rig } else { LinkedKind::Object };
            ![&object.id, &rig].contains(&&c.id) || !is_movement(kind, &c.field)
        });
        if edited.is_empty() {
            return;
        }
        match choice {
            Some(Side::Aether) if !driven.locked => {
                let agreed = leader(driven);
                if let Some(d) = out.get_mut(&object.id) {
                    d.take.remove(DRIVEN);
                }
                if let Some(item) = self.link.items.get_mut(&object.id) {
                    item.driven = Some(Driven { muted: true, ..driven.clone() });
                    let agreed = Agreed { ours: agreed.clone(), theirs: agreed };
                    item.agreed.insert(DRIVEN.to_owned(), agreed);
                }
            }
            Some(Side::Other) => {
                for (id, field) in edited {
                    match self.theirs.fields.get(&id) {
                        None => {
                            self.dropped.insert(object.id.clone());
                        }
                        Some(theirs) => {
                            let d = out.entry(id).or_default();
                            let set =
                                if theirs.contains_key(&field) { &mut d.take } else { &mut d.gone };
                            set.insert(field);
                        }
                    }
                }
            }
            _ => {
                if choice.is_some() {
                    let text = format!("{}: its movement cannot be taken over", object.name);
                    self.report.warnings.push(text);
                }
                for (_, field) in edited.into_iter().filter(|(_, f)| f != "bones") {
                    let (id, name) = (object.id.clone(), object.name.clone());
                    self.report.conflicts.push(Conflict { id, name, field, driven: true });
                }
            }
        }
    }

    // Materials.

    fn materials(&mut self, decisions: &BTreeMap<String, Decision>) -> Result<(), Error> {
        let mut commands = Vec::new();
        let mut images: HashMap<usize, ImageId> = HashMap::new();
        let mut replaced: Vec<ImageId> = Vec::new();
        for m in &self.package.materials {
            let Some(decision) = decisions.get(&m.id) else { continue };
            let old = self.link.items.get(&m.id).and_then(|i| i.asset).map(GraphId);
            let name = clean_name(&m.name);
            if decision.takes("values") || decision.takes(SURFACE) {
                let mut slots = [None; 5];
                let kinds = ["base_color", "metallic_roughness", "normal", "occlusion", "emissive"];
                for (slot, kind) in slots.iter_mut().zip(kinds) {
                    let Some(&number) = m.textures.get(kind) else { continue };
                    let Some(image) = self.package.images.get(number) else {
                        let text = format!("{}: the image for {kind} is missing", m.name);
                        self.report.warnings.push(text);
                        continue;
                    };
                    *slot = Some(number);
                    if images.contains_key(&number) {
                        continue;
                    }
                    let same = |(_, i): &(ImageId, &aether_core::ImageAsset)| {
                        i.file.data() == image.file.data()
                    };
                    let known = self.bus.scene().images().find(same).map(|(id, _)| id);
                    let id = known.unwrap_or_else(|| {
                        let id = ImageId(self.next_asset);
                        self.next_asset += 1;
                        commands.push(EngineCommand::AddImage {
                            id: Some(id),
                            name: clean_name(&image.name),
                            file: image.file.clone(),
                        });
                        id
                    });
                    images.insert(number, id);
                }
                let finite = |v: f32, other: f32| if v.is_finite() { v } else { other };
                let has = |kind: &str| m.second_uvs.iter().any(|s| s == kind);
                let mut values = GlbMaterial {
                    base_color: m.base_color,
                    metallic: finite(m.metallic, 0.0),
                    roughness: finite(m.roughness, 0.5),
                    emissive: m.emissive,
                    emissive_strength: finite(m.emissive_strength, 1.0),
                    normal_scale: finite(m.normal_scale, 1.0),
                    textures: GlbTextures {
                        base_color: slots[0],
                        metallic_roughness: slots[1],
                        normal: slots[2],
                        occlusion: slots[3],
                        emissive: slots[4],
                        on_second: SecondUvs {
                            base_color: has("base_color"),
                            metallic_roughness: has("metallic_roughness"),
                            normal: has("normal"),
                            occlusion: has("occlusion"),
                            emissive: has("emissive"),
                        },
                    },
                    opacity: m.opacity,
                    surface: m.surface,
                    vertex_colors: m.vertex_colors,
                };
                if !(m.base_color.is_finite() && m.emissive.is_finite()) {
                    return Err(Error::damaged(format!("{} has a broken colour", m.name)));
                }
                // What was not taken stays as it is here.
                let mut own_images: Vec<ImageId> = Vec::new();
                let first = self.package.images.len();
                let before = old.and_then(|o| self.scene().graph(o));
                let own = before.map(|g| {
                    aether_dcc::graph_to_glb(&g.graph, |id| {
                        own_images.push(id);
                        first + own_images.len() - 1
                    })
                });
                let mut edited = None;
                match &own {
                    Some((own, _)) if !decision.takes(SURFACE) => {
                        (values.opacity, values.surface) = (own.opacity, own.surface);
                        values.vertex_colors = own.vertex_colors;
                        values.textures.on_second = own.textures.on_second;
                    }
                    Some((own, lost)) if !decision.takes("values") => {
                        // Nodes that other programs cannot see must not get lost.
                        edited = before.filter(|_| !lost.is_empty()).map(|g| {
                            let mut graph = (*g.graph).clone();
                            let surface = GraphEdit::SetSurface { surface: values.surface };
                            let value = SocketValue::Float(values.opacity);
                            let input = graph.output_node().map(|n| SocketId::new(n, "opacity"));
                            let value = input.map(|input| GraphEdit::SetValue { input, value });
                            for edit in std::iter::once(surface).chain(value) {
                                // Both are known to fit.
                                let _ = graph.apply(&edit);
                            }
                            graph
                        });
                        values = GlbMaterial {
                            opacity: values.opacity,
                            surface: values.surface,
                            vertex_colors: values.vertex_colors,
                            textures: GlbTextures {
                                on_second: values.textures.on_second,
                                ..own.textures
                            },
                            ..own.clone()
                        };
                    }
                    _ => {}
                }
                let image = |i: usize| match i.checked_sub(first) {
                    Some(own) => own_images.get(own).copied(),
                    None => images.get(&i).copied(),
                };
                let graph = edited.unwrap_or_else(|| aether_dcc::graph_from_glb(&values, image));
                let id = GraphId(self.new_asset());
                // Until its name is taken over, too, it keeps the old one.
                let kept = old.and_then(|o| self.scene().graph(o)).map(|g| g.name.clone());
                let name = kept.filter(|_| !decision.takes("name")).unwrap_or(name);
                commands.push(EngineCommand::CreateGraph {
                    id: Some(id),
                    name,
                    graph: Arc::new(graph),
                });
                let known = old.and_then(|o| Some((o, self.scene().graph(o)?)));
                if let Some((old, before)) = known {
                    replaced.extend(before.graph.images());
                    let users = self.scene().graph_users(old).into_iter();
                    commands.extend(
                        users.map(|e| EngineCommand::AssignGraph { id: e, graph: Some(id) }),
                    );
                    commands.push(EngineCommand::DeleteGraph { id: old });
                    self.report.changed += 1;
                }
                let item = self.link.items.entry(m.id.clone());
                item.or_insert_with(|| LinkedItem::new(LinkedKind::Material)).asset = Some(id.0);
            } else if let Some(old) = old.filter(|_| decision.takes("name")) {
                commands.push(EngineCommand::RenameGraph { id: old, name });
                self.report.changed += 1;
            }
        }
        self.run("materials", commands)?;
        // Otherwise, painting on a texture would leave each of its versions in the scene.
        replaced.sort();
        replaced.dedup();
        let is_used =
            |i: &ImageId| self.scene().graphs().any(|(_, g)| g.graph.images().contains(i));
        replaced.retain(|i| self.scene().image(*i).is_some() && !is_used(i));
        let commands = replaced.into_iter().map(|id| EngineCommand::RemoveImage { id }).collect();
        self.run("old images", commands)
    }

    // Objects and collections.

    /// The entity that something goes below, and the bone it hangs on.
    fn target(&self, id: &str) -> Option<EntityId> {
        self.link.items.get(id)?.entity.filter(|e| self.scene().contains(*e))
    }

    /// What a moving light or camera hangs on, or else the entity itself.
    fn outer(&self, id: &str) -> Option<EntityId> {
        let holder = self.link.items.get(id)?.holder;
        holder.filter(|e| self.scene().contains(*e)).or_else(|| self.target(id))
    }

    fn root(&self) -> Option<EntityId> {
        self.link.root.filter(|r| self.scene().contains(*r))
    }

    fn entities(&mut self, decisions: &BTreeMap<String, Decision>) -> Result<(), Error> {
        struct Thing<'a> {
            id: &'a str,
            kind: LinkedKind,
            name: &'a str,
            parent: Option<&'a str>,
            object: Option<&'a Object>,
        }
        let package = self.package;
        let collections = package.collections.iter().map(|c| Thing {
            id: &c.id,
            kind: LinkedKind::Collection,
            name: &c.name,
            parent: c.parent.as_deref(),
            object: None,
        });
        let objects = package.objects.iter().map(|o| Thing {
            id: &o.id,
            kind: LinkedKind::Object,
            name: &o.name,
            parent: o.parent.as_deref().or(o.collections.first().map(String::as_str)),
            object: Some(o),
        });
        let things: Vec<Thing<'_>> = collections.chain(objects).collect();

        let mut new = Vec::new();
        let mut counts: HashMap<Option<EntityId>, usize> = HashMap::new();
        let mut changes = Vec::new();
        let mut moves = Vec::new();
        for thing in &things {
            let Some(decision) = decisions.get(thing.id) else { continue };
            // New entities are not in the scene yet, but can be parents already.
            let parent = thing.parent.and_then(|p| self.link.items.get(p)?.entity);
            let parent =
                parent.filter(|p| self.scene().contains(*p) || p.0 >= self.scene().next_id().0);
            if thing.parent.is_some() && parent.is_none() {
                let text = format!("{} is at the top, since its parent is not here", thing.name);
                self.report.warnings.push(text);
            }
            let parent = parent.or(self.root());
            let name = clean_name(thing.name);
            let item = self.link.items.get(thing.id);
            let Some(id) = item.and_then(|i| i.entity).filter(|_| !decision.is_new) else {
                let id = self.new_entity();
                let count = counts.entry(parent).or_insert_with(|| match parent {
                    Some(p) => self.bus.scene().children(p).map_or(0, |c| c.len()),
                    None => self.bus.scene().roots().len(),
                });
                let mut entity = EntityDesc::empty(name);
                if let Some(o) = thing.object {
                    entity.transform = unit(o.transform);
                    entity.visible = o.visible;
                    (entity.light, entity.camera, entity.body) = (o.light, o.camera, o.body);
                }
                new.push(spawn(id, parent, *count, entity));
                *count += 1;
                let item = self.link.items.entry(thing.id.to_owned());
                item.or_insert_with(|| LinkedItem::new(thing.kind)).entity = Some(id);
                self.report.added += 1;
                continue;
            };
            let before = changes.len() + moves.len();
            let outer = self.outer(thing.id).unwrap_or(id);
            if decision.takes("name") {
                changes.push(EngineCommand::Rename { id, name });
            }
            if decision.takes("parent") && self.scene().parent(outer) != parent {
                moves.push((outer, parent));
            }
            if let Some(o) = thing.object {
                if decision.takes("transform") {
                    // The bone of a moving one rests at the place, and comes with its clips.
                    let is_held = outer != id;
                    let transform = if is_held { Transform::IDENTITY } else { unit(o.transform) };
                    for id in [id, outer].into_iter().take(1 + usize::from(is_held)) {
                        changes.push(EngineCommand::SetTransform { id, transform });
                    }
                }
                if decision.takes("visible") {
                    changes.push(EngineCommand::SetVisible { id, visible: o.visible });
                }
                if decision.takes("light") {
                    changes.push(EngineCommand::SetLight { id, light: o.light });
                }
                if decision.takes("camera") {
                    changes.push(EngineCommand::SetCamera { id, camera: o.camera });
                }
                if decision.takes(BODY) {
                    changes.push(EngineCommand::SetBody { id, body: o.body });
                }
            }
            let is_changed = changes.len() + moves.len() > before
                || ["parent", "mesh", "materials"].iter().any(|f| decision.takes(f));
            self.report.changed += usize::from(is_changed);
        }
        let mut commands = Vec::new();
        commands.extend(new);
        let away = |(id, parent): (EntityId, Option<EntityId>)| EngineCommand::Reparent {
            id,
            parent,
            index: None,
            keep_world_transform: false,
        };
        // Two things may change places, so all let go first.
        if moves.len() > 1 {
            commands.extend(moves.iter().map(|(id, _)| away((*id, None))));
        }
        commands.extend(moves.into_iter().map(away));
        commands.extend(changes);
        for thing in &things {
            let (Some(o), Some(decision)) = (thing.object, decisions.get(thing.id)) else {
                continue;
            };
            if let Some(item) = self.link.items.get_mut(thing.id) {
                if decision.is_new || decision.takes("parent") || !item.collections.is_empty() {
                    item.collections.clone_from(&o.collections);
                }
                if decision.is_new || decision.takes("materials") {
                    item.materials.clone_from(&o.materials);
                }
                // The names may have changed, whoever moves it.
                let muted = item.driven.as_ref().is_some_and(|d| d.muted);
                let keeps = item.driven.is_some() && !decision.is_new && !decision.takes(DRIVEN);
                item.driven = o.driven.clone().map(|d| match keeps {
                    true => Driven { muted, ..d },
                    false => d,
                });
                if item.driven.is_none() {
                    item.agreed.remove(DRIVEN);
                }
            }
        }
        self.run("objects", commands)
    }

    /// Joints, soft bodies, characters, sounds and scripts. Joints need both of their objects.
    fn gameplay(&mut self, decisions: &BTreeMap<String, Decision>) -> Result<(), Error> {
        let package = self.package;
        let objects = package.objects.iter().filter_map(|o| {
            let decision = decisions.get(&o.id)?;
            let fields = gameplay::FIELDS.into_iter().filter(|f| decision.takes(f));
            Some((o, self.target(&o.id)?, fields.collect()))
        });
        let mut taken = gameplay::Taken {
            scene: self.scene(),
            package,
            objects: objects.collect(),
            entity: &|id| self.target(id),
            next_asset: self.next_asset,
            warnings: Vec::new(),
        };
        let commands = taken.commands();
        let (next_asset, warnings) = (taken.next_asset, taken.warnings);
        self.next_asset = next_asset;
        self.report.warnings.extend(warnings);
        self.run("gameplay", commands)
    }

    // Meshes, bones and clips.

    fn shapes(&mut self, decisions: &BTreeMap<String, Decision>) -> Result<(), Error> {
        let package = self.package;
        let mut commands = Vec::new();
        // First make room for the parts of each mesh.
        let mut skinned: BTreeMap<&str, Vec<&Object>> = BTreeMap::new();
        for o in &package.objects {
            let Some(decision) = decisions.get(&o.id) else { continue };
            let Some(item) = self.link.items.get(&o.id) else { continue };
            let Some(entity) = item.entity else { continue };
            let is_shown = |p: &LinkedPart| self.bus.scene().contains(p.entity);
            let old: Vec<LinkedPart> = item.parts.iter().copied().filter(is_shown).collect();
            let mut parts = old.clone();
            if decision.takes("mesh") {
                let slots: Vec<u32> = self
                    .theirs
                    .parts
                    .get(&o.id)
                    .map(|p| p.iter().map(|p| p.slot).collect())
                    .unwrap_or_default();
                parts = self.make_parts(entity, &o.name, &old, &slots, &mut commands);
                if let Some(rig) = o.rig.as_deref().filter(|_| !parts.is_empty()) {
                    skinned.entry(rig).or_default().push(o);
                } else {
                    let own = self.theirs.parts.get(&o.id).into_iter().flatten();
                    for (part, own) in parts.iter().zip(own) {
                        let mut doc = own.mesh.clone();
                        doc.ties = None;
                        let mesh = Arc::new(BMesh::try_from(&doc).map_err(Error::Damaged)?);
                        let id = part.entity;
                        if self.scene().skin(id).is_some() {
                            commands.push(EngineCommand::SetSkin { id, skin: None });
                        }
                        let mesh = Some(MeshSource::Custom(mesh));
                        commands.push(EngineCommand::SetMesh { id, mesh });
                    }
                }
            }
            // New parts need their material even if those of the others are in conflict.
            for part in &parts {
                if !decision.takes("materials") && old.contains(part) {
                    continue;
                }
                let material = o.materials.get(part.slot as usize).filter(|m| !m.is_empty());
                let graph = material.and_then(|m| self.link.items.get(m)?.asset).map(GraphId);
                if self.scene().material_graph(part.entity) != graph {
                    commands.push(EngineCommand::AssignGraph { id: part.entity, graph });
                }
            }
            if let Some(item) = self.link.items.get_mut(&o.id) {
                item.parts = parts;
            }
        }
        self.run("meshes", commands)?;

        let own = package.rigs.iter().filter(|r| {
            decisions.get(&r.id).is_some_and(|d| !d.take.is_empty() || !d.gone.is_empty())
        });
        let mut rigs: BTreeSet<&str> = own.map(|r| r.id.as_str()).collect();
        rigs.extend(skinned.keys());
        for id in rigs {
            let objects = skinned.remove(id).unwrap_or_default();
            self.rig(id, decisions.get(id), &objects)?;
        }
        self.hang(decisions)
    }

    /// Decides which entity shows which material of a mesh.
    fn make_parts(
        &mut self,
        entity: EntityId,
        name: &str,
        old: &[LinkedPart],
        slots: &[u32],
        commands: &mut Vec<EngineCommand>,
    ) -> Vec<LinkedPart> {
        let clear = |id: EntityId, scene: &Scene, commands: &mut Vec<EngineCommand>| {
            if scene.skin(id).is_some() {
                commands.push(EngineCommand::SetSkin { id, skin: None });
            }
            if scene.has_mesh(id) {
                commands.push(EngineCommand::SetMesh { id, mesh: None });
            }
        };
        let mut parts = Vec::new();
        let mut new = Vec::new();
        let is_single = slots.len() == 1;
        let children = self.scene().children(entity).map_or(0, |c| c.len());
        for (i, &slot) in slots.iter().enumerate() {
            let known = old.iter().find(|p| p.slot == slot).map(|p| p.entity);
            let own = if is_single {
                entity
            } else if let Some(known) = known.filter(|k| *k != entity) {
                known
            } else {
                let id = self.new_entity();
                let desc = EntityDesc::empty(clean_name(&format!("{name} part {}", i + 1)));
                new.push(spawn(id, Some(entity), children + new.len(), desc));
                id
            };
            parts.push(LinkedPart { slot, entity: own });
        }
        for part in old.iter().filter(|p| parts.iter().all(|n| n.entity != p.entity)) {
            clear(part.entity, self.bus.scene(), commands);
            if part.entity != entity
                && self.is_free(part.entity)
                && !self.has_own_parts(part.entity, None)
            {
                commands.push(EngineCommand::Delete { id: part.entity });
            }
        }
        // New ones come after those that go, so they have to be counted again.
        let gone = commands.iter().filter(|c| match c {
            EngineCommand::Delete { id } => self.scene().parent(*id) == Some(entity),
            _ => false,
        });
        let gone = gone.count();
        for command in &mut new {
            if let EngineCommand::Spawn { index: Some(index), .. } = command {
                *index -= gone;
            }
        }
        commands.extend(new);
        parts
    }

    /// Whether an entity has a light, camera or part of the game that the other program does not
    /// have.
    fn has_own_parts(&self, id: EntityId, item: Option<&LinkedItem>) -> bool {
        let Some(e) = self.scene().describe(id) else { return false };
        let is_shared = |field: &str| {
            let item = item.filter(|i| i.entity == Some(id));
            item.and_then(|i| i.agreed.get(field)).is_some_and(|a| !a.theirs.is_empty())
        };
        e.light.is_some() && !is_shared("light")
            || e.camera.is_some() && !is_shared("camera")
            || e.body.is_some() && !is_shared(BODY)
            || gameplay::has(&e).any(|field| !is_shared(field))
    }

    /// Whether nothing but the other program's content would be lost with an entity, apart from
    /// what [`Self::has_own_parts`] looks for.
    fn is_free(&self, id: EntityId) -> bool {
        let Some(e) = self.scene().describe(id) else { return false };
        let has_children = self.scene().children(id).is_some_and(|c| !c.is_empty());
        !(has_children
            || e.blend_tree.is_some()
            || e.ik.is_some()
            || e.splats.is_some()
            || e.usd.is_some())
    }

    /// Brings one rig up to date, with the meshes that came along.
    fn rig(
        &mut self,
        id: &str,
        decision: Option<&Decision>,
        objects: &[&Object],
    ) -> Result<(), Error> {
        let sent = self.package.rigs.iter().find(|r| r.id == id);
        // The one that the clips move themselves, if it is a light or camera.
        let lamp = sent.and_then(|s| {
            let is_lamp =
                |o: &&Object| o.id == s.object && (o.light.is_some() || o.camera.is_some());
            self.package.objects.iter().find(is_lamp)
        });
        let known = self.link.items.get(id).and_then(|i| i.asset).map(RigId);
        let known = known.filter(|r| self.scene().rig(*r).is_some());
        let old = known.and_then(|r| self.scene().rig(r)).map(|r| r.rig.clone());
        let old = old.unwrap_or_default();
        let is_new = known.is_none();
        let takes = |field: &str| is_new || decision.is_some_and(|d| d.takes(field));

        let mut rig = Rig { morphs: old.morphs.clone(), ..Rig::default() };
        match sent.filter(|_| takes("bones")) {
            Some(sent) => rig.bones.extend(sent.bones.iter().map(|b| {
                let t = unit(b.rest);
                let (translation, rotation, scale) = (t.translation, t.rotation, t.scale);
                let rest = BonePose { translation, rotation, scale };
                Bone { name: b.name.clone(), parent: b.parent, rest }
            })),
            None => rig.bones.clone_from(&old.bones),
        }
        let needs_still = rig.bones.is_empty()
            || old.bone_named(STILL).is_some()
            || objects.iter().any(|o| {
                let joints = o.mesh.as_ref().map(|m| &m.joints);
                joints.is_some_and(|j| j.is_empty() || j.iter().any(String::is_empty))
            });
        if needs_still && rig.bone_named(STILL).is_none() {
            rig.bones.push(Bone { name: STILL.into(), parent: None, rest: BonePose::IDENTITY });
        }
        let number = number_map(&rig.bones);
        // Where the bones of the old rig are now.
        let moved: Vec<Option<u16>> =
            old.bones.iter().map(|b| number.get(b.name.as_str()).copied()).collect();

        let mut names: Vec<Morph> = std::mem::take(&mut rig.morphs);
        let mut morph = |name: &str, rest: Option<f32>| -> u16 {
            let i = names.iter().position(|m| m.name == name).unwrap_or_else(|| {
                names.push(Morph { name: name.to_owned(), rest: 0.0 });
                names.len() - 1
            });
            if let Some(rest) = rest.filter(|r| r.is_finite()) {
                names[i].rest = rest;
            }
            i as u16
        };

        // Meshes hang on the new places of the bones just as they did on the old ones.
        let before = old.rest_places();
        let after = rig.rest_places();
        for skin in &old.skins {
            let mut skin = skin.clone();
            for (bone, bind) in skin.bones.iter_mut().zip(&mut skin.binds) {
                let new = moved[usize::from(*bone)].unwrap_or(0);
                *bind = after[usize::from(new)].inverse() * (before[usize::from(*bone)] * *bind);
                *bone = new;
            }
            rig.skins.push(skin);
        }
        let mut meshes = Vec::new();
        for o in objects {
            let (Some(shape), Some(parts)) = (&o.mesh, self.theirs.parts.get(&o.id)) else {
                continue;
            };
            let place = shape.to_rig.map_or(Affine3A::IDENTITY, |m| Affine3A::from_cols_array(&m));
            let to_mesh = place.inverse();
            if !(place.is_finite() && to_mesh.is_finite()) {
                let text = format!("{} has no size, so its bones do not move it", o.name);
                self.report.warnings.push(text);
                continue;
            }
            let mut bones = Vec::new();
            for name in &shape.joints {
                let name = if name.is_empty() { STILL } else { name };
                let bone = number.get(name).copied();
                if bone.is_none() {
                    let text = format!("{}: the bone {name} is missing", o.name);
                    self.report.warnings.push(text);
                }
                bones.push(bone.unwrap_or(0));
            }
            if bones.is_empty() {
                bones.push(number.get(STILL).copied().unwrap_or(0));
            }
            let binds: Vec<Affine3A> =
                bones.iter().map(|&b| after[usize::from(b)].inverse() * place).collect();
            let morphs: Vec<u16> =
                shape.shapes.iter().map(|s| morph(&s.name, Some(s.rest))).collect();
            let targets = self.link.items.get(&o.id).map(|i| i.parts.clone()).unwrap_or_default();
            for (part, target) in parts.iter().zip(targets) {
                let mut doc = part.mesh.clone();
                let ties = doc.ties.get_or_insert_default();
                ties.shapes.iter_mut().for_each(|s| s.morph = morphs[usize::from(s.morph)]);
                let mesh = BMesh::try_from(&doc).map_err(Error::Damaged)?;
                let ties: Ties = mesh.ties().unwrap_or_default();
                let skin = Skin {
                    name: clean_name(&o.name),
                    bones: bones.clone(),
                    binds: binds.clone(),
                    to_mesh,
                    ties,
                };
                let entity = target.entity;
                let own = self.scene().skin(entity).filter(|s| Some(s.rig) == known);
                let place = match own {
                    Some(own) => {
                        rig.skins[own.skin as usize] = skin;
                        own.skin
                    }
                    None => {
                        rig.skins.push(skin);
                        rig.skins.len() as u32 - 1
                    }
                };
                meshes.push((entity, mesh, place));
            }
        }

        // Clips keep their numbers unless one before them goes.
        let users = known.map(|r| self.users(r)).unwrap_or_default();
        let mut clip_moved: Vec<Option<u32>> = Vec::new();
        let sent_clip = |name: &str| sent.and_then(|s| s.clips.iter().find(|c| c.name == name));
        for clip in &old.clips {
            let field = format!("{CLIP}{}", clip.name);
            let old_number = clip_moved.len() as u32;
            let is_gone = decision.is_some_and(|d| d.gone.contains(&field));
            let is_blended =
                users.iter().any(|u| u.tree.as_ref().is_some_and(|t| plays(&t.root, old_number)));
            if is_gone && !is_blended {
                clip_moved.push(None);
                continue;
            }
            if is_gone {
                let text =
                    format!("the clip {} was deleted there, but a blend tree plays it", clip.name);
                self.report.warnings.push(text);
            }
            clip_moved.push(Some(rig.clips.len() as u32));
            rig.clips.push(match sent_clip(&clip.name).filter(|_| takes(&field)) {
                Some(new) => {
                    let new = clip_from(new, &number_of(&number), &mut morph);
                    // Actions of armatures cannot change the lights and cameras on their bones.
                    let kept = clip
                        .channels()
                        .iter()
                        .filter(|c| lamp.is_none() && c.property.is_setting());
                    let kept = kept.filter_map(|c| {
                        Some(Channel { bone: moved[usize::from(c.bone)]?, ..c.clone() })
                    });
                    Clip::new(
                        clip.name.clone(),
                        new.channels().iter().cloned().chain(kept).collect(),
                    )
                }
                None => {
                    let channels = clip.channels().iter().filter_map(|c| {
                        let is_shape = c.property == aether_asset::rig::Property::Weight;
                        let bone = if is_shape { c.bone } else { moved[usize::from(c.bone)]? };
                        Some(Channel { bone, ..c.clone() })
                    });
                    Clip::new(clip.name.clone(), channels.collect())
                }
            });
        }
        for new in sent.into_iter().flat_map(|s| &s.clips) {
            let is_known = old.clips.iter().any(|c| c.name == new.name);
            if !is_known && takes(&format!("{CLIP}{}", new.name)) {
                let clip = clip_from(new, &number_of(&number), &mut morph);
                rig.clips.push(clip);
            }
        }
        rig.morphs = names;
        rig.validate().map_err(Error::damaged)?;

        let mut commands = Vec::new();
        let is_moved = moved.iter().enumerate().any(|(i, to)| *to != Some(i as u16))
            || clip_moved.iter().enumerate().any(|(i, to)| *to != Some(i as u32));
        let active = sent.and_then(|s| s.active.as_ref()).and_then(|a| rig.clip_named(a));
        let rig = Arc::new(rig);
        let rig_id = if let Some(rig_id) = known {
            let users = if is_moved { users } else { Vec::new() };
            for user in &users {
                commands.extend(user.let_go());
            }
            if *rig != *old {
                let is_edited = rig.clips != old.clips;
                self.report.changed += usize::from(is_edited);
                commands.push(EngineCommand::SetRig { id: rig_id, rig });
            }
            for user in users {
                user.take_back(rig_id, &moved, &clip_moved, &mut commands);
            }
            // A light whose action has another name now goes on with that one.
            let holder = lamp.and_then(|o| self.outer(&o.id));
            let animator = holder.and_then(|h| Some((h, self.scene().animator(h)?)));
            if let Some((id, animator)) = animator.filter(|(_, a)| a.rig == rig_id) {
                let is_lost = animator
                    .clip
                    .is_some_and(|c| clip_moved.get(c as usize).is_none_or(|to| to.is_none()));
                if is_lost && active.is_some() {
                    let animator = Some(Animator { clip: active, ..animator });
                    commands.push(EngineCommand::SetAnimator { id, animator });
                }
            }
            rig_id
        } else {
            let rig_id = RigId(self.new_asset());
            let owner = sent.and_then(|s| self.target(&s.object));
            let name = owner.and_then(|o| Some(self.scene().name(o)?.to_string()));
            let name = clean_name(name.as_deref().unwrap_or("Bones"));
            commands.push(EngineCommand::AddRig { id: Some(rig_id), name, rig });
            let owner = match (lamp, owner) {
                (Some(lamp), Some(owner)) => Some(self.hold(lamp, owner, rig_id, &mut commands)),
                _ => owner,
            };
            if let Some(owner) = owner {
                let animator = Animator { clip: active, ..Animator::new(rig_id) };
                commands.push(EngineCommand::SetAnimator { id: owner, animator: Some(animator) });
            }
            let item = self.link.items.entry(id.to_owned());
            item.or_insert_with(|| LinkedItem::new(LinkedKind::Rig)).asset = Some(rig_id.0);
            rig_id
        };
        for (id, mesh, skin) in meshes {
            let mesh = Some(MeshSource::Custom(Arc::new(mesh)));
            commands.push(EngineCommand::SetMesh { id, mesh });
            let skin = Some(Skinned { rig: rig_id, skin });
            if self.scene().skin(id) != skin {
                commands.push(EngineCommand::SetSkin { id, skin });
            }
        }
        self.run("bones", commands)
    }

    /// Puts a light or camera that began to move on the bone of a new entity, which takes its
    /// place. Returns the entity that has to play the clips.
    fn hold(
        &mut self,
        object: &Object,
        lamp: EntityId,
        rig: RigId,
        commands: &mut Vec<EngineCommand>,
    ) -> EntityId {
        let holder = self.new_entity();
        let name = clean_name(&format!("{} movement", object.name));
        commands.extend(aether_core::hold(self.scene(), lamp, holder, rig, name));
        if let Some(item) = self.link.items.get_mut(&object.id) {
            item.holder = Some(holder);
        }
        holder
    }

    /// Takes lights and cameras that no longer move from what held them.
    fn release(&mut self, present: &HashSet<&str>) -> Result<(), Error> {
        for o in &self.package.objects {
            let id = format!("{}/rig", o.id);
            let (Some(holder), Some(lamp)) = (self.outer(&o.id), self.target(&o.id)) else {
                continue;
            };
            if holder == lamp || present.contains(id.as_str()) {
                continue;
            }
            let rig = self.link.items.get(&id);
            // Movement that was made here, and has not been sent yet.
            if rig.is_some_and(|rig| rig.agreed.is_empty()) {
                continue;
            }
            if rig.is_some_and(|rig| self.is_edited(rig)) {
                let text = format!(
                    "{} no longer moves there, but still does here, since its clips were changed",
                    o.name
                );
                self.report.warnings.push(text);
                continue;
            }
            self.let_stand(o)?;
        }
        Ok(())
    }

    /// Takes a light or camera from what holds it, and puts it where the other program has it.
    fn let_stand(&mut self, o: &Object) -> Result<(), Error> {
        let mut commands = Vec::new();
        if let (Some(holder), Some(lamp)) = (self.outer(&o.id), self.target(&o.id))
            && holder != lamp
        {
            let id = format!("{}/rig", o.id);
            let scene = self.scene();
            let parent = scene.parent(holder);
            let index = Some(index_of(scene, holder));
            commands.push(EngineCommand::Reparent {
                id: lamp,
                parent,
                index,
                keep_world_transform: false,
            });
            let attachment = scene.attachment(holder);
            commands.push(EngineCommand::SetAttachment { id: lamp, attachment });
            let transform = unit(o.transform);
            commands.push(EngineCommand::SetTransform { id: lamp, transform });
            let others = scene.children(holder).is_some_and(|c| c.iter().any(|c| *c != lamp));
            if !others && self.is_free_alone(holder) && !self.has_own_parts(holder, None) {
                commands.push(EngineCommand::Delete { id: holder });
                commands.extend(self.unused_rig(&id, &[holder, lamp]));
            } else {
                commands.push(EngineCommand::SetAnimator { id: holder, animator: None });
            }
            if let Some(item) = self.link.items.get_mut(&o.id) {
                item.holder = None;
            }
            self.report.changed += 1;
        }
        self.run("still", commands)
    }

    /// Removes the rig of a light or camera if nothing but `gone` uses it.
    fn unused_rig(&self, id: &str, gone: &[EntityId]) -> Option<EngineCommand> {
        let rig = RigId(self.link.items.get(id)?.asset?);
        self.scene().rig(rig)?;
        let is_used = self.users(rig).iter().any(|u| !gone.contains(&u.id));
        (!is_used).then_some(EngineCommand::RemoveRig { id: rig })
    }

    /// Whether something was changed here since both sides agreed. Where it hangs may have
    /// changed because its parent went first.
    fn is_edited(&self, item: &LinkedItem) -> bool {
        let index = Index::new(&self.link);
        let ours = index.ours(self.scene(), item).unwrap_or_default();
        item.agreed.iter().any(|(f, a)| f != "parent" && ours.get(f).is_some_and(|o| *o != a.ours))
    }

    /// Everything that names bones or clips of a rig by their numbers.
    fn users(&self, rig: RigId) -> Vec<User> {
        let scene = self.scene();
        let records = scene.records();
        let animators: HashSet<EntityId> = records
            .iter()
            .filter(|r| r.entity.animator.is_some_and(|a| a.rig == rig))
            .map(|r| r.id)
            .collect();
        records
            .into_iter()
            .map(|r| User {
                id: r.id,
                animator: r.entity.animator.filter(|a| a.rig == rig),
                tree: r.entity.blend_tree.filter(|_| animators.contains(&r.id)),
                attachment: r.entity.attachment.filter(|a| a.rig == rig),
                ik: r.entity.ik.filter(|ik| animators.contains(&ik.animator)),
            })
            .filter(|u| {
                u.animator.is_some() || u.tree.is_some() || u.attachment.is_some() || u.ik.is_some()
            })
            .collect()
    }

    /// Hangs objects on bones, or takes them off.
    fn hang(&mut self, decisions: &BTreeMap<String, Decision>) -> Result<(), Error> {
        let mut commands = Vec::new();
        for o in &self.package.objects {
            if !decisions.get(&o.id).is_some_and(|d| d.takes("parent")) {
                continue;
            }
            let Some(id) = self.outer(&o.id) else { continue };
            let wanted = o.bone.as_ref().and_then(|bone| {
                let animator = self.scene().animator(self.target(o.parent.as_ref()?)?)?;
                let bone = self.scene().rig(animator.rig)?.rig.bone_named(bone)?;
                Some(Attachment { rig: animator.rig, bone })
            });
            if o.bone.is_some() && wanted.is_none() {
                let text = format!("{} does not hang on its bone, which is missing", o.name);
                self.report.warnings.push(text);
            }
            if self.scene().attachment(id) != wanted {
                commands.push(EngineCommand::SetAttachment { id, attachment: wanted });
            }
        }
        self.run("bones", commands)
    }

    // What is left.

    fn deletions(&mut self) -> Result<(), Error> {
        let dropped = std::mem::take(&mut self.dropped);
        for o in self.package.objects.iter().filter(|o| dropped.contains(&o.id)) {
            self.let_stand(o)?;
            self.link.items.remove(&format!("{}/rig", o.id));
        }
        let Some(present) = &self.package.present else { return Ok(()) };
        let present: HashSet<&str> = present.iter().map(String::as_str).collect();
        self.release(&present)?;
        let mut gone: Vec<(String, LinkedItem)> = Vec::new();
        // A material may go together with its object, which is no edit of the object.
        let before = self.link.clone();
        self.link.items.retain(|id, item| {
            // What was never confirmed may just not have arrived.
            let is_gone = !item.agreed.is_empty() && !present.contains(id.as_str());
            if is_gone {
                gone.push((id.clone(), item.clone()));
            }
            !is_gone
        });
        let shown: HashSet<EntityId> = gone.iter().flat_map(|(_, i)| own(i)).collect();
        // Children first, so that parents are free when it is their turn.
        let depth =
            |e: EntityId| std::iter::successors(Some(e), |e| self.bus.scene().parent(*e)).count();
        gone.sort_by_key(|(_, i)| std::cmp::Reverse(i.entity.map_or(0, depth)));
        let index = Index::new(&before);
        let mut kept: HashSet<EntityId> = HashSet::new();
        let mut commands = Vec::new();
        let mut report = std::mem::take(&mut self.report);
        for (id, item) in &gone {
            let Some(entity) = item.entity.filter(|e| self.scene().contains(*e)) else { continue };
            let ours = index.ours(self.scene(), item).unwrap_or_default();
            // Where it hangs may have changed because its parent went first.
            let is_edited = item
                .agreed
                .iter()
                .any(|(f, a)| f != "parent" && ours.get(f).is_some_and(|o| *o != a.ours));
            let rig = format!("{id}/rig");
            let holder = item.holder.filter(|h| self.scene().contains(*h));
            let clips = gone.iter().find(|(i, _)| holder.is_some() && *i == rig);
            let clips = clips.and_then(|(_, rig)| Some((rig, index.ours(self.scene(), rig)?)));
            let has_clips = clips.is_some_and(|(rig, ours)| {
                rig.agreed.iter().any(|(f, a)| ours.get(f).is_some_and(|o| *o != a.ours))
            });
            let is_edited = is_edited || has_clips;
            let children = [Some(entity), holder].into_iter().flatten();
            let children = children.filter_map(|e| self.scene().children(e));
            let children: Vec<EntityId> = children.flat_map(|c| c.to_vec()).collect();
            let has_others = children.iter().any(|c| !shown.contains(c) || kept.contains(c));
            let has_uses =
                own(item).any(|e| !self.is_free_alone(e) || self.has_own_parts(e, Some(item)));
            if is_edited || has_others || has_uses {
                let name = self.scene().name(entity).map(|n| n.to_string()).unwrap_or_default();
                let why = if is_edited {
                    "it was changed here"
                } else if has_uses {
                    "it takes part in the game"
                } else {
                    "it has children"
                };
                report.warnings.push(format!("{name} was deleted there, but stays, since {why}"));
                kept.insert(entity);
                continue;
            }
            commands.push(EngineCommand::Delete { id: holder.unwrap_or(entity) });
            if let Some(holder) = holder {
                let asset = before.items.get(&rig).and_then(|r| r.asset).map(RigId);
                let asset = asset.filter(|r| self.scene().rig(*r).is_some());
                let is_other = |u: &User| ![entity, holder].contains(&u.id);
                let asset = asset.filter(|r| !self.users(*r).iter().any(is_other));
                commands.extend(asset.map(|id| EngineCommand::RemoveRig { id }));
            }
            report.removed += 1;
        }
        self.report = report;
        self.run("deletions", commands)
    }

    fn is_free_alone(&self, id: EntityId) -> bool {
        let has_children = self.scene().children(id).is_some_and(|c| !c.is_empty());
        if !has_children {
            return self.is_free(id);
        }
        // Children are checked by themselves, so only its own uses count.
        let Some(e) = self.scene().describe(id) else { return true };
        !(e.blend_tree.is_some() || e.ik.is_some())
    }

    /// Writes down what both sides have now for everything that was taken over.
    fn remember(&mut self, decisions: &BTreeMap<String, Decision>) {
        let before = self.link.clone();
        let index = Index::new(&before);
        for (id, decision) in decisions {
            let Some(item) = self.link.items.get_mut(id) else { continue };
            for field in &decision.gone {
                item.agreed.remove(field);
            }
            if decision.take.is_empty() {
                continue;
            }
            let Some(ours) = index.ours(self.bus.scene(), item) else { continue };
            for field in &decision.take {
                let Some(theirs) = self.theirs.fields.get(id).and_then(|t| t.get(field)) else {
                    continue;
                };
                let ours = ours.get(field).cloned().unwrap_or_default();
                item.agreed.insert(field.clone(), Agreed { ours, theirs: theirs.clone() });
            }
        }
    }
}

/// The place of an entity among those with the same parent.
fn index_of(scene: &Scene, id: EntityId) -> usize {
    let is_it = |ids: &[EntityId]| ids.iter().position(|e| *e == id).unwrap_or(0);
    match scene.parent(id) {
        Some(parent) => scene.children(parent).map_or(0, |c| is_it(&c)),
        None => is_it(scene.roots()),
    }
}

/// The entities that only exist because of an item.
fn own(item: &LinkedItem) -> impl Iterator<Item = EntityId> + '_ {
    item.entity.into_iter().chain(item.holder).chain(item.parts.iter().map(|p| p.entity))
}

/// Names of all things in a package, by ID.
pub(super) fn names(package: &Package) -> HashMap<&str, &str> {
    let objects = package.objects.iter().map(|o| (o.id.as_str(), o.name.as_str()));
    let names: HashMap<&str, &str> = objects
        .chain(package.collections.iter().map(|c| (c.id.as_str(), c.name.as_str())))
        .chain(package.materials.iter().map(|m| (m.id.as_str(), m.name.as_str())))
        .collect();
    let rigs = package.rigs.iter();
    let rigs = rigs.filter_map(|r| Some((r.id.as_str(), *names.get(r.object.as_str())?)));
    let rigs: Vec<_> = rigs.collect();
    names.into_iter().chain(rigs).collect()
}

fn number_map(bones: &[Bone]) -> HashMap<String, u16> {
    // The first of several with the same name counts.
    bones.iter().enumerate().rev().map(|(i, b)| (b.name.clone(), i as u16)).collect()
}

fn number_of(map: &HashMap<String, u16>) -> impl Fn(&str) -> Option<u16> + '_ {
    |name| map.get(name).copied()
}

fn clip_from(
    clip: &ClipInfo,
    bone: &impl Fn(&str) -> Option<u16>,
    morph: &mut impl FnMut(&str, Option<f32>) -> u16,
) -> Clip {
    let channels = clip.channels.iter().filter_map(|c| {
        let bone = match c.property {
            Moved::Weight => morph(&c.target, None),
            _ => bone(joint_name(&c.target))?,
        };
        Some(Channel {
            bone,
            property: c.property.into(),
            interpolation: c.curve.into(),
            times: c.times.clone(),
            values: c.values.clone(),
        })
    });
    Clip::new(clip.name.clone(), channels.collect())
}

fn plays(node: &BlendNode, number: u32) -> bool {
    match node {
        BlendNode::Clip { clip, .. } => *clip == number,
        BlendNode::Line { points, .. } => points.iter().any(|p| plays(&p.node, number)),
        BlendNode::Plane { points, .. } => points.iter().any(|p| plays(&p.node, number)),
        BlendNode::Layer { base, over, .. } => plays(base, number) || plays(over, number),
    }
}

fn renumber(node: &mut BlendNode, bones: &[Option<u16>], clips: &[Option<u32>]) {
    match node {
        BlendNode::Clip { clip, .. } => {
            *clip = clips.get(*clip as usize).copied().flatten().unwrap_or(0);
        }
        BlendNode::Line { points, .. } => {
            points.iter_mut().for_each(|p| renumber(&mut p.node, bones, clips));
        }
        BlendNode::Plane { points, .. } => {
            points.iter_mut().for_each(|p| renumber(&mut p.node, bones, clips));
        }
        BlendNode::Layer { base, over, bone, .. } => {
            *bone = bone.and_then(|b| bones.get(usize::from(b)).copied().flatten());
            renumber(base, bones, clips);
            renumber(over, bones, clips);
        }
    }
}

/// An entity that names bones or clips by their numbers.
struct User {
    id: EntityId,
    animator: Option<Animator>,
    tree: Option<BlendTree>,
    attachment: Option<Attachment>,
    ik: Option<aether_core::Ik>,
}

impl User {
    /// Lets go of all numbers, so that the rig can change.
    fn let_go(&self) -> Vec<EngineCommand> {
        let id = self.id;
        let mut out = Vec::new();
        if self.ik.is_some() {
            out.push(EngineCommand::SetIk { id, ik: None });
        }
        if self.tree.is_some() {
            out.push(EngineCommand::SetBlendTree { id, blend_tree: None });
        }
        if let Some(a) = self.animator {
            let animator = Some(Animator { clip: None, root_motion: None, ..a });
            out.push(EngineCommand::SetAnimator { id, animator });
        }
        if self.attachment.is_some() {
            out.push(EngineCommand::SetAttachment { id, attachment: None });
        }
        out
    }

    /// Uses the new numbers.
    fn take_back(
        self,
        rig: RigId,
        bones: &[Option<u16>],
        clips: &[Option<u32>],
        out: &mut Vec<EngineCommand>,
    ) {
        let id = self.id;
        let bone = |b: u16| bones.get(usize::from(b)).copied().flatten();
        if let Some(a) = self.animator {
            let clip = a.clip.and_then(|c| clips.get(c as usize).copied().flatten());
            let animator = Some(Animator { clip, root_motion: a.root_motion.and_then(bone), ..a });
            out.push(EngineCommand::SetAnimator { id, animator });
        }
        if let Some(mut tree) = self.tree {
            renumber(&mut tree.root, bones, clips);
            out.push(EngineCommand::SetBlendTree { id, blend_tree: Some(tree) });
        }
        if let Some(bone) = self.attachment.and_then(|a| bone(a.bone)) {
            let attachment = Some(Attachment { rig, bone });
            out.push(EngineCommand::SetAttachment { id, attachment });
        }
        if let Some((ik, bone)) = self.ik.and_then(|ik| Some((ik, bone(ik.bone)?))) {
            out.push(EngineCommand::SetIk { id, ik: Some(aether_core::Ik { bone, ..ik }) });
        }
    }
}
