//! Prepares a scene for the player. Work that takes long is remembered by the hash of what went
//! into it, so only assets that changed are prepared again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;

use aether_core::asset::material_graph::ColorSpace;
use aether_core::asset::pak::hash;
use aether_core::asset::texture::widen;
use aether_core::asset::{
    BakedHulls, BakedMesh, BlockFormat, ImageFile, ImageId, MaterialGraph, PakWriter, Texture, Ties,
};
use aether_core::*;
use aether_game::package::{CookedScene, Manifest, Stored, names};
use aether_physics::{Hull, decompose::decompose_triangles, pieces_of_collider};
use aether_render::meshlet;
use thiserror::Error;

/// Part of every hash. Raise it whenever the same input should give another result, for example
/// after a change to meshlets, hulls or shaders.
const VERSION: u32 = 3;
/// Images that compression changes more than this, in decibels, are named to the user.
const LEAST_QUALITY: f32 = 32.0;
const START_SCENE: &str = "scenes/start";

#[derive(Debug, Error)]
pub enum CookError {
    #[error("{what} cannot be exported: {reason}")]
    Asset { what: String, reason: String },
    #[error("the cache in {path} cannot be used: {error}")]
    Cache { path: PathBuf, error: std::io::Error },
    #[error("the export was cancelled")]
    Cancelled,
}

/// A finished game.
#[derive(Debug)]
pub struct Cooked {
    pub pak: Vec<u8>,
    /// What had to be prepared.
    pub made: Vec<String>,
    /// What was still in the cache.
    pub reused: Vec<String>,
}

/// Something that takes long.
struct Job<'a> {
    name: String,
    /// Hash of everything that goes in.
    key: String,
    input: Input<'a>,
}

enum Input<'a> {
    /// `ties` move a mesh that has none of its own.
    Mesh {
        source: MeshSource,
        pieces: Vec<u32>,
        ties: Option<Ties>,
    },
    Shader(&'a MaterialGraph),
    Image {
        file: &'a ImageFile,
        is_srgb: bool,
        format: BlockFormat,
    },
}

impl Job<'_> {
    fn run(&self) -> Result<Vec<u8>, String> {
        match &self.input {
            Input::Mesh { source, pieces, ties } => {
                Ok(bake(source, pieces, ties.as_ref()).to_bytes())
            }
            Input::Shader(graph) => {
                let compiled = aether_render::check_shader(graph)?;
                serde_json::to_vec(&compiled).map_err(|e| e.to_string())
            }
            Input::Image { file, is_srgb, format } => compress(file, *is_srgb, *format),
        }
    }
}

/// A compressed texture. Its sides are the next multiples of 4, which devices ask for.
fn compress(file: &ImageFile, is_srgb: bool, format: BlockFormat) -> Result<Vec<u8>, String> {
    let size = Texture::suitable(file.size());
    let pixels = widen(file.size(), &file.decode()?, size, is_srgb);
    Ok(Texture::compress(size, pixels, is_srgb, format)?.to_ktx2())
}

/// How far a compressed texture is from its image, if that can be seen.
fn visible_loss(file: &ImageFile, data: &[u8]) -> Option<f32> {
    let texture = Texture::from_ktx2(data).ok()?;
    let pixels = widen(file.size(), &file.decode().ok()?, texture.size(), texture.is_srgb);
    texture.quality(&pixels).ok().filter(|&q| q < LEAST_QUALITY)
}

/// Works out meshlets, and convex hulls for each limit in `pieces`.
fn bake(source: &MeshSource, pieces: &[u32], of_rig: Option<&Ties>) -> BakedMesh {
    let (triangles, point_of) = source.triangulate();
    let hulls = pieces.iter().map(|&max_pieces| {
        let hulls =
            decompose_triangles(&triangles.positions, &triangles.indices, max_pieces as usize);
        BakedHulls { max_pieces, data: Hull::list_to_bytes(&hulls) }
    });
    let hulls = hulls.collect();
    let ties = source.ties();
    let meshlets = match ties.as_ref().or(of_rig) {
        Some(ties) => meshlet::build_moving(&triangles, ties, &point_of),
        None => meshlet::build(&triangles),
    };
    BakedMesh { triangles, point_of, meshlets: meshlets.to_bytes(), hulls, ties }
}

