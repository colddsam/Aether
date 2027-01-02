//! The serializable command set. Every scene edit, whoever makes it, is one of these.

use std::sync::Arc;

use aether_asset::{GraphEdit, ImageFile, ImageId, MaterialGraph, Rig};
#[cfg(feature = "editing")]
use aether_dcc::rigging::{ClipEdit, NewBone, RigEdit, WeightEdit, new_rig};
#[cfg(feature = "editing")]
use aether_dcc::{DccOp, Shape};
use serde::{Deserialize, Serialize};

use crate::animation::*;
use crate::audio::*;
use crate::command_bus::CommandReport;
use crate::components::*;
use crate::document::{DocumentError, SceneDocument};
use crate::layers::*;
use crate::links::*;
use crate::logic_graph::LogicEdit;
use crate::materials::*;
use crate::physics::*;
use crate::render_settings::{RenderOptions, RenderTier};
#[cfg(feature = "editing")]
use crate::rigging::{self, EditWeights};
use crate::scene::*;
use crate::scripts::*;
use crate::splats::*;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[expect(clippy::large_enum_variant, reason = "commands are few, and spawning is a common one")]
pub enum EngineCommand {
    /// Create an entity. Omit `id` to have one assigned; omit `index` to append.
    Spawn {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<EntityId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<EntityId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        entity: EntityDesc,
    },
    /// Delete an entity and all its descendants.
    Delete {
        id: EntityId,
    },
    /// Recreate deleted entities, parents first. This is the inverse of `delete`.
    Restore {
        entities: Vec<EntityRecord>,
    },
    Rename {
        id: EntityId,
        name: String,
    },
    /// Move an entity in the hierarchy. A null or missing `parent` makes it a root.
    Reparent {
        id: EntityId,
        #[serde(default)]
        parent: Option<EntityId>,
        /// Position among the new siblings; omit to append.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        /// Adjust the local transform so the entity does not move in the world.
        #[serde(default)]
        keep_world_transform: bool,
    },
    /// Replace the local transform. Omitted fields reset to identity.
    SetTransform {
        id: EntityId,
        transform: Transform,
    },
    SetVisible {
        id: EntityId,
        visible: bool,
    },
    /// Set the mesh, or remove it with null.
    SetMesh {
        id: EntityId,
        mesh: Option<MeshSource>,
    },
    /// Create an entity with an editable mesh.
    #[cfg(feature = "editing")]
    CreateMesh(CreateMesh),
    /// Run a modeling operator on an entity's mesh. A built-in primitive becomes editable first.
    #[cfg(feature = "editing")]
    Dcc(DccCommand),
    /// Set the PBR material, or remove it with null. Omitted fields take default values.
    SetMaterial {
        id: EntityId,
        material: Option<Material>,
    },
    /// Create a material graph. Without `graph` it is a plain Principled BSDF.
    CreateGraph {
        /// Omit to have an ID assigned.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<GraphId>,
        name: String,
        #[serde(default)]
        graph: Arc<MaterialGraph>,
    },
    /// Delete a material graph that no entity uses.
    DeleteGraph {
        id: GraphId,
    },
    RenameGraph {
        id: GraphId,
        name: String,
    },
    /// Change a material graph. If any edit fails, none is applied.
    EditGraph {
        id: GraphId,
        edits: Vec<GraphEdit>,
    },
    /// Use a material graph for an entity, or go back to its plain material with null.
    AssignGraph {
        id: EntityId,
        graph: Option<GraphId>,
    },
    /// Add a PNG or JPEG image for use in material graphs.
    AddImage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<ImageId>,
        name: String,
        file: ImageFile,
    },
    /// Remove an image that no material graph uses.
    RemoveImage {
        id: ImageId,
    },
    /// Add a capture made of Gaussian splats.
    AddSplats {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<SplatId>,
        name: String,
        cloud: SplatCloud,
    },
    /// Remove a capture that no entity shows.
    RemoveSplats {
        id: SplatId,
    },
    /// Show a capture at an entity, or remove it with null.
    SetSplats {
        id: EntityId,
        splats: Option<SplatId>,
    },
    /// Keep an OpenUSD file with everything it refers to. Importing one does this.
    AddLayers {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<LayersId>,
        name: String,
        layers: Arc<Layers>,
    },
    /// Remove OpenUSD layers that no entity comes from.
    RemoveLayers {
        id: LayersId,
    },
    /// Say which prim of an OpenUSD file the entity comes from, or cut the tie with null.
    SetUsdPrim {
        id: EntityId,
        usd: Option<UsdPrim>,
    },
    /// Tie parts of the scene to a file that another program edits as well. Linking to Blender
    /// does this.
    AddLink {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<LinkId>,
        name: String,
        link: Arc<Link>,
    },
    /// Replace what is remembered about a link.
    SetLink {
        id: LinkId,
        link: Arc<Link>,
    },
    /// Decide which program moves an entity that constraints, drivers or parents move in the
    /// other one. With `aether`, the next exchange switches those off over there, and they can be
    /// given back later. Nothing is deleted.
    LeadMovement {
        id: EntityId,
        aether: bool,
    },
    /// Forget a link. Entities and assets stay.
    RemoveLink {
        id: LinkId,
    },
    /// Set the light, or remove it with null.
    SetLight {
        id: EntityId,
        light: Option<Light>,
    },
    /// Set the camera, or remove it with null.
    SetCamera {
        id: EntityId,
        camera: Option<Camera>,
    },
    /// Set the rigid body, or remove it with null.
    SetBody {
        id: EntityId,
        body: Option<Body>,
    },
    /// Tie the entity's body to another one, or remove the joint with null.
    SetJoint {
        id: EntityId,
        joint: Option<Joint>,
    },
    /// Make the entity's mesh bend like cloth or jelly, or stop it with null.
    SetSoftBody {
        id: EntityId,
        soft_body: Option<SoftBody>,
    },
    /// Make the entity a walking character, or remove that with null.
    SetCharacter {
        id: EntityId,
        character: Option<Character>,
    },
    /// Add a .wav or .ogg file for audio sources.
    AddSound {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<SoundId>,
        name: String,
        file: SoundFile,
    },
    /// Remove a sound that no audio source plays.
    RemoveSound {
        id: SoundId,
    },
    /// Set the audio source, or remove it with null.
    SetAudioSource {
        id: EntityId,
        audio_source: Option<AudioSource>,
    },
    /// Make the entity the ears of the scene, or stop that with null.
    SetAudioListener {
        id: EntityId,
        audio_listener: Option<AudioListener>,
    },
    /// Add a gameplay script, as Rhai source or as a graph.
    AddScript {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<ScriptId>,
        name: String,
        source: ScriptSource,
    },
    /// Remove a script that no entity runs.
    RemoveScript {
        id: ScriptId,
    },
    RenameScript {
        id: ScriptId,
        name: String,
    },
    /// Replace what a script does. While the scene plays, entities that run it switch over and
    /// keep their variables. Unlike other changes made while playing, this one stays.
    SetScriptSource {
        id: ScriptId,
        source: ScriptSource,
    },
    /// Change the nodes and links of a script made as a graph.
    EditScriptGraph {
        id: ScriptId,
        edits: Vec<LogicEdit>,
    },
    /// Choose the script that an entity runs, or none with null.
    SetScript {
        id: EntityId,
        script: Option<ScriptId>,
    },
    /// Add the bones, skins and clips of a model. Importing a .glb file does this.
    AddRig {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<RigId>,
        name: String,
        rig: Arc<Rig>,
    },
    /// Remove a rig that no entity uses.
    RemoveRig {
        id: RigId,
    },
    /// Play clips on the meshes of the entity and its descendants, or stop that with null.
    /// While the scene plays, another clip fades in.
    SetAnimator {
        id: EntityId,
        animator: Option<Animator>,
    },
    /// Let the entity's mesh follow the bones of a rig, or stop that with null.
    SetSkin {
        id: EntityId,
        skin: Option<Skinned>,
    },
    /// Hang the entity on a bone of an animator above it, or let go with null. Its transform is
    /// then relative to the bone.
    SetAttachment {
        id: EntityId,
        attachment: Option<Attachment>,
    },
    /// Choose how much of each shape the entity's animator shows, or let all rest with null.
    SetMorphs {
        id: EntityId,
        morphs: Option<Morphs>,
    },
    /// Mix clips of the entity's animator by parameters, or stop that with null. The tree plays
    /// while the animator has no clip.
    SetBlendTree {
        id: EntityId,
        blend_tree: Option<BlendTree>,
    },
    /// Pull a bone of an animator to the entity, or let go with null.
    SetIk {
        id: EntityId,
        ik: Option<Ik>,
    },
    /// Replace the bones, shapes, skins and clips of a rig. Everything that uses it has to fit.
    SetRig {
        id: RigId,
        rig: Arc<Rig>,
    },
    /// Copy clips of one rig to another whose bones have other names, places or directions. Both
    /// models should rest in about the same pose and look the same way.
    #[cfg(feature = "editing")]
    RetargetClips {
        from: RigId,
        to: RigId,
        /// Indices of the clips; empty for all.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        clips: Vec<u32>,
        /// Pairs of bone names, `[from, to]`, for bones whose names do not say that they belong
        /// together.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bones: Vec<[String; 2]>,
    },
    /// Make a rig from bones, without skins or clips. Follow it with `bind_skin`.
    #[cfg(feature = "editing")]
    CreateRig {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<RigId>,
        name: String,
        /// Parents come before their children.
        bones: Vec<NewBone>,
    },
    /// Add, remove, rename, move and rearrange bones. Meshes keep their shape while they rest,
    /// clips keep their movement, and everything that uses a bone follows it to its new number.
    #[cfg(feature = "editing")]
    EditRig {
        id: RigId,
        edits: Vec<RigEdit>,
    },
    /// Let a light or camera move: it hangs on the bone of a new entity from then on, which takes
    /// its place and plays a clip without keys. Set those with `edit_clips`. Nothing looks
    /// different at first.
    #[cfg(feature = "editing")]
    AnimateLamp {
        id: EntityId,
        /// Omit to have an ID assigned.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        holder: Option<EntityId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rig: Option<RigId>,
        /// Name of the clip. Defaults to that of the entity.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<String>,
    },
    /// Add, remove and rename clips of a rig, and set, move and remove their keys. Whatever plays
    /// a clip follows it to its new number.
    #[cfg(feature = "editing")]
    EditClips {
        id: RigId,
        edits: Vec<ClipEdit>,
    },
    /// Tie the entity's mesh to all bones of a rig where both are now, with automatic weights.
    /// This replaces its skin. The entity gets an animator with the rig unless one is above it.
    #[cfg(feature = "editing")]
    BindSkin {
        id: EntityId,
        rig: RigId,
    },
    /// Set or paint how much a bone moves the vertices of a mesh with a skin.
    #[cfg(feature = "editing")]
    EditWeights(EditWeights),
    /// Replace the sky, ambient light, exposure, fog, physics and audio settings.
    SetEnvironment {
        environment: Environment,
    },
    /// Choose what the renderer may ask of the graphics device, or null to pick the best match.
    /// Rendering settings are saved with the scene, so exported games start with them. They cannot
    /// be undone.
    SetRenderTier {
        tier: Option<RenderTier>,
    },
    /// Change how the viewport is rendered; omitted settings stay as they are. Anti-aliasing over
    /// time and the kind of global illumination are saved with the scene.
    SetRenderOptions {
        options: RenderOptions,
    },
    /// Run several commands as one undo step. If any fails, none is applied.
    Batch {
        label: String,
        commands: Vec<EngineCommand>,
    },
    /// Replace the whole scene. This clears the undo history.
    LoadScene {
        scene: SceneDocument,
    },
    /// Undo the latest step.
    Undo,
    /// Redo the latest undone step.
    Redo,
}

