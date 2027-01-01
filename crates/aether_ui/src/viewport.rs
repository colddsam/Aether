//! The 3D viewport: camera navigation, picking, gizmos, drops and overlays.

use aether_core::glam::{Vec2, Vec3};
use aether_core::picking::{Ray, pick};
use aether_core::{CommandBus, DebugView, EngineCommand, GiMode, RenderOptions, RenderTier};
use aether_render::Msaa;
use egui::{
    Align, Align2, Color32, FontId, Frame, Key, Layout, Margin, PointerButton, Pos2, Rect,
    Response, Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};

use crate::assets::AssetItem;
use crate::debug_overlay;
use crate::gizmo::{GizmoInput, GizmoSpace, GizmoTool, Projector};
use crate::lamp_keys;
use crate::state::{EditorMode, EditorState, UiContext};
use crate::studio::{self, StudioMode};
use crate::theme;
use aether_game::PlayState;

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
    if !(in_studio && state.studio.takes_pointer()) && !state.game_camera {
        navigate(ui, state, &response, rect);
    }
    let projector = Projector::new(state.view(cx.bus.scene()), rect);
    if !(in_studio && studio::viewport(ui, state, cx, &response, &projector)) {
        gizmo_and_picking(ui, state, cx, &response, &projector);
    }
    accept_drop(ui, state, cx, &response, &projector);
    debug_overlay::paint(&ui.painter_at(rect), state, cx, &projector);
    game_keys(ui, state, cx, &response);

    toolbar(ui, state, cx.bus, rect);
    orientation_axes(ui, projector.view, rect);
    if state.show_stats {
        statistics(ui, state, cx, rect);
    }
    if in_studio {
        studio::scene_overlays(ui, state, cx, rect);
    } else if cx.play == PlayState::Stopped {
        lamp_keys::timeline(ui, state, cx.bus.scene(), rect);
    }
    if cx.play != PlayState::Stopped {
        play_banner(ui, state, cx, rect);
    }
}

/// While the scene plays, a click into the viewport gives the keyboard to scripts, and Escape
/// takes it back.
fn game_keys(ui: &Ui, state: &mut EditorState, cx: &UiContext<'_>, response: &Response) {
    let begins = cx.play == PlayState::Playing && !state.was_playing;
    state.was_playing = cx.play == PlayState::Playing;
    if !state.was_playing {
        if std::mem::take(&mut state.game_keys) {
            response.surrender_focus();
        }
        return;
    }
    if begins || response.clicked() {
        response.request_focus();
    }
    if response.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
        response.surrender_focus();
        state.game_keys = false;
        return;
    }
    // Focus may arrive only in the next frame.
    state.game_keys = response.has_focus();
    if state.game_keys {
        // Otherwise arrows and Tab would move on to the next field.
        let all = egui::EventFilter {
            tab: true,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, all));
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
    let free = state.selection.filter(|id| !scene.is_led_elsewhere(*id));
    let target = free.and_then(|id| state.target(scene, id));
    let modifiers = ui.input(|i| i.modifiers);
    let origin = ui.input(|i| i.pointer.press_origin());
    let covered = origin.or(response.hover_pos()).is_some_and(|at| state.timeline_covers(at));
    let input = GizmoInput {
        pointer: response.interact_pointer_pos().or_else(|| response.hover_pos()),
        press_origin: origin,
        drag_started: response.drag_started_by(PointerButton::Primary)
            && !modifiers.alt
            && !covered,
        down: ui.input(|i| i.pointer.primary_down()),
        snap: modifiers.command,
    };
    if let Some(transform) = state.gizmo.update(target, state.tool, state.space, projector, input)
        && let Some(target) = target
    {
        let command = state.place(scene, target.id, transform);
        state.edit(command);
    }
    state.interacting |= state.gizmo.is_dragging();

    if let Some(target) = &target {
        let painter = ui.painter_at(projector.rect);
        state.gizmo.paint(&painter, target, state.tool, state.space, projector);
    }
    light_icons(ui, state, cx, projector);

    if response.clicked()
        && !state.gizmo.is_active()
        && !covered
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

fn toolbar(ui: &mut Ui, state: &mut EditorState, bus: &CommandBus, rect: Rect) {
    let mut area = rect.shrink(10.0);
    // Separators fill the height they are given, so limit it to one row.
    area.set_height(area.height().min(32.0));
    overlay(ui, area, Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let in_studio = state.mode == EditorMode::Studio;
        if in_studio && state.studio_mode() != StudioMode::Object {
            ui.menu_button("View", |ui| view_options(ui, state, bus));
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
        ui.menu_button("View", |ui| view_options(ui, state, bus));
    });
}

