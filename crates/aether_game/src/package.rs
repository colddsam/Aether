//! The content of a `.aetherpak` file, and how a game reads it.

use std::sync::Arc;

use aether_core::asset::pak::PakError;
use aether_core::asset::{BakedMesh, Compiled, ImageFile, ImageId, Pak, Rig, bytes::Damaged};
use aether_core::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error;

/// Where the parts of a game are in its archive.
pub mod names {
    use aether_core::Primitive;

    pub const MANIFEST: &str = "game.json";

    pub fn primitive(primitive: Primitive) -> String {
        format!("primitives/{}", primitive.name().to_lowercase())
    }
    /// Assets are named after their content, so that scenes share them.
    pub fn asset(kind: &str, sha256: &str) -> String {
        format!("{kind}/{sha256}")
    }
}

/// Read first; says what the game is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub title: String,
    pub start_scene: String,
    pub scenes: Vec<String>,
}

/// An asset of a scene that is stored on its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    pub id: u64,
    pub name: String,
    pub entry: String,
}

/// A scene whose large parts are entries of their own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CookedScene {
    /// Without what the other lists hold.
    pub document: SceneDocument,
    /// Entries with the meshes of entities.
    pub meshes: Vec<(EntityId, String)>,
    pub images: Vec<Stored>,
    pub sounds: Vec<Stored>,
    pub splats: Vec<Stored>,
    /// Entries with compiled shaders.
    pub shaders: Vec<(GraphId, String)>,
    /// Scripts that are text. Visual scripts stay in the document.
    pub scripts: Vec<Stored>,
    pub rigs: Vec<Stored>,
}

#[derive(Debug, Error)]
pub enum PackageError {
    #[error(transparent)]
    Archive(#[from] PakError),
    #[error("{entry} cannot be read: {reason}")]
    Entry { entry: String, reason: String },
}

fn broken(entry: &str, reason: impl ToString) -> PackageError {
    PackageError::Entry { entry: entry.to_owned(), reason: reason.to_string() }
}

fn json<T: DeserializeOwned>(pak: &Pak, entry: &str) -> Result<T, PackageError> {
    serde_json::from_slice(pak.get(entry)?).map_err(|e| broken(entry, e))
}

fn mesh(pak: &Pak, entry: &str) -> Result<Arc<BakedMesh>, PackageError> {
    let mesh = BakedMesh::from_bytes(pak.get(entry)?);
    mesh.map(Arc::new).map_err(|e: Damaged| broken(entry, e))
}

pub fn manifest(pak: &Pak) -> Result<Manifest, PackageError> {
    json(pak, names::MANIFEST)
}

/// Hands the built-in shapes of a game to the engine. Has to happen before anything uses them.
pub fn use_primitives(pak: &Pak) -> Result<(), PackageError> {
    let mut meshes = Vec::with_capacity(Primitive::ALL.len());
    for primitive in Primitive::ALL {
        meshes.push(mesh(pak, &names::primitive(primitive))?);
    }
    if let Ok(meshes) = meshes.try_into() {
        aether_core::mesh::use_primitives(meshes);
    }
    Ok(())
}

/// Puts a scene together again.
pub fn scene(pak: &Pak, name: &str) -> Result<SceneDocument, PackageError> {
    let cooked: CookedScene = json(pak, name)?;
    let mut scene = cooked.document;
    let mut meshes = std::collections::HashMap::new();
    for (id, entry) in &cooked.meshes {
        let mesh = match meshes.get(entry) {
            Some(mesh) => Arc::clone(mesh),
            None => {
                let mesh = mesh(pak, entry)?;
                meshes.insert(entry, mesh.clone());
                mesh
            }
        };
        if let Some(record) = scene.entities.iter_mut().find(|r| r.id == *id) {
            record.entity.mesh = Some(MeshSource::Baked(mesh));
        }
    }
    for Stored { id, name, entry } in cooked.images {
        let file = ImageFile::cooked(pak.get(&entry)?).map_err(|e| broken(&entry, e))?;
        scene.images.push(ImageRecord { id: ImageId(id), name, file });
    }
    for Stored { id, name, entry } in cooked.sounds {
        let file = SoundFile::new(pak.get(&entry)?).map_err(|e| broken(&entry, e))?;
        scene.sounds.push(SoundRecord { id: SoundId(id), name, file });
    }
    for Stored { id, name, entry } in cooked.splats {
        let cloud = SplatCloud::from_file(pak.get(&entry)?).map_err(|e| broken(&entry, e))?;
        scene.splats.push(SplatRecord { id: SplatId(id), name, cloud });
    }
    for Stored { id, name, entry } in cooked.scripts {
        let code = std::str::from_utf8(pak.get(&entry)?).map_err(|e| broken(&entry, e))?;
        let source = ScriptSource::code(code);
        scene.scripts.push(ScriptRecord { id: ScriptId(id), name, source });
    }
    for Stored { id, name, entry } in cooked.rigs {
        let rig = Rig::from_bytes(pak.get(&entry)?).map_err(|e| broken(&entry, e))?;
        scene.rigs.push(RigRecord { id: RigId(id), name, rig: Arc::new(rig) });
    }
    scene.scripts.sort_by_key(|s| s.id);
    for (id, entry) in cooked.shaders {
        let compiled: Compiled = json(pak, &entry)?;
        if let Some(graph) = scene.material_graphs.iter_mut().find(|g| g.id == id) {
            graph.compiled = Some(Arc::new(compiled));
        }
    }
    Ok(scene)
}
