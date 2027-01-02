//! Properties of the selected entity, or of the environment when nothing is selected.

use aether_core::dcc::rigging::Keyed;
use aether_core::glam::{EulerRot, Quat, Vec3};
use aether_core::{
    Camera, EngineCommand, EntityId, Light, LightKind, Material, MeshSource, Primitive, RenderTier,
    Scene, Transform,
};
use egui::{CollapsingHeader, ComboBox, DragValue, Grid, ScrollArea, Slider, TextEdit, Ui};

use aether_game::PlayState;

use crate::animation_section;
use crate::audio_section;
use crate::lamp_keys;
use crate::physics_section;
use crate::script_section;
use crate::state::{EditorMode, EditorState, UiContext};
use crate::studio::nodes::surface_choice;
use crate::theme;
use crate::{blender_section, usd_section};

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match state.selection {
        Some(id) if cx.bus.scene().contains(id) => entity(ui, state, cx, id),
        _ => environment(ui, state, cx),
    });
}

pub(crate) fn section(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    CollapsingHeader::new(egui::RichText::new(title).strong().color(theme::TEXT_STRONG))
        .default_open(true)
        .show_unindented(ui, |ui| {
            ui.add_space(2.0);
            add(ui);
        });
}

/// Two columns: labels and controls.
pub(crate) fn properties(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    Grid::new(id).num_columns(2).min_col_width(74.0).spacing([10.0, 7.0]).show(ui, add);
}

pub(crate) fn slider(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) -> bool {
    ui.label(label);
    slider_cell(ui, value, range)
}

fn slider_cell(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>) -> bool {
    ui.spacing_mut().slider_width = (ui.available_width() - 66.0).max(60.0);
    let changed =
        ui.add(Slider::new(value, range).update_while_editing(false).max_decimals(3)).changed();
    ui.end_row();
    changed
}

fn color(ui: &mut Ui, label: &str, value: &mut Vec3) -> bool {
    ui.label(label);
    color_cell(ui, value)
}

fn color_cell(ui: &mut Ui, value: &mut Vec3) -> bool {
    let mut rgb = value.to_array();
    let changed = ui.color_edit_button_rgb(&mut rgb).changed();
    if changed {
        // The picker can overshoot 1 by a rounding error.
        *value = Vec3::from(rgb).clamp(Vec3::ZERO, Vec3::ONE);
    }
    ui.end_row();
    changed
}

/// A choice between values that are named by their kind.
pub(crate) fn choice<T: Copy>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    all: &[T],
    name: impl Fn(T) -> &'static str,
) -> bool {
    ui.label(label);
    let current = name(*value);
    let mut changed = false;
    ComboBox::from_id_salt(label).selected_text(current).show_ui(ui, |ui| {
        for &option in all {
            let is_current = name(option) == current;
            if ui.selectable_label(is_current, name(option)).clicked() && !is_current {
                *value = option;
                changed = true;
            }
        }
    });
    ui.end_row();
    changed
}

pub(crate) fn number(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    speed: f64,
    least: f32,
    unit: &str,
) -> bool {
    ui.label(label);
    let drag = DragValue::new(value)
        .speed(speed)
        .range(least..=1e5)
        .max_decimals(4)
        .suffix(unit)
        .update_while_editing(false);
    let changed = ui.add(drag).changed();
    ui.end_row();
    changed
}

pub(crate) fn check(ui: &mut Ui, label: &str, value: &mut bool, hint: &str) -> bool {
    ui.label(label);
    let changed = ui.checkbox(value, "").on_hover_text(hint).changed();
    ui.end_row();
    changed
}

pub(crate) fn vector(ui: &mut Ui, label: &str, value: &mut Vec3, speed: f32, suffix: &str) -> bool {
    ui.label(label);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let width = ((ui.available_width() - 8.0) / 3.0).clamp(44.0, 110.0);
        for axis in 0..3 {
            let response = ui.add_sized(
                [width, 20.0],
                DragValue::new(&mut value[axis])
                    .speed(speed)
                    .max_decimals(3)
                    .suffix(suffix)
                    .update_while_editing(false),
            );
            let edge = response.rect;
            ui.painter().vline(
                edge.left() + 1.0,
                edge.shrink2(egui::vec2(0.0, 3.0)).y_range(),
                egui::Stroke::new(2.0, theme::AXES[axis]),
            );
            changed |= response.changed();
        }
    });
    ui.end_row();
    changed
}