#[cfg(feature = "editing")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CreateMesh {
    /// Omit to have an ID assigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<EntityId>,
    /// Defaults to the name of the shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub shape: Shape,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub material: Material,
}

#[cfg(feature = "editing")]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DccCommand {
    pub id: EntityId,
    #[serde(rename = "edit")]
    pub op: DccOp,
}

/// Result of applying a command: its exact replay and its inverse.
pub(crate) struct Applied {
    pub forward: EngineCommand,
    pub inverse: EngineCommand,
}

const MAX_BATCH_DEPTH: usize = 16;

impl EngineCommand {
    /// Grows whenever commands or their settings are added; none is ever taken away. Aether 0.3.0
    /// had version 1. Version 2 added those that edit rigs, weights and clips, and
    /// [`crate::GiMode::Sdf`]. Version 3 added keys for shapes, `adapt_to_device`, and scenes of
    /// version 7. Version 4 added OpenUSD layers, and version 5 links to other programs. Version 6
    /// added spot and area lights, `far` and `ortho_height` of cameras, and clips that change lights
    /// and cameras. Version 7 added shadows of lights, keys for settings, `animate_lamp` and
    /// `lead_movement`. Version 8 added opacity, colours of meshes, further sets of UVs, and eight
    /// bones for each point.
    pub const VERSION: u32 = 8;

    pub fn spawn(entity: EntityDesc) -> Self {
        Self::Spawn { id: None, parent: None, index: None, entity }
    }

