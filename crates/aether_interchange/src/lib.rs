//! Reads and writes the files of other 3D programs. Whatever is read becomes one
//! [`EngineCommand`], so it can be undone, recorded and done by agents like every other edit.
//!
//! Files come as bytes, and the files that they refer to through [`Source::files`], so nothing
//! but `disk` depends on a file system. Exported games do not contain this crate.

pub mod bvh;
mod cad;
#[cfg(not(target_arch = "wasm32"))]
pub mod disk;
pub mod fbx;
mod for_unreal;
mod gltf_files;
mod iges;
pub mod link;
pub mod materialx;
pub mod model;
mod obj;
mod ply;
mod points;
mod polygon;
mod shading;
mod step;
mod stl;
mod text;
pub mod textures;
mod unreal;
pub mod usd;

use std::collections::HashMap;

use aether_core::interchange::{add_file, clean_name, export_glb};
use aether_core::{EngineCommand, EntityId, EntityRecord, Scene, SplatId};
use aether_dcc::glb::{self, GlbError, GlbImage};
use thiserror::Error;

pub use for_unreal::{RecordSoft, export_for_unreal};
pub use model::Model;
use model::Node;

#[derive(Debug, Error)]
pub enum Error {
    #[error("the file is damaged: {0}")]
    Damaged(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Limit(&'static str),
    #[error("there is nothing to export")]
    Empty,
    #[error("the export was cancelled")]
    Stopped,
    #[error(transparent)]
    Glb(#[from] GlbError),
}

impl Error {
    pub(crate) fn damaged(what: impl std::fmt::Display) -> Self {
        Self::Damaged(what.to_string())
    }
    pub(crate) fn unsupported(what: impl std::fmt::Display) -> Self {
        Self::Unsupported(what.to_string())
    }
}

/// Files that hold objects, movement, materials or points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Glb,
    Gltf,
    Usda,
    Usdc,
    /// Either of the two above. Written as the binary one.
    Usd,
    Usdz,
    Fbx,
    Obj,
    Stl,
    Ply,
    Splat,
    Las,
    Laz,
    Bvh,
    MaterialX,
    Step,
    Iges,
    /// What the connectors for other programs write and read.
    Package,
}

impl Format {
    pub const ALL: [Self; 18] = [
        Self::Glb,
        Self::Gltf,
        Self::Usda,
        Self::Usdc,
        Self::Usd,
        Self::Usdz,
        Self::Fbx,
        Self::Obj,
        Self::Stl,
        Self::Ply,
        Self::Splat,
        Self::Las,
        Self::Laz,
        Self::Bvh,
        Self::MaterialX,
        Self::Step,
        Self::Iges,
        Self::Package,
    ];

    /// The first one is used for new files.
    pub const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Glb => &["glb"],
            Self::Gltf => &["gltf"],
            Self::Usda => &["usda"],
            Self::Usdc => &["usdc"],
            Self::Usd => &["usd"],
            Self::Usdz => &["usdz"],
            Self::Fbx => &["fbx"],
            Self::Obj => &["obj"],
            Self::Stl => &["stl"],
            Self::Ply => &["ply"],
            Self::Splat => &["splat"],
            Self::Las => &["las"],
            Self::Laz => &["laz"],
            Self::Bvh => &["bvh"],
            Self::MaterialX => &["mtlx"],
            Self::Step => &["step", "stp"],
            Self::Iges => &["iges", "igs"],
            Self::Package => &["aetherlink"],
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Glb => "glTF binary",
            Self::Gltf => "glTF",
            Self::Usda | Self::Usdc | Self::Usd | Self::Usdz => "OpenUSD",
            Self::Fbx => "FBX",
            Self::Obj => "OBJ",
            Self::Stl => "STL",
            Self::Ply => "PLY",
            Self::Splat => "Gaussian splats",
            Self::Las | Self::Laz => "LAS point cloud",
            Self::Bvh => "BVH motion",
            Self::MaterialX => "MaterialX",
            Self::Step => "STEP",
            Self::Iges => "IGES",
            Self::Package => "Aether package",
        }
    }

