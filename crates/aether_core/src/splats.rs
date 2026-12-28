//! Captured scenes made of soft, coloured ellipsoids (3D Gaussian splatting), and the files
//! that hold them.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytemuck::{Pod, Zeroable};
use glam::{Quat, Vec3};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::command::EngineCommand;
use crate::components::{EntityDesc, EntityId, Transform};
use crate::scene::{Aabb, Scene};

/// Identifies a capture of the scene. Several entities can show the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct SplatId(pub u64);

impl std::fmt::Display for SplatId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// One ellipsoid, laid out as in `.splat` files.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Splat {
    pub position: [f32; 3],
    /// Standard deviations along its own axes.
    pub scale: [f32; 3],
    /// 8-bit sRGB and opacity.
    pub color: [u8; 4],
    /// The quaternion's w, x, y and z, each from -1 to 1 as 0 to 255.
    pub rotation: [u8; 4],
}

impl Splat {
    pub fn new(position: Vec3, scale: Vec3, rotation: Quat, color: [u8; 4]) -> Self {
        let q = if rotation.length_squared() > 1e-12 && rotation.is_finite() {
            rotation.normalize()
        } else {
            Quat::IDENTITY
        };
        let rotation = [q.w, q.x, q.y, q.z].map(|v| (v * 128.0 + 128.0).round() as u8);
        Self { position: position.into(), scale: scale.into(), color, rotation }
    }

    /// Whether it can be drawn at all.
    fn is_usable(&self) -> bool {
        self.position.iter().all(|v| v.abs() < 1e9)
            && self.scale.iter().all(|v| (0.0..1e9).contains(v))
            && self.color[3] > 0
            && self.rotation != [128; 4]
    }
}

/// Coefficient of the constant spherical harmonic, which holds the base colour.
const CONSTANT_HARMONIC: f32 = 0.282_094_8;

/// The splats of a capture. Clones share the memory. Serialized as base64.
#[derive(Clone)]
pub struct SplatCloud {
    splats: Arc<[Splat]>,
    bounds: Aabb,
}

impl PartialEq for SplatCloud {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.splats, &other.splats) || self.splats == other.splats
    }
}

impl std::fmt::Debug for SplatCloud {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SplatCloud({} splats)", self.splats.len())
    }
}

impl SplatCloud {
    /// Leaves out splats that are invisible or not finite.
    pub fn new(mut splats: Vec<Splat>) -> Result<Self, String> {
        splats.retain(Splat::is_usable);
        if splats.is_empty() {
            return Err("the file has no visible splats".to_owned());
        }
        if u32::try_from(splats.len()).is_err() {
            return Err("the file has too many splats".to_owned());
        }
        let bounds = usual_bounds(&splats);
        Ok(Self { splats: splats.into(), bounds })
    }

    /// Reads a `.ply` file with Gaussian splats, or a `.splat` file.
    pub fn from_file(data: &[u8]) -> Result<Self, String> {
        if data.starts_with(b"ply\n") || data.starts_with(b"ply\r\n") {
            read_ply(data)
        } else {
            read_raw(data)
        }
    }

    pub fn splats(&self) -> &[Splat] {
        &self.splats
    }
    /// Where the splats are. Of large captures the outermost 1% on each side do not count,
    /// since most have strays far away.
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }
    pub fn bytes(&self) -> usize {
        size_of_val(&*self.splats)
    }
    /// Identifies the content cheaply: equal for clones, different for other live captures.
    pub fn address(&self) -> usize {
        self.splats.as_ptr() as usize
    }
}

fn usual_bounds(splats: &[Splat]) -> Aabb {
    let strays = splats.len() / 100;
    let mut bounds = Aabb::EMPTY;
    let mut values = Vec::with_capacity(splats.len());
    for axis in 0..3 {
        values.clear();
        values.extend(splats.iter().map(|s| s.position[axis]));
        let last = values.len() - 1;
        bounds.min[axis] = *values.select_nth_unstable_by(strays, f32::total_cmp).1;
        bounds.max[axis] = *values.select_nth_unstable_by(last - strays, f32::total_cmp).1;
    }
    bounds
}

fn read_raw(data: &[u8]) -> Result<SplatCloud, String> {
    if data.is_empty() || !data.len().is_multiple_of(size_of::<Splat>()) {
        return Err("this is neither a .ply nor a .splat file".to_owned());
    }
    // The data may start at any address, so splats are copied out one by one.
    let records = data.as_chunks::<{ size_of::<Splat>() }>().0;
    SplatCloud::new(records.iter().map(|r| bytemuck::pod_read_unaligned(r)).collect())
}

type Read = fn(&[u8]) -> f32;