    /// A command that copies an entity and its descendants next to the original.
    pub fn duplicate(scene: &Scene, id: EntityId) -> Option<Self> {
        let mut entities = scene.subtree(id);
        let first_new = scene.next_id().0;
        let new_ids: std::collections::HashMap<EntityId, EntityId> =
            entities.iter().zip(first_new..).map(|(e, new)| (e.id, EntityId(new))).collect();
        for record in &mut entities {
            record.id = new_ids[&record.id];
            // The copied root keeps its original parent, which is not part of the copy.
            record.parent = record.parent.map(|p| new_ids.get(&p).copied().unwrap_or(p));
            // Joints inside the copy hold copies.
            if let Some(joint) = &mut record.entity.joint {
                joint.other = joint.other.map(|o| new_ids.get(&o).copied().unwrap_or(o));
            }
            if let Some(ik) = &mut record.entity.ik {
                ik.animator = new_ids.get(&ik.animator).copied().unwrap_or(ik.animator);
                ik.pole = ik.pole.map(|p| new_ids.get(&p).copied().unwrap_or(p));
            }
        }
        let root = entities.first_mut()?;
        root.index += 1;
        let label = format!("Duplicate {}", root.entity.name);
        if !root.entity.name.ends_with(" copy") {
            root.entity.name.push_str(" copy");
        }
        Some(Self::Batch { label, commands: vec![Self::Restore { entities }] })
    }

    /// Short text for the undo menu and activity log.
    pub fn label(&self) -> String {
        match self {
            Self::Spawn { entity, .. } => format!("Add {}", entity.name),
            Self::Delete { id } => format!("Delete {id}"),
            Self::Restore { entities } => match entities.first() {
                Some(e) => format!("Restore {}", e.entity.name),
                None => "Restore".to_owned(),
            },
            Self::Rename { name, .. } => format!("Rename to {name}"),
            Self::Reparent { id, .. } => format!("Reparent {id}"),
            Self::SetTransform { id, .. } => format!("Transform {id}"),
            Self::SetVisible { id, visible } => {
                format!("{} {id}", if *visible { "Show" } else { "Hide" })
            }
            Self::SetMesh { id, .. } => format!("Change mesh of {id}"),
            #[cfg(feature = "editing")]
            Self::CreateMesh(c) => format!("Add {}", c.name.as_deref().unwrap_or(c.shape.name())),
            #[cfg(feature = "editing")]
            Self::Dcc(c) => format!("{} {}", c.op.label(), c.id),
            Self::SetMaterial { id, .. } => format!("Change material of {id}"),
            Self::CreateGraph { name, .. } => format!("Add material {name}"),
            Self::DeleteGraph { id } => format!("Delete material graph {id}"),
            Self::RenameGraph { name, .. } => format!("Rename material to {name}"),
            Self::EditGraph { edits, .. } => match edits.as_slice() {
                [GraphEdit::AddNode { node, .. }] => format!("Add {} node", node.kind.name()),
                [GraphEdit::RemoveNode { .. }] => "Delete node".to_owned(),
                [GraphEdit::MoveNode { .. }] => "Move node".to_owned(),
                [GraphEdit::SetValue { input, .. }] => {
                    format!("Change {}", input.socket.replace('_', " "))
                }
                [GraphEdit::SetSurface { .. }] => "Change transparency".to_owned(),
                [GraphEdit::Connect { .. }] => "Connect nodes".to_owned(),
                [GraphEdit::Disconnect { .. }] => "Disconnect nodes".to_owned(),
                _ => "Edit material graph".to_owned(),
            },
            Self::AssignGraph { id, .. } => format!("Change material graph of {id}"),
            Self::AddImage { name, .. } => format!("Add image {name}"),
            Self::RemoveImage { id } => format!("Remove image {}", id.0),
            Self::AddSplats { name, .. } => format!("Add capture {name}"),
            Self::RemoveSplats { id } => format!("Remove capture {id}"),
            Self::SetSplats { id, .. } => format!("Change capture of {id}"),
            Self::AddLayers { name, .. } => format!("Add OpenUSD layers {name}"),
            Self::RemoveLayers { id } => format!("Remove OpenUSD layers {id}"),
            Self::AddLink { name, .. } => format!("Link {name}"),
            Self::SetLink { id, .. } => format!("Update link {id}"),
            Self::LeadMovement { aether: true, .. } => "Take over the movement".to_owned(),
            Self::LeadMovement { .. } => "Give the movement back".to_owned(),
            Self::RemoveLink { id } => format!("Remove link {id}"),
            Self::SetUsdPrim { id, .. } => format!("Change the OpenUSD prim of {id}"),
            Self::SetLight { id, .. } => format!("Change light of {id}"),
            Self::SetCamera { id, .. } => format!("Change camera of {id}"),
            Self::SetBody { id, .. } => format!("Change body of {id}"),
            Self::SetJoint { id, .. } => format!("Change joint of {id}"),
            Self::SetSoftBody { id, .. } => format!("Change soft body of {id}"),
            Self::SetCharacter { id, .. } => format!("Change character of {id}"),
            Self::AddSound { name, .. } => format!("Add sound {name}"),
            Self::RemoveSound { id } => format!("Remove sound {id}"),
            Self::SetAudioSource { id, .. } => format!("Change audio source of {id}"),
            Self::SetAudioListener { id, .. } => format!("Change audio listener of {id}"),
            Self::AddScript { name, .. } => format!("Add script {name}"),
            Self::RemoveScript { id } => format!("Remove script {id}"),
            Self::RenameScript { name, .. } => format!("Rename script to {name}"),
            Self::SetScriptSource { id, .. } => format!("Change script {id}"),
            Self::EditScriptGraph { edits, .. } => match edits.as_slice() {
                [LogicEdit::AddNode { node, .. }] => format!("Add {} node", node.kind.name()),
                [LogicEdit::RemoveNode { .. }] => "Remove node".to_owned(),
                [LogicEdit::MoveNode { .. }] => "Move node".to_owned(),
                [LogicEdit::Connect { .. }] => "Connect nodes".to_owned(),
                [LogicEdit::Disconnect { .. }] => "Disconnect nodes".to_owned(),
                _ => "Edit logic graph".to_owned(),
            },
            Self::SetScript { id, .. } => format!("Change script of {id}"),
            Self::AddRig { name, .. } => format!("Add rig {name}"),
            Self::RemoveRig { id } => format!("Remove rig {id}"),
            Self::SetAnimator { id, .. } => format!("Change animator of {id}"),
            Self::SetSkin { id, .. } => format!("Change skin of {id}"),
            Self::SetAttachment { id, .. } => format!("Change what {id} hangs on"),
            Self::SetMorphs { id, .. } => format!("Change shapes of {id}"),
            Self::SetBlendTree { id, .. } => format!("Change blend tree of {id}"),
            Self::SetIk { id, .. } => format!("Change what {id} pulls"),
            Self::SetRig { id, .. } => format!("Change rig {id}"),
            #[cfg(feature = "editing")]
            Self::RetargetClips { from, to, .. } => format!("Copy clips from rig {from} to {to}"),
            #[cfg(feature = "editing")]
            Self::CreateRig { name, .. } => format!("Add rig {name}"),
            #[cfg(feature = "editing")]
            Self::EditRig { edits, .. } => match edits.as_slice() {
                [RigEdit::AddBone(new)] => format!("Add bone {}", new.name),
                [RigEdit::RemoveBone { .. }] => "Remove bone".to_owned(),
                [RigEdit::RenameBone { name, .. }] => format!("Rename bone to {name}"),
                [RigEdit::SetParent { .. }] => "Change parent of bone".to_owned(),
                [RigEdit::SetRest { .. }] => "Move bone".to_owned(),
                _ => "Edit bones".to_owned(),
            },
            #[cfg(feature = "editing")]
            Self::AnimateLamp { .. } => "Let it move".to_owned(),
            #[cfg(feature = "editing")]
            Self::EditClips { edits, .. } => match edits.as_slice() {
                [ClipEdit::AddClip { name, .. }, ..] => format!("Add clip {name}"),
                [ClipEdit::RemoveClip { .. }] => "Remove clip".to_owned(),
                [ClipEdit::RenameClip { name, .. }] => format!("Rename clip to {name}"),
                [ClipEdit::SetKeys { time, .. }] => format!("Set keys at {time:.2} s"),
                [ClipEdit::RemoveKeys { time, .. }] => format!("Remove keys at {time:.2} s"),
                [ClipEdit::MoveKeys { to, .. }] => format!("Move keys to {to:.2} s"),
                _ => "Record keys".to_owned(),
            },
            #[cfg(feature = "editing")]
            Self::BindSkin { id, rig } => format!("Tie {id} to rig {rig}"),
            #[cfg(feature = "editing")]
            Self::EditWeights(EditWeights { change: WeightEdit::Paint(_), .. }) => {
                "Paint weights".to_owned()
            }
            #[cfg(feature = "editing")]
            Self::EditWeights(_) => "Set weights".to_owned(),
            Self::SetEnvironment { .. } => "Change environment".to_owned(),
            Self::SetRenderTier { tier: Some(tier) } => format!("Render with {}", tier.name()),
            Self::SetRenderTier { tier: None } => "Choose the render tier automatically".to_owned(),
            Self::SetRenderOptions { .. } => "Change rendering settings".to_owned(),
            Self::Batch { label, .. } => label.clone(),
            Self::LoadScene { scene } => format!("Load scene {}", scene.name),
            Self::Undo => "Undo".to_owned(),
            Self::Redo => "Redo".to_owned(),
        }
    }

