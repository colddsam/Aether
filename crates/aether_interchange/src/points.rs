//! Point clouds: LAS and LAZ from laser scanners, and points in PLY files. They are shown as
//! small round splats.

use std::io::Cursor;

use aether_asset::rig::BonePose;
use aether_core::{Splat, SplatCloud, splats};
use glam::{DVec3, Quat, Vec3};

use crate::model::Node;
use crate::stl::upright;
use crate::{Error, Model, ply};

const MAX_POINTS: u64 = 50_000_000;

/// A coloured point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Dot {
    pub position: [f64; 3],
    pub color: [u8; 4],
}

/// Trained splats, turned upright.
pub(crate) fn read_splats(data: &[u8], name: &str) -> Result<Model, Error> {
    let cloud = SplatCloud::from_file(data).map_err(Error::unsupported)?;
    let mut node = Node::new(name, None);
    // Files with an ending of `.splat` are trained as well.
    if !data.starts_with(b"ply") || ply::has_trained_splats(data) {
        node.pose = BonePose { rotation: splats::upright().rotation, ..BonePose::IDENTITY };
    }
    node.splats = Some(cloud);
    Ok(Model { nodes: vec![node], ..Model::default() })
}

/// Makes splats at the places of points, with their width or one that suits the gaps.
pub(crate) fn cloud(dots: &[Dot], width: Option<f64>) -> Result<SplatCloud, Error> {
    let gap = || {
        let at = |d: &Dot| DVec3::from(d.position);
        let min = dots.iter().fold(DVec3::INFINITY, |m, d| m.min(at(d)));
        let max = dots.iter().fold(DVec3::NEG_INFINITY, |m, d| m.max(at(d)));
        (max - min).max_element() / (dots.len() as f64).sqrt()
    };
    // Splats fade out, so half of the radius looks about right.
    let radius = width.filter(|w| *w > 0.0).map_or_else(|| gap() * 0.4, |w| w * 0.25);
    let radius = Vec3::splat(radius.clamp(1e-4, 1e3) as f32);
    let splat =
        |d: &Dot| Splat::new(DVec3::from(d.position).as_vec3(), radius, Quat::IDENTITY, d.color);
    SplatCloud::new(dots.iter().map(splat).collect()).map_err(Error::damaged)
}

/// Makes splats of about the size of the gaps between the points.
pub(crate) fn model(dots: Vec<Dot>, name: &str, is_z_up: bool) -> Result<Model, Error> {
    let at = |d: &Dot| DVec3::from(d.position);
    let usable: Vec<Dot> = dots.into_iter().filter(|d| at(d).is_finite()).collect();
    let min = usable.iter().fold(DVec3::INFINITY, |m, d| m.min(at(d)));
    let max = usable.iter().fold(DVec3::NEG_INFINITY, |m, d| m.max(at(d)));
    if usable.is_empty() {
        return Err(Error::damaged("it has no points"));
    }
    let size = max - min;
    let mut sides = size.to_array();
    sides.sort_by(f64::total_cmp);
    // Scans are mostly surfaces, so the two long sides matter.
    let gap = (sides[2] * sides[1].max(sides[2] * 0.05) / usable.len() as f64).sqrt();
    let radius = Vec3::splat((gap * 0.4).clamp(1e-4, 1e3) as f32);
    // Places on maps are too far away for 32 bits, so points are kept near their middle.
    let is_far = min.abs().max(max.abs()).max_element() > 1000.0;
    let origin = if is_far { ((min + max) * 0.5).round() } else { DVec3::ZERO };
    let splats = usable
        .iter()
        .map(|d| Splat::new((at(d) - origin).as_vec3(), radius, Quat::IDENTITY, d.color));
    let cloud = SplatCloud::new(splats.collect()).map_err(Error::damaged)?;
    let mut node = Node::new(name, None);
    if is_z_up {
        node.pose.rotation = upright();
    }
    node.splats = Some(cloud);
    let mut warnings = Vec::new();
    if is_far {
        let [x, y, z] = origin.to_array();
        warnings.push(format!("the points were moved by -({x}, {y}, {z}) to be near the origin"));
    }
    Ok(Model { nodes: vec![node], warnings, ..Model::default() })
}