fn entity(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>, id: EntityId) {
    let scene = cx.bus.scene();
    ui.horizontal(|ui| {
        let mut visible = scene.is_visible(id);
        if ui.checkbox(&mut visible, "").on_hover_text("Visible").changed() {
            state.command(EngineCommand::SetVisible { id, visible });
        }
        name_field(ui, state, id, scene.name(id).as_deref().unwrap_or_default());
    });
    ui.weak(format!("Entity {id}"));

    if let Some(target) = state.target(scene, id) {
        section(ui, "Transform", |ui| {
            ui.add_enabled_ui(!scene.is_led_elsewhere(id), |ui| {
                transform_section(ui, state, scene, id, target.local);
            });
        });
    }
    usd_section::show(ui, state, cx, id);
    blender_section::show(ui, state, cx, id);
    if let Some(mesh) = scene.mesh(id) {
        section(ui, "Mesh", |ui| {
            let mut selected = mesh.primitive();
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("mesh").selected_text(mesh.name()).show_ui(ui, |ui| {
                    for primitive in Primitive::ALL {
                        ui.selectable_value(&mut selected, Some(primitive), primitive.name());
                    }
                });
                if ui.button("Remove").clicked() {
                    state.command(EngineCommand::SetMesh { id, mesh: None });
                }
            });
            if selected != mesh.primitive() {
                let mesh = selected.map(MeshSource::Primitive);
                state.command(EngineCommand::SetMesh { id, mesh });
            }
            if let Some(mesh) = mesh.custom() {
                ui.weak(format!(
                    "{} vertices, {} edges, {} faces",
                    mesh.vert_count(),
                    mesh.edge_count(),
                    mesh.face_count()
                ));
            }
        });
        let material = scene.material(id);
        section(ui, "PBR material", |ui| {
            let graph = scene.material_graph(id).and_then(|g| scene.graph(g));
            ui.horizontal(|ui| {
                crate::studio::nodes::material_choice(ui, state, scene, id);
                if graph.is_none() && ui.button("Create node material").clicked() {
                    state.command(crate::studio::nodes::create_material(scene, id));
                }
                if graph.is_some()
                    && state.mode != EditorMode::Studio
                    && ui.button("Edit nodes").clicked()
                {
                    state.mode = EditorMode::Studio;
                }
            });
            ui.add_space(4.0);
            match graph {
                Some(asset) => {
                    let count = asset.graph.nodes().count();
                    ui.weak(if count == 1 {
                        "1 node".to_owned()
                    } else {
                        format!("{count} nodes")
                    });
                }
                None => material_section(ui, state, id, material),
            }
        });
    }
    let capture = scene.shown_splats(id);
    if let Some((_, asset)) = capture.and_then(|id| scene.splats().find(|(other, _)| *other == id))
    {
        section(ui, "Gaussian splats", |ui| {
            ui.label(&asset.name);
            ui.weak(format!(
                "{} splats, {:.1} MiB",
                asset.cloud.splats().len(),
                asset.cloud.bytes() as f32 / (1 << 20) as f32
            ));
            ui.weak("Not lit by the scene, and casts no shadows.");
            if ui.button("Remove").clicked() {
                state.command(EngineCommand::SetSplats { id, splats: None });
            }
        });
    }
    // While keys are edited, the chosen moment of the clip.
    let is_keyed = state.keyed_lamp(scene, id).is_some();
    let light = if is_keyed { scene.shown_light(id) } else { scene.light(id) };
    if let Some(light) = light {
        section(ui, "Light", |ui| light_section(ui, state, scene, id, light));
    }
    let camera = if is_keyed { scene.shown_camera(id) } else { scene.camera(id) };
    if let Some(camera) = camera {
        section(ui, "Camera", |ui| camera_section(ui, state, scene, id, camera));
    }
    if (light.is_some() || camera.is_some()) && cx.play == PlayState::Stopped {
        section(ui, "Movement", |ui| lamp_keys::section(ui, state, scene, id));
    }
    physics_section::show(ui, state, cx, id);
    audio_section::show(ui, state, cx, id);
    script_section::show(ui, state, cx, id);
    animation_section::show(ui, state, cx, id);

    ui.add_space(10.0);
    ui.menu_button("+ Add component", |ui| {
        if !scene.has_mesh(id) && ui.button("Mesh").clicked() {
            state.command(EngineCommand::Batch {
                label: format!("Add mesh to {id}"),
                commands: vec![
                    EngineCommand::SetMesh { id, mesh: Some(Primitive::Cube.into()) },
                    EngineCommand::SetMaterial { id, material: Some(Material::default()) },
                ],
            });
        }
        if scene.light(id).is_none() && ui.button("Light").clicked() {
            state.command(EngineCommand::SetLight { id, light: Some(Light::POINT) });
        }
        if scene.camera(id).is_none() && ui.button("Camera").clicked() {
            state.command(EngineCommand::SetCamera { id, camera: Some(Camera::default()) });
        }
        ui.separator();
        physics_section::add_menu(ui, state, scene, id);
        ui.separator();
        audio_section::add_menu(ui, state, scene, id);
        ui.separator();
        script_section::add_menu(ui, state, scene, id);
        animation_section::add_menu(ui, state, scene, id);
    });
}

