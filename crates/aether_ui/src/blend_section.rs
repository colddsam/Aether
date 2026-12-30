//! Blend trees in the inspector.

use aether_core::asset::Rig;
use aether_core::{
    BlendNode, BlendParameter, BlendTree, EngineCommand, EntityId, LinePoint, PlanePoint,
};
use egui::{ComboBox, DragValue, TextEdit, Ui};

use crate::animation_section::bone_choice;
use crate::state::EditorState;

fn clip(clip: u32) -> BlendNode {
    BlendNode::Clip { clip, speed: 1.0 }
}

/// A tree to begin with: goes through the first clips, one after the other.
pub fn first(clips: u32) -> BlendTree {
    let points = (0..clips.min(3)).map(|c| LinePoint { at: c as f32, node: clip(c) }).collect();
    BlendTree {
        parameters: vec![BlendParameter { name: "blend".into(), value: 0.0 }],
        root: BlendNode::Line { parameter: "blend".into(), points },
    }
}

/// Everything that a node needs to be shown.
struct Names<'a> {
    parameters: Vec<String>,
    rig: &'a Rig,
}

pub fn show(ui: &mut Ui, state: &mut EditorState, id: EntityId, current: BlendTree, rig: &Rig) {
    let mut tree = current.clone();
    let mut removed = None;
    let mut renamed = None;
    let count = tree.parameters.len();
    for (i, parameter) in tree.parameters.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            // Takes effect when the field is left, so that names are never half typed.
            let field = ui.make_persistent_id(("blend parameter", id.0, i));
            let mut name = ui.data(|d| d.get_temp(field)).unwrap_or_else(|| parameter.name.clone());
            let edit = TextEdit::singleline(&mut name).char_limit(64).desired_width(80.0);
            let response = ui.add(edit).on_hover_text("What scripts call it");
            if response.has_focus() {
                ui.data_mut(|d| d.insert_temp(field, name));
            } else if response.lost_focus() {
                ui.data_mut(|d| d.remove::<String>(field));
                if !name.trim().is_empty() && name != parameter.name {
                    renamed = Some((i, name));
                }
            }
            ui.add(DragValue::new(&mut parameter.value).speed(0.02).max_decimals(3));
            if count > 1 && ui.small_button("\u{d7}").on_hover_text("Remove").clicked() {
                removed = Some(i);
            }
        });
    }
    if let Some((i, name)) = renamed
        && tree.parameters.iter().all(|p| p.name != name)
    {
        let old = std::mem::replace(&mut tree.parameters[i].name, name.clone());
        rename(&mut tree.root, &old, &name);
    }
    if let Some(i) = removed {
        let old = tree.parameters.remove(i).name;
        let other = tree.parameters[0].name.clone();
        rename(&mut tree.root, &old, &other);
    }
    if ui.small_button("Add parameter").clicked() {
        let is_free = |name: &String| tree.parameters.iter().all(|p| p.name != *name);
        let name = (1..).map(|i| format!("value {i}")).find(is_free);
        tree.parameters.push(BlendParameter { name: name.unwrap_or_default(), value: 0.0 });
    }
    ui.add_space(4.0);
    let names = Names { parameters: tree.parameters.iter().map(|p| p.name.clone()).collect(), rig };
    ui.push_id("blend tree", |ui| node(ui, &mut tree.root, &names, 1));
    if tree != current {
        state.edit(EngineCommand::SetBlendTree { id, blend_tree: Some(tree) });
    }
    if ui.small_button("Remove blend tree").clicked() {
        state.command(EngineCommand::SetBlendTree { id, blend_tree: None });
    }
}

fn rename(node: &mut BlendNode, old: &str, new: &str) {
    let change = |name: &mut String| {
        if name == old {
            new.clone_into(name);
        }
    };
    match node {
        BlendNode::Clip { .. } => {}
        BlendNode::Line { parameter, points } => {
            change(parameter);
            points.iter_mut().for_each(|p| rename(&mut p.node, old, new));
        }
        BlendNode::Plane { x, y, points } => {
            [x, y].into_iter().for_each(change);
            points.iter_mut().for_each(|p| rename(&mut p.node, old, new));
        }
        BlendNode::Layer { base, over, weight, .. } => {
            weight.iter_mut().for_each(change);
            rename(base, old, new);
            rename(over, old, new);
        }
    }
}

fn choice(ui: &mut Ui, salt: &str, value: &mut String, names: &Names<'_>) {
    ComboBox::from_id_salt(salt).width(70.0).selected_text(value.as_str()).show_ui(ui, |ui| {
        for name in &names.parameters {
            ui.selectable_value(value, name.clone(), name);
        }
    });
}

