//! The tool shelf at the left of the studio: every shortcut also has a button here.

use aether_core::dcc::sculpt::{BrushKind, Falloff};
use aether_core::dcc::{DccOp, MAX_UV_SETS, SelectAction, SelectMode, Shape, UnwrapMethod, uv};
use aether_core::glam::{EulerRot, Quat, Vec3};
use aether_core::{CreateMesh, EngineCommand, Material, Scene, Transform};
use egui::{Button, ComboBox, DragValue, Grid, ScrollArea, Slider, Ui, vec2};

use super::scene_tools::{delete_selected, select_through_edge};
use super::{StudioMode, Tool, rigging};
use crate::state::{EditorState, UiContext};
use crate::theme;

const SHAPES: [(&str, Shape); 8] = [
    ("Cube", Shape::CUBE),
    ("Plane", Shape::PLANE),
    ("UV sphere", Shape::UV_SPHERE),
    ("Ico sphere", Shape::ICO_SPHERE),
    ("Cylinder", Shape::CYLINDER),
    ("Cone", Shape::CONE),
    ("Torus", Shape::TORUS),
    ("Capsule", Shape::CAPSULE),
];

pub(super) fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(8.0);
    ui.label(egui::RichText::new(text).size(12.0).color(theme::TEXT_WEAK));
}

pub(super) fn tool(ui: &mut Ui, text: &str, keys: &str) -> bool {
    let button = Button::new(text).shortcut_text(keys).min_size(vec2(ui.available_width(), 24.0));
    ui.add(button).clicked()
}

/// One of several choices side by side.
pub(super) fn option(ui: &mut Ui, selected: bool, text: &str) -> egui::Response {
    ui.spacing_mut().button_padding.x = 2.0;
    let size = vec2(ui.available_width(), 24.0);
    ui.add_sized(size, Button::selectable(selected, text).wrap_mode(egui::TextWrapMode::Extend))
}

/// Buttons side by side in equal widths.
pub(super) fn pair(ui: &mut Ui, labels: [&str; 2]) -> [bool; 2] {
    let mut clicked = [false; 2];
    ui.columns(2, |columns| {
        for ((ui, label), clicked) in columns.iter_mut().zip(labels).zip(&mut clicked) {
            let size = vec2(ui.available_width(), 24.0);
            *clicked = ui.add(Button::new(label).min_size(size)).clicked();
        }
    });
    clicked
}

pub(crate) fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let scene = cx.bus.scene();
    egui::Frame::new().fill(theme::BACKGROUND).corner_radius(6).inner_margin(2).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        // Equal widths would have no room for the longest names.
        let font = egui::TextStyle::Button.resolve(ui.style());
        let widths = StudioMode::ALL.map(|mode| {
            let text = mode.name().to_owned();
            ui.painter().layout_no_wrap(text, font.clone(), theme::TEXT).size().x
        });
        let gap = (ui.available_width() - widths.iter().sum::<f32>()) / widths.len() as f32;
        ui.horizontal(|ui| {
            for (mode, width) in StudioMode::ALL.into_iter().zip(widths) {
                let size = vec2(width + gap.max(2.0), 24.0);
                ui.spacing_mut().button_padding.x = 0.0;
                let segment = Button::selectable(state.studio.mode == mode, mode.name());
                let response = ui.add_sized(size, segment.wrap_mode(egui::TextWrapMode::Extend));
                let response = match mode {
                    StudioMode::Edit => response.on_hover_text("Edit the mesh (Tab)"),
                    StudioMode::Rig => {
                        response.on_hover_text("Build a skeleton and tie the mesh to it")
                    }
                    _ => response,
                };
                if response.clicked() {
                    state.set_studio_mode(mode, scene);
                }
            }
        });
    });
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match state.studio.mode {
        StudioMode::Object => object(ui, state, cx),
        StudioMode::Edit => edit(ui, state, scene),
        StudioMode::Sculpt => sculpt(ui, state),
        StudioMode::Uv => uv_tools(ui, state, scene),
        StudioMode::Rig => rigging::shelf(ui, state, scene),
    });
}