    /// Approximate memory held by this command, for budgeting the undo history.
    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            Self::SetMesh { mesh: Some(mesh), .. } => mesh.heap_bytes(),
            Self::Spawn { entity, .. } => entity_bytes(entity),
            Self::Restore { entities } => entities.iter().map(|e| entity_bytes(&e.entity)).sum(),
            #[cfg(feature = "editing")]
            Self::Dcc(c) => c.op.heap_bytes(),
            #[cfg(feature = "editing")]
            Self::EditWeights(EditWeights { change: WeightEdit::Paint(stroke), .. }) => {
                size_of_val(stroke.points.as_slice())
            }
            // Recordings can be long.
            #[cfg(feature = "editing")]
            Self::EditClips { edits, .. } => {
                let keys = |e: &ClipEdit| match e {
                    ClipEdit::SetKeys { bones, shapes, settings, .. } => {
                        size_of_val(bones.as_slice())
                            + size_of_val(shapes.as_slice())
                            + settings
                                .iter()
                                .map(|s| size_of_val(s) + 4 * s.value.len())
                                .sum::<usize>()
                    }
                    _ => 0,
                };
                size_of_val(edits.as_slice()) + edits.iter().map(keys).sum::<usize>()
            }
            Self::AddImage { file, .. } => file.data().len(),
            Self::AddSplats { cloud, .. } => cloud.bytes(),
            Self::AddLayers { layers, .. } => layers.bytes(),
            Self::AddLink { link, .. } | Self::SetLink { link, .. } => link.heap_bytes(),
            Self::AddSound { file, .. } => file.data().len(),
            Self::AddRig { rig, .. } | Self::SetRig { rig, .. } => rig.heap_bytes(),
            Self::AddScript { source, .. } | Self::SetScriptSource { source, .. } => {
                source.heap_bytes()
            }
            Self::Batch { commands, .. } => commands.iter().map(Self::heap_bytes).sum(),
            _ => 0,
        }
    }

    /// True if a later command of the same gesture replaces this one: the bus takes it back
    /// before running the next, so dragging re-runs an operator with a new value.
    pub(crate) fn is_replaced_by(&self, next: &Self) -> bool {
        match (self, next) {
            #[cfg(feature = "editing")]
            (Self::Dcc(a), Self::Dcc(b)) => {
                a.id == b.id && std::mem::discriminant(&a.op) == std::mem::discriminant(&b.op)
            }
            #[cfg(feature = "editing")]
            (Self::EditRig { id: a, edits: old }, Self::EditRig { id: b, edits: new }) => {
                let moved = |edits: &[RigEdit]| match edits {
                    [RigEdit::SetRest { bone, .. }] => Some(*bone),
                    _ => None,
                };
                a == b && moved(old).is_some() && moved(old) == moved(new)
            }
            #[cfg(feature = "editing")]
            (Self::EditClips { id: a, edits: old }, Self::EditClips { id: b, edits: new }) => {
                a == b
                    && match (old.as_slice(), new.as_slice()) {
                        // A drag that turns more bones than it began with goes on, too.
                        (
                            [ClipEdit::SetKeys { clip: a, time: at, .. }],
                            [ClipEdit::SetKeys { clip: b, time: then, .. }],
                        ) => a == b && at == then,
                        (
                            [
                                ClipEdit::MoveKeys {
                                    clip: a,
                                    from: at,
                                    bones: ba,
                                    shapes: sa,
                                    settings: ta,
                                    ..
                                },
                            ],
                            [
                                ClipEdit::MoveKeys {
                                    clip: b,
                                    from: then,
                                    bones: bb,
                                    shapes: sb,
                                    settings: tb,
                                    ..
                                },
                            ],
                        ) => a == b && at == then && ba == bb && sa == sb && ta == tb,
                        _ => false,
                    }
            }
            #[cfg(feature = "editing")]
            (Self::EditWeights(a), Self::EditWeights(b)) => {
                let kind = |e: &EditWeights| std::mem::discriminant(&e.change);
                (a.id, a.bone, kind(a)) == (b.id, b.bone, kind(b))
            }
            _ => false,
        }
    }

    /// True if `next` overwrites exactly what `self` wrote, so a drag can merge the two.
    pub(crate) fn is_superseded_by(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::SetTransform { id: a, .. }, Self::SetTransform { id: b, .. })
            | (Self::SetMaterial { id: a, .. }, Self::SetMaterial { id: b, .. })
            | (Self::SetLight { id: a, .. }, Self::SetLight { id: b, .. })
            | (Self::SetCamera { id: a, .. }, Self::SetCamera { id: b, .. })
            | (Self::SetBody { id: a, .. }, Self::SetBody { id: b, .. })
            | (Self::SetJoint { id: a, .. }, Self::SetJoint { id: b, .. })
            | (Self::SetSoftBody { id: a, .. }, Self::SetSoftBody { id: b, .. })
            | (Self::SetCharacter { id: a, .. }, Self::SetCharacter { id: b, .. })
            | (Self::SetAudioSource { id: a, .. }, Self::SetAudioSource { id: b, .. })
            | (Self::SetAnimator { id: a, .. }, Self::SetAnimator { id: b, .. })
            | (Self::SetMorphs { id: a, .. }, Self::SetMorphs { id: b, .. })
            | (Self::SetBlendTree { id: a, .. }, Self::SetBlendTree { id: b, .. })
            | (Self::SetIk { id: a, .. }, Self::SetIk { id: b, .. })
            | (Self::SetAudioListener { id: a, .. }, Self::SetAudioListener { id: b, .. }) => {
                a == b
            }
            (Self::SetScriptSource { id: a, .. }, Self::SetScriptSource { id: b, .. }) => a == b,
            (
                Self::EditScriptGraph { id: a, edits: old },
                Self::EditScriptGraph { id: b, edits: new },
            ) => {
                a == b
                    && old.len() == new.len()
                    && old.iter().zip(new).all(|pair| match pair {
                        (
                            LogicEdit::SetValue { input: a, .. },
                            LogicEdit::SetValue { input: b, .. },
                        ) => a == b,
                        (LogicEdit::MoveNode { id: a, .. }, LogicEdit::MoveNode { id: b, .. })
                        | (LogicEdit::SetKind { id: a, .. }, LogicEdit::SetKind { id: b, .. }) => {
                            a == b
                        }
                        _ => false,
                    })
            }
            (Self::SetEnvironment { .. }, Self::SetEnvironment { .. }) => true,
            (Self::EditGraph { id: a, edits: old }, Self::EditGraph { id: b, edits: new }) => {
                a == b
                    && old.len() == new.len()
                    && old.iter().zip(new).all(|pair| match pair {
                        (
                            GraphEdit::SetValue { input: a, .. },
                            GraphEdit::SetValue { input: b, .. },
                        ) => a == b,
                        (GraphEdit::MoveNode { id: a, .. }, GraphEdit::MoveNode { id: b, .. })
                        | (GraphEdit::SetKind { id: a, .. }, GraphEdit::SetKind { id: b, .. }) => {
                            a == b
                        }
                        _ => false,
                    })
            }
            _ => false,
        }
    }

    /// Notes the IDs created by this (already applied) command.
    pub(crate) fn collect_created(&self, out: &mut CommandReport) {
        match self {
            Self::Spawn { id: Some(id), .. } => out.created.push(*id),
            #[cfg(feature = "editing")]
            Self::CreateMesh(CreateMesh { id: Some(id), .. }) => out.created.push(*id),
            Self::Restore { entities } => out.created.extend(entities.iter().map(|e| e.id)),
            Self::CreateGraph { id: Some(id), .. } => out.graphs.push(*id),
            Self::AddImage { id: Some(id), .. } => out.images.push(*id),
            Self::AddSplats { id: Some(id), .. } => out.splats.push(*id),
            Self::AddLayers { id: Some(id), .. } => out.layers.push(*id),
            Self::AddLink { id: Some(id), .. } => out.links.push(*id),
            Self::AddSound { id: Some(id), .. } => out.sounds.push(*id),
            Self::AddScript { id: Some(id), .. } => out.scripts.push(*id),
            Self::AddRig { id: Some(id), .. } => out.rigs.push(*id),
            #[cfg(feature = "editing")]
            Self::CreateRig { id: Some(id), .. } => out.rigs.push(*id),
            #[cfg(feature = "editing")]
            Self::AnimateLamp { holder, rig, .. } => {
                out.created.extend(*holder);
                out.rigs.extend(*rig);
            }
            Self::EditScriptGraph { edits, .. } => {
                out.nodes.extend(edits.iter().filter_map(|e| match e {
                    LogicEdit::AddNode { id, .. } => *id,
                    _ => None,
                }));
            }
            Self::EditGraph { edits, .. } => {
                out.nodes.extend(edits.iter().filter_map(|e| match e {
                    GraphEdit::AddNode { id, .. } => *id,
                    _ => None,
                }));
            }
            Self::Batch { commands, .. } => commands.iter().for_each(|c| c.collect_created(out)),
            _ => {}
        }
    }

    pub(crate) fn apply(self, scene: &mut Scene) -> Result<Applied, SceneError> {
        self.apply_nested(scene, 0)
    }

    fn apply_nested(self, scene: &mut Scene, depth: usize) -> Result<Applied, SceneError> {
        let inverse = match &self {
            Self::Spawn { id, parent, index, entity } => {
                let id = id.unwrap_or_else(|| scene.next_id());
                let index = match (index, parent) {
                    (Some(i), _) => *i,
                    (None, None) => scene.roots().len(),
                    (None, Some(p)) => scene.children(*p).ok_or(SceneError::NotFound(*p))?.len(),
                };
                let record = EntityRecord { id, parent: *parent, index, entity: entity.clone() };
                scene.insert(&record)?;
                // Resolve id and index so redo recreates the very same entity.
                return Ok(Applied {
                    forward: Self::Spawn {
                        id: Some(id),
                        parent: record.parent,
                        index: Some(index),
                        entity: record.entity,
                    },
                    inverse: Self::Delete { id },
                });
            }
            Self::Delete { id } => Self::Restore { entities: scene.remove(*id)? },
            Self::Restore { entities } => {
                let Some(first) = entities.first() else {
                    return Err(SceneError::InvalidValue("restore needs at least one entity"));
                };
                let mut inserted: Vec<EntityId> = Vec::with_capacity(entities.len());
                for record in entities {
                    // Everything must hang off the first entity, so deleting it is the inverse.
                    let result = if !inserted.is_empty()
                        && !record.parent.is_some_and(|p| inserted.contains(&p))
                    {
                        Err(SceneError::InvalidValue("restore must describe a single subtree"))
                    } else {
                        scene.insert(record)
                    };
                    if let Err(error) = result {
                        if !inserted.is_empty() {
                            scene.remove(first.id)?;
                        }
                        return Err(error);
                    }
                    inserted.push(record.id);
                }
                Self::Delete { id: first.id }
            }
            Self::Rename { id, name } => {
                Self::Rename { id: *id, name: scene.set_name(*id, name.clone())? }
            }
            Self::Reparent { id, parent, index, keep_world_transform } => {
                return reparent(scene, *id, *parent, *index, *keep_world_transform);
            }
            Self::SetTransform { id, transform } => {
                Self::SetTransform { id: *id, transform: scene.set_transform(*id, *transform)? }
            }
            Self::SetVisible { id, visible } => {
                Self::SetVisible { id: *id, visible: scene.set_visible(*id, *visible)? }
            }
            Self::SetMesh { id, mesh } => {
                Self::SetMesh { id: *id, mesh: scene.set_mesh(*id, mesh.clone())? }
            }
            #[cfg(feature = "editing")]
            Self::CreateMesh(c) => {
                let mesh = c.shape.build().map_err(SceneError::InvalidValue)?;
                let name = c.name.clone().unwrap_or_else(|| c.shape.name().to_owned());
                let entity = EntityDesc::custom_mesh(name, mesh, c.material).at(c.transform);
                let spawn = Self::Spawn { id: c.id, parent: c.parent, index: None, entity };
                let applied = spawn.apply_nested(scene, depth)?;
                // Remember the shape instead of its vertices.
                let Self::Delete { id } = applied.inverse else { return Ok(applied) };
                let forward = Self::CreateMesh(CreateMesh { id: Some(id), ..c.clone() });
                return Ok(Applied { forward, inverse: Self::Delete { id } });
            }
            #[cfg(feature = "editing")]
            Self::Dcc(DccCommand { id, op }) => apply_dcc(scene, *id, op)?,
            Self::SetMaterial { id, material } => {
                material.as_ref().map_or(Ok(()), validate_material)?;
                Self::SetMaterial { id: *id, material: scene.set_component(*id, *material)? }
            }
            Self::CreateGraph { id, name, graph } => {
                let id = scene.add_graph(*id, name, graph.clone(), None)?;
                let (name, graph) = (name.clone(), graph.clone());
                return Ok(Applied {
                    forward: Self::CreateGraph { id: Some(id), name, graph },
                    inverse: Self::DeleteGraph { id },
                });
            }
            Self::DeleteGraph { id } => {
                let GraphAsset { name, graph, .. } = scene.remove_graph(*id)?;
                Self::CreateGraph { id: Some(*id), name, graph }
            }
            Self::RenameGraph { id, name } => {
                Self::RenameGraph { id: *id, name: scene.rename_graph(*id, name.clone())? }
            }
            Self::EditGraph { id, edits } => {
                let (old, added) = scene.edit_graph(*id, edits)?;
                let mut edits = edits.clone();
                for (edit, added) in edits.iter_mut().zip(added) {
                    if let GraphEdit::AddNode { id, .. } = edit {
                        *id = added;
                    }
                }
                let restore = GraphEdit::Replace { graph: old.as_ref().clone() };
                return Ok(Applied {
                    forward: Self::EditGraph { id: *id, edits },
                    inverse: Self::EditGraph { id: *id, edits: vec![restore] },
                });
            }
            Self::AssignGraph { id, graph } => {
                graph.map_or(Ok(()), |g| scene.check_graph(g))?;
                Self::AssignGraph { id: *id, graph: scene.set_component(*id, *graph)? }
            }
            Self::AddImage { id, name, file } => {
                let image = ImageAsset { name: name.clone(), file: file.clone() };
                let id = scene.add_image(*id, image)?;
                let (name, file) = (name.clone(), file.clone());
                return Ok(Applied {
                    forward: Self::AddImage { id: Some(id), name, file },
                    inverse: Self::RemoveImage { id },
                });
            }
            Self::RemoveImage { id } => {
                let ImageAsset { name, file } = scene.remove_image(*id)?;
                Self::AddImage { id: Some(*id), name, file }
            }
            Self::AddSplats { id, name, cloud } => {
                let asset = SplatAsset { name: name.clone(), cloud: cloud.clone() };
                let id = scene.add_splats(*id, asset)?;
                let (name, cloud) = (name.clone(), cloud.clone());
                return Ok(Applied {
                    forward: Self::AddSplats { id: Some(id), name, cloud },
                    inverse: Self::RemoveSplats { id },
                });
            }
            Self::RemoveSplats { id } => {
                let SplatAsset { name, cloud } = scene.remove_splats(*id)?;
                Self::AddSplats { id: Some(*id), name, cloud }
            }
            Self::SetSplats { id, splats } => {
                splats.map_or(Ok(()), |s| scene.check_splats(s))?;
                Self::SetSplats { id: *id, splats: scene.set_component(*id, *splats)? }
            }
            Self::AddLayers { id, name, layers } => {
                let asset = LayersAsset { name: name.clone(), layers: layers.clone() };
                let id = scene.add_layers(*id, asset)?;
                let (name, layers) = (name.clone(), layers.clone());
                return Ok(Applied {
                    forward: Self::AddLayers { id: Some(id), name, layers },
                    inverse: Self::RemoveLayers { id },
                });
            }
            Self::RemoveLayers { id } => {
                let LayersAsset { name, layers } = scene.remove_layers(*id)?;
                Self::AddLayers { id: Some(*id), name, layers }
            }
            Self::AddLink { id, name, link } => {
                let asset = LinkAsset { name: name.clone(), link: link.clone() };
                let id = scene.add_link(*id, asset)?;
                return Ok(Applied {
                    forward: Self::AddLink { id: Some(id), name: name.clone(), link: link.clone() },
                    inverse: Self::RemoveLink { id },
                });
            }
            Self::SetLink { id, link } => {
                Self::SetLink { id: *id, link: scene.set_link(*id, link.clone())? }
            }
            Self::LeadMovement { id, aether } => {
                let (link, new) = lead(scene, *id, *aether)?;
                Self::SetLink { id: link, link: scene.set_link(link, new)? }
            }
            Self::RemoveLink { id } => {
                let LinkAsset { name, link } = scene.remove_link(*id)?;
                Self::AddLink { id: Some(*id), name, link }
            }
            Self::SetUsdPrim { id, usd } => {
                usd.as_ref().map_or(Ok(()), |u| scene.check_usd(u))?;
                Self::SetUsdPrim { id: *id, usd: scene.set_component(*id, usd.clone())? }
            }
            Self::SetLight { id, light } => {
                light.as_ref().map_or(Ok(()), validate_light)?;
                Self::SetLight { id: *id, light: scene.set_component(*id, *light)? }
            }
            Self::SetCamera { id, camera } => {
                camera.as_ref().map_or(Ok(()), validate_camera)?;
                Self::SetCamera { id: *id, camera: scene.set_component(*id, *camera)? }
            }
            Self::SetBody { id, body } => {
                body.as_ref().map_or(Ok(()), Body::validate)?;
                Self::SetBody { id: *id, body: scene.set_component(*id, *body)? }
            }
            Self::SetJoint { id, joint } => {
                joint.as_ref().map_or(Ok(()), Joint::validate)?;
                if joint.is_some_and(|j| j.other == Some(*id)) {
                    return Err(SceneError::InvalidValue("a joint needs two different bodies"));
                }
                Self::SetJoint { id: *id, joint: scene.set_component(*id, *joint)? }
            }
            Self::SetSoftBody { id, soft_body } => {
                soft_body.as_ref().map_or(Ok(()), SoftBody::validate)?;
                Self::SetSoftBody { id: *id, soft_body: scene.set_component(*id, *soft_body)? }
            }
            Self::SetCharacter { id, character } => {
                character.as_ref().map_or(Ok(()), Character::validate)?;
                Self::SetCharacter { id: *id, character: scene.set_component(*id, *character)? }
            }
            Self::AddSound { id, name, file } => {
                let sound = SoundAsset { name: name.clone(), file: file.clone() };
                let id = scene.add_sound(*id, sound)?;
                let (name, file) = (name.clone(), file.clone());
                return Ok(Applied {
                    forward: Self::AddSound { id: Some(id), name, file },
                    inverse: Self::RemoveSound { id },
                });
            }
            Self::RemoveSound { id } => {
                let SoundAsset { name, file } = scene.remove_sound(*id)?;
                Self::AddSound { id: Some(*id), name, file }
            }
            Self::SetAudioSource { id, audio_source } => {
                audio_source.as_ref().map_or(Ok(()), |s| s.validate(scene))?;
                let audio_source = scene.set_component(*id, *audio_source)?;
                Self::SetAudioSource { id: *id, audio_source }
            }
            Self::SetAudioListener { id, audio_listener } => {
                audio_listener.as_ref().map_or(Ok(()), AudioListener::validate)?;
                let audio_listener = scene.set_component(*id, *audio_listener)?;
                Self::SetAudioListener { id: *id, audio_listener }
            }
            Self::AddScript { id, name, source } => {
                let script = ScriptAsset { name: name.clone(), source: source.clone() };
                let id = scene.add_script(*id, script)?;
                let (name, source) = (name.clone(), source.clone());
                return Ok(Applied {
                    forward: Self::AddScript { id: Some(id), name, source },
                    inverse: Self::RemoveScript { id },
                });
            }
            Self::RemoveScript { id } => {
                let ScriptAsset { name, source } = scene.remove_script(*id)?;
                Self::AddScript { id: Some(*id), name, source }
            }
            Self::RenameScript { id, name } => {
                Self::RenameScript { id: *id, name: scene.rename_script(*id, name.clone())? }
            }
            Self::SetScriptSource { id, source } => {
                let source = scene.set_script_source(*id, source.clone())?;
                Self::SetScriptSource { id: *id, source }
            }
            Self::EditScriptGraph { id, edits } => {
                let (old, added) = scene.edit_script_graph(*id, edits)?;
                let mut edits = edits.clone();
                for (edit, added) in edits.iter_mut().zip(added) {
                    if let LogicEdit::AddNode { id, .. } = edit {
                        *id = added;
                    }
                }
                return Ok(Applied {
                    forward: Self::EditScriptGraph { id: *id, edits },
                    inverse: Self::SetScriptSource { id: *id, source: old },
                });
            }
            Self::SetScript { id, script } => {
                script.map_or(Ok(()), |s| scene.check_script(s))?;
                Self::SetScript { id: *id, script: scene.set_component(*id, *script)? }
            }
            Self::AddRig { id, name, rig } => {
                let asset = RigAsset { name: name.clone(), rig: rig.clone() };
                let id = scene.add_rig(*id, asset)?;
                let (name, rig) = (name.clone(), rig.clone());
                return Ok(Applied {
                    forward: Self::AddRig { id: Some(id), name, rig },
                    inverse: Self::RemoveRig { id },
                });
            }
            Self::RemoveRig { id } => {
                let RigAsset { name, rig } = scene.remove_rig(*id)?;
                Self::AddRig { id: Some(*id), name, rig }
            }
            Self::SetAnimator { id, animator } => {
                animator.map_or(Ok(()), |a| a.validate(scene))?;
                if let (Some(animator), Some(tree)) = (animator, scene.blend_tree(*id)) {
                    tree.check_rig(scene, animator)?;
                }
                Self::SetAnimator { id: *id, animator: scene.set_component(*id, *animator)? }
            }
            Self::SetSkin { id, skin } => {
                skin.map_or(Ok(()), |s| s.validate(scene))?;
                Self::SetSkin { id: *id, skin: scene.set_component(*id, *skin)? }
            }
            Self::SetAttachment { id, attachment } => {
                attachment.map_or(Ok(()), |a| a.validate(scene))?;
                let attachment = scene.set_component(*id, *attachment)?;
                Self::SetAttachment { id: *id, attachment }
            }
            Self::SetMorphs { id, morphs } => {
                morphs.as_ref().map_or(Ok(()), Morphs::validate)?;
                Self::SetMorphs { id: *id, morphs: scene.set_component(*id, morphs.clone())? }
            }
            Self::SetBlendTree { id, blend_tree } => {
                blend_tree.as_ref().map_or(Ok(()), BlendTree::validate)?;
                if let (Some(tree), Some(animator)) = (blend_tree, scene.animator(*id)) {
                    tree.check_rig(scene, &animator)?;
                }
                let blend_tree = scene.set_component(*id, blend_tree.clone())?;
                Self::SetBlendTree { id: *id, blend_tree }
            }
            Self::SetIk { id, ik } => {
                ik.as_ref().map_or(Ok(()), Ik::validate)?;
                if ik.is_some_and(|ik| ik.animator == *id || ik.pole == Some(*id)) {
                    return Err(SceneError::InvalidValue(
                        "a bone is pulled to another entity than its animator and pole",
                    ));
                }
                Self::SetIk { id: *id, ik: scene.set_component(*id, *ik)? }
            }
            Self::SetRig { id, rig } => {
                Self::SetRig { id: *id, rig: scene.set_rig(*id, rig.clone())? }
            }
            #[cfg(feature = "editing")]
            Self::RetargetClips { from, to, clips, bones } => {
                Self::SetRig { id: *to, rig: retarget(scene, [*from, *to], clips, bones)? }
            }
            #[cfg(feature = "editing")]
            Self::CreateRig { id, name, bones } => {
                let asset = RigAsset { name: name.clone(), rig: Arc::new(new_rig(bones)?) };
                let id = scene.add_rig(*id, asset)?;
                let (name, bones) = (name.clone(), bones.clone());
                return Ok(Applied {
                    forward: Self::CreateRig { id: Some(id), name, bones },
                    inverse: Self::RemoveRig { id },
                });
            }
            #[cfg(feature = "editing")]
            Self::EditRig { id, edits } => {
                let commands = rigging::edit_rig(scene, *id, edits)?;
                Self::Batch { label: self.label(), commands }.apply_batch(scene, depth)?.inverse
            }
            #[cfg(feature = "editing")]
            Self::AnimateLamp { id, holder, rig, clip } => {
                let holder = holder.unwrap_or_else(|| scene.next_id());
                let rig = rig.unwrap_or_else(|| RigId(scene.next_asset_id()));
                let commands = rigging::animate(scene, *id, holder, rig, clip.as_deref())?;
                let batch = Self::Batch { label: self.label(), commands };
                let inverse = batch.apply_batch(scene, depth)?.inverse;
                let (holder, rig) = (Some(holder), Some(rig));
                let forward = Self::AnimateLamp { id: *id, holder, rig, clip: clip.clone() };
                return Ok(Applied { forward, inverse });
            }
            #[cfg(feature = "editing")]
            Self::EditClips { id, edits } => {
                let commands = rigging::edit_clips(scene, *id, edits)?;
                Self::Batch { label: self.label(), commands }.apply_batch(scene, depth)?.inverse
            }
            #[cfg(feature = "editing")]
            Self::BindSkin { id, rig } => {
                let commands = rigging::bind(scene, *id, *rig)?;
                Self::Batch { label: self.label(), commands }.apply_batch(scene, depth)?.inverse
            }
            #[cfg(feature = "editing")]
            Self::EditWeights(edit) => {
                let op = rigging::weights(scene, edit)?;
                apply_dcc(scene, edit.id, &op)?
            }
            Self::SetEnvironment { environment } => {
                validate_environment(environment)?;
                Self::SetEnvironment {
                    environment: std::mem::replace(&mut scene.environment, *environment),
                }
            }
            Self::Batch { .. } => return self.apply_batch(scene, depth),
            Self::SetRenderTier { .. } | Self::SetRenderOptions { .. } => {
                return Err(SceneError::NotAllowed("rendering settings cannot be part of a batch"));
            }
            Self::LoadScene { .. } | Self::Undo | Self::Redo => {
                return Err(SceneError::NotAllowed(
                    "load_scene, undo and redo cannot be part of a batch",
                ));
            }
        };
        Ok(Applied { forward: self, inverse })
    }

    fn apply_batch(self, scene: &mut Scene, depth: usize) -> Result<Applied, SceneError> {
        let Self::Batch { label, commands } = self else {
            return Err(SceneError::NotAllowed("not a batch"));
        };
        if depth >= MAX_BATCH_DEPTH {
            return Err(SceneError::NotAllowed("batches are nested too deeply"));
        }
        let mut forward = Vec::with_capacity(commands.len());
        let mut inverse = Vec::with_capacity(commands.len());
        for command in commands {
            match command.apply_nested(scene, depth + 1) {
                Ok(applied) => {
                    forward.push(applied.forward);
                    inverse.push(applied.inverse);
                }
                Err(error) => {
                    for undo in inverse.into_iter().rev() {
                        undo.apply_nested(scene, depth + 1)?;
                    }
                    return Err(error);
                }
            }
        }
        inverse.reverse();
        Ok(Applied {
            forward: Self::Batch { label: label.clone(), commands: forward },
            inverse: Self::Batch { label, commands: inverse },
        })
    }
}

