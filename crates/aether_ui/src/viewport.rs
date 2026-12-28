//! The 3D viewport: camera navigation, picking, gizmos, drops and overlays.

use aether_core::EngineCommand;
use aether_core::glam::{Vec2, Vec3};
use aether_core::picking::{Ray, pick};
use aether_render::Msaa;
use egui::{
    Align, Align2, Color32, FontId, Frame, Key, Layout, Margin, PointerButton, Pos2, Rect,
    Response, Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};

use crate::assets::AssetItem;
use crate::gizmo::{GizmoInput, GizmoSpace, GizmoTool, Projector, Target};
use crate::state::{EditorMode, EditorState, PlayState, UiContext};
use crate::studio::{self, StudioMode};
use crate::theme;

const LOOK_SPEED: f32 = 0.005;

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    if rect.width() < 8.0 || rect.height() < 8.0 {
        return;
    }
    let scale = ui.ctx().pixels_per_point();
    state.viewport_pixels =
        [(rect.width() * scale).round() as u32, (rect.height() * scale).round() as u32];
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter_at(rect).image(cx.viewport_texture, rect, uv, Color32::WHITE);

    let in_studio = state.mode == EditorMode::Studio;
    if !(in_studio && state.studio.takes_pointer()) {
        navigate(ui, state, &response, rect);
    }
    let projector = Projector::new(state.camera.view(), rect);
    if !(in_studio && studio::viewport(ui, state, cx, &response, &projector)) {
        gizmo_and_picking(ui, state, cx, &response, &projector);
    }
    accept_drop(ui, state, cx, &response, &projector);

    toolbar(ui, state, rect);
    orientation_axes(ui, state, rect);
    if state.show_stats {
        statistics(ui, state, cx, rect);
    }
    if in_studio {
        studio::scene_overlays(ui, state, cx, rect);
    }
    if cx.play != PlayState::Stopped {
        play_banner(ui, cx, rect);
    }
}

fn navigate(ui: &Ui, state: &mut EditorState, response: &Response, rect: Rect) {
    let (modifiers, scroll, dt) =
        ui.input(|i| (i.modifiers, i.smooth_scroll_delta().y, i.stable_dt.min(0.1)));
    let delta = response.drag_delta();
    let turn = Vec2::new(delta.x, delta.y) * LOOK_SPEED;
    let alt_drag =
        response.dragged_by(PointerButton::Primary) && modifiers.alt && !state.gizmo.is_dragging();
    let middle = response.dragged_by(PointerButton::Middle);

    state.flying = response.dragged_by(PointerButton::Secondary);
    if state.flying {
        state.camera.look(turn);
        let axis = |positive: Key, negative: Key| {
            ui.input(|i| {
                f32::from(u8::from(i.key_down(positive)))
                    - f32::from(u8::from(i.key_down(negative)))
            })
        };
        let direction = Vec3::new(axis(Key::D, Key::A), axis(Key::E, Key::Q), axis(Key::S, Key::W));
        let boost = if modifiers.shift { 4.0 } else { 1.0 };
        state.camera.fly(direction, dt * boost);
        if scroll != 0.0 {
            state.camera.fly_speed =
                (state.camera.fly_speed * 1.002f32.powf(scroll)).clamp(0.1, 200.0);
        }
    } else if (middle && modifiers.shift) || (alt_drag && modifiers.shift) {
        state.camera.pan(Vec2::new(delta.x, delta.y) / rect.height());
    } else if middle || alt_drag {
        state.camera.orbit(turn);
    } else if response.contains_pointer() && scroll != 0.0 {
        state.camera.zoom(scroll / 50.0);
    }
    if state.flying || middle || alt_drag {
        state.interacting = true;
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
}

fn gizmo_and_picking(
    ui: &Ui,
    state: &mut EditorState,
    cx: &UiContext<'_>,
    response: &Response,
    projector: &Projector,
) {
    let scene = cx.bus.scene();
    let target = state.selection.and_then(|id| {
        Some(Target {
            id,
            local: scene.transform(id)?,
            parent: match scene.parent(id) {
                Some(parent) => scene.world_transform(parent)?,
                None => Default::default(),
            },
        })
    });
    let modifiers = ui.input(|i| i.modifiers);
    let input = GizmoInput {
        pointer: response.interact_pointer_pos().or_else(|| response.hover_pos()),
        press_origin: ui.input(|i| i.pointer.press_origin()),
        drag_started: response.drag_started_by(PointerButton::Primary) && !modifiers.alt,
        down: ui.input(|i| i.pointer.primary_down()),
        snap: modifiers.command,
    };
    if let Some(transform) = state.gizmo.update(target, state.tool, state.space, projector, input)
        && let Some(target) = target
    {
        state.edit(EngineCommand::SetTransform { id: target.id, transform });
    }
    state.interacting |= state.gizmo.is_dragging();

    if let Some(target) = &target {
        let painter = ui.painter_at(projector.rect);
        state.gizmo.paint(&painter, target, state.tool, state.space, projector);
    }
    light_icons(ui, state, cx, projector);

    if response.clicked()
        && !state.gizmo.is_active()
        && !modifiers.alt
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let icon = icon_at(cx, projector, pointer);
        state.selection = icon.or_else(|| pick(scene, &projector.ray(pointer)).map(|(id, _)| id));
    }
}