fn object(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let scene = cx.bus.scene();
    heading(ui, "Add mesh");
    for row in SHAPES.as_chunks::<2>().0 {
        for (clicked, (_, shape)) in pair(ui, row.map(|(name, _)| name)).into_iter().zip(row) {
            if clicked {
                let at = state.camera.focus.with_y(0.0) + Vec3::Y * shape.base_height();
                state.command(EngineCommand::CreateMesh(CreateMesh {
                    id: None,
                    parent: None,
                    name: None,
                    shape: *shape,
                    transform: Transform::from_translation(at),
                    material: Material::default(),
                }));
            }
        }
    }
    heading(ui, "Transform");
    transform_tools(ui, state, scene);
    heading(ui, "Object");
    if tool(ui, "Duplicate", "Shift D") {
        state.duplicate_selection(cx.bus);
    }
    if tool(ui, "Delete", "X") {
        state.delete_selection();
    }
    heading(ui, "Shading");
    shading(ui, state);
}

fn transform_tools(ui: &mut Ui, state: &mut EditorState, scene: &Scene) {
    for (tool_, keys) in [(Tool::Grab, "G"), (Tool::Rotate, "R"), (Tool::Scale, "S")] {
        if tool(ui, tool_.name(), keys) {
            state.start_tool(tool_, scene);
        }
    }
}

fn shading(ui: &mut Ui, state: &mut EditorState) {
    let [smooth, flat] = pair(ui, ["Smooth", "Flat"]);
    if (smooth || flat) && state.selection.is_some() {
        let sharp_angle_degrees = smooth.then_some(40.0);
        state.edit_mesh(DccOp::SetShading { smooth, sharp_angle_degrees });
    }
}

fn select_modes(ui: &mut Ui, state: &mut EditorState, scene: &Scene) {
    let current = state.selection.and_then(|id| scene.editable_mesh(id)).map(|m| m.mode());
    heading(ui, "Select");
    ui.columns(3, |columns| {
        for (ui, (mode, name, keys)) in columns.iter_mut().zip([
            (SelectMode::Vertex, "Vertex", "1"),
            (SelectMode::Edge, "Edge", "2"),
            (SelectMode::Face, "Face", "3"),
        ]) {
            let segment = option(ui, current == Some(mode), name);
            if segment.on_hover_text(format!("Select by {name} ({keys})")).clicked() {
                state.edit_mesh(DccOp::Select(SelectAction::Mode { mode }));
            }
        }
    });
    ui.checkbox(&mut state.studio.x_ray, "X-ray")
        .on_hover_text("Show and select what is hidden behind the surface (Alt+Z)");
}

fn select_actions(ui: &mut Ui, state: &mut EditorState, scene: &Scene) {
    for (labels, hint, actions) in [
        (["All", "None"], "A, Alt+A", [SelectAction::All, SelectAction::None]),
        (["Grow", "Shrink"], "Ctrl +, Ctrl -", [SelectAction::Grow, SelectAction::Shrink]),
    ] {
        let row = ui.scope(|ui| pair(ui, labels));
        row.response.on_hover_text(hint);
        let clicked = row.inner;
        for (clicked, action) in clicked.into_iter().zip(actions) {
            if clicked {
                state.edit_mesh(DccOp::Select(action));
            }
        }
    }
    let [edge_loop, edge_ring] = pair(ui, ["Edge loop", "Edge ring"]);
    if edge_loop || edge_ring {
        select_through_edge(state, scene, edge_ring);
    }
    if tool(ui, "Invert", "Ctrl I") {
        state.edit_mesh(DccOp::Select(SelectAction::Invert));
    }
}

fn edit(ui: &mut Ui, state: &mut EditorState, scene: &Scene) {
    select_modes(ui, state, scene);
    select_actions(ui, state, scene);
    heading(ui, "Transform");
    transform_tools(ui, state, scene);
    heading(ui, "Build");
    for (tool_, keys) in [
        (Tool::Extrude, "E"),
        (Tool::Inset, "I"),
        (Tool::Bevel, "Ctrl B"),
        (Tool::LoopCut, "Ctrl R"),
    ] {
        if tool(ui, tool_.name(), keys) {
            state.start_tool(tool_, scene);
        }
    }
    if tool(ui, "Subdivide", "") {
        state.edit_mesh(DccOp::Subdivide { levels: 1 });
    }
    heading(ui, "Clean up");
    if tool(ui, "Merge by distance", "M") {
        state.edit_mesh(DccOp::MergeByDistance { distance: 0.001 });
    }
    if tool(ui, "Delete selected", "X") {
        delete_selected(state, scene);
    }
    if tool(ui, "Recalculate normals", "Shift N") {
        state.edit_mesh(DccOp::RecalculateNormals);
    }
    if tool(ui, "Flip normals", "") {
        state.edit_mesh(DccOp::FlipNormals);
    }
    heading(ui, "Shading");
    shading(ui, state);
}

