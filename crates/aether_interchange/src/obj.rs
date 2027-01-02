//! Wavefront OBJ with its materials (MTL).

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

use aether_asset::SurfaceMode;
use aether_dcc::glb::GlbMaterial;
use glam::{Vec2, Vec3};

use crate::model::{Mesh, Node, Surface};
use crate::text::{Names, decode, float, floats, plain};
use crate::{Error, Images, Model, Source, textures};

#[derive(Default)]
struct Part {
    name: String,
    mesh: Mesh,
    /// Numbers of the points in the mesh, by those in the file.
    points: HashMap<usize, u32>,
    materials: Vec<Option<usize>>,
    has_normals: bool,
    is_smooth: bool,
}

/// Numbers start at 1; negative ones count from the end.
fn index(word: &str, count: usize) -> Result<usize, Error> {
    let bad = || Error::damaged(format!("{word:?} points nowhere"));
    let i: i64 = word.parse().map_err(|_| bad())?;
    let i = if i < 0 { count as i64 + i } else { i - 1 };
    usize::try_from(i).ok().filter(|&i| i < count).ok_or_else(bad)
}

pub(crate) fn read(source: &Source<'_>) -> Result<Model, Error> {
    let text = decode(source.data).replace("\\\r\n", " ").replace("\\\n", " ");
    let mut model = Model::default();
    let mut images = Images::new(source);
    let (mut points, mut uvs, mut normals) = (Vec::new(), Vec::new(), Vec::new());
    let mut known: HashMap<String, usize> = HashMap::new();
    let mut parts: Vec<Part> = Vec::new();
    let mut name = source.stem().to_owned();
    let mut has_objects = false;
    let mut is_new = true;
    let (mut material, mut is_smooth, mut skipped) = (None, false, 0);
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let mut words = rest.split_whitespace();
        match key {
            "v" => points.push(Vec3::from(floats(&mut words)?)),
            "vt" => {
                let u = float(words.next().unwrap_or("0"))?;
                uvs.push(Vec2::new(u, float(words.next().unwrap_or("0"))?));
            }
            "vn" => normals.push(Vec3::from(floats(&mut words)?)),
            // Groups only matter in files without objects.
            "o" | "g" if key == "o" || !has_objects => {
                has_objects |= key == "o";
                name = if rest.trim().is_empty() { source.stem() } else { rest.trim() }.to_owned();
                is_new = true;
            }
            "s" => is_smooth = !matches!(rest.trim(), "off" | "0"),
            "usemtl" => {
                let name = rest.trim();
                material = known.get(name).copied();
                if material.is_none() && !name.is_empty() {
                    // Without the MTL file, the name is still worth keeping.
                    known.insert(name.to_owned(), model.materials.len());
                    material = Some(model.materials.len());
                    model
                        .materials
                        .push(Surface { name: name.to_owned(), values: GlbMaterial::default() });
                }
            }
            "mtllib" => match source.find(rest.trim()) {
                Some((path, data)) => {
                    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
                    read_materials(&decode(&data), folder, &mut images, &mut model, &mut known)?;
                }
                None => {
                    model.warnings.push(format!("the materials {} were not found", rest.trim()))
                }
            },
            "f" => {
                if is_new {
                    parts.push(Part { name: name.clone(), ..Part::default() });
                    is_new = false;
                }
                let Some(part) = parts.last_mut() else { continue };
                let mut corners = Vec::new();
                for word in words {
                    let mut numbers = word.split('/');
                    let point = index(numbers.next().unwrap_or(""), points.len())?;
                    let next = part.mesh.points.len() as u32;
                    let place = *part.points.entry(point).or_insert(next);
                    if place == next {
                        part.mesh.points.push(points[point]);
                    }
                    corners.push(place);
                    let uv = numbers.next().filter(|w| !w.is_empty());
                    let uv = uv.map(|w| index(w, uvs.len())).transpose()?;
                    part.mesh.uvs.push(uv.map_or(Vec2::ZERO, |i| uvs[i]));
                    let normal = numbers.next().filter(|w| !w.is_empty());
                    let normal = normal.map(|w| index(w, normals.len())).transpose()?;
                    part.has_normals |= normal.is_some();
                    part.mesh.normals.push(normal.map_or(Vec3::ZERO, |i| normals[i]));
                }
                part.is_smooth |= is_smooth;
                part.mesh.push_face(corners);
                let slot = part.materials.iter().position(|m| *m == material);
                let slot = slot.unwrap_or_else(|| {
                    part.materials.push(material);
                    part.materials.len() - 1
                });
                part.mesh.slots.push(slot as u32);
            }
            "l" | "p" | "curv" | "curv2" | "surf" => skipped += 1,
            _ => {}
        }
    }
    if skipped > 0 {
        model.warnings.push(format!("{skipped} lines, points and curves were left out"));
    }
    for mut part in parts {
        if !part.has_normals {
            part.mesh.normals.clear();
            if part.is_smooth {
                part.mesh.smooth();
            }
        }
        let mut node = Node::new(part.name, None);
        node.mesh = Some(Arc::new(part.mesh));
        node.materials = part.materials;
        model.nodes.push(node);
    }
    if model.nodes.is_empty() {
        return Err(Error::damaged("it has no faces"));
    }
    Ok(model)
}