    pub const fn is_usd(self) -> bool {
        matches!(self, Self::Usda | Self::Usdc | Self::Usd | Self::Usdz)
    }

    pub const fn can_export(self) -> bool {
        !matches!(self, Self::Splat)
    }

    /// The format of a file, by the end of its name.
    pub fn of_path(path: &str) -> Option<Self> {
        let (_, extension) = path.rsplit_once('.')?;
        let extension = extension.to_ascii_lowercase();
        Self::ALL.into_iter().find(|f| f.extensions().contains(&extension.as_str()))
    }

    /// Ends of the names of all files that can be read.
    pub fn import_extensions() -> Vec<&'static str> {
        Self::ALL.iter().flat_map(|f| f.extensions()).copied().collect()
    }
}

/// A file to read.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    /// The name of the file, without folders.
    pub name: &'a str,
    pub data: &'a [u8],
    /// Gives the content of a file next to this one, or below its folder. Paths have `/` between
    /// names and never lead out of the folder.
    pub files: &'a dyn Fn(&str) -> Option<Vec<u8>>,
}

/// For files that stand alone.
pub fn no_files(_: &str) -> Option<Vec<u8>> {
    None
}

impl Source<'_> {
    /// The name without its end.
    pub fn stem(&self) -> &str {
        self.name.rsplit_once('.').map_or(self.name, |(stem, _)| stem)
    }

    /// Finds a file that this one refers to. Paths from other computers and paths out of the
    /// folder are only looked up by their last name.
    pub(crate) fn find(&self, path: &str) -> Option<(String, Vec<u8>)> {
        let path = path.replace('\\', "/");
        let name = path.rsplit('/').next()?.to_owned();
        let places = [inside(&path), inside(&name), inside(&format!("textures/{name}"))];
        places.into_iter().flatten().find_map(|p| Some((p.clone(), (self.files)(&p)?)))
    }
}

/// A path without `.` and `..`, if it stays in the folder.
pub(crate) fn inside(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    if path.starts_with('/') {
        return None;
    }
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    let path = parts.join("/");
    aether_core::layers::is_inside(&path).then_some(path)
}

/// Collects the images that a file refers to.
pub(crate) struct Images<'a> {
    source: &'a Source<'a>,
    known: HashMap<String, Option<usize>>,
}

impl<'a> Images<'a> {
    pub fn new(source: &'a Source<'a>) -> Self {
        Self { source, known: HashMap::new() }
    }

    pub fn load(&mut self, model: &mut Model, path: &str) -> Option<usize> {
        if let Some(known) = self.known.get(path) {
            return *known;
        }
        let found = match self.source.find(path) {
            Some((path, data)) => self.add(model, &path, &data),
            None => {
                model.warnings.push(format!("the image {path} was not found"));
                None
            }
        };
        self.known.insert(path.to_owned(), found);
        found
    }

    /// Adds an image that is stored in the file itself, as object `id`.
    pub fn embed(&mut self, model: &mut Model, id: i64, path: &str, data: &[u8]) -> Option<usize> {
        let key = format!("*{id}");
        if let Some(known) = self.known.get(&key) {
            return *known;
        }
        let found = self.add(model, &path.replace('\\', "/"), data);
        self.known.insert(key, found);
        found
    }

    /// Adds an image whose content is known.
    pub fn add(&mut self, model: &mut Model, path: &str, data: &[u8]) -> Option<usize> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        match textures::read(data) {
            Ok((file, lost)) => {
                model.warnings.extend(lost.map(|lost| format!("the image {path}: {lost}")));
                model.images.push(GlbImage { name: name.to_owned(), file });
                Some(model.images.len() - 1)
            }
            Err(error) => {
                model.warnings.push(format!("the image {path} was left out: {error}"));
                None
            }
        }
    }
}

pub struct Imported {
    /// Adds the content of the file below one new entity.
    pub command: EngineCommand,
    /// What was left out or changed.
    pub warnings: Vec<String>,
}