fn sculpt(ui: &mut Ui, state: &mut EditorState) {
    heading(ui, "Brush");
    let brush = &mut state.studio.brush;
    for row in BrushKind::ALL.as_chunks::<2>().0 {
        ui.columns(2, |columns| {
            for (ui, kind) in columns.iter_mut().zip(*row) {
                let segment = option(ui, brush.kind == kind, kind.name());
                if segment.clicked() {
                    brush.kind = kind;
                }
            }
        });
    }
    ui.add_space(4.0);
    ui.spacing_mut().slider_width = (ui.available_width() - 60.0).max(60.0);
    ui.label("Radius ([ and ])");
    ui.add(Slider::new(&mut brush.radius, 0.01..=2.0).logarithmic(true).max_decimals(3));
    ui.label("Strength");
    ui.add(Slider::new(&mut brush.strength, 0.0..=1.0).max_decimals(2));
    ComboBox::from_label("Falloff").selected_text(brush.falloff.name()).show_ui(ui, |ui| {
        for falloff in Falloff::ALL {
            ui.selectable_value(&mut brush.falloff, falloff, falloff.name());
        }
    });
    ui.checkbox(&mut brush.invert, "Dig instead of raise");
    ui.horizontal(|ui| {
        ui.label("Mirror");
        for (on, name) in brush.symmetry.iter_mut().zip(["X", "Y", "Z"]) {
            ui.toggle_value(on, name);
        }
    });
    ui.add_space(2.0);
    ui.weak("Ctrl inverts and Shift smooths while you paint. Esc cancels a stroke.");
    heading(ui, "Remesh");
    ui.horizontal(|ui| {
        ui.label("Voxel size");
        ui.add(
            DragValue::new(&mut state.studio.voxel_size)
                .speed(0.001)
                .range(0.002..=1.0)
                .max_decimals(3),
        );
    });
    if tool(ui, "Voxel remesh", "") {
        let voxel_size = state.studio.voxel_size;
        state.edit_mesh(DccOp::VoxelRemesh { voxel_size });
    }
    if tool(ui, "Subdivide", "") {
        state.edit_mesh(DccOp::Subdivide { levels: 1 });
    }
}

fn uv_tools(ui: &mut Ui, state: &mut EditorState, scene: &Scene) {
    select_modes(ui, state, scene);
    select_actions(ui, state, scene);
    heading(ui, "Seams");
    let [mark, clear] = pair(ui, ["Mark seam", "Clear seam"]);
    if mark || clear {
        state.edit_mesh(DccOp::SetSeam { seam: mark });
    }
    ui.weak("Alt-click an edge to select its loop.");
    heading(ui, "Unwrap");
    ui.horizontal(|ui| {
        ui.label("Margin");
        let margin = DragValue::new(&mut state.studio.margin).speed(0.001).range(0.0..=0.1);
        ui.add(margin.max_decimals(3));
    });
    let margin = state.studio.margin;
    let count = state
        .selection
        .and_then(|id| scene.editable_mesh(id))
        .map_or(1, |mesh| mesh.corner_layers().uv_sets as u32);
    // One more than there are stands for a new one.
    let uv_set = &mut state.studio.uv_set;
    *uv_set = (*uv_set).min(count).min(MAX_UV_SETS as u32 - 1);
    let name = |set: u32| match set < count {
        true => format!("UV {}", set + 1),
        false => "New set".to_owned(),
    };
    ui.horizontal(|ui| {
        ui.label("Set");
        ComboBox::from_id_salt("uv set").selected_text(name(*uv_set)).show_ui(ui, |ui| {
            for set in 0..(count + 1).min(MAX_UV_SETS as u32) {
                ui.selectable_value(uv_set, set, name(set));
            }
        });
    });
    let uv_set = *uv_set;
    if tool(ui, "Unwrap along seams", "U") {
        state.edit_mesh(DccOp::Unwrap { method: UnwrapMethod::Seams, margin, uv_set });
    }
    if tool(ui, "Smart box project", "") {
        state.edit_mesh(DccOp::Unwrap { method: UnwrapMethod::SmartBox, margin, uv_set });
    }
    let Some(mesh) = state.selection.and_then(|id| scene.editable_mesh(id)) else { return };
    // Measuring large meshes takes long, so do it once per change.
    let shown = (uv_set.min(count - 1)) as usize;
    let stamp = (mesh.shape_stamp(), shown);
    let report = match state.studio.uv_editor.report {
        Some((of, report)) if of == stamp => report,
        _ => {
            let report = uv::report(&mesh.with_uv_set(shown));
            state.studio.uv_editor.report = Some((stamp, report));
            report
        }
    };
    heading(ui, "Result");
    let plural = if report.charts == 1 { "" } else { "s" };
    ui.weak(format!("{} piece{plural}", report.charts));
    ui.weak(format!("{:.0}% of the square used", report.coverage * 100.0));
    ui.weak(format!("{:.2} angle distortion (1 is none)", report.angle_distortion));
}