const ICON_RADIUS: f32 = 9.0;

/// Entities without a mesh are drawn as icons, so they can be seen and clicked.
fn for_each_icon(
    cx: &UiContext<'_>,
    projector: &Projector,
    mut visit: impl FnMut(aether_core::EntityId, Pos2, Color32),
) {
    let scene = cx.bus.scene();
    scene.for_each_light(|id, light, world| {
        if !scene.has_mesh(id)
            && let Some(at) = projector.screen_position(world.translation.into())
        {
            let c = light.color.clamp(Vec3::splat(0.25), Vec3::ONE).map(f32::sqrt) * 255.0;
            visit(id, at, Color32::from_rgb(c.x as u8, c.y as u8, c.z as u8));
        }
    });
}

fn light_icons(ui: &Ui, state: &EditorState, cx: &UiContext<'_>, projector: &Projector) {
    let painter = ui.painter_at(projector.rect);
    for_each_icon(cx, projector, |id, at, color| {
        let selected = state.selection == Some(id);
        let outline = if selected { theme::ACCENT } else { Color32::from_black_alpha(160) };
        painter.circle(at, 4.0, color, Stroke::new(1.5, outline));
        for i in 0..8 {
            let direction = egui::Vec2::angled(i as f32 * std::f32::consts::TAU / 8.0);
            painter.line_segment(
                [at + direction * 6.5, at + direction * ICON_RADIUS],
                Stroke::new(1.5, if selected { theme::ACCENT } else { color }),
            );
        }
    });
}

fn icon_at(
    cx: &UiContext<'_>,
    projector: &Projector,
    pointer: Pos2,
) -> Option<aether_core::EntityId> {
    let mut best = None;
    for_each_icon(cx, projector, |id, at, _| {
        let distance = at.distance(pointer);
        if distance <= ICON_RADIUS + 2.0 && best.is_none_or(|(d, _)| distance < d) {
            best = Some((distance, id));
        }
    });
    best.map(|(_, id)| id)
}