/// Reads a file and returns the command that adds it to the scene.
pub fn import(scene: &Scene, format: Format, source: &Source<'_>) -> Result<Imported, Error> {
    let mut new = import_all(scene, format, source)?;
    if matches!(format, Format::Glb | Format::Gltf | Format::Fbx) {
        new.warnings.extend(unreal::tidy(&mut new.command, source)?);
    }
    Ok(new)
}

fn import_all(scene: &Scene, format: Format, source: &Source<'_>) -> Result<Imported, Error> {
    let model = match format {
        Format::Glb | Format::Gltf => {
            let data = gltf_files::join(source)?;
            let mut file = glb::import(&data)?;
            let warnings = std::mem::take(&mut file.warnings);
            let command = add_file(scene, file, source.stem());
            return Ok(Imported { command, warnings });
        }
        Format::Usda | Format::Usdc | Format::Usd | Format::Usdz => {
            return usd::import(scene, source);
        }
        Format::Package => {
            let package = link::Package::read(source.data)?;
            let new = link::receive(scene, &package, None, &link::Choices::new())?;
            let nothing = || Error::unsupported("the package has nothing new");
            let command = new.command.ok_or_else(nothing)?;
            return Ok(Imported { command, warnings: new.report.warnings });
        }
        _ => read(format, source)?,
    };
    add_model(scene, model, source.stem())
}

/// Reads a file without putting it into a scene. OpenUSD and glTF files have ways of their own.
pub fn read(format: Format, source: &Source<'_>) -> Result<Model, Error> {
    match format {
        Format::Fbx => fbx::read(source),
        Format::Obj => obj::read(source),
        Format::Stl => stl::read(source.data, source.stem()),
        Format::Ply => ply::read(source.data, source.stem()),
        Format::Splat => points::read_splats(source.data, source.stem()),
        Format::Las | Format::Laz => points::read_las(source.data, source.stem()),
        Format::Bvh => bvh::read(source.data, source.stem()),
        Format::MaterialX => materialx::read(source),
        Format::Step => step::read(source.data, source.stem()),
        Format::Iges => iges::read(source.data, source.stem()),
        Format::Usda | Format::Usdc | Format::Usd | Format::Usdz => usd::read(source),
        Format::Glb | Format::Gltf => {
            Err(Error::unsupported("glTF files are read straight into scenes"))
        }
        Format::Package => Err(Error::unsupported("packages are read straight into scenes")),
    }
}

/// Returns the command that adds a model to the scene, below one new entity called `name`.
pub fn add_model(scene: &Scene, model: Model, name: &str) -> Result<Imported, Error> {
    let Added { assets, entities, warnings, .. } = add_nodes(scene, model, name)?;
    Ok(Imported { command: batch(name, assets, entities), warnings })
}

fn batch(name: &str, mut assets: Vec<EngineCommand>, entities: Vec<EntityRecord>) -> EngineCommand {
    assets.push(EngineCommand::Restore { entities });
    EngineCommand::Batch { label: format!("Import {name}"), commands: assets }
}

/// What a model adds to a scene.
pub(crate) struct Added {
    pub assets: Vec<EngineCommand>,
    /// First the one for the file.
    pub entities: Vec<EntityRecord>,
    /// The prim of each of them but the first.
    pub prims: Vec<Option<String>>,
    /// The next free number for an asset.
    pub next_asset: u64,
    pub warnings: Vec<String>,
}