fn key(kind: &str, input: &impl serde::Serialize) -> Result<String, String> {
    let json = serde_json::to_vec(&(VERSION, kind, input)).map_err(|e| e.to_string())?;
    Ok(hash(&json))
}

fn failed(what: impl Into<String>) -> impl FnOnce(String) -> CookError {
    let what = what.into();
    move |reason| CookError::Asset { what, reason }
}

/// Meshes that entities show, and the limits that their colliders split them with.
#[derive(Default)]
struct Meshes {
    by_shape: BTreeMap<String, Shape>,
    of_entities: Vec<(EntityId, String)>,
}

struct Shape {
    name: String,
    source: MeshSource,
    pieces: BTreeSet<u32>,
    /// From the rig, if the mesh has none of its own.
    ties: Option<Ties>,
}

impl Meshes {
    /// Takes the meshes that are not shared by all games out of the entities.
    fn take(document: &mut SceneDocument) -> Result<Self, CookError> {
        let mut all = Self::default();
        // Entities share meshes until one is edited, so most need no hash of their own.
        let mut seen: BTreeMap<(u64, Option<(RigId, u32)>), String> = BTreeMap::new();
        let rigs = &document.rigs;
        for EntityRecord { id, entity, .. } in &mut document.entities {
            let Some(source) = &entity.mesh else { continue };
            let primitive = source.primitive();
            let source = match primitive {
                // The editor does the same when a scene starts to play.
                Some(p) if entity.soft_body.is_some() => match aether_physics::dense_mesh(p) {
                    Some(mesh) => MeshSource::from(mesh),
                    None => continue,
                },
                Some(_) => continue,
                None => source.clone(),
            };
            let skin = entity.skin.filter(|_| source.ties().is_none());
            let part = skin.map(|s| (s.rig, s.skin));
            let ties = skin.and_then(|skin| {
                let rig = &rigs.iter().find(|r| r.id == skin.rig)?.rig;
                Some(rig.skins.get(skin.skin as usize)?.ties.clone())
            });
            let known = source.stamp().and_then(|stamp| seen.get(&(stamp, part)));
            let shape = match known {
                Some(shape) => shape.clone(),
                None => key("shape", &(&source, ties.as_ref().map(|t| hash(&t.to_bytes()))))
                    .map_err(failed(&entity.name))?,
            };
            if let Some(stamp) = source.stamp() {
                seen.insert((stamp, part), shape.clone());
            }
            let Shape { pieces, .. } = all.by_shape.entry(shape.clone()).or_insert_with(|| Shape {
                name: entity.name.clone(),
                source,
                pieces: BTreeSet::new(),
                ties,
            });
            if let Some(body) = &entity.body {
                pieces.extend(pieces_of_collider(body, None));
            }
            all.of_entities.push((*id, shape));
            entity.mesh = None;
        }
        Ok(all)
    }
}

/// Limits that colliders of built-in shapes use unless a scene asks for others.
fn pieces_of_primitive(document: &SceneDocument, primitive: Primitive) -> Vec<u32> {
    let usual = pieces_of_collider(&Body::default(), Some(primitive));
    let chosen = document.entities.iter().filter_map(|r| {
        let is_it = r.entity.mesh.as_ref()?.primitive() == Some(primitive);
        pieces_of_collider(r.entity.body.as_ref().filter(|_| is_it)?, Some(primitive))
    });
    // Scripts can give any shape a hull.
    chosen.chain(usual).chain([1]).collect::<BTreeSet<_>>().into_iter().collect()
}

/// Like [`cook_for`], with images as they are.
pub fn cook(
    document: SceneDocument,
    title: &str,
    cache: &Path,
    messages: &Sender<String>,
    cancel: &AtomicBool,
) -> Result<Cooked, CookError> {
    cook_for(None, document, title, cache, messages, cancel)
}