/// The path at the end of a line, after options such as `-bm 0.5`, and that number.
fn map_path(rest: &str) -> (String, f32) {
    let mut words = rest.split_whitespace().peekable();
    let mut strength = 1.0;
    while let Some(option) = words.next_if(|w| w.starts_with('-') && w.len() > 1) {
        let numbers = match option {
            "-o" | "-s" | "-t" => 3,
            "-mm" => 2,
            _ => 1,
        };
        for _ in 0..numbers {
            let is_free = matches!(option, "-o" | "-s" | "-t");
            let Some(word) = words.next_if(|w| !is_free || w.parse::<f32>().is_ok()) else {
                break;
            };
            if option == "-bm" {
                strength = word.parse().unwrap_or(1.0);
            }
        }
    }
    (words.collect::<Vec<_>>().join(" "), strength)
}

#[derive(Default)]
struct Maps {
    roughness: Option<usize>,
    metallic: Option<usize>,
    opacity: Option<usize>,
}

fn read_materials(
    text: &str,
    folder: &str,
    images: &mut Images<'_>,
    model: &mut Model,
    known: &mut HashMap<String, usize>,
) -> Result<(), Error> {
    let first = model.materials.len();
    let mut maps: Vec<Maps> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        if key == "newmtl" {
            let name = rest.trim().to_owned();
            known.insert(name.clone(), model.materials.len());
            model.materials.push(Surface { name, values: GlbMaterial::default() });
            maps.push(Maps::default());
            continue;
        }
        let at = model.materials.len().wrapping_sub(1);
        let Some(maps) = maps.last_mut() else { continue };
        let mut words = rest.split_whitespace();
        let mut image = |model: &mut Model| {
            let (path, strength) = map_path(rest);
            let path = if folder.is_empty() { path } else { format!("{folder}/{path}") };
            (images.load(model, &path), strength)
        };
        let is_first = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        match key {
            "Kd" => {
                let color = Vec3::from(floats(&mut words)?).map(is_first);
                model.materials[at].values.base_color = color;
            }
            "Ke" => {
                let color = Vec3::from(floats(&mut words)?).max(Vec3::ZERO);
                let peak = color.max_element().max(1.0);
                let values = &mut model.materials[at].values;
                (values.emissive, values.emissive_strength) = (color / peak, peak);
            }
            "Ns" => {
                let shine = float(words.next().unwrap_or("0"))?.max(0.0);
                model.materials[at].values.roughness = is_first((2.0 / (shine + 2.0)).sqrt());
            }
            "Pr" => model.materials[at].values.roughness = is_first(floats::<1>(&mut words)?[0]),
            "Pm" => model.materials[at].values.metallic = is_first(floats::<1>(&mut words)?[0]),
            // Some programs write how see-through it is instead.
            "d" | "Tr" => {
                let v = is_first(floats::<1>(&mut words)?[0]);
                model.materials[at].values.opacity = if key == "d" { v } else { 1.0 - v };
            }
            "map_d" => maps.opacity = image(model).0,
            "map_Kd" => {
                let image = image(model).0;
                let values = &mut model.materials[at].values;
                values.textures.base_color = image;
                // Some programs leave the colour black next to a texture.
                if values.base_color == Vec3::ZERO {
                    values.base_color = Vec3::ONE;
                }
            }
            "map_Ke" => {
                let image = image(model).0;
                let values = &mut model.materials[at].values;
                values.textures.emissive = image;
                if values.emissive == Vec3::ZERO {
                    values.emissive = Vec3::ONE;
                }
            }
            "map_Pr" => maps.roughness = image(model).0,
            "map_Pm" => maps.metallic = image(model).0,
            "norm" | "map_Bump" | "map_bump" | "bump" => {
                let (image, strength) = image(model);
                let values = &mut model.materials[at].values;
                (values.textures.normal, values.normal_scale) = (image, strength);
            }
            _ => {}
        }
    }
    for (i, maps) in maps.into_iter().enumerate() {
        model.join_maps(first + i, maps.roughness, maps.metallic);
        let values = &mut model.materials[first + i].values;
        if values.opacity < 1.0 || maps.opacity.is_some() {
            values.surface = SurfaceMode::Blend;
        }
        model.join_opacity(first + i, maps.opacity.map(|image| (image, 0)));
    }
    Ok(())
}

