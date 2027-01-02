//! Versioned scene files.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::animation::{RigAsset, RigRecord};
use crate::audio::{SoundAsset, SoundRecord};
use crate::components::{EntityDesc, EntityRecord, Environment, Material, MeshSource};
use crate::layers::{LayersAsset, LayersRecord};
use crate::links::{LinkAsset, LinkRecord};
use crate::materials::*;
use crate::render_settings::SceneRendering;
use crate::scene::{Scene, SceneError, validate_environment};
use crate::scripts::{ScriptAsset, ScriptRecord};
use crate::splats::{SplatAsset, SplatRecord};

#[derive(Debug, Error)]
pub enum DocumentError {
    #[error("this is not a valid Aether scene file: {0}")]
    Parse(#[from] serde_json::Error),
    #[error(
        "scene file version {found} is not supported (this build reads up to version {supported}; \
         a newer Aether may open it)"
    )]
    Version { found: u32, supported: u32 },
    #[error("the scene file is inconsistent: {0}")]
    Scene(#[from] SceneError),
}

/// Serialized form of a whole scene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SceneDocument {
    /// The oldest version that has everything in the scene.
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub environment: Environment,
    /// How to render the scene, if not as usual.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rendering: Option<SceneRendering>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_graphs: Vec<GraphRecord>,
    /// Captures made of Gaussian splats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub splats: Vec<SplatRecord>,
    /// OpenUSD files that entities come from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<LayersRecord>,
    /// Ties to files that other programs edit as well.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<LinkRecord>,
    /// Sound files that audio sources and scripts play.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<SoundRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<ScriptRecord>,
    /// Bones, skins and clips of models.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rigs: Vec<RigRecord>,
    /// Parents come before their children.
    pub entities: Vec<EntityRecord>,
}

/// Whether an entity has a light or camera that version 9 cannot hold.
fn is_new_in_10(entity: &EntityDesc) -> bool {
    use crate::components::LightKind::{Area, Spot};
    entity.light.is_some_and(|l| matches!(l.kind, Spot { .. } | Area { .. }))
        || entity.camera.is_some_and(|c| c.far.is_some() || c.ortho_height.is_some())
}

/// Whether an entity has a light that version 10 cannot hold.
fn is_new_in_11(entity: &EntityDesc) -> bool {
    entity.light.is_some_and(|l| !l.casts_shadow || l.radius != 0.0)
}

/// Whether an entity has a mesh or material that version 11 cannot hold.
fn is_new_in_12(entity: &EntityDesc) -> bool {
    let is_material = |m: &Material| m.opacity != 1.0 || !m.surface.is_opaque() || m.vertex_colors;
    entity.material.as_ref().is_some_and(is_material)
        || entity.mesh.as_ref().is_some_and(MeshSource::is_new_in_12)
}

pub(crate) fn script_records(scene: &Scene) -> Vec<ScriptRecord> {
    let record = |(id, s): (_, &ScriptAsset)| ScriptRecord {
        id,
        name: s.name.clone(),
        source: s.source.clone(),
    };
    scene.scripts().map(record).collect()
}

impl SceneDocument {
    pub const VERSION: u32 = 12;
    /// Version 1 lacks editable meshes, material graphs and images, version 2 lacks fog and
    /// splats, version 3 lacks physics, audio and scripts, version 4 lacks rigs, version 5 lacks
    /// shapes, blend trees, inverse kinematics and attachments, version 6 lacks `rendering`,
    /// version 7 lacks OpenUSD layers, version 8 lacks links, and version 9 lacks spot and area
    /// lights, far planes, orthographic cameras and clips that change lights and cameras. Version 10
    /// lacks shadows of lights, and version 11 opacity, colours of meshes, further sets of UVs, and
    /// more than four bones for each point. All are otherwise the same.
    const OLDEST: u32 = 1;
    /// The version of scenes without anything that is new in later ones.
    const PLAIN: u32 = 6;

    pub fn empty(name: impl Into<String>) -> Self {
        Self {
            version: Self::PLAIN,
            name: name.into(),
            environment: Environment::default(),
            rendering: None,
            images: Vec::new(),
            material_graphs: Vec::new(),
            splats: Vec::new(),
            layers: Vec::new(),
            links: Vec::new(),
            sounds: Vec::new(),
            scripts: Vec::new(),
            rigs: Vec::new(),
            entities: Vec::new(),
        }
    }

