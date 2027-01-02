//! STL, as 3D printers and CAD programs use it: only triangles, with Z up.

use std::collections::HashMap;
use std::sync::Arc;

use aether_asset::rig::BonePose;
use glam::{Quat, Vec3};

use crate::model::{Mesh, Node};
use crate::text::{decode, floats};
use crate::{Error, Model};

/// Turns Z up into Y up.
pub(crate) fn upright() -> Quat {
    Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)
}

pub(crate) fn read(data: &[u8], name: &str) -> Result<Model, Error> {
    let count = data.get(80..84).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    // Binary files may begin with "solid" too, but their size gives them away.
    let is_binary = count.is_some_and(|n| n.checked_mul(50) == data.len().checked_sub(84));
    let mut mesh = Mesh::default();
    let mut known: HashMap<[u32; 3], u32> = HashMap::new();
    let mut add = |mesh: &mut Mesh, triangle: [Vec3; 3]| {
        let corners = triangle.map(|p| {
            // Both zeros are the same place.
            let p = p + Vec3::ZERO;
            *known.entry(p.to_array().map(f32::to_bits)).or_insert_with(|| {
                mesh.points.push(p);
                mesh.points.len() as u32 - 1
            })
        });
        mesh.push_face(corners);
    };
    if is_binary || !data.trim_ascii_start().starts_with(b"solid") {
        let records = data.get(84..).unwrap_or(&[]);
        if !is_binary && count.is_none_or(|n| n > records.len() / 50) {
            return Err(Error::damaged("it is not an STL file, or it is cut off"));
        }
        for record in records.as_chunks::<50>().0.iter().take(count.unwrap_or(0)) {
            let number = |i: usize| {
                let b = &record[i * 4..];
                f32::from_le_bytes([b[0], b[1], b[2], b[3]])
            };
            // The normal comes first, but follows from the corners.
            let at = |i: usize| Vec3::new(number(i), number(i + 1), number(i + 2));
            add(&mut mesh, [at(3), at(6), at(9)]);
        }
    } else {
        let mut corners = Vec::new();
        for line in decode(data).lines() {
            let mut words = line.split_whitespace();
            match words.next() {
                Some("vertex") => corners.push(Vec3::from(floats(&mut words)?)),
                Some("endfacet") => {
                    let Ok(triangle) = <[Vec3; 3]>::try_from(std::mem::take(&mut corners)) else {
                        return Err(Error::damaged("a facet does not have three corners"));
                    };
                    add(&mut mesh, triangle);
                }
                _ => {}
            }
        }
    }
    if mesh.sizes.is_empty() {
        return Err(Error::damaged("it has no triangles"));
    }
    let mut node = Node::new(name, None);
    node.pose = BonePose { rotation: upright(), ..BonePose::IDENTITY };
    node.mesh = Some(Arc::new(mesh));
    Ok(Model { nodes: vec![node], ..Model::default() })
}

pub(crate) fn write(model: &Model, warnings: &mut Vec<String>) -> Result<Vec<u8>, Error> {
    model.warn_still(warnings, "STL");
    if !model.materials.is_empty() {
        warnings.push("STL has no materials, UVs or colours of vertices".to_owned());
    }
    let turn = upright().inverse();
    let mut out = b"Aether Engine".to_vec();
    out.resize(84, 0);
    let mut count = 0u32;
    for shown in model.shown_meshes() {
        let mesh = &shown.mesh;
        for (t, _) in mesh.triangles() {
            let [a, b, c] = t.map(|c| turn * mesh.points[mesh.corners[c] as usize]);
            let normal = (b - a).cross(c - a).normalize_or_zero();
            for v in [normal, a, b, c] {
                v.to_array().iter().for_each(|v| out.extend(v.to_le_bytes()));
            }
            out.extend([0; 2]);
            count = count.checked_add(1).ok_or(Error::Limit("there are too many triangles"))?;
        }
    }
    if count == 0 {
        return Err(Error::Empty);
    }
    out[80..84].copy_from_slice(&count.to_le_bytes());
    Ok(out)
}
