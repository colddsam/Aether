//! BVH, the usual format for motion capture: a skeleton and the turns of its joints.

use std::collections::HashMap;
use std::fmt::Write;

use aether_asset::rig::{BonePose, Channel, Interpolation, Property};
use glam::{EulerRot, Quat, Vec3};

use crate::model::{ModelClip, Node};
use crate::text::{decode, float, floats, plain};
use crate::{Error, Model};

/// Skeletons higher than this are taken to be in centimetres.
const TALL: f32 = 10.0;

struct Joint {
    node: usize,
    channels: Vec<String>,
}

pub(crate) fn read(data: &[u8], name: &str) -> Result<Model, Error> {
    let text = decode(data);
    let mut words = text.split_whitespace();
    let bad = |what: &str| Error::damaged(what);
    if words.next() != Some("HIERARCHY") {
        return Err(bad("it is not a BVH file"));
    }
    let mut nodes: Vec<Node> = Vec::new();
    let mut joints: Vec<Joint> = Vec::new();
    // Open brackets, with the joint they belong to. Ends of limbs have none.
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut next: Option<usize> = None;
    loop {
        match words.next().ok_or_else(|| bad("it is cut off"))? {
            word @ ("ROOT" | "JOINT") => {
                let name = words.next().unwrap_or("Joint");
                let parent = open.last().copied().flatten();
                if (word == "ROOT") != open.is_empty() {
                    return Err(bad("a joint is in the wrong place"));
                }
                next = Some(nodes.len());
                nodes.push(Node::new(name, parent));
                joints.push(Joint { node: nodes.len() - 1, channels: Vec::new() });
            }
            "End" => {
                words.next();
                next = None;
            }
            "{" => open.push(next),
            "}" => {
                open.pop().ok_or_else(|| bad("a bracket has no partner"))?;
            }
            "OFFSET" => {
                let offset = Vec3::from(floats(&mut words)?);
                if let Some(Some(node)) = open.last() {
                    nodes[*node].pose.translation = offset;
                }
            }
            "CHANNELS" => {
                let count: usize =
                    words.next().and_then(|w| w.parse().ok()).ok_or_else(|| bad("no count"))?;
                if count > 6 {
                    return Err(bad("a joint has more than 6 channels"));
                }
                let channels = words.by_ref().take(count).map(str::to_ascii_lowercase).collect();
                let joint = open.last().copied().flatten();
                let joint = joints.iter_mut().find(|j| Some(j.node) == joint);
                joint.ok_or_else(|| bad("channels belong to no joint"))?.channels = channels;
            }
            "MOTION" => break,
            word => return Err(bad(&format!("{word:?} is unknown"))),
        }
    }
    let mut frames = 0usize;
    let mut step = 0.0;
    while let Some(word) = words.next() {
        if word == "Frames:" {
            frames = words.next().and_then(|w| w.parse().ok()).ok_or_else(|| bad("no frames"))?;
        } else if word == "Time:" {
            step = float(words.next().unwrap_or(""))?;
            break;
        }
    }
    if !(step.is_finite() && step > 0.0) {
        return Err(bad("the time of a frame is not a positive number"));
    }
    let width: usize = joints.iter().map(|j| j.channels.len()).sum();
    let values: Result<Vec<f32>, Error> = words.map(float).collect();
    let values = values?;
    if width == 0 || values.len() / width < frames {
        return Err(bad("frames are missing"));
    }
    let times: Vec<f32> = (0..frames).map(|f| f as f32 * step).collect();
    let mut clip = ModelClip { name: name.to_owned(), ..ModelClip::default() };
    let mut start = 0;
    for joint in &joints {
        let rest = nodes[joint.node].pose.translation;
        let (mut moves, mut turns) = (Vec::new(), Vec::new());
        for row in values.chunks_exact(width).take(frames) {
            let (mut at, mut turn, mut has_moved) = (rest, Quat::IDENTITY, false);
            for (channel, &v) in joint.channels.iter().zip(&row[start..]) {
                let angle = v.to_radians();
                match channel.as_str() {
                    "xposition" => (at.x, has_moved) = (v, true),
                    "yposition" => (at.y, has_moved) = (v, true),
                    "zposition" => (at.z, has_moved) = (v, true),
                    "xrotation" => turn *= Quat::from_rotation_x(angle),
                    "yrotation" => turn *= Quat::from_rotation_y(angle),
                    "zrotation" => turn *= Quat::from_rotation_z(angle),
                    _ => return Err(bad("a channel is unknown")),
                }
            }
            if has_moved {
                moves.extend(at.to_array());
            }
            turns.extend(turn.normalize().to_array());
        }
        start += joint.channels.len();
        for (property, values) in [(Property::Translation, moves), (Property::Rotation, turns)] {
            if !values.is_empty() {
                let interpolation = Interpolation::Linear;
                let times = times.clone();
                clip.channels.push((
                    joint.node,
                    Channel { bone: 0, property, interpolation, times, values },
                ));
            }
        }
    }
    let mut model = Model { nodes, clips: vec![clip], ..Model::default() };
    let heights: Vec<f32> = model.places().iter().map(|p| p.translation.y).collect();
    let tall = heights.iter().copied().fold(f32::NEG_INFINITY, f32::max)
        - heights.iter().copied().fold(f32::INFINITY, f32::min);
    if tall > TALL {
        model.warnings.push("the skeleton was taken to be in centimetres".to_owned());
        let pose = BonePose { scale: Vec3::splat(0.01), ..BonePose::IDENTITY };
        model.wrap("Skeleton", pose);
    }
    Ok(model)
}