/// Fields for the settings of an operator. Returns true if one changed.
pub(super) fn operator_settings(ui: &mut Ui, op: &mut DccOp) -> bool {
    let mut changed = false;
    let mut number = |ui: &mut Ui, label: &str, value: &mut f32, speed: f32, min: f32, max: f32| {
        ui.label(label);
        let field = DragValue::new(value).speed(speed).range(min..=max).max_decimals(4);
        changed |= ui.add(field.update_while_editing(false)).changed();
        ui.end_row();
    };
    let mut other = false;
    let any = f32::INFINITY;
    Grid::new("operator").num_columns(2).spacing([12.0, 5.0]).show(ui, |ui| {
        let mut count = |ui: &mut Ui, label: &str, value: &mut u32, max: u32| {
            ui.label(label);
            let field = DragValue::new(value).speed(0.05).range(1..=max);
            other |= ui.add(field.update_while_editing(false)).changed();
            ui.end_row();
        };
        match op {
            DccOp::Extrude { distance, individual, .. } => {
                number(ui, "Distance", distance, 0.005, -any, any);
                ui.label("Each face");
                other |= ui.checkbox(individual, "").changed();
                ui.end_row();
            }
            DccOp::Inset { thickness, depth, individual } => {
                number(ui, "Thickness", thickness, 0.002, 0.0, any);
                number(ui, "Depth", depth, 0.002, -any, any);
                ui.label("Each face");
                other |= ui.checkbox(individual, "").changed();
                ui.end_row();
            }
            DccOp::Bevel { width, segments, profile, .. } => {
                number(ui, "Width", width, 0.002, 0.0001, any);
                count(ui, "Segments", segments, 64);
                number(ui, "Profile", profile, 0.005, 0.0, 1.0);
            }
            DccOp::LoopCut { cuts, slide, .. } => {
                count(ui, "Cuts", cuts, 256);
                number(ui, "Slide", slide, 0.005, -1.0, 1.0);
            }
            DccOp::MergeByDistance { distance } => {
                number(ui, "Distance", distance, 0.0005, 0.0, any);
            }
            DccOp::Subdivide { levels } => count(ui, "Levels", levels, 6),
            DccOp::VoxelRemesh { voxel_size } => {
                number(ui, "Voxel size", voxel_size, 0.0005, 0.002, any);
            }
            DccOp::SetShading { sharp_angle_degrees: Some(angle), .. } => {
                number(ui, "Sharp above", angle, 0.5, 0.0, 180.0);
            }
            DccOp::Unwrap { margin, .. } => number(ui, "Margin", margin, 0.0005, 0.0, 0.1),
            DccOp::Transform { translation, rotation, scale, .. } => {
                for (i, label) in ["Move X", "Move Y", "Move Z"].into_iter().enumerate() {
                    number(ui, label, &mut translation[i], 0.005, -any, any);
                }
                if *rotation != Quat::IDENTITY {
                    let (y, x, z) = rotation.to_euler(EulerRot::YXZ);
                    let mut degrees = Vec3::new(x, y, z).map(f32::to_degrees);
                    let before = degrees;
                    for (i, label) in ["Turn X", "Turn Y", "Turn Z"].into_iter().enumerate() {
                        number(ui, label, &mut degrees[i], 0.5, -360.0, 360.0);
                    }
                    if degrees != before {
                        let r = degrees.map(f32::to_radians);
                        *rotation = Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z);
                    }
                }
                if *scale != Vec3::ONE {
                    for (i, label) in ["Scale X", "Scale Y", "Scale Z"].into_iter().enumerate() {
                        number(ui, label, &mut scale[i], 0.005, -any, any);
                    }
                }
            }
            _ => {}
        }
    });
    changed | other
}