/// All points of a model, where they are shown.
pub(crate) fn dots(model: &Model) -> Result<Vec<Dot>, Error> {
    let places = model.places();
    let mut out = Vec::new();
    for (node, place) in model.nodes.iter().zip(places) {
        for splat in node.splats.iter().flat_map(|s| s.splats()) {
            let p = place.transform_point3(Vec3::from(splat.position)).as_dvec3();
            out.push(Dot { position: p.to_array(), color: splat.color });
        }
    }
    if out.is_empty() { Err(Error::Empty) } else { Ok(out) }
}

pub(crate) fn read_las(data: &[u8], name: &str) -> Result<Model, Error> {
    if !data.starts_with(b"LASF") {
        return Err(Error::damaged("it is not a LAS file"));
    }
    let mut reader = las::Reader::new(Cursor::new(data.to_vec())).map_err(Error::damaged)?;
    let count = reader.header().number_of_points();
    if count > MAX_POINTS {
        return Err(Error::Limit("the file has more than 50 million points"));
    }
    let mut points: Vec<las::Point> = Vec::new();
    // In parts, since the count in the header of a damaged file can be anything.
    loop {
        let part = reader.read_points(100_000).map_err(Error::damaged)?;
        if part.is_empty() {
            break;
        }
        for point in part.points() {
            points.push(point.map_err(Error::damaged)?);
        }
        if points.len() as u64 > MAX_POINTS {
            return Err(Error::Limit("the file has more than 50 million points"));
        }
    }
    // Some programs write colours with 8 bits into the 16.
    let colors = || points.iter().filter_map(|p| p.color);
    let is_small = colors().all(|c| c.red.max(c.green).max(c.blue) < 256);
    let byte = |v: u16| if is_small { v as u8 } else { (v >> 8) as u8 };
    let brightest = points.iter().map(|p| p.intensity).max().unwrap_or(0).max(1);
    let dots = points.iter().map(|p| {
        let grey = 55 + (u32::from(p.intensity) * 200 / u32::from(brightest)) as u8;
        let color = p.color.map_or([grey; 3], |c| [byte(c.red), byte(c.green), byte(c.blue)]);
        Dot { position: [p.x, p.y, p.z], color: [color[0], color[1], color[2], 255] }
    });
    model(dots.collect(), name, true)
}

pub(crate) fn write_las(model: &Model, is_packed: bool) -> Result<Vec<u8>, Error> {
    let dots = dots(model)?;
    let mut builder = las::Builder::new(las::raw::Header {
        version: las::Version::new(1, 2),
        ..Default::default()
    })
    .map_err(Error::damaged)?;
    let mut format = las::point::Format::new(2).map_err(Error::damaged)?;
    format.is_compressed = is_packed;
    builder.point_format = format;
    // Tenths of millimetres, or as fine as the extent allows.
    let far = dots.iter().flat_map(|d| d.position).fold(0.0f64, |m, v| m.max(v.abs()));
    let scale = (far / 2e9).max(1e-4);
    let axis = las::Transform { scale, offset: 0.0 };
    builder.transforms = las::Vector { x: axis, y: axis, z: axis };
    builder.generating_software = "Aether Engine".to_owned();
    builder.date = None;
    let header = builder.into_header().map_err(Error::damaged)?;
    let mut writer = las::Writer::new(Cursor::new(Vec::new()), header).map_err(Error::damaged)?;
    for dot in dots {
        let [x, y, z] = dot.position;
        let [red, green, blue] = [0, 1, 2].map(|i| u16::from(dot.color[i]) * 257);
        let point = las::Point {
            x,
            // Back to Z up.
            y: -z,
            z: y,
            color: Some(las::Color { red, green, blue }),
            ..las::Point::default()
        };
        writer.write_point(point).map_err(Error::damaged)?;
    }
    Ok(writer.into_inner().map_err(Error::damaged)?.into_inner())
}