/// Frames for each second in new files.
const RATE: f32 = 60.0;

/// Writes the first skeleton with its first clip.
pub(crate) fn write(model: &Model, warnings: &mut Vec<String>) -> Result<String, Error> {
    let clip = model.clips.first();
    // Joints are whatever a clip moves or a mesh hangs on, with all that is below.
    let mut is_joint = vec![false; model.nodes.len()];
    let moved = clip.into_iter().flat_map(|c| &c.channels).map(|c| c.0);
    moved.chain(model.skins.iter().flat_map(|s| s.joints.iter().copied())).for_each(|n| {
        is_joint[n] = true;
    });
    for i in 0..model.nodes.len() {
        is_joint[i] |=
            model.nodes[i].mesh.is_none() && model.nodes[i].parent.is_some_and(|p| is_joint[p]);
    }
    let first = is_joint
        .iter()
        .position(|j| *j)
        .ok_or_else(|| Error::unsupported("BVH files need a skeleton, and there is none"))?;
    if model.clips.len() > 1 {
        warnings.push(format!("BVH holds one clip; only {} was written", model.clips[0].name));
    }
    if model.nodes.iter().any(|n| n.mesh.is_some()) {
        warnings.push("BVH has no meshes".to_owned());
    }
    let mut children: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, node) in model.nodes.iter().enumerate().filter(|(i, _)| is_joint[*i]) {
        if let Some(parent) = node.parent {
            children.entry(parent).or_default().push(i);
        }
    }
    // The format has no scale, so lengths are measured where the joints are at rest.
    let places = model.places();
    let scale_of = |i: usize| {
        let parent = model.nodes[i].parent.filter(|_| i != first);
        let parent = parent.or(model.nodes[i].parent);
        parent.map_or(Vec3::ONE, |p| places[p].to_scale_rotation_translation().0)
    };
    let outer = model.nodes[first]
        .parent
        .map_or(Quat::IDENTITY, |p| places[p].to_scale_rotation_translation().1);
    let mut out = "HIERARCHY\n".to_owned();
    let mut order = Vec::new();
    let mut stack = vec![(first, 0usize, false)];
    while let Some((i, depth, is_done)) = stack.pop() {
        let tab = "\t".repeat(depth);
        if is_done {
            let _ = writeln!(out, "{tab}}}");
            continue;
        }
        order.push(i);
        let word = if i == first { "ROOT" } else { "JOINT" };
        let t = model.nodes[i].pose.translation * scale_of(i);
        let _ = write!(
            out,
            "{tab}{word} {}\n{tab}{{\n{tab}\tOFFSET {} {} {}\n{tab}\tCHANNELS 6 Xposition \
             Yposition Zposition Zrotation Xrotation Yrotation\n",
            plain(&model.nodes[i].name),
            t.x,
            t.y,
            t.z
        );
        stack.push((i, depth, true));
        match children.get(&i) {
            Some(below) => stack.extend(below.iter().rev().map(|&c| (c, depth + 1, false))),
            None => {
                let _ =
                    writeln!(out, "{tab}\tEnd Site\n{tab}\t{{\n{tab}\t\tOFFSET 0 0 0\n{tab}\t}}");
            }
        }
    }
    let seconds = clip
        .into_iter()
        .flat_map(|c| &c.channels)
        .filter_map(|(_, c)| c.times.last())
        .fold(0.0f32, |a, &b| a.max(b));
    let frames = (seconds * RATE).round().min(1e6) as usize + 1;
    let _ = write!(out, "MOTION\nFrames: {frames}\nFrame Time: {}\n", 1.0 / RATE);
    for f in 0..frames {
        let time = f as f32 / RATE;
        for &i in &order {
            let mut pose = model.nodes[i].pose;
            let channels = clip.into_iter().flat_map(|c| &c.channels).filter(|c| c.0 == i);
            channels.for_each(|(_, c)| c.apply(time, &mut pose));
            let mut t = pose.translation * scale_of(i);
            if i == first {
                // Whatever holds the skeleton turns with it.
                t = outer * t;
                pose.rotation = outer * pose.rotation;
            }
            let (z, x, y) = pose.rotation.to_euler(EulerRot::ZXY);
            let [z, x, y] = [z, x, y].map(f32::to_degrees);
            let _ = write!(out, "{} {} {} {z} {x} {y} ", t.x, t.y, t.z);
        }
        out.push('\n');
    }
    Ok(out)
}