pub fn view_options(ui: &mut Ui, state: &mut EditorState, bus: &CommandBus) {
    ui.checkbox(&mut state.show_grid, "Grid");
    ui.checkbox(&mut state.show_stats, "Statistics");
    ui.checkbox(&mut state.game_camera, "Look through the camera")
        .on_hover_text("The selected camera, or else the first one in the scene");
    ui.menu_button("Helper lines", |ui| {
        let lines = &mut state.debug;
        ui.checkbox(&mut lines.colliders, "Colliders")
            .on_hover_text("Green: awake. Grey: asleep. Blue: fixed. Yellow: sensor");
        ui.checkbox(&mut lines.contacts, "Contacts");
        ui.checkbox(&mut lines.rays, "Raycasts of scripts");
        ui.checkbox(&mut lines.sounds, "Reach of sounds");
        ui.checkbox(&mut lines.bones, "Bones");
    });
    ui.checkbox(&mut state.realtime, "Redraw continuously")
        .on_hover_text("Turn off to save power. Frame rates are then not meaningful.");
    let settings = bus.render_settings();
    let mut taa = settings.taa;
    if ui.checkbox(&mut taa, "Temporal anti-aliasing").changed() {
        let options = RenderOptions { taa: Some(taa), ..RenderOptions::default() };
        state.command(EngineCommand::SetRenderOptions { options });
    }
    let mut msaa = state.msaa == Msaa::X4;
    let usable = !taa && bus.render_tier() == RenderTier::Tier0;
    ui.add_enabled(usable, egui::Checkbox::new(&mut msaa, "4x MSAA"))
        .on_disabled_hover_text("Used in Tier 0 while temporal anti-aliasing is off");
    state.msaa = if msaa { Msaa::X4 } else { Msaa::Off };
    ui.menu_button(format!("Renderer: {}", bus.render_tier().name()), |ui| {
        render_tiers(ui, state, bus);
    });
    ui.menu_button(format!("Reflected light: {}", bus.gi_mode().name()), |ui| {
        gi_modes(ui, state, bus);
    });
    ui.menu_button(format!("Show: {}", bus.debug_view().name()), |ui| {
        debug_views(ui, state, bus);
    });
    ui.separator();
    let quarter = std::f32::consts::FRAC_PI_2;
    for (name, yaw, pitch) in [("Front", 0.0, 0.0), ("Right", quarter, 0.0), ("Top", 0.0, -quarter)]
    {
        if ui.button(name).clicked() {
            state.camera.look_along(yaw, pitch);
        }
    }
}

/// Chooses the render tier.
pub fn render_tiers(ui: &mut Ui, state: &mut EditorState, bus: &CommandBus) {
    let support = bus.render_support();
    let chosen = bus.render_settings().tier;
    let automatic = format!("Automatic ({})", support.automatic.name());
    if ui.radio(chosen.is_none(), automatic).clicked() {
        state.command(EngineCommand::SetRenderTier { tier: None });
    }
    for tier in RenderTier::ALL {
        let button = egui::RadioButton::new(chosen == Some(tier), tier.name());
        let response = ui.add_enabled(tier <= support.best, button);
        if response.on_disabled_hover_text(&*support.missing).clicked() {
            state.command(EngineCommand::SetRenderTier { tier: Some(tier) });
        }
    }
}

/// Chooses how reflected light is computed.
pub fn gi_modes(ui: &mut Ui, state: &mut EditorState, bus: &CommandBus) {
    let tier = bus.render_tier();
    let settings = bus.render_settings();
    for mode in GiMode::ALL {
        let name = match mode {
            GiMode::Auto => format!("Automatic ({})", bus.resolve_gi(mode).name()),
            _ => mode.name().to_owned(),
        };
        let button = egui::RadioButton::new(settings.gi == mode, name);
        let response = ui.add_enabled(mode.needs() <= tier, button);
        let hint = format!("Needs {} or higher", mode.needs().name());
        if response.on_disabled_hover_text(hint).clicked() {
            let options = RenderOptions { gi: Some(mode), ..RenderOptions::default() };
            state.command(EngineCommand::SetRenderOptions { options });
        }
    }
    ui.separator();
    let mut adapt = settings.adapt_to_device;
    let hint = "Games use a lower tier and cheaper light on devices that are too weak for what is \
                chosen here. The editor always shows what is chosen.";
    if ui.checkbox(&mut adapt, "Less on weak devices").on_hover_text(hint).changed() {
        let options = RenderOptions { adapt_to_device: Some(adapt), ..RenderOptions::default() };
        state.command(EngineCommand::SetRenderOptions { options });
    }
}

/// Chooses between the finished image and what the renderer works with.
pub fn debug_views(ui: &mut Ui, state: &mut EditorState, bus: &CommandBus) {
    for view in DebugView::ALL {
        let button = egui::RadioButton::new(bus.debug_view() == view, view.name());
        let response = ui.add_enabled(view.works_in(bus.render_tier()), button);
        if response.on_disabled_hover_text("Needs Tier 1 or higher").clicked() {
            let options = RenderOptions { debug_view: Some(view), ..RenderOptions::default() };
            state.command(EngineCommand::SetRenderOptions { options });
        }
    }
}

fn orientation_axes(ui: &Ui, view: aether_render::CameraView, rect: Rect) {
    let center = pos2(rect.right() - 46.0, rect.bottom() - 46.0);
    if rect.height() < 160.0 {
        return;
    }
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
        if s.meshlets_drawn > 0 {
            let (drawn, culled) = (s.meshlets_drawn, s.meshlets_culled);
            ui.weak(format!("Meshlets: {drawn} drawn, {culled} culled"));
        }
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

fn play_banner(ui: &Ui, state: &EditorState, cx: &UiContext<'_>, rect: Rect) {
    let (text, color) = match cx.play {
        PlayState::Paused => ("Paused", theme::TEXT_WEAK),
        _ => ("Playing", theme::GOOD),
    };
    let painter = ui.painter_at(rect);
    painter.rect_stroke(rect, 0.0, Stroke::new(2.0, color), egui::StrokeKind::Inside);
    let keys = match cx.play {
        PlayState::Playing if state.game_keys => "Keys go to the game, Esc takes them back",
        PlayState::Playing => "Click here to give the game your keys",
        _ => "Changes are undone when you stop",
    };
    let text = format!("{text}  {:.1} s   {keys}", cx.play_seconds);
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
