//! Physics components in the inspector.

use aether_core::glam::Vec3;
use aether_core::{
    Body, BodyKind, Character, Collider, EngineCommand, EntityId, Joint, JointKind,
    PhysicsSettings, Pins, Scene, SoftBody,
};
use egui::{ComboBox, DragValue, Ui};

use crate::inspector::{check, choice, number, properties, section, slider, vector};
use crate::state::{EditorState, UiContext};

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>, id: EntityId) {
    let scene = cx.bus.scene();
    if let Some(body) = scene.body(id) {
        section(ui, "Rigid body", |ui| body_section(ui, state, id, body));
    }
    if let Some(joint) = scene.joint(id) {
        section(ui, "Joint", |ui| joint_section(ui, state, scene, id, joint));
    }
    if let Some(soft) = scene.soft_body(id) {
        section(ui, "Soft body", |ui| soft_section(ui, state, id, soft));
    }
    if let Some(character) = scene.character(id) {
        section(ui, "Character", |ui| character_section(ui, state, id, character));
    }
}

/// Entries of the "Add component" menu.
pub fn add_menu(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId) {
    let has_soft = scene.soft_body(id).is_some();
    let has_character = scene.character(id).is_some();
    let body = scene.body(id);
    if body.is_none() && !has_soft && !has_character {
        if ui.button("Rigid body").clicked() {
            state.command(EngineCommand::SetBody { id, body: Some(Body::default()) });
        }
        if ui.button("Static collider").clicked() {
            state.command(EngineCommand::SetBody { id, body: Some(Body::fixed()) });
        }
        if scene.has_mesh(id) && ui.button("Cloth or soft body").clicked() {
            let soft_body = Some(SoftBody::default());
            state.command(EngineCommand::SetSoftBody { id, soft_body });
        }
        if ui.button("Character").clicked() {
            state
                .command(EngineCommand::SetCharacter { id, character: Some(Character::default()) });
        }
    }
    if body.is_some() && scene.joint(id).is_none() && ui.button("Joint").clicked() {
        let joint = Some(Joint::new(JointKind::Spherical));
        state.command(EngineCommand::SetJoint { id, joint });
    }
}

fn body_section(ui: &mut Ui, state: &mut EditorState, id: EntityId, current: Body) {
    let mut body = current;
    let mut changed = false;
    properties(ui, "body", |ui| {
        changed |= choice(ui, "Moves", &mut body.kind, &BodyKind::ALL, BodyKind::name);
        let half = 0.5;
        let mut shapes = vec![
            Collider::Auto,
            Collider::Sphere { radius: half },
            Collider::Box { half_size: Vec3::splat(half) },
            Collider::Capsule { radius: 0.25, half_height: 0.25 },
            Collider::ConvexHull,
            Collider::DECOMPOSED,
        ];
        if body.kind != BodyKind::Dynamic {
            shapes.push(Collider::Mesh);
        } else if body.collider == Collider::Mesh {
            // Moving bodies cannot use one.
            body.collider = Collider::DECOMPOSED;
        }
        changed |= choice(ui, "Collider", &mut body.collider, &shapes, Collider::name);
        match &mut body.collider {
            Collider::Sphere { radius } => {
                changed |= number(ui, "Radius", radius, 0.01, 1e-3, " m");
            }
            Collider::Box { half_size } => {
                changed |= vector(ui, "Half size", half_size, 0.01, " m");
                *half_size = half_size.max(Vec3::splat(1e-3));
            }
            Collider::Capsule { radius, half_height } => {
                changed |= number(ui, "Radius", radius, 0.01, 1e-3, " m");
                changed |= number(ui, "Half height", half_height, 0.01, 0.0, " m");
            }
            Collider::Decomposed { max_pieces } => {
                ui.label("Most pieces");
                let drag = DragValue::new(max_pieces).range(1..=64).update_while_editing(false);
                changed |= ui.add(drag).changed();
                ui.end_row();
            }
            Collider::Auto | Collider::ConvexHull | Collider::Mesh => {}
        }
        if body.kind == BodyKind::Dynamic {
            ui.label("Mass");
            ui.horizontal(|ui| {
                let mut own = body.mass.is_some();
                let hint = "Without it, the mass follows from the size at 500 kg/m\u{b3}";
                if ui.checkbox(&mut own, "").on_hover_text(hint).changed() {
                    body.mass = own.then_some(1.0);
                    changed = true;
                }
                match &mut body.mass {
                    Some(mass) => {
                        let drag = DragValue::new(mass).speed(0.1).range(1e-3..=1e6);
                        changed |= ui.add(drag.suffix(" kg").update_while_editing(false)).changed();
                    }
                    None => drop(ui.weak("From its size")),
                }
            });
            ui.end_row();
        }
        // Static friction is never smaller, so both keep their ratio.
        let ratio = body.static_friction / body.friction.max(1e-3);
        if slider(ui, "Friction", &mut body.friction, 0.0..=1.5) {
            let ratio = ratio.clamp(1.0, 2.0);
            body.static_friction = (body.friction * ratio).max(body.friction);
            changed = true;
        }
        changed |= slider(ui, "Bounce", &mut body.restitution, 0.0..=1.0);
        if body.kind == BodyKind::Dynamic {
            changed |= slider(ui, "Drag", &mut body.linear_damping, 0.0..=5.0);
            changed |= slider(ui, "Spin drag", &mut body.angular_damping, 0.0..=5.0);
            changed |= slider(ui, "Gravity", &mut body.gravity_scale, -2.0..=2.0);
        }
        let hint = "Lets everything through and only reports what touches it";
        changed |= check(ui, "Sensor", &mut body.sensor, hint);
    });
    if changed {
        state.edit(EngineCommand::SetBody { id, body: Some(body) });
    }
    if ui.small_button("Remove rigid body").clicked() {
        state.command(EngineCommand::SetBody { id, body: None });
    }
}