fn name_field(ui: &mut Ui, state: &mut EditorState, id: EntityId, current: &str) {
    let mut text = match state.name_edit.take() {
        Some((edited, text)) if edited == id => text,
        _ => current.to_owned(),
    };
    let field = ui.add(
        TextEdit::singleline(&mut text)
            .id_salt(("name", id.0))
            .char_limit(128)
            .desired_width(f32::INFINITY),
    );
    if field.has_focus() {
        state.name_edit = Some((id, text));
    } else if field.lost_focus() && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        let name = text.trim();
        if !name.is_empty() && name != current {
            state.command(EngineCommand::Rename { id, name: name.to_owned() });
        }
    }
}

fn to_degrees(rotation: Quat) -> Vec3 {
    let (y, x, z) = rotation.to_euler(EulerRot::YXZ);
    // Adding 0 turns -0 into 0 for display.
    Vec3::new(x, y, z).map(|r| (r.to_degrees() * 1000.0).round() / 1000.0 + 0.0)
}

fn from_degrees(degrees: Vec3) -> Quat {
    let r = degrees.map(f32::to_radians);
    Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z).normalize()
}

fn transform_section(
    ui: &mut Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    current: Transform,
) {
    let mut new = current;
    let mut degrees = match state.euler {
        Some((edited, rotation, degrees)) if edited == id && rotation == current.rotation => {
            degrees
        }
        _ => to_degrees(current.rotation),
    };
    let mut changed = false;
    properties(ui, "transform", |ui| {
        changed |= vector(ui, "Position", &mut new.translation, 0.02, " m");
        if vector(ui, "Rotation", &mut degrees, 0.5, "\u{b0}") {
            new.rotation = from_degrees(degrees);
            changed = true;
        }
        changed |= vector(ui, "Scale", &mut new.scale, 0.01, "");
    });
    state.euler = Some((id, new.rotation, degrees));
    if ui.small_button("Reset transform").clicked() {
        let command = state.place(scene, id, Transform::IDENTITY);
        state.command(command);
    } else if changed {
        let command = state.place(scene, id, new);
        state.edit(command);
    }
}

fn material_section(ui: &mut Ui, state: &mut EditorState, id: EntityId, current: Option<Material>) {
    let mut m = current.unwrap_or_default();
    let mut changed = false;
    properties(ui, "material", |ui| {
        changed |= color(ui, "Base colour", &mut m.base_color);
        changed |= slider(ui, "Metallic", &mut m.metallic, 0.0..=1.0);
        changed |= slider(ui, "Roughness", &mut m.roughness, 0.0..=1.0);
        changed |= color(ui, "Emission", &mut m.emissive);
        changed |= slider(ui, "Strength", &mut m.emissive_strength, 0.0..=50.0);
        ui.label("Surface");
        ui.horizontal(|ui| changed |= surface_choice(ui, &mut m.surface, 110.0));
        ui.end_row();
        if !m.surface.is_opaque() {
            changed |= slider(ui, "Opacity", &mut m.opacity, 0.0..=1.0);
        }
        ui.label("Mesh colours");
        changed |= ui.checkbox(&mut m.vertex_colors, "Multiply").changed();
        ui.end_row();
    });
    if changed {
        state.edit(EngineCommand::SetMaterial { id, material: Some(m) });
    }
}