fn entity_bytes(entity: &EntityDesc) -> usize {
    entity.mesh.as_ref().map_or(0, MeshSource::heap_bytes)
}

#[cfg(feature = "editing")]
/// Runs a modeling operator and returns its inverse: an exact small edit where the topology
/// stays the same, and otherwise the previous mesh.
fn apply_dcc(scene: &mut Scene, id: EntityId, op: &DccOp) -> Result<EngineCommand, SceneError> {
    if !scene.contains(id) {
        return Err(SceneError::NotFound(id));
    }
    // The first weights are set on a copy, since only the whole mesh before had none.
    let is_first = matches!(op, DccOp::SetWeights(_))
        && scene.editable_mesh(id).is_some_and(|m| !m.has_weights());
    if op.keeps_topology()
        && !is_first
        && scene.editable_mesh(id).is_some()
        && let Some(inverse) = scene.edit_mesh(id, |mesh| op.run_in_place(mesh))?
    {
        return Ok(EngineCommand::Dcc(DccCommand { id, op: inverse }));
    }
    // From now on the mesh itself has to know what moves its points.
    let mut mesh = rigging::own_mesh(scene, id)?;
    op.run(&mut mesh)?;
    Ok(EngineCommand::SetMesh { id, mesh: scene.set_mesh(id, Some(mesh.into()))? })
}

