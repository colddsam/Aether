//! Writes a small animated model as a `.glb` file: an arm with two bones that holds a sword, and
//! a rock that does not move. Other crates use this file for their tests, too.
#![allow(dead_code, reason = "each test file uses a part")]

use aether_core::glam::{Mat4, Quat, Vec3};
use aether_core::*;

#[derive(Default)]
pub struct Glb {
    pub bin: Vec<u8>,
    views: Vec<String>,
    accessors: Vec<String>,
}

impl Glb {
    /// Adds an accessor and returns its number.
    fn add(&mut self, bytes: &[u8], count: usize, component: u32, kind: &str, more: &str) -> usize {
        self.views.push(format!(
            r#"{{"buffer":0,"byteOffset":{},"byteLength":{}}}"#,
            self.bin.len(),
            bytes.len()
        ));
        self.bin.extend(bytes);
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        self.accessors.push(format!(
            r#"{{"bufferView":{},"componentType":{component},"count":{count},"type":"{kind}"{more}}}"#,
            self.views.len() - 1
        ));
        self.accessors.len() - 1
    }

    fn floats<const N: usize>(&mut self, values: &[[f32; N]], more: &str) -> usize {
        let bytes: Vec<u8> = values.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
        let kind = match N {
            1 => "SCALAR",
            3 => "VEC3",
            4 => "VEC4",
            _ => "MAT4",
        };
        self.add(&bytes, values.len(), 5126, kind, more)
    }

    fn finish(self, rest: &str) -> Vec<u8> {
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{}}}],"bufferViews":[{}],"accessors":[{}],{rest}}}"#,
            self.bin.len(),
            self.views.join(","),
            self.accessors.join(",")
        );
        pack(json, &self.bin)
    }
}

/// Joins the two parts of a `.glb` file.
pub fn pack(mut json: String, bin: &[u8]) -> Vec<u8> {
    while !json.len().is_multiple_of(4) {
        json.push(' ');
    }
    let mut out = b"glTF".to_vec();
    let total = 12 + 8 + json.len() + 8 + bin.len();
    out.extend([2, total as u32, json.len() as u32].iter().flat_map(|v| v.to_le_bytes()));
    out.extend(b"JSON");
    out.extend(json.as_bytes());
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    out
}

/// Takes them apart again.
pub fn unpack(glb: &[u8]) -> (String, Vec<u8>) {
    let length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let json = String::from_utf8(glb[20..20 + length].to_vec()).unwrap();
    (json, glb[28 + length..].to_vec())
}