fn node(ui: &mut Ui, node: &mut BlendNode, names: &Names<'_>, depth: usize) {
    let first = || names.parameters.first().cloned().unwrap_or_default();
    ui.horizontal(|ui| {
        let kind = match node {
            BlendNode::Clip { .. } => "Clip",
            BlendNode::Line { .. } => "Along a line",
            BlendNode::Plane { .. } => "On a plane",
            BlendNode::Layer { .. } => "Layers",
        };
        let mut new = None;
        ComboBox::from_id_salt("kind").width(90.0).selected_text(kind).show_ui(ui, |ui| {
            if ui.selectable_label(kind == "Clip", "Clip").clicked() {
                new = Some(clip(0));
            }
            // What was here stays, as a part of the new node.
            if depth >= BlendTree::MOST_DEPTH {
                return;
            }
            if ui.selectable_label(kind == "Along a line", "Along a line").clicked() {
                let points = vec![LinePoint { at: 0.0, node: node.clone() }];
                new = Some(BlendNode::Line { parameter: first(), points });
            }
            if ui.selectable_label(kind == "On a plane", "On a plane").clicked() {
                let points = vec![PlanePoint { at: [0.0; 2], node: node.clone() }];
                new = Some(BlendNode::Plane { x: first(), y: first(), points });
            }
            if ui.selectable_label(kind == "Layers", "Layers").clicked() {
                new = Some(BlendNode::Layer {
                    base: Box::new(node.clone()),
                    over: Box::new(clip(0)),
                    weight: None,
                    bone: None,
                    additive: false,
                });
            }
        });
        match node {
            BlendNode::Clip { clip, speed } => {
                let name = |c: u32| names.rig.clips.get(c as usize).map_or("", |c| &c.name);
                ComboBox::from_id_salt("clip").width(80.0).selected_text(name(*clip)).show_ui(
                    ui,
                    |ui| {
                        for i in 0..names.rig.clips.len() as u32 {
                            ui.selectable_value(clip, i, name(i));
                        }
                    },
                );
                let drag = DragValue::new(speed).speed(0.01).range(0.05..=10.0).prefix("\u{d7}");
                ui.add(drag).on_hover_text("Speed");
            }
            BlendNode::Line { parameter, .. } => choice(ui, "x", parameter, names),
            BlendNode::Plane { x, y, .. } => {
                choice(ui, "x", x, names);
                choice(ui, "y", y, names);
            }
            BlendNode::Layer { additive, .. } => {
                ui.checkbox(additive, "Add").on_hover_text("Adds the upper layer to the lower one");
            }
        }
        // Choosing the same kind again changes nothing.
        if let Some(new) = new
            && std::mem::discriminant(&new) != std::mem::discriminant(node)
        {
            *node = new;
        }
    });
    ui.indent("parts", |ui| match node {
        BlendNode::Clip { .. } => {}
        BlendNode::Line { points, .. } => {
            let add = |points: &mut Vec<LinePoint>| {
                let at = points.last().map_or(0.0, |p| p.at + 1.0);
                points.push(LinePoint { at, node: clip(0) });
            };
            list(ui, points, add, |ui, points, i| {
                // Points stay in order and apart from each other.
                let low = i.checked_sub(1).map_or(-1e4, |i| points[i].at + 1e-3);
                let high = points.get(i + 1).map_or(1e4, |p| p.at - 1e-3);
                let point = &mut points[i];
                ui.add(DragValue::new(&mut point.at).speed(0.02).range(low..=high).prefix("at "));
                self::node(ui, &mut point.node, names, depth + 1);
            });
        }
        BlendNode::Plane { points, .. } => {
            let add = |points: &mut Vec<PlanePoint>| {
                let far = points.iter().map(|p| p.at[0]).fold(-1.0, f32::max);
                points.push(PlanePoint { at: [far + 1.0, 0.0], node: clip(0) });
            };
            list(ui, points, add, |ui, points, i| {
                let point = &mut points[i];
                ui.horizontal(|ui| {
                    for (value, axis) in point.at.iter_mut().zip(["x ", "y "]) {
                        ui.add(DragValue::new(value).speed(0.02).range(-1e4..=1e4).prefix(axis));
                    }
                });
                self::node(ui, &mut point.node, names, depth + 1);
            });
        }
        BlendNode::Layer { base, over, weight, bone, .. } => {
            ui.push_id("base", |ui| self::node(ui, base, names, depth + 1));
            ui.horizontal(|ui| {
                ui.weak("below");
                bone_choice(ui, "mask", bone, names.rig, Some("all bones"));
                let mut is_weighted = weight.is_some();
                ui.checkbox(&mut is_weighted, "").on_hover_text("A parameter sets how much shows");
                match weight {
                    Some(weight) if is_weighted => choice(ui, "weight", weight, names),
                    _ => *weight = is_weighted.then(first),
                }
            });
            ui.push_id("over", |ui| self::node(ui, over, names, depth + 1));
        }
    });
}

/// Points of a node, with buttons to add and remove some.
fn list<T>(
    ui: &mut Ui,
    points: &mut Vec<T>,
    add: impl FnOnce(&mut Vec<T>),
    show: impl Fn(&mut Ui, &mut [T], usize),
) {
    let mut removed = None;
    for i in 0..points.len() {
        ui.push_id(i, |ui| {
            show(ui, points, i);
            if points.len() > 1 && ui.small_button("Remove point").clicked() {
                removed = Some(i);
            }
        });
    }
    removed.map(|i| points.remove(i));
    if points.len() < BlendTree::MOST_POINTS && ui.small_button("Add point").clicked() {
        add(points);
    }
}