/// Prepares a scene and everything in it. Images of materials are compressed as `textures`,
/// except for those of a few pixels, which would only grow. `cache` is a folder for finished work, which is made
/// if it does not exist. `messages` hears what is being done.
pub fn cook_for(
    textures: Option<BlockFormat>,
    mut document: SceneDocument,
    title: &str,
    cache: &Path,
    messages: &Sender<String>,
    cancel: &AtomicBool,
) -> Result<Cooked, CookError> {
    for script in &document.scripts {
        aether_script::check(&script.source)
            .map_err(|e| failed(format!("Script {}", script.name))(e.to_string()))?;
    }
    let meshes = Meshes::take(&mut document)?;
    let graphs = document.material_graphs.clone();
    let images = std::mem::take(&mut document.images);

    let mut jobs = Vec::new();
    for primitive in Primitive::ALL {
        let pieces = pieces_of_primitive(&document, primitive);
        let name = format!("Shape {}", primitive.name());
        jobs.push(Job {
            key: key("primitive", &(primitive, &pieces)).map_err(failed(&name))?,
            name,
            input: Input::Mesh { source: MeshSource::Primitive(primitive), pieces, ties: None },
        });
    }
    let shapes: Vec<&String> = meshes.by_shape.keys().collect();
    for (shape, Shape { name, source, pieces, ties }) in &meshes.by_shape {
        let pieces: Vec<u32> = pieces.iter().copied().collect();
        let name = format!("Mesh of {name}");
        jobs.push(Job {
            key: key("mesh", &(shape, &pieces)).map_err(failed(&name))?,
            name,
            input: Input::Mesh { source: source.clone(), pieces, ties: ties.clone() },
        });
    }
    for graph in &graphs {
        let name = format!("Material {}", graph.name);
        let key = key("shader", &graph.graph).map_err(failed(&name))?;
        jobs.push(Job { name, key, input: Input::Shader(&graph.graph) });
    }
    let mut is_srgb: BTreeMap<ImageId, bool> = BTreeMap::new();
    for (image, space) in graphs.iter().flat_map(|g| g.graph.compile()).flat_map(|c| c.textures) {
        *is_srgb.entry(image).or_default() |= space == ColorSpace::Srgb;
    }
    let mut compressed = Vec::new();
    for ImageRecord { id, name, file } in &images {
        let (Some(format), Some(&is_srgb)) = (textures, is_srgb.get(id)) else { continue };
        // Files that cannot be read show as magenta in games, like in the editor.
        if !Texture::saves_memory(file.size()) || file.decode().is_err() {
            continue;
        }
        let name = format!("Image {name}");
        let key = key("image", &(hash(file.data()), is_srgb, format.name()));
        let key = key.map_err(failed(&name))?;
        jobs.push(Job { name, key, input: Input::Image { file, is_srgb, format } });
        compressed.push(*id);
    }

    let done = run(&jobs, cache, messages, cancel)?;
    let mut pak = PakWriter::default();
    let mut add = |kind: &str, data: Arc<[u8]>| {
        let entry = names::asset(kind, &hash(&data));
        pak.add(entry.clone(), data);
        entry
    };
    let mut results = done.iter().map(|d| d.data.clone());
    let primitives: Vec<_> = results.by_ref().take(Primitive::ALL.len()).collect();
    let baked: BTreeMap<_, _> = shapes
        .into_iter()
        .zip(results.by_ref())
        .map(|(shape, data)| (shape, add("meshes", data)))
        .collect();
    let shaders = graphs.iter().zip(results.by_ref());
    let shaders = shaders.map(|(g, data)| (g.id, add("shaders", data))).collect();
    let textures: BTreeMap<_, _> = compressed.into_iter().zip(results).collect();

    let sounds = std::mem::take(&mut document.sounds);
    let splats = std::mem::take(&mut document.splats);
    // Games only need what was made of OpenUSD files and of those of linked programs.
    document.layers.clear();
    document.links.clear();
    document.entities.iter_mut().for_each(|r| r.entity.usd = None);
    document.version = document.version.min(7);
    let rigs = std::mem::take(&mut document.rigs);
    let (text, visual): (Vec<_>, Vec<_>) = std::mem::take(&mut document.scripts)
        .into_iter()
        .partition(|s| matches!(s.source, ScriptSource::Code { .. }));
    document.scripts = visual;
    let mut store = |kind: &str, id: u64, name: String, data: &[u8]| Stored {
        id,
        name,
        entry: add(kind, data.into()),
    };
    let scene = CookedScene {
        document,
        meshes: meshes.of_entities.iter().map(|(id, s)| (*id, baked[s].clone())).collect(),
        images: images
            .iter()
            .map(|i| {
                let data = textures.get(&i.id).map_or(i.file.data(), |t| t);
                store("images", i.id.0, i.name.clone(), data)
            })
            .collect(),
        sounds: sounds
            .into_iter()
            .map(|s| store("sounds", s.id.0, s.name, s.file.data()))
            .collect(),
        splats: splats
            .into_iter()
            .map(|s| store("splats", s.id.0, s.name, bytemuck::cast_slice(s.cloud.splats())))
            .collect(),
        shaders,
        rigs: rigs.into_iter().map(|r| store("rigs", r.id.0, r.name, &r.rig.to_bytes())).collect(),
        scripts: text
            .into_iter()
            .filter_map(|s| match &s.source {
                ScriptSource::Code { code } => {
                    Some(store("scripts", s.id.0, s.name.clone(), code.as_bytes()))
                }
                ScriptSource::Graph { .. } => None,
            })
            .collect(),
    };
    let to_json = |what: &str, value: serde_json::Result<Vec<u8>>| {
        value.map_err(|e| failed(what)(e.to_string()))
    };
    for (primitive, data) in Primitive::ALL.into_iter().zip(primitives) {
        pak.add(names::primitive(primitive), data);
    }
    pak.add(START_SCENE, to_json("The scene", serde_json::to_vec(&scene))?);
    let manifest = Manifest {
        title: title.to_owned(),
        start_scene: START_SCENE.to_owned(),
        scenes: vec![START_SCENE.to_owned()],
    };
    pak.add(names::MANIFEST, to_json("The game", serde_json::to_vec(&manifest))?);

    let (mut made, mut reused) = (Vec::new(), Vec::new());
    for (job, done) in jobs.iter().zip(&done) {
        if done.reused { &mut reused } else { &mut made }.push(job.name.clone());
    }
    Ok(Cooked { pak: pak.finish(), made, reused })
}