pub(crate) fn write(
    model: &Model,
    stem: &str,
    warnings: &mut Vec<String>,
) -> Result<Vec<(String, Vec<u8>)>, Error> {
    model.warn_still(warnings, "OBJ");
    model.warn_corners(warnings, "OBJ", false);
    let mut out = format!("# Aether Engine\nmtllib {stem}.mtl\n");
    let mut names = Names::default();
    let surfaces: Vec<String> =
        model.materials.iter().map(|m| names.free(plain(&m.name))).collect();
    let (mut points, mut corners) = (1, 1);
    // Writing to a string cannot fail.
    for shown in model.shown_meshes() {
        let mesh = &shown.mesh;
        let _ = writeln!(out, "o {}", model.nodes[shown.node].name.replace(['\n', '\r'], " "));
        for p in &mesh.points {
            let _ = writeln!(out, "v {} {} {}", p.x, p.y, p.z);
        }
        for uv in &mesh.uvs {
            let _ = writeln!(out, "vt {} {}", uv.x, uv.y);
        }
        for n in &mesh.normals {
            let _ = writeln!(out, "vn {} {} {}", n.x, n.y, n.z);
        }
        let mut current = None;
        for (f, range) in mesh.faces().enumerate() {
            let material = shown.materials.get(mesh.slot(f)).copied().flatten();
            if current != Some(material) {
                current = Some(material);
                if let Some(name) = material.and_then(|m| surfaces.get(m)) {
                    let _ = writeln!(out, "usemtl {name}");
                }
            }
            out.push('f');
            for c in range {
                let (point, corner) = (points + mesh.corners[c] as usize, corners + c);
                let _ = match (mesh.uvs.is_empty(), mesh.normals.is_empty()) {
                    (true, true) => write!(out, " {point}"),
                    (false, true) => write!(out, " {point}/{corner}"),
                    (true, false) => write!(out, " {point}//{corner}"),
                    (false, false) => write!(out, " {point}/{corner}/{corner}"),
                };
            }
            out.push('\n');
        }
        points += mesh.points.len();
        corners += mesh.corners.len();
    }
    if points == 1 {
        return Err(Error::Empty);
    }
    let mut files = Vec::new();
    let mut lib = "# Aether Engine\n".to_owned();
    let mut image_files = ImageFiles::new(model, stem);
    for (name, surface) in surfaces.iter().zip(&model.materials) {
        let m = &surface.values;
        let [r, g, b] = m.base_color.to_array();
        let e = m.emissive * m.emissive_strength;
        // The old value, for programs that do not know roughness.
        let shine = (2.0 / m.roughness.max(0.045).powi(2) - 2.0).clamp(0.0, 1000.0);
        let _ = write!(
            lib,
            "\nnewmtl {name}\nKd {r} {g} {b}\nKe {} {} {}\nNs {shine}\nPr {}\nPm {}\nd {}\nillum 2\n",
            e.x,
            e.y,
            e.z,
            m.roughness,
            m.metallic,
            if m.surface.is_opaque() { 1.0 } else { m.opacity }
        );
        if matches!(m.surface, SurfaceMode::Mask { .. }) {
            warnings.push(format!("{name}: OBJ cannot cut surfaces out, so it became see-through"));
        }
        let t = &m.textures;
        let on = t.on_second;
        if on.base_color || on.metallic_roughness || on.emissive || on.normal {
            warnings.push(format!("{name}: images on the second set of UVs moved to the first"));
        }
        let alpha = t.base_color.filter(|_| !m.surface.is_opaque());
        for (key, image, channel) in [
            ("map_Kd", t.base_color, None),
            ("map_d", alpha, Some(3)),
            ("map_Pr", t.metallic_roughness, Some(1)),
            ("map_Pm", t.metallic_roughness, Some(2)),
            ("map_Ke", t.emissive, None),
        ] {
            if let Some(file) = image.and_then(|i| image_files.add(i, channel)) {
                let _ = writeln!(lib, "{key} {file}");
            }
        }
        if let Some(file) = t.normal.and_then(|i| image_files.add(i, None)) {
            let _ = writeln!(lib, "norm -bm {} {file}", m.normal_scale);
        }
        if t.occlusion.is_some() {
            warnings.push(format!("{name}: OBJ has no ambient occlusion"));
        }
    }
    files.push((format!("{stem}.obj"), out.into_bytes()));
    files.push((format!("{stem}.mtl"), lib.into_bytes()));
    files.extend(image_files.files);
    Ok(files)
}

