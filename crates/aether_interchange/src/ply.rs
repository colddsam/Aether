//! PLY with polygons, points or Gaussian splats.

use std::collections::HashMap;
use std::sync::Arc;

use aether_asset::SurfaceMode;
use aether_core::SplatCloud;
use aether_dcc::glb::GlbMaterial;
use glam::{Vec2, Vec3, Vec4};

use crate::model::{Mesh, Node, Surface};
use crate::points::{self, Dot};
use crate::textures::{decode_srgb, encode_srgb};
use crate::{Error, Model};

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Ascii,
    Little,
    Big,
}

#[derive(Clone, Copy)]
enum Number {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Number {
    fn named(name: &str) -> Result<Self, Error> {
        Ok(match name {
            "char" | "int8" => Self::I8,
            "uchar" | "uint8" => Self::U8,
            "short" | "int16" => Self::I16,
            "ushort" | "uint16" => Self::U16,
            "int" | "int32" => Self::I32,
            "uint" | "uint32" => Self::U32,
            "float" | "float32" => Self::F32,
            "double" | "float64" => Self::F64,
            _ => return Err(Error::damaged(format!("the type {name} is unknown"))),
        })
    }

    /// What colours of this type are divided by.
    fn full(self) -> f64 {
        match self {
            Self::I8 | Self::U8 => 255.0,
            Self::I16 | Self::U16 => 65535.0,
            _ => 1.0,
        }
    }
}

struct Reader<'a> {
    rest: &'a [u8],
    encoding: Encoding,
}

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (first, rest) =
            self.rest.split_first_chunk::<N>().ok_or_else(|| Error::damaged("it is cut off"))?;
        self.rest = rest;
        let mut out = *first;
        if self.encoding == Encoding::Big {
            out.reverse();
        }
        Ok(out)
    }

    fn number(&mut self, ty: Number) -> Result<f64, Error> {
        if self.encoding == Encoding::Ascii {
            let rest = self.rest.trim_ascii_start();
            let end = rest.iter().position(u8::is_ascii_whitespace).unwrap_or(rest.len());
            let (word, rest) = rest.split_at(end);
            self.rest = rest;
            let word = std::str::from_utf8(word).ok().and_then(|w| w.parse().ok());
            return word.ok_or_else(|| Error::damaged("a number is missing"));
        }
        Ok(match ty {
            Number::I8 => i8::from_le_bytes(self.bytes()?).into(),
            Number::U8 => u8::from_le_bytes(self.bytes()?).into(),
            Number::I16 => i16::from_le_bytes(self.bytes()?).into(),
            Number::U16 => u16::from_le_bytes(self.bytes()?).into(),
            Number::I32 => i32::from_le_bytes(self.bytes()?).into(),
            Number::U32 => u32::from_le_bytes(self.bytes()?).into(),
            Number::F32 => f32::from_le_bytes(self.bytes()?).into(),
            Number::F64 => f64::from_le_bytes(self.bytes()?),
        })
    }
}

struct Property {
    name: String,
    ty: Number,
    /// The type of the length, for lists.
    list: Option<Number>,
}

struct Element {
    name: String,
    count: usize,
    properties: Vec<Property>,
}

fn read_header(data: &[u8]) -> Result<(Encoding, Vec<Element>, &[u8]), Error> {
    let bad = || Error::damaged("its header is not complete");
    let end = data.windows(10).take(1 << 20).position(|w| w == b"end_header").ok_or_else(bad)?;
    let header = std::str::from_utf8(&data[..end]).map_err(Error::damaged)?;
    let line = data[end..].iter().position(|b| *b == b'\n').ok_or_else(bad)?;
    let mut encoding = Encoding::Ascii;
    let mut elements: Vec<Element> = Vec::new();
    for line in header.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match *words.as_slice() {
            ["format", format, ..] => {
                encoding = match format {
                    "ascii" => Encoding::Ascii,
                    "binary_little_endian" => Encoding::Little,
                    "binary_big_endian" => Encoding::Big,
                    _ => return Err(Error::damaged(format!("the encoding {format} is unknown"))),
                };
            }
            ["element", name, count] => elements.push(Element {
                name: name.to_owned(),
                count: count.parse().map_err(Error::damaged)?,
                properties: Vec::new(),
            }),
            ["property", "list", length, ty, name] => {
                elements.last_mut().ok_or_else(bad)?.properties.push(Property {
                    name: name.to_owned(),
                    ty: Number::named(ty)?,
                    list: Some(Number::named(length)?),
                });
            }
            ["property", ty, name] => elements
                .last_mut()
                .ok_or_else(bad)?
                .properties
                .push(Property { name: name.to_owned(), ty: Number::named(ty)?, list: None }),
            _ => {}
        }
    }
    Ok((encoding, elements, &data[end + line + 1..]))
}