fn accept_drop(
    ui: &Ui,
    state: &mut EditorState,
    cx: &UiContext<'_>,
    response: &Response,
    projector: &Projector,
) {
    if response.dnd_hover_payload::<AssetItem>().is_some() {
        ui.painter_at(projector.rect).rect_stroke(
            projector.rect,
            0.0,
            Stroke::new(2.0, theme::ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    let Some(item) = response.dnd_release_payload::<AssetItem>() else { return };
    let Some(pointer) = ui.input(|i| i.pointer.latest_pos()) else { return };
    let ray = projector.ray(pointer);
    let hit = pick(cx.bus.scene(), &ray);
    match item.material() {
        Some(material) => {
            if let Some((id, _)) = hit {
                state.selection = Some(id);
                state.command(EngineCommand::SetMaterial { id, material: Some(material) });
            }
        }
        None => {
            let point = drop_point(&ray, hit.map(|(_, t)| t), state.camera.distance);
            if let Some(command) = item.spawn_at(point) {
                state.command(command);
            }
        }
    }
}

/// Surface under the pointer, else the ground, else a point in front of the camera.
fn drop_point(ray: &Ray, surface: Option<f32>, fallback: f32) -> Vec3 {
    let ground = ray.hit_plane(Vec3::ZERO, Vec3::Y).filter(|t| *t < 500.0);
    ray.at(surface.or(ground).unwrap_or(fallback))
}

fn overlay_frame() -> Frame {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(22, 23, 27, 215))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(6, 4))
}

pub(crate) fn overlay<R>(
    ui: &mut Ui,
    area: Rect,
    layout: Layout,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.scope_builder(UiBuilder::new().max_rect(area).layout(layout), |ui| {
        ui.set_clip_rect(area);
        overlay_frame().show(ui, add).inner
    })
    .inner
}

fn toolbar(ui: &mut Ui, state: &mut EditorState, rect: Rect) {
    let mut area = rect.shrink(10.0);
    // Separators fill the height they are given, so limit it to one row.
    area.set_height(area.height().min(32.0));
    overlay(ui, area, Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let in_studio = state.mode == EditorMode::Studio;
        if in_studio && state.studio_mode() != StudioMode::Object {
            ui.menu_button("View", |ui| view_options(ui, state));
            return;
        }
        for (tool, name, hint) in [
            (GizmoTool::Select, "Select", "Select (Q)"),
            (GizmoTool::Translate, "Move", "Move (W). Hold Ctrl to snap to 0.5 m"),
            (GizmoTool::Rotate, "Rotate", "Rotate (E). Hold Ctrl to snap to 15\u{b0}"),
            (GizmoTool::Scale, "Scale", "Scale (R). Hold Ctrl to snap to 0.1"),
        ] {
            let button = ui.selectable_value(&mut state.tool, tool, name);
            // In the studio these letters start other tools.
            if !in_studio {
                button.on_hover_text(hint);
            }
        }
        ui.separator();
        let (name, other) = match state.space {
            GizmoSpace::World => ("World", GizmoSpace::Local),
            GizmoSpace::Local => ("Local", GizmoSpace::World),
        };
        if ui.button(name).on_hover_text("Gizmo axes: world or local (X)").clicked() {
            state.space = other;
        }
        ui.separator();
        ui.menu_button("View", |ui| view_options(ui, state));
    });
}

pub fn view_options(ui: &mut Ui, state: &mut EditorState) {
    ui.checkbox(&mut state.show_grid, "Grid");
    ui.checkbox(&mut state.show_stats, "Statistics");
    ui.checkbox(&mut state.realtime, "Redraw continuously")
        .on_hover_text("Turn off to save power. Frame rates are then not meaningful.");
    let mut msaa = state.msaa == Msaa::X4;
    ui.checkbox(&mut msaa, "Anti-aliasing (4x MSAA)");
    state.msaa = if msaa { Msaa::X4 } else { Msaa::Off };
    ui.separator();
    let quarter = std::f32::consts::FRAC_PI_2;
    for (name, yaw, pitch) in [("Front", 0.0, 0.0), ("Right", quarter, 0.0), ("Top", 0.0, -quarter)]
    {
        if ui.button(name).clicked() {
            state.camera.look_along(yaw, pitch);
        }
    }
}