struct Done {
    data: Arc<[u8]>,
    reused: bool,
}

/// Does the jobs on all processors but one. The results are in the order of the jobs.
fn run(
    jobs: &[Job<'_>],
    cache: &Path,
    messages: &Sender<String>,
    cancel: &AtomicBool,
) -> Result<Vec<Done>, CookError> {
    let unusable = |error| CookError::Cache { path: cache.to_owned(), error };
    std::fs::create_dir_all(cache).map_err(unusable)?;
    let next = AtomicUsize::new(0);
    let work = || {
        let mut results = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(job) = jobs.get(index) else { return results };
            if cancel.load(Ordering::Relaxed) {
                results.push((index, Err(CookError::Cancelled)));
                return results;
            }
            results.push((index, finish(job, cache, messages)));
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1));
    let threads = threads.clamp(1, jobs.len().max(1));
    let mut results: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        let results = workers
            .into_iter()
            .map(|w| w.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
        results.flatten().collect()
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

fn finish(job: &Job<'_>, cache: &Path, messages: &Sender<String>) -> Result<Done, CookError> {
    let path = cache.join(&job.key);
    if let Some(data) = read(&path) {
        return Ok(Done { data, reused: true });
    }
    // Nobody has to listen.
    let _ = messages.send(format!("Preparing: {}", job.name));
    let data = job.run().map_err(failed(&job.name))?;
    if let Input::Image { file, .. } = &job.input
        && let Some(quality) = visible_loss(file, &data)
    {
        let name = &job.name;
        let _ = messages.send(format!("{name} loses detail when compressed ({quality:.0} dB)"));
    }
    write(&path, &data).map_err(|error| CookError::Cache { path, error })?;
    Ok(Done { data: data.into(), reused: false })
}

const HASH: usize = 64;

/// Files begin with the hash of the rest, so damaged ones are made again.
fn read(path: &Path) -> Option<Arc<[u8]>> {
    let file = std::fs::read(path).ok()?;
    let (sum, data) = file.split_at_checked(HASH)?;
    (hash(data).as_bytes() == sum).then(|| data.into())
}

/// Other exports may use the same cache at the same time, so files appear complete.
fn write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_extension(format!("{}-{count}.tmp", std::process::id()));
    let result = std::fs::write(&temporary, [hash(data).as_bytes(), data].concat())
        .and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}