/// Where the known numbers of a vertex are.
const COLUMNS: [&[&str]; 12] = [
    &["x"],
    &["y"],
    &["z"],
    &["nx"],
    &["ny"],
    &["nz"],
    &["s", "u", "texture_u", "s0"],
    &["t", "v", "texture_v", "t0"],
    &["red", "r", "diffuse_red"],
    &["green", "g", "diffuse_green"],
    &["blue", "b", "diffuse_blue"],
    &["alpha", "a"],
];

pub(crate) fn read(data: &[u8], name: &str) -> Result<Model, Error> {
    if !data.starts_with(b"ply") {
        return Err(Error::damaged("it is not a PLY file"));
    }
    let (encoding, elements, rest) = read_header(data)?;
    let vertex = elements.iter().find(|e| e.name == "vertex");
    if vertex.is_some_and(|v| v.properties.iter().any(|p| p.name == "f_dc_0"))
        || elements.iter().any(|e| e.name == "chunk")
    {
        return points::read_splats(data, name);
    }
    let mut reader = Reader { rest, encoding };
    let mut vertices: Vec<[f64; 12]> = Vec::new();
    let mut has = [false; 12];
    let mut mesh = Mesh::default();
    let mut face_uvs: Vec<Vec2> = Vec::new();
    for element in &elements {
        // Nothing takes less than a byte, so counts cannot ask for more than the file has.
        if element.count > reader.rest.len() && !element.properties.is_empty() {
            return Err(Error::damaged("it is cut off"));
        }
        let columns: Vec<Option<usize>> = element
            .properties
            .iter()
            .map(|p| COLUMNS.iter().position(|names| names.contains(&p.name.as_str())))
            .collect();
        let is_vertex = element.name == "vertex";
        if is_vertex {
            columns.iter().flatten().for_each(|&c| has[c] = true);
        }
        for _ in 0..if element.properties.is_empty() { 0 } else { element.count } {
            let mut vertex = [0.0; 12];
            vertex[11] = 1.0;
            let (mut corners, mut uvs) = (None, Vec::new());
            for (property, column) in element.properties.iter().zip(&columns) {
                let Some(length) = property.list else {
                    let value = reader.number(property.ty)?;
                    if let Some(c) = column.filter(|_| is_vertex) {
                        vertex[c] = if c >= 8 { value / property.ty.full() } else { value };
                    }
                    continue;
                };
                let length = reader.number(length)?;
                if !(0.0..=reader.rest.len() as f64).contains(&length) {
                    return Err(Error::damaged("a list is longer than the file"));
                }
                let values: Result<Vec<f64>, Error> =
                    (0..length as usize).map(|_| reader.number(property.ty)).collect();
                match property.name.as_str() {
                    "vertex_indices" | "vertex_index" => corners = Some(values?),
                    "texcoord" => uvs = values?,
                    _ => _ = values?,
                }
            }
            if is_vertex {
                vertices.push(vertex);
            } else if let Some(corners) = corners.filter(|_| element.name == "face") {
                if corners.iter().any(|&c| c < 0.0 || c >= f64::from(u32::MAX)) {
                    return Err(Error::damaged("a face points nowhere"));
                }
                if uvs.len() == corners.len() * 2 {
                    let uvs = uvs.as_chunks::<2>().0;
                    face_uvs.extend(uvs.iter().map(|uv| Vec2::new(uv[0] as f32, uv[1] as f32)));
                }
                mesh.push_face(corners.into_iter().map(|c| c as u32));
            }
        }
    }
    if !(has[0] && has[1] && has[2]) || vertices.is_empty() {
        return Err(Error::damaged("its vertices have no positions"));
    }
    if mesh.sizes.is_empty() {
        let dots = vertices.iter().map(|v| Dot {
            position: [v[0], v[1], v[2]],
            color: if has[8] {
                [v[8], v[9], v[10], v[11]].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
            } else {
                [200, 200, 200, 255]
            },
        });
        return points::model(dots.collect(), name, false);
    }
    if mesh.corners.iter().any(|&c| c as usize >= vertices.len()) {
        return Err(Error::damaged("a face points nowhere"));
    }
    // Files split vertices where normals or texture places differ; here corners have those.
    let float3 = |v: &[f64]| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32);
    let mut known: HashMap<[u32; 3], u32> = HashMap::new();
    let welded: Vec<u32> = vertices
        .iter()
        .map(|v| {
            let p = float3(v) + Vec3::ZERO;
            *known.entry(p.to_array().map(f32::to_bits)).or_insert_with(|| {
                mesh.points.push(p);
                mesh.points.len() as u32 - 1
            })
        })
        .collect();
    let corner = |c: &u32| &vertices[*c as usize];
    if has[3] && has[4] && has[5] {
        mesh.normals = mesh.corners.iter().map(|c| float3(&corner(c)[3..])).collect();
    }
    if face_uvs.len() == mesh.corners.len() {
        mesh.uvs = face_uvs;
    } else if has[6] && has[7] {
        let uv = |v: &[f64; 12]| Vec2::new(v[6] as f32, v[7] as f32);
        mesh.uvs = mesh.corners.iter().map(|c| uv(corner(c))).collect();
    }
    let mut model = Model::default();
    let mut node = Node::new(name, None);
    if has[8] && has[9] && has[10] {
        let color = |v: &[f64; 12]| {
            let [r, g, b, a] = [v[8], v[9], v[10], v[11]].map(|v| v.clamp(0.0, 1.0) as f32);
            Vec4::new(decode_srgb(r), decode_srgb(g), decode_srgb(b), a)
        };
        mesh.colors = mesh.corners.iter().map(|c| color(corner(c))).collect();
        let is_clear = mesh.colors.iter().any(|c| c.w < 1.0);
        let values = GlbMaterial {
            base_color: Vec3::ONE,
            vertex_colors: true,
            surface: if is_clear { SurfaceMode::Blend } else { SurfaceMode::Opaque },
            ..GlbMaterial::default()
        };
        model.materials.push(Surface { name: name.to_owned(), values });
        node.materials = vec![Some(0)];
    }
    mesh.corners.iter_mut().for_each(|c| *c = welded[*c as usize]);
    node.mesh = Some(Arc::new(mesh));
    model.nodes.push(node);
    Ok(model)
}

