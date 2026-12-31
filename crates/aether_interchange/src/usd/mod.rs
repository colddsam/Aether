//! OpenUSD: scenes made of layers.
//!
//! Importing keeps the files in the scene, and each entity knows its prim. So variants can still
//! be chosen later, and exporting writes only what was changed, as a layer over the old ones.

mod edits;
mod files;
mod overlay;
mod read;
mod variants;
mod write;

use std::collections::BTreeMap;
use std::sync::Arc;

use aether_core::interchange::clean_name;
use aether_core::{EngineCommand, EntityId, Layers, LayersId, Scene, Transform, UsdPrim};

pub(crate) use files::quoted;
pub use read::VariantSet;
pub use variants::{set_variant, variants};

use crate::text::Names;
use crate::{Added, Error, Exported, Format, Imported, Model, Source, add_nodes, batch};

/// Adds what was read to a scene, without the layers themselves.
fn place(
    scene: &Scene,
    read: &mut read::Scene,
    name: &str,
    id: impl FnOnce(u64) -> LayersId,
    variants: &BTreeMap<String, String>,
) -> Result<(Added, LayersId), Error> {
    let mut added = add_nodes(scene, std::mem::take(&mut read.model), name)?;
    let id = id(added.next_asset);
    let link =
        |prim: &str| UsdPrim { layers: id, prim: prim.to_owned(), variants: BTreeMap::new() };
    let root = &mut added.entities[0].entity;
    let (translation, rotation, scale) =
        (read.placement.translation, read.placement.rotation, read.placement.scale);
    root.transform = Transform { translation, rotation, scale };
    root.usd = Some(UsdPrim { variants: variants.clone(), ..link("/") });
    for (record, prim) in added.entities[1..].iter_mut().zip(&added.prims) {
        record.entity.usd = prim.as_deref().map(link);
    }
    Ok((added, id))
}

/// The command that adds a file and its layers.
fn fresh(
    scene: &Scene,
    read: &mut read::Scene,
    name: &str,
    layers: &Arc<Layers>,
    variants: &BTreeMap<String, String>,
) -> Result<Imported, Error> {
    let (mut added, id) = place(scene, read, name, LayersId, variants)?;
    added.assets.push(EngineCommand::AddLayers {
        id: Some(id),
        name: clean_name(name),
        layers: layers.clone(),
    });
    let command = batch(name, added.assets, added.entities);
    Ok(Imported { command, warnings: added.warnings })
}

pub(crate) fn import(scene: &Scene, source: &Source<'_>) -> Result<Imported, Error> {
    let mut warnings = Vec::new();
    let layers = Arc::new(files::gather(source, &mut warnings)?);
    let none = BTreeMap::new();
    let mut read = read::read(&layers, &none)?;
    let mut out = fresh(scene, &mut read, source.stem(), &layers, &none)?;
    warnings.append(&mut out.warnings);
    out.warnings = warnings;
    Ok(out)
}

/// Reads a file as it is shown at first.
pub(crate) fn read(source: &Source<'_>) -> Result<Model, Error> {
    let mut warnings = Vec::new();
    let layers = files::gather(source, &mut warnings)?;
    let read::Scene { mut model, placement, .. } = read::read(&layers, &BTreeMap::new())?;
    model.wrap(source.stem(), placement);
    warnings.append(&mut model.warnings);
    model.warnings = warnings;
    Ok(model)
}

/// The entity that stands for the file which this one comes from.
pub fn file_of(scene: &Scene, id: EntityId) -> Option<EntityId> {
    let mut at = Some(id);
    while let Some(id) = at {
        if scene.usd_prim(id).is_some_and(|u| u.prim == "/") {
            return Some(id);
        }
        at = scene.parent(id);
    }
    None
}

pub(crate) fn export(
    scene: &Scene,
    root: Option<EntityId>,
    format: Format,
    stem: &str,
) -> Result<Exported, Error> {
    let name = format!("{stem}.{}", format.extensions()[0]);
    let mut warnings = Vec::new();
    let is_file = |id: EntityId| {
        scene
            .usd_prim(id)
            .filter(|u| u.prim == "/")
            .and_then(|u| scene.layers_of(u.layers))
            .is_some()
    };
    let only = root.or_else(|| match scene.roots() {
        [only] => Some(*only),
        _ => None,
    });
    let mut files = if let Some(only) = only.filter(|id| is_file(*id)) {
        overlay::write(scene, only, format, &name, stem, &mut warnings)?
    } else {
        let records = root.map_or_else(|| scene.records(), |id| scene.subtree(id));
        if records.iter().any(|r| is_file(r.id)) {
            warnings.push(
                "layers and variants of imported OpenUSD files are only kept if one of them is \
                 exported alone"
                    .to_owned(),
            );
        }
        let mut model = Model::of_scene(scene, root)?;
        warnings.append(&mut model.warnings);
        let id = Names::default().free(crate::materialx::identifier(stem));
        let written = write::Writer::new(&model, &format!("/{id}"), stem).write(stem);
        warnings.extend(written.warnings);
        let text = write::header(&id, written.end) + &written.text;
        let mut files = vec![(name.clone(), write::encode(text, format, |_| Ok(()))?)];
        files.extend(written.images);
        files
    };
    if format == Format::Usdz {
        // The binary layer inside has its usual ending.
        files[0].0 = format!("{stem}.usdc");
        files = vec![(name, write::pack(&files)?)];
    }
    Ok(Exported { files, warnings })
}