fn orientation_axes(ui: &Ui, state: &EditorState, rect: Rect) {
    let center = pos2(rect.right() - 46.0, rect.bottom() - 46.0);
    if rect.height() < 160.0 {
        return;
    }
    let view = state.camera.view();
    let mut axes = [0, 1, 2].map(|i| {
        let axis = Vec3::AXES[i];
        (i, vec2(axis.dot(view.right()), -axis.dot(view.up())), axis.dot(view.forward()))
    });
    // Far axes first.
    axes.sort_by(|a, b| b.2.total_cmp(&a.2));
    let painter = ui.painter_at(rect);
    for (i, direction, _) in axes {
        let tip = center + direction * 26.0;
        painter.line_segment([center, tip], Stroke::new(2.0, theme::AXES[i]));
        painter.circle_filled(tip, 7.5, theme::AXES[i]);
        painter.text(
            tip,
            Align2::CENTER_CENTER,
            ["X", "Y", "Z"][i],
            FontId::proportional(10.0),
            Color32::from_rgb(20, 20, 22),
        );
    }
}

fn statistics(ui: &mut Ui, state: &EditorState, cx: &UiContext<'_>, rect: Rect) {
    if rect.width() < 560.0 {
        return;
    }
    let area = Rect::from_min_max(pos2(rect.right() - 210.0, rect.top() + 10.0), rect.max);
    overlay(ui, area.with_max_x(rect.right() - 10.0), Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.set_width(188.0);
        let (average, slowest) = (cx.frame_times.average(), cx.frame_times.slowest_percent());
        let rate = |seconds: f32| if seconds > 0.0 { 1.0 / seconds } else { 0.0 };
        if state.realtime {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("{:.0} FPS", rate(average)))
                        .size(17.0)
                        .color(theme::TEXT_STRONG),
                );
                ui.label(format!("{:.2} ms", average * 1000.0));
            });
            ui.weak(format!("1% low {:.0} FPS", rate(slowest)));
            frame_graph(ui, cx);
        } else {
            ui.weak("Redrawing on demand");
        }
        let s = cx.stats;
        ui.weak(format!("Triangles: {}", grouped(s.triangles)));
        ui.weak(format!("Draw calls: {}", s.draw_calls));
        ui.weak(format!("Meshes: {}, point lights: {}", s.instances, s.point_lights));
    });
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn frame_graph(ui: &mut Ui, cx: &UiContext<'_>) {
    let (rect, _) = ui.allocate_exact_size(vec2(188.0, 26.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let width = rect.width() / crate::FrameTimes::CAPACITY as f32;
    // The full height is 33.3 ms (30 FPS); the line marks 16.7 ms (60 FPS).
    for (i, seconds) in cx.frame_times.iter().enumerate() {
        let height = (seconds * 30.0).min(1.0) * rect.height();
        let x = rect.left() + i as f32 * width;
        let bar =
            Rect::from_min_max(pos2(x, rect.bottom() - height), pos2(x + width, rect.bottom()));
        let color = if seconds > 1.0 / 28.0 { theme::BAD } else { theme::GOOD };
        painter.rect_filled(bar, 0.0, color.gamma_multiply(0.8));
    }
    painter.hline(rect.x_range(), rect.center().y, Stroke::new(1.0, Color32::from_white_alpha(50)));
}

fn play_banner(ui: &Ui, cx: &UiContext<'_>, rect: Rect) {
    let (text, color) = match cx.play {
        PlayState::Paused => ("Paused", theme::TEXT_WEAK),
        _ => ("Playing", theme::GOOD),
    };
    let painter = ui.painter_at(rect);
    painter.rect_stroke(rect, 0.0, Stroke::new(2.0, color), egui::StrokeKind::Inside);
    let text = format!("{text}  {:.1} s   Changes are undone when you stop", cx.play_seconds);
    let at = pos2(rect.center().x, rect.bottom() - 14.0);
    let galley = painter.layout_no_wrap(text, FontId::proportional(13.0), color);
    let bounds = Align2::CENTER_BOTTOM.anchor_size(at, galley.size());
    painter.rect_filled(bounds.expand2(vec2(10.0, 5.0)), 6.0, Color32::from_black_alpha(190));
    painter.galley(bounds.min, galley, color);
}

#[cfg(test)]
mod tests {
    #[test]
    fn groups_digits() {
        assert_eq!(super::grouped(7), "7");
        assert_eq!(super::grouped(1_234_567), "1,234,567");
    }
}