pub(crate) fn write(model: &Model, warnings: &mut Vec<String>) -> Result<Vec<u8>, Error> {
    let meshes = model.shown_meshes();
    if meshes.is_empty() {
        return write_points(&points::dots(model)?);
    }
    model.warn_still(warnings, "PLY");
    model.warn_corners(warnings, "PLY", true);
    if !model.materials.is_empty() {
        warnings.push("PLY has no materials".to_owned());
    }
    let mut vertices: Vec<u8> = Vec::new();
    let has_colors = meshes.iter().any(|m| !m.mesh.colors.is_empty());
    let mut known: HashMap<([u32; 8], [u8; 4]), u32> = HashMap::new();
    let mut faces: Vec<u8> = Vec::new();
    let mut count = 0u32;
    for shown in &meshes {
        let mesh = &shown.mesh;
        for range in mesh.faces() {
            count += 1;
            // Longer lists than 255 need another type for their length.
            faces.extend((range.len() as u32).to_le_bytes());
            for c in range {
                let [x, y, z] = mesh.points[mesh.corners[c] as usize].to_array();
                let [nx, ny, nz] = mesh.normals.get(c).copied().unwrap_or(Vec3::Y).to_array();
                let [u, v] = mesh.uvs.get(c).copied().unwrap_or(Vec2::ZERO).to_array();
                let key = [x, y, z, nx, ny, nz, u, v];
                let next = known.len() as u32;
                let [r, g, b, a] = mesh.colors.get(c).copied().unwrap_or(Vec4::ONE).to_array();
                let color = [encode_srgb(r), encode_srgb(g), encode_srgb(b), a]
                    .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                let number = *known.entry((key.map(f32::to_bits), color)).or_insert(next);
                if number == next {
                    key.iter().for_each(|v| vertices.extend(v.to_le_bytes()));
                    if has_colors {
                        vertices.extend(color);
                    }
                }
                faces.extend(number.to_le_bytes());
            }
        }
    }
    let mut out = format!(
        "ply\nformat binary_little_endian 1.0\ncomment Aether Engine\nelement vertex {}\n{}{}\
         element face {count}\nproperty list uint uint vertex_indices\nend_header\n",
        known.len(),
        ["x", "y", "z", "nx", "ny", "nz", "s", "t"]
            .map(|p| format!("property float {p}\n"))
            .concat(),
        if has_colors {
            "property uchar red\nproperty uchar green\nproperty uchar blue\nproperty uchar alpha\n"
        } else {
            ""
        },
    )
    .into_bytes();
    out.extend(vertices);
    out.extend(faces);
    Ok(out)
}

fn write_points(dots: &[Dot]) -> Result<Vec<u8>, Error> {
    let mut out = format!(
        "ply\nformat binary_little_endian 1.0\ncomment Aether Engine\nelement vertex {}\n\
         property double x\nproperty double y\nproperty double z\nproperty uchar red\n\
         property uchar green\nproperty uchar blue\nproperty uchar alpha\nend_header\n",
        dots.len()
    )
    .into_bytes();
    for dot in dots {
        dot.position.iter().for_each(|v| out.extend(v.to_le_bytes()));
        out.extend(dot.color);
    }
    Ok(out)
}

/// Whether a PLY file holds splats that were trained, which have Y pointing down.
pub(crate) fn has_trained_splats(data: &[u8]) -> bool {
    SplatCloud::from_file(data).is_ok()
}