/// Clips: "Bend" turns the elbow by 90 degrees in 1 s, "Slide" moves the shoulder along a curve
/// in 2 s, "Hop" lifts the shoulder at once after 0.5 s and ends at 1 s.
pub fn arm() -> Vec<u8> {
    let mut glb = Glb::default();
    let corners = [[-0.2, -0.2], [0.2, -0.2], [0.2, 0.2], [-0.2, 0.2]];
    let column: Vec<[f32; 3]> =
        [0.0, 2.0, 4.0].iter().flat_map(|&y| corners.map(|[x, z]| [x, y, z])).collect();
    let mut faces: Vec<u16> = vec![0, 1, 2, 0, 2, 3, 8, 10, 9, 8, 11, 10];
    for row in [0u16, 4] {
        for i in 0..4 {
            let (a, b) = (row + i, row + (i + 1) % 4);
            faces.extend([a, a + 4, b, b, a + 4, b + 4]);
        }
    }
    let limits = r#","min":[-0.2,0,-0.2],"max":[0.2,4,0.2]"#;
    let positions = glb.floats(&column, limits);
    let bytes: Vec<u8> = faces.iter().flat_map(|i| i.to_le_bytes()).collect();
    let indices = glb.add(&bytes, faces.len(), 5123, "SCALAR", "");
    // Joint 1 is the shoulder and joint 0 the elbow. The middle follows both alike.
    let joints: Vec<u8> = [[1u8, 0, 0, 0]; 12].concat();
    let joints = glb.add(&joints, 12, 5121, "VEC4", "");
    let weights: Vec<u8> =
        [[255u8, 0, 0, 0], [128, 128, 0, 0], [0, 255, 0, 0]].map(|w| [w; 4].concat()).concat();
    let weights = glb.add(&weights, 12, 5121, "VEC4", r#","normalized":true"#);
    let binds = [Mat4::from_translation(Vec3::Y * -2.0), Mat4::IDENTITY];
    let binds = glb.floats(&binds.map(|m| m.to_cols_array()), "");

    let second = glb.floats(&[[0.0], [1.0]], r#","min":[0],"max":[1]"#);
    let half = std::f32::consts::FRAC_1_SQRT_2 * 32767.0;
    let turns = [0, 0, 0, 32767, 0, 0, half.round() as i16, half.round() as i16];
    let turns: Vec<u8> = turns.iter().flat_map(|v: &i16| v.to_le_bytes()).collect();
    let turns = glb.add(&turns, 2, 5122, "VEC4", r#","normalized":true"#);
    let two_seconds = glb.floats(&[[0.0], [2.0]], r#","min":[0],"max":[2]"#);
    let zero = [0.0; 3];
    let curve = glb.floats(&[zero, zero, [3.0, 0.0, 0.0], zero, [4.0, 0.0, 0.0], zero], "");
    let hops = glb.floats(&[[0.0], [0.5], [1.0]], r#","min":[0],"max":[1]"#);
    let heights = glb.floats(&[zero, [0.0, 1.0, 0.0], [0.0, 1.0, 0.0]], "");

    let sword = glb.floats(
        &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        r#","min":[0,0,0],"max":[1,1,0]"#,
    );
    glb.finish(&format!(
        r#""scene":0,"scenes":[{{"nodes":[0,5]}}],"nodes":[
        {{"name":"Armature","scale":[0.5,0.5,0.5],"children":[1,3]}},
        {{"name":"Shoulder","children":[2]}},
        {{"name":"Elbow","translation":[0,2,0],"children":[4]}},
        {{"name":"Body","mesh":0,"skin":0,"translation":[100,0,0]}},
        {{"name":"Sword","mesh":1,"translation":[0,2,0]}},
        {{"name":"Rock","mesh":1,"translation":[5,0,0]}}],
        "meshes":[
        {{"primitives":[{{"attributes":{{"POSITION":{positions},"JOINTS_0":{joints},"WEIGHTS_0":{weights}}},"indices":{indices}}}]}},
        {{"primitives":[{{"attributes":{{"POSITION":{sword}}}}}]}}],
        "skins":[{{"joints":[2,1],"inverseBindMatrices":{binds}}}],
        "animations":[
        {{"name":"Bend","samplers":[{{"input":{second},"output":{turns}}}],"channels":[{{"sampler":0,"target":{{"node":2,"path":"rotation"}}}}]}},
        {{"name":"Slide","samplers":[{{"input":{two_seconds},"output":{curve},"interpolation":"CUBICSPLINE"}}],"channels":[{{"sampler":0,"target":{{"node":1,"path":"translation"}}}}]}},
        {{"name":"Hop","samplers":[{{"input":{hops},"output":{heights},"interpolation":"STEP"}}],"channels":[{{"sampler":0,"target":{{"node":1,"path":"translation"}}}}]}}]"#
    ))
}

/// A square of 2 by 2 with two shapes. "Up" lifts the right side by 1 and rests at 0.25, and
/// "Out" moves one corner by 2 to the right. The clip "Talk" turns "Up" from 0 to 1 and "Out"
/// from 1 to 0 in 1 s; the clip "Grow" makes the square twice as large in 1 s.
pub fn face() -> Vec<u8> {
    let mut glb = Glb::default();
    let square = [[-1.0, 0.0, -1.0], [-1.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 0.0, -1.0]];
    let positions = glb.floats(&square, r#","min":[-1,0,-1],"max":[1,0,1]"#);
    let bytes: Vec<u8> = [0u16, 1, 2, 0, 2, 3].iter().flat_map(|i| i.to_le_bytes()).collect();
    let indices = glb.add(&bytes, 6, 5123, "SCALAR", "");
    let (zero, up) = ([0.0; 3], [0.0, 1.0, 0.0]);
    let up = glb.floats(&[zero, zero, up, up], r#","min":[0,0,0],"max":[0,1,0]"#);
    let out = glb.floats(&[zero, zero, [2.0, 0.0, 0.0], zero], r#","min":[0,0,0],"max":[2,0,0]"#);
    let second = glb.floats(&[[0.0], [1.0]], r#","min":[0],"max":[1]"#);
    let weights = glb.floats(&[[0.0], [1.0], [1.0], [0.0]], "");
    let sizes = glb.floats(&[[1.0; 3], [2.0; 3]], "");
    glb.finish(&format!(
        r#""scene":0,"scenes":[{{"nodes":[0]}}],
        "nodes":[{{"name":"Face","mesh":0,"weights":[0.25,0]}}],
        "meshes":[{{"extras":{{"targetNames":["Up","Out"]}},"weights":[0.5,0.5],"primitives":[
        {{"attributes":{{"POSITION":{positions}}},"indices":{indices},"targets":[{{"POSITION":{up}}},{{"POSITION":{out}}}]}}]}}],
        "animations":[
        {{"name":"Talk","samplers":[{{"input":{second},"output":{weights}}}],"channels":[{{"sampler":0,"target":{{"node":0,"path":"weights"}}}}]}},
        {{"name":"Grow","samplers":[{{"input":{second},"output":{sizes}}}],"channels":[{{"sampler":0,"target":{{"node":0,"path":"scale"}}}}]}}]"#
    ))
}

pub fn import(bus: &mut CommandBus, glb: &[u8]) -> EntityId {
    let command = interchange::import_glb(bus.scene(), glb, "Arm").unwrap();
    bus.dispatch(CommandSource::Editor, command).unwrap().created[0]
}

pub fn named(bus: &CommandBus, name: &str) -> EntityId {
    let document = bus.document();
    let found = document.entities.iter().find(|r| r.entity.name == name);
    found.unwrap_or_else(|| panic!("{name} is missing")).id
}

/// The shown corners of a mesh, in the world.
pub fn corners(bus: &CommandBus, id: EntityId) -> Vec<Vec3> {
    let scene = bus.scene();
    let world = scene.world_transform(id).unwrap();
    let mesh = scene.triangles(id).unwrap();
    mesh.positions.iter().map(|&p| world.transform_point3(p)).collect()
}

/// The mean of the corners that are highest while nothing moves: the hand.
pub fn hand(bus: &CommandBus) -> Vec3 {
    let id = named(bus, "Body");
    let shown = corners(bus, id);
    let (rest, _) = bus.scene().mesh(id).unwrap().triangulate();
    let top: Vec<Vec3> =
        rest.positions.iter().zip(shown).filter(|(p, _)| p.y > 3.9).map(|(_, s)| s).collect();
    top.iter().sum::<Vec3>() / top.len() as f32
}

pub fn assert_near(a: Vec3, b: Vec3) {
    assert!(a.abs_diff_eq(b, 2e-3), "{a} is not {b}");
}

pub fn turn(degrees: f32) -> Quat {
    Quat::from_rotation_z(degrees.to_radians())
}