/// Size in bytes of a PLY number, and how to read it.
fn number(ty: &str) -> Option<(usize, Read)> {
    Some(match ty {
        "char" | "int8" => (1, |b| f32::from(b[0] as i8)),
        "uchar" | "uint8" => (1, |b| f32::from(b[0])),
        "short" | "int16" => (2, |b| f32::from(i16::from_le_bytes([b[0], b[1]]))),
        "ushort" | "uint16" => (2, |b| f32::from(u16::from_le_bytes([b[0], b[1]]))),
        "int" | "int32" => (4, |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32),
        "uint" | "uint32" => (4, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32),
        "float" | "float32" => (4, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        "double" | "float64" => (8, |b| f64::from_le_bytes(std::array::from_fn(|i| b[i])) as f32),
        _ => return None,
    })
}

/// What trained captures store for each splat.
const PROPERTIES: [&str; 14] = [
    "x", "y", "z", "f_dc_0", "f_dc_1", "f_dc_2", "opacity", "scale_0", "scale_1", "scale_2",
    "rot_0", "rot_1", "rot_2", "rot_3",
];

fn read_ply(data: &[u8]) -> Result<SplatCloud, String> {
    const END: &[u8] = b"end_header";
    let end = data.windows(END.len()).take(1 << 20).position(|w| w == END);
    let end = end.ok_or("the .ply file has no complete header")?;
    let header =
        std::str::from_utf8(&data[..end]).map_err(|_| "the header of the .ply file is not text")?;
    let line_end = data[end..].iter().position(|b| *b == b'\n');
    let mut body = &data[end + line_end.ok_or("the .ply file ends after its header")? + 1..];

    // Finds the vertices; elements before them are skipped.
    let mut count = None;
    let mut stride = 0;
    let mut before = 0usize;
    let mut found: [Option<(usize, Read)>; 14] = [None; 14];
    let mut in_vertices = false;
    let mut current = 0usize;
    for line in header.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match *words.as_slice() {
            ["format", format, ..] if format != "binary_little_endian" => {
                return Err(format!(
                    "the .ply file is stored as {format}; only binary_little_endian is supported"
                ));
            }
            ["element", "chunk", _] => {
                return Err("this is a compressed .ply file, which is not supported; export it \
                            uncompressed or as .splat"
                    .to_owned());
            }
            ["element", name, n] => {
                in_vertices = name == "vertex";
                current = n.parse().map_err(|_| "the header of the .ply file is damaged")?;
                if in_vertices {
                    count = Some(current);
                }
            }
            ["property", "list", ..] if count.is_none() => {
                return Err("the .ply file has lists before its vertices".to_owned());
            }
            ["property", "list", ..] if in_vertices => {
                return Err("the vertices of the .ply file contain lists".to_owned());
            }
            ["property", "list", ..] => {}
            ["property", ty, name] => {
                let (size, read) =
                    number(ty).ok_or_else(|| format!("the .ply file uses an unknown type {ty}"))?;
                if in_vertices {
                    if let Some(i) = PROPERTIES.iter().position(|p| *p == name) {
                        found[i] = Some((stride, read));
                    }
                    stride += size;
                } else if count.is_none() {
                    before = size
                        .checked_mul(current)
                        .and_then(|bytes| before.checked_add(bytes))
                        .ok_or("the header of the .ply file is damaged")?;
                }
            }
            _ => {}
        }
    }
    let count = count.ok_or("the .ply file has no vertices")?;
    let mut columns = [(0, number("float").ok_or("")?.1); 14];
    for ((column, found), name) in columns.iter_mut().zip(found).zip(PROPERTIES) {
        *column = found.ok_or_else(|| {
            format!("this .ply file does not hold Gaussian splats: its vertices have no {name}")
        })?;
    }
    body = body.get(before..).ok_or("the .ply file is incomplete")?;
    let needed = count.checked_mul(stride).ok_or("the header of the .ply file is damaged")?;
    let body = body.get(..needed).ok_or_else(|| {
        let has = body.len() / stride.max(1);
        format!("the .ply file is incomplete: it has {has} of {count} splats")
    })?;

    let splats = body.chunks_exact(stride).map(|record| {
        let v = columns.map(|(offset, read)| read(&record[offset..]));
        let [x, y, z, r, g, b, opacity, s0, s1, s2, q0, q1, q2, q3] = v;
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let color = [r, g, b].map(|c| byte(0.5 + CONSTANT_HARMONIC * c));
        let alpha = byte(1.0 / (1.0 + (-opacity).exp()));
        Splat::new(
            Vec3::new(x, y, z),
            Vec3::new(s0.exp(), s1.exp(), s2.exp()),
            Quat::from_xyzw(q1, q2, q3, q0),
            [color[0], color[1], color[2], alpha],
        )
    });
    SplatCloud::new(splats.collect())
}

impl Serialize for SplatCloud {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytemuck::cast_slice::<_, u8>(&self.splats)))
    }
}

impl<'de> Deserialize<'de> for SplatCloud {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let text = String::deserialize(deserializer)?;
        read_raw(&STANDARD.decode(text).map_err(D::Error::custom)?).map_err(D::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for SplatCloud {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SplatCloud".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "The content of a .splat file, encoded as base64."
        })
    }
}

#[derive(Clone, Debug)]
pub struct SplatAsset {
    pub name: String,
    pub cloud: SplatCloud,
}

/// A capture as stored in scene files.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SplatRecord {
    pub id: SplatId,
    pub name: String,
    pub cloud: SplatCloud,
}

/// Turns captures upright: training tools have Y pointing down.
pub fn upright() -> Transform {
    Transform::IDENTITY.with_rotation(Quat::from_xyzw(1.0, 0.0, 0.0, 0.0))
}

/// A command that adds a capture and an entity that shows it.
pub fn import(
    scene: &Scene,
    file: &[u8],
    name: &str,
    transform: Transform,
    parent: Option<EntityId>,
) -> Result<EngineCommand, String> {
    let cloud = SplatCloud::from_file(file)?;
    let id = SplatId(scene.next_asset_id());
    let entity = EntityDesc { splats: Some(id), ..EntityDesc::empty(name) }.at(transform);
    Ok(EngineCommand::Batch {
        label: format!("Import {name}"),
        commands: vec![
            EngineCommand::AddSplats { id: Some(id), name: name.to_owned(), cloud },
            EngineCommand::Spawn { id: None, parent, index: None, entity },
        ],
    })
}