fn joint_section(
    ui: &mut Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    current: Joint,
) {
    let mut joint = current;
    let mut changed = false;
    properties(ui, "joint", |ui| {
        let kinds = [
            JointKind::Fixed,
            JointKind::Revolute { axis: Vec3::Z, limits: None },
            JointKind::Spherical,
            JointKind::Distance { length: None, rope: false },
            JointKind::Distance { length: None, rope: true },
        ];
        changed |= choice(ui, "Type", &mut joint.kind, &kinds, JointKind::name);
        ui.label("Tied to");
        let name = |other: EntityId| {
            scene.name(other).map_or_else(|| "Missing".to_owned(), |n| (*n).to_owned())
        };
        let selected = joint.other.map_or_else(|| "The world".to_owned(), name);
        ComboBox::from_id_salt("tied to").selected_text(selected).show_ui(ui, |ui| {
            changed |= ui.selectable_value(&mut joint.other, None, "The world").changed();
            let mut bodies = Vec::new();
            scene.collect_with::<Body>(&mut bodies);
            for other in bodies.into_iter().filter(|other| *other != id) {
                let label = format!("{} ({other})", name(other));
                changed |= ui.selectable_value(&mut joint.other, Some(other), label).changed();
            }
        });
        ui.end_row();
        changed |= vector(ui, "Anchor", &mut joint.anchor, 0.01, " m");
        match &mut joint.kind {
            JointKind::Revolute { axis, limits } => {
                let mut turned = *axis;
                if vector(ui, "Axis", &mut turned, 0.01, "") && turned.length() > 1e-2 {
                    *axis = turned;
                    changed = true;
                }
                let mut limited = limits.is_some();
                if check(ui, "Limits", &mut limited, "Stops at a smallest and largest angle") {
                    *limits = limited.then_some([-45.0, 45.0]);
                    changed = true;
                }
                if let Some([least, most]) = limits {
                    changed |= slider(ui, "Smallest (\u{b0})", least, -180.0..=*most);
                    changed |= slider(ui, "Largest (\u{b0})", most, *least..=180.0);
                }
            }
            JointKind::Distance { length, .. } => {
                changed |= vector(ui, "Other end", &mut joint.other_anchor, 0.01, " m");
                let mut own = length.is_some();
                let hint = "Without it, the joint keeps the distance at the start";
                if check(ui, "Set length", &mut own, hint) {
                    *length = own.then_some(1.0);
                    changed = true;
                }
                if let Some(length) = length {
                    changed |= number(ui, "Length", length, 0.01, 0.0, " m");
                }
            }
            JointKind::Fixed | JointKind::Spherical => {}
        }
        changed |= number(ui, "Gives way", &mut joint.compliance, 1e-4, 0.0, " m/N");
        changed |= slider(ui, "Damping", &mut joint.damping, 0.0..=20.0);
    });
    if changed {
        state.edit(EngineCommand::SetJoint { id, joint: Some(joint) });
    }
    if scene.body(id).is_none() {
        ui.colored_label(crate::theme::ACCENT, "Needs a rigid body to have an effect.");
    }
    if ui.small_button("Remove joint").clicked() {
        state.command(EngineCommand::SetJoint { id, joint: None });
    }
}