/// Images of a model as files next to the main one, each written once.
pub(crate) struct ImageFiles<'a> {
    model: &'a Model,
    stem: String,
    names: Names,
    known: HashMap<(usize, Option<usize>), String>,
    pub files: Vec<(String, Vec<u8>)>,
}

impl<'a> ImageFiles<'a> {
    pub fn new(model: &'a Model, stem: &str) -> Self {
        let (names, known, files) = Default::default();
        Self { model, stem: plain(stem), names, known, files }
    }

    /// The name of the file with an image, or with one channel of it.
    pub fn add(&mut self, image: usize, channel: Option<usize>) -> Option<String> {
        if let Some(name) = self.known.get(&(image, channel)) {
            return Some(name.clone());
        }
        let from = self.model.images.get(image)?;
        let file = match channel {
            Some(c) => textures::channel(&from.file, c).ok()?,
            None => from.file.clone(),
        };
        let end = if file.mime_type() == "image/png" { "png" } else { "jpg" };
        let part = ["_ao", "_roughness", "_metallic", "_opacity"];
        let part = channel.and_then(|c| part.get(c)).copied().unwrap_or("");
        let name = self.names.free(format!("{}_{}{part}", self.stem, plain(&from.name)));
        let name = format!("{name}.{end}");
        self.files.push((name.clone(), file.data().to_vec()));
        self.known.insert((image, channel), name.clone());
        Some(name)
    }
}
