//! glTF import and export at the level of scenes.

use std::collections::BTreeMap;
use std::sync::Arc;

use aether_asset::TriangleMesh;
use aether_dcc::glb::{self, GlbError, GlbFile, GlbImage, GlbMaterial, GlbNode, Triangles};
use aether_dcc::{ImageId, RenderMesh};
use glam::Vec3;

use crate::command::EngineCommand;
use crate::components::*;
use crate::materials::GraphId;
use crate::mesh::primitive_mesh;
use crate::scene::Scene;

/// Writes the entity with its descendants, or the whole scene, as a `.glb` file. Lights and
/// cameras become empty nodes. Returns warnings about what glTF cannot store.
pub fn export_glb(
    scene: &Scene,
    root: Option<EntityId>,
) -> Result<(Vec<u8>, Vec<String>), GlbError> {
    let records = root.map_or_else(|| scene.records(), |id| scene.subtree(id));
    if records.is_empty() {
        return Err(GlbError::Unsupported("there is nothing to export"));
    }
    let custom: Vec<Option<RenderMesh>> = records
        .iter()
        .map(|r| r.entity.mesh.as_ref()?.custom().map(|mesh| RenderMesh::new(mesh)))
        .collect();
    let number = |id| records.iter().position(|r| Some(r.id) == id);
    let mut warnings = Vec::new();
    let mut images: Vec<ImageId> = Vec::new();
    let mut materials: BTreeMap<GraphId, GlbMaterial> = BTreeMap::new();
    for id in records.iter().filter_map(|r| r.entity.material_graph) {
        let Some(asset) = scene.graph(id).filter(|_| !materials.contains_key(&id)) else {
            continue;
        };
        let (material, lost) = aether_dcc::graph_to_glb(&asset.graph, |image| {
            images.iter().position(|&i| i == image).unwrap_or_else(|| {
                images.push(image);
                images.len() - 1
            })
        });
        if !lost.is_empty() {
            warnings.push(format!(
                "material {}: procedural nodes cannot be exported; plain values were used for {}",
                asset.name,
                lost.join(", ").replace('_', " "),
            ));
        }
        materials.insert(id, material);
    }
    let nodes: Vec<_> = records
        .iter()
        .zip(&custom)
        .map(|(r, custom)| {
            let mesh: Option<&TriangleMesh> = custom.as_deref().or_else(|| {
                r.entity.mesh.as_ref().and_then(MeshSource::primitive).map(primitive_mesh)
            });
            let t = r.entity.transform;
            GlbNode {
                name: r.entity.name.clone(),
                parent: number(r.parent),
                translation: t.translation,
                rotation: t.rotation,
                scale: t.scale,
                mesh: mesh.map(|m| {
                    let triangles = Triangles {
                        positions: &m.positions,
                        normals: &m.normals,
                        uvs: &m.uvs,
                        indices: &m.indices,
                    };
                    let graph = r.entity.material_graph.and_then(|g| materials.get(&g)).cloned();
                    let flat = || r.entity.material.unwrap_or_default().into();
                    (triangles, graph.unwrap_or_else(flat))
                }),
            }
        })
        .collect();
    let images = images
        .into_iter()
        .filter_map(|id| scene.image(id))
        .map(|i| GlbImage { name: i.name.clone(), file: i.file.clone() })
        .collect();
    Ok((glb::export(&GlbFile { nodes, images })?, warnings))
}

/// Reads a `.glb` file and returns the command that adds its contents to the scene, below one
/// new entity called `name`.
pub fn import_glb(scene: &Scene, data: &[u8], name: &str) -> Result<EngineCommand, GlbError> {
    let GlbFile { nodes, images } = glb::import(data)?;
    // Images and graphs share one number range.
    let first_image = scene.next_asset_id();
    let first_graph = first_image + images.len() as u64;
    let mut commands: Vec<EngineCommand> = images
        .into_iter()
        .zip(first_image..)
        .map(|(image, id)| EngineCommand::AddImage {
            id: Some(ImageId(id)),
            name: clean_name(&image.name),
            file: image.file,
        })
        .collect();
    let mut graphs: Vec<GlbMaterial> = Vec::new();
    let first = scene.next_id().0;
    let root = EntityRecord {
        id: EntityId(first),
        parent: None,
        index: scene.roots().len(),
        entity: EntityDesc::empty(clean_name(name)),
    };
    let mut child_counts = vec![0; nodes.len() + 1];
    let mut entities = vec![root];
    for (i, node) in nodes.into_iter().enumerate() {
        let parent = node.parent.map_or(0, |p| p + 1);
        let transform =
            Transform { translation: node.translation, rotation: node.rotation, scale: node.scale };
        let (mesh, material, material_graph) = node.mesh.map_or((None, None, None), |(mesh, m)| {
            // Entities with equal textured materials share one graph.
            let graph = (!m.textures.is_empty()).then(|| {
                let known = graphs.iter().position(|g| *g == m).unwrap_or_else(|| {
                    let graph =
                        aether_dcc::graph_from_glb(&m, |i| Some(ImageId(first_image + i as u64)));
                    let id = first_graph + graphs.len() as u64;
                    commands.push(EngineCommand::CreateGraph {
                        id: Some(GraphId(id)),
                        name: clean_name(&format!("{} material", node.name)),
                        graph: Arc::new(graph),
                    });
                    graphs.push(m.clone());
                    graphs.len() - 1
                });
                GraphId(first_graph + known as u64)
            });
            let material = Material {
                base_color: m.base_color,
                metallic: m.metallic,
                roughness: m.roughness,
                emissive: m.emissive,
                emissive_strength: m.emissive_strength,
            };
            (Some(mesh.into()), Some(material), graph)
        });
        entities.push(EntityRecord {
            id: EntityId(first + 1 + i as u64),
            parent: Some(EntityId(first + parent as u64)),
            index: child_counts[parent],
            entity: EntityDesc {
                mesh,
                material,
                material_graph,
                ..EntityDesc::empty(clean_name(&node.name)).at(transform)
            },
        });
        child_counts[parent] += 1;
    }
    let label = format!("Import {name}");
    commands.push(EngineCommand::Restore { entities });
    Ok(EngineCommand::Batch { label, commands })
}

fn clean_name(name: &str) -> String {
    let name: String = name.trim().chars().take(128).collect();
    if name.is_empty() { "Imported".to_owned() } else { name }
}

impl From<Material> for GlbMaterial {
    fn from(m: Material) -> Self {
        Self {
            base_color: m.base_color.clamp(Vec3::ZERO, Vec3::ONE),
            metallic: m.metallic,
            roughness: m.roughness,
            emissive: m.emissive,
            emissive_strength: m.emissive_strength,
            ..Self::default()
        }
    }
}