fn soft_section(ui: &mut Ui, state: &mut EditorState, id: EntityId, current: SoftBody) {
    let mut soft = current;
    let mut changed = false;
    properties(ui, "soft body", |ui| {
        changed |= number(ui, "Mass", &mut soft.mass, 0.05, 1e-3, " kg");
        changed |= number(ui, "Stretch", &mut soft.stretch, 1e-4, 0.0, " m/N");
        changed |= number(ui, "Fold", &mut soft.bend, 1e-3, 0.0, " m/N");
        changed |= slider(ui, "Thickness (m)", &mut soft.thickness, 0.001..=0.2);
        changed |= slider(ui, "Friction", &mut soft.friction, 0.0..=1.5);
        changed |= slider(ui, "Drag", &mut soft.damping, 0.0..=5.0);
        changed |= slider(ui, "Pressure", &mut soft.pressure, 0.0..=3.0);
        let pins = [Pins::None, Pins::Corners, Pins::Side { direction: Vec3::Y }];
        changed |= choice(ui, "Pinned", &mut soft.pins, &pins, |p| match p {
            Pins::None => "Nowhere",
            Pins::Corners => "Corners",
            Pins::Side { .. } => "One side",
        });
        if let Pins::Side { direction } = &mut soft.pins {
            let mut turned = *direction;
            if vector(ui, "Direction", &mut turned, 0.01, "") && turned.length() > 1e-2 {
                *direction = turned;
                changed = true;
            }
        }
        let hint = "Keeps folds from passing through each other";
        changed |= check(ui, "Touches itself", &mut soft.collide_with_self, hint);
    });
    ui.weak("Open meshes are cloth. Pressure only matters for closed ones.");
    if changed {
        state.edit(EngineCommand::SetSoftBody { id, soft_body: Some(soft) });
    }
    if ui.small_button("Remove soft body").clicked() {
        state.command(EngineCommand::SetSoftBody { id, soft_body: None });
    }
}

fn character_section(ui: &mut Ui, state: &mut EditorState, id: EntityId, current: Character) {
    let mut c = current;
    let mut changed = false;
    properties(ui, "character", |ui| {
        changed |= slider(ui, "Radius (m)", &mut c.radius, 0.05..=2.0);
        changed |= slider(ui, "Height (m)", &mut c.height, 0.1..=5.0);
        changed |= slider(ui, "Steepest (\u{b0})", &mut c.max_slope_degrees, 0.0..=89.0);
        changed |= slider(ui, "Step (m)", &mut c.step_height, 0.0..=1.0);
        changed |= slider(ui, "Gravity", &mut c.gravity_scale, 0.0..=3.0);
        changed |= number(ui, "Pushes with", &mut c.push_mass, 0.5, 0.0, " kg");
    });
    if changed {
        c.height = c.height.max(c.radius * 2.0);
        c.step_height = c.step_height.min(c.height * 0.5);
        state.edit(EngineCommand::SetCharacter { id, character: Some(c) });
    }
    if ui.small_button("Remove character").clicked() {
        state.command(EngineCommand::SetCharacter { id, character: None });
    }
}

/// Settings of the whole scene.
pub fn settings(ui: &mut Ui, physics: &mut PhysicsSettings) -> bool {
    let mut changed = false;
    properties(ui, "physics", |ui| {
        changed |= vector(ui, "Gravity", &mut physics.gravity, 0.05, "");
        ui.label("Steps per tick");
        let hint = "More make stacks and joints stiffer and cost more time";
        let drag = DragValue::new(&mut physics.substeps).range(1..=32).update_while_editing(false);
        changed |= ui.add(drag).on_hover_text(hint).changed();
        ui.end_row();
    });
    changed
}