fn light_name(kind: LightKind) -> &'static str {
    match kind {
        LightKind::Directional => "Sun",
        LightKind::Point { .. } => "Point",
        LightKind::Spot { .. } => "Spot",
        LightKind::Area { .. } => "Area",
    }
}

fn range_of(kind: &mut LightKind) -> Option<&mut f32> {
    match kind {
        LightKind::Directional => None,
        LightKind::Point { range }
        | LightKind::Spot { range, .. }
        | LightKind::Area { range, .. } => Some(range),
    }
}

fn light_section(
    ui: &mut Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    current: Light,
) {
    let mut light = current;
    let mut changed = false;
    properties(ui, "light", |ui| {
        ui.label("Type");
        let now = light_name(light.kind);
        ComboBox::from_id_salt("light type").selected_text(now).show_ui(ui, |ui| {
            for new in [Light::SUN, Light::POINT, Light::SPOT, Light::AREA] {
                let name = light_name(new.kind);
                if ui.selectable_label(name == now, name).clicked() && name != now {
                    // The sun is measured differently, but the others are as bright as before.
                    let (old, mut kind) = (light, new.kind);
                    let keeps =
                        range_of(&mut kind).is_some() && range_of(&mut light.kind).is_some();
                    if let (Some(range), Some(before)) =
                        (range_of(&mut kind), range_of(&mut light.kind))
                    {
                        *range = *before;
                    }
                    let intensity = if keeps { old.intensity } else { new.intensity };
                    light = Light { kind, intensity, ..old };
                    changed = true;
                }
            }
        });
        ui.end_row();
        let mut name = |ui: &mut Ui, text: &str, setting| {
            lamp_keys::label(ui, state, scene, id, text, setting);
        };
        name(ui, "Colour", Keyed::LightColor);
        changed |= color_cell(ui, &mut light.color);
        let maximum = if light.kind == LightKind::Directional { 20.0 } else { 500.0 };
        name(ui, "Intensity", Keyed::LightIntensity);
        changed |= slider_cell(ui, &mut light.intensity, 0.0..=maximum);
        if let Some(range) = range_of(&mut light.kind) {
            name(ui, "Range (m)", Keyed::LightRange);
            changed |= slider_cell(ui, range, 0.1..=100.0);
        }
        match &mut light.kind {
            LightKind::Spot { angle_degrees, blend, .. } => {
                name(ui, "Cone (\u{b0})", Keyed::LightAngle);
                changed |= slider_cell(ui, angle_degrees, 1.0..=180.0);
                name(ui, "Soft edge", Keyed::LightBlend);
                changed |= slider_cell(ui, blend, 0.0..=1.0);
            }
            LightKind::Area { width, height, round, .. } => {
                name(ui, "Width (m)", Keyed::LightWidth);
                changed |= slider_cell(ui, width, 0.01..=10.0);
                name(ui, "Height (m)", Keyed::LightHeight);
                changed |= slider_cell(ui, height, 0.01..=10.0);
                ui.label("Round");
                changed |= ui.checkbox(round, "").changed();
                ui.end_row();
            }
            LightKind::Directional | LightKind::Point { .. } => {}
        }
        ui.label("Shadows");
        let hint = "Without them, its light also shines through walls";
        changed |= ui.checkbox(&mut light.casts_shadow, "").on_hover_text(hint).changed();
        ui.end_row();
        if light.casts_shadow
            && matches!(light.kind, LightKind::Point { .. } | LightKind::Spot { .. })
        {
            changed |= slider(ui, "Softness (m)", &mut light.radius, 0.0..=1.0);
        }
    });
    if changed {
        state.change_light(scene, id, current, light);
    }
    if ui.small_button("Remove light").clicked() {
        state.command(EngineCommand::SetLight { id, light: None });
    }
}