    /// Everything in a scene. Rendering settings are not part of it: see
    /// [`crate::CommandBus::document`].
    pub fn capture(scene: &Scene) -> Self {
        let mut document = Self {
            version: Self::PLAIN,
            name: scene.name.clone(),
            environment: scene.environment,
            rendering: None,
            images: scene
                .images()
                .map(|(id, i)| ImageRecord { id, name: i.name.clone(), file: i.file.clone() })
                .collect(),
            material_graphs: scene
                .graphs()
                .map(|(id, g)| GraphRecord {
                    id,
                    name: g.name.clone(),
                    graph: g.graph.clone(),
                    compiled: g.compiled.clone(),
                })
                .collect(),
            // Captures are large, so those that nothing shows any more are left out.
            splats: scene
                .splats()
                .filter(|(id, _)| scene.shows_splats(*id))
                .map(|(id, s)| SplatRecord { id, name: s.name.clone(), cloud: s.cloud.clone() })
                .collect(),
            layers: scene
                .layers()
                .filter(|(id, _)| scene.uses_layers(*id))
                .map(|(id, l)| LayersRecord { id, name: l.name.clone(), layers: l.layers.clone() })
                .collect(),
            links: scene
                .links()
                .map(|(id, l)| LinkRecord { id, name: l.name.clone(), link: l.link.clone() })
                .collect(),
            sounds: scene
                .sounds()
                .map(|(id, s)| SoundRecord { id, name: s.name.clone(), file: s.file.clone() })
                .collect(),
            scripts: script_records(scene),
            rigs: scene
                .rigs()
                .map(|(id, r)| RigRecord { id, name: r.name.clone(), rig: r.rig.clone() })
                .collect(),
            entities: scene.records(),
        };
        document.version = document.needed_version();
        document
    }

    /// Builds a fresh scene, so a bad document never leaves a half-loaded one behind.
    pub fn build(&self) -> Result<Scene, DocumentError> {
        Self::check_version(self.version)?;
        validate_environment(&self.environment)?;
        let mut scene = Scene::new(self.name.clone(), self.environment);
        for ImageRecord { id, name, file } in &self.images {
            let image = ImageAsset { name: name.clone(), file: file.clone() };
            scene.add_image(Some(*id), image)?;
        }
        for GraphRecord { id, name, graph, compiled } in &self.material_graphs {
            scene.add_graph(Some(*id), name, graph.clone(), compiled.clone())?;
        }
        for SplatRecord { id, name, cloud } in &self.splats {
            let asset = SplatAsset { name: name.clone(), cloud: cloud.clone() };
            scene.add_splats(Some(*id), asset)?;
        }
        for LayersRecord { id, name, layers } in &self.layers {
            scene.add_layers(
                Some(*id),
                LayersAsset { name: name.clone(), layers: layers.clone() },
            )?;
        }
        for LinkRecord { id, name, link } in &self.links {
            scene.add_link(Some(*id), LinkAsset { name: name.clone(), link: link.clone() })?;
        }
        for SoundRecord { id, name, file } in &self.sounds {
            let sound = SoundAsset { name: name.clone(), file: file.clone() };
            scene.add_sound(Some(*id), sound)?;
        }
        for ScriptRecord { id, name, source } in &self.scripts {
            let script = ScriptAsset { name: name.clone(), source: source.clone() };
            scene.add_script(Some(*id), script)?;
        }
        for RigRecord { id, name, rig } in &self.rigs {
            scene.add_rig(Some(*id), RigAsset { name: name.clone(), rig: rig.clone() })?;
        }
        for record in &self.entities {
            scene.insert(record)?;
        }
        scene.refresh();
        Ok(scene)
    }

    fn check_version(found: u32) -> Result<(), DocumentError> {
        if (Self::OLDEST..=Self::VERSION).contains(&found) {
            Ok(())
        } else {
            Err(DocumentError::Version { found, supported: Self::VERSION })
        }
    }

    /// The oldest version that has everything in this document. Files are marked with it, so that
    /// older builds open all they can show, and refuse the rest instead of losing it.
    fn needed_version(&self) -> u32 {
        // Aether 0.3.0 reads up to version 6. What came before it is not told apart.
        let has_settings = self.rigs.iter().any(|r| r.rig.has_settings());
        let is_driven =
            self.links.iter().any(|l| l.link.items.values().any(|i| i.driven.is_some()));
        let has_opacity =
            self.material_graphs.iter().any(|g| g.graph.has_opacity_or_more_corners());
        let is_wide = self.rigs.iter().any(|r| r.rig.is_wide());
        if has_opacity || is_wide || self.entities.iter().any(|r| is_new_in_12(&r.entity)) {
            12
        } else if is_driven || self.entities.iter().any(|r| is_new_in_11(&r.entity)) {
            11
        } else if has_settings || self.entities.iter().any(|r| is_new_in_10(&r.entity)) {
            10
        } else if !self.links.is_empty() {
            9
        } else if !self.layers.is_empty() {
            8
        } else if self.rendering.is_some() {
            7
        } else {
            Self::PLAIN
        }
    }

    /// Sets how to render the scene, and the version that this takes.
    pub fn set_rendering(&mut self, rendering: Option<SceneRendering>) {
        self.rendering = rendering;
        self.version = self.needed_version();
    }

    pub fn to_json(&self) -> Result<String, DocumentError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(json: &str) -> Result<Self, DocumentError> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }
        // Check the version first: a newer file should say so, not fail on an unknown field.
        let Header { version } = serde_json::from_str(json)?;
        Self::check_version(version)?;
        let mut document: Self = serde_json::from_str(json)?;
        document.version = document.needed_version();
        Ok(document)
    }
}