pub(crate) fn add_nodes(scene: &Scene, model: Model, name: &str) -> Result<Added, Error> {
    if model.nodes.is_empty() {
        return Err(Error::damaged("it has no objects"));
    }
    // Lights, cameras and point clouds are no part of the common form, and come afterwards.
    let nodes: Vec<Node> = model.nodes.iter().map(|n| Node { mesh: None, ..n.clone() }).collect();
    let model::Lowered { file, origin, mut warnings } = model.lower()?;
    let unknown = || Error::unsupported("the import has an unknown form");
    let EngineCommand::Batch { commands: mut assets, .. } = add_file(scene, file, name) else {
        return Err(unknown());
    };
    let Some(EngineCommand::Restore { mut entities }) = assets.pop() else {
        return Err(unknown());
    };
    let mut next_asset = scene.next_asset_id() + assets.len() as u64;
    let mut seen = vec![false; nodes.len()];
    let mut prims = Vec::with_capacity(origin.len());
    for (record, (from, slot)) in entities[1..].iter_mut().zip(origin) {
        let node = &nodes[from];
        let entity = &mut record.entity;
        entity.visible = node.visible;
        prims.push(match slot {
            Some(slot) => node.part_prims.get(slot).cloned(),
            None => node.prim.clone(),
        });
        if slot.is_some() || std::mem::replace(&mut seen[from], true) {
            continue;
        }
        (entity.light, entity.camera) = (node.light, node.camera);
        if let Some(cloud) = &node.splats {
            let id = SplatId(next_asset);
            next_asset += 1;
            entity.splats = Some(id);
            let (name, cloud) = (clean_name(&node.name), cloud.clone());
            assets.push(EngineCommand::AddSplats { id: Some(id), name, cloud });
        }
    }
    warnings.dedup();
    Ok(Added { assets, entities, prims, next_asset, warnings })
}

#[derive(Debug)]
pub struct Exported {
    /// Names and contents. The first is the file itself; it refers to the others.
    pub files: Vec<(String, Vec<u8>)>,
    /// What the format cannot store.
    pub warnings: Vec<String>,
}

/// Writes the entity with its descendants, or the whole scene. `stem` is the name of the new file
/// without its end.
pub fn export(
    scene: &Scene,
    root: Option<EntityId>,
    format: Format,
    stem: &str,
) -> Result<Exported, Error> {
    export_with(scene, root, format, stem, &|_, _| None)
}

/// Like [`export`]. Packages also get synthesized sounds as files that `render` makes, which
/// `aether_audio::render` can do.
pub fn export_with(
    scene: &Scene,
    root: Option<EntityId>,
    format: Format,
    stem: &str,
    render: link::RenderSound<'_>,
) -> Result<Exported, Error> {
    let name = format!("{stem}.{}", format.extensions()[0]);
    if matches!(format, Format::Glb | Format::Gltf) {
        let (data, warnings) = export_glb(scene, root)?;
        let files = if format == Format::Glb {
            vec![(name, data)]
        } else {
            gltf_files::split(&data, stem)?
        };
        return Ok(Exported { files, warnings });
    }
    if format.is_usd() {
        return usd::export(scene, root, format, stem);
    }
    if format == Format::Package {
        let mut package = link::to_package(scene, root, stem)?;
        package.render_sounds(render);
        let warnings = std::mem::take(&mut package.warnings);
        return Ok(Exported { files: vec![(name, package.to_bytes()?)], warnings });
    }
    let mut model = Model::of_scene(scene, root)?;
    let mut warnings = std::mem::take(&mut model.warnings);
    let files = match format {
        Format::Fbx => fbx::write(&model, stem, &mut warnings)?,
        Format::Obj => obj::write(&model, stem, &mut warnings)?,
        Format::Stl => vec![(name, stl::write(&model, &mut warnings)?)],
        Format::Ply => vec![(name, ply::write(&model, &mut warnings)?)],
        Format::Las | Format::Laz => {
            vec![(name, points::write_las(&model, format == Format::Laz)?)]
        }
        Format::Bvh => vec![(name, bvh::write(&model, &mut warnings)?.into_bytes())],
        Format::MaterialX => materialx::write_files(&model, stem)?,
        Format::Step => vec![(name, step::write(&model, stem)?)],
        Format::Iges => vec![(name, iges::write(&model, stem)?)],
        _ => return Err(Error::unsupported(format!("{} files cannot be written", format.name()))),
    };
    Ok(Exported { files, warnings })
}