fn camera_section(
    ui: &mut Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    current: Camera,
) {
    let mut camera = current;
    let mut changed = false;
    properties(ui, "camera", |ui| {
        let mut name = |ui: &mut Ui, text: &str, setting| {
            lamp_keys::label(ui, state, scene, id, text, setting);
        };
        ui.label("Orthographic");
        let mut is_flat = camera.ortho_height.is_some();
        if ui.checkbox(&mut is_flat, "").changed() {
            camera.ortho_height = is_flat.then_some(5.0);
            changed = true;
        }
        ui.end_row();
        if let Some(height) = &mut camera.ortho_height {
            name(ui, "Height (m)", Keyed::CameraHeight);
            changed |= slider_cell(ui, height, 0.1..=100.0);
        } else {
            name(ui, "View (\u{b0})", Keyed::CameraAngle);
            changed |= slider_cell(ui, &mut camera.fov_y_degrees, 10.0..=140.0);
        }
        name(ui, "Near (m)", Keyed::CameraNear);
        changed |= slider_cell(ui, &mut camera.near, 0.01..=10.0);
        ui.label("Has an end");
        let mut has_end = camera.far.is_some();
        if ui.checkbox(&mut has_end, "").changed() {
            camera.far = has_end.then_some(Camera::FLAT_FAR);
            changed = true;
        }
        ui.end_row();
        if let Some(far) = &mut camera.far {
            name(ui, "Far (m)", Keyed::CameraFar);
            changed |= slider_cell(ui, far, (camera.near + 0.1)..=10_000.0);
        }
        // Moving the near plane may not overtake the far one.
        camera.far = camera.far.map(|far| far.max(camera.near + 0.1));
    });
    if changed {
        state.change_camera(scene, id, current, camera);
    }
    if ui.small_button("Remove camera").clicked() {
        state.command(EngineCommand::SetCamera { id, camera: None });
    }
}

fn environment(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    ui.weak("Nothing is selected. These settings apply to the whole scene.");
    let mut environment = *cx.bus.scene().environment();
    let mut changed = false;
    section(ui, "Environment", |ui| {
        properties(ui, "environment", |ui| {
            changed |= color(ui, "Sky", &mut environment.zenith);
            changed |= color(ui, "Horizon", &mut environment.horizon);
            changed |= color(ui, "Ground", &mut environment.ground);
            changed |= slider(ui, "Ambient", &mut environment.ambient, 0.0..=3.0);
            changed |= slider(ui, "Exposure", &mut environment.exposure, -8.0..=8.0);
        });
    });
    section(ui, "Fog", |ui| {
        if cx.bus.render_tier() != RenderTier::Tier2 {
            ui.weak("Only Tier 2 shows fog.");
        }
        let fog = &mut environment.fog;
        properties(ui, "fog", |ui| {
            changed |= slider(ui, "Density", &mut fog.density, 0.0..=0.5);
            changed |= slider(ui, "Thins out (1/m)", &mut fog.height_falloff, 0.0..=2.0);
            changed |= slider(ui, "Base height (m)", &mut fog.base_height, -50.0..=50.0);
            changed |= slider(ui, "Halo", &mut fog.anisotropy, -0.9..=0.9);
            changed |= color(ui, "Colour", &mut fog.color);
        });
    });
    section(ui, "Physics", |ui| {
        changed |= physics_section::settings(ui, &mut environment.physics);
    });
    section(ui, "Sound", |ui| {
        changed |= audio_section::settings(ui, state, cx.bus.scene(), &mut environment.audio);
    });
    if cx.bus.scene().rigs().next().is_some() {
        section(ui, "Rigs", |ui| animation_section::settings(ui, state, cx.bus.scene()));
    }
    if changed {
        state.edit(EngineCommand::SetEnvironment { environment });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn euler_angles_round_trip() {
        for degrees in [Vec3::ZERO, Vec3::new(30.0, -120.0, 45.0), Vec3::new(-80.0, 170.0, 5.0)] {
            assert!(to_degrees(from_degrees(degrees)).abs_diff_eq(degrees, 0.01));
        }
    }
}