/// The transform that puts something to a place in the world.
fn local_transform(base: glam::Affine3A, world: glam::Affine3A) -> Result<Transform, SceneError> {
    if base.matrix3.determinant().abs() < 1e-12 {
        return Err(SceneError::InvalidValue(
            "cannot keep the world transform under a parent with zero scale",
        ));
    }
    let local = Transform::from_affine(&(base.inverse() * world));
    validate_transform(&local)?;
    Ok(local)
}

fn reparent(
    scene: &mut Scene,
    id: EntityId,
    parent: Option<EntityId>,
    index: Option<usize>,
    keep_world: bool,
) -> Result<Applied, SceneError> {
    let old_local = scene.transform(id).ok_or(SceneError::NotFound(id))?;
    let old_parent = scene.parent(id);
    let old_index = scene.sibling_index(id);
    if keep_world {
        // Earlier commands in a batch may have moved ancestors.
        scene.update_world_transforms();
    }
    let world = scene.world_transform(id).ok_or(SceneError::NotFound(id))?;
    scene.reparent(id, parent, index)?;
    let new_local = if keep_world {
        // Only now is it known whether the entity hangs on a bone of another animator.
        let local = local_transform(scene.base_transform(id), world);
        if local.is_err() {
            scene.reparent(id, old_parent, old_index)?;
        }
        local?
    } else {
        old_local
    };
    scene.set_transform(id, new_local)?;

    let step = |parent, index, transform| EngineCommand::Batch {
        label: format!("Reparent {id}"),
        commands: vec![
            EngineCommand::Reparent { id, parent, index, keep_world_transform: false },
            EngineCommand::SetTransform { id, transform },
        ],
    };
    Ok(Applied {
        forward: step(parent, scene.sibling_index(id), new_local),
        inverse: step(old_parent, old_index, old_local),
    })
}

/// Error from dispatching a command.
/// The link after one of both programs was chosen to move an entity.
fn lead(scene: &Scene, id: EntityId, aether: bool) -> Result<(LinkId, Arc<Link>), SceneError> {
    if !scene.contains(id) {
        return Err(SceneError::NotFound(id));
    }
    let is_it = |i: &LinkedItem| [i.entity, i.holder].contains(&Some(id)) && i.driven.is_some();
    for (number, asset) in scene.links() {
        let Some((key, _)) = asset.link.items.iter().find(|(_, i)| is_it(i)) else { continue };
        let (key, mut link) = (key.clone(), (*asset.link).clone());
        if let Some(driven) = link.items.get_mut(&key).and_then(|i| i.driven.as_mut()) {
            if driven.locked && aether {
                return Err(SceneError::NotAllowed(
                    "the other program cannot hand over this movement",
                ));
            }
            driven.muted = aether;
        }
        return Ok((number, Arc::new(link)));
    }
    Err(SceneError::NotAllowed("nothing but its own clips moves it in another program"))
}

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error(transparent)]
    Scene(#[from] SceneError),
    #[error(transparent)]
    Document(#[from] DocumentError),
}
