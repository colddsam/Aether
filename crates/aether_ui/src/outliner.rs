//! Scene hierarchy with search, renaming, visibility and drag-and-drop reparenting.

use aether_core::glam::Vec3;
use aether_core::{AudioSource, EngineCommand, EntityDesc, EntityId, Primitive, Scene, Transform};
use egui::{
    Align2, Color32, FontId, Key, Rect, ScrollArea, Sense, Stroke, TextEdit, Ui, pos2, vec2,
};

use crate::assets::AssetItem;
use crate::state::{EditorState, UiContext};
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Row {
    pub id: EntityId,
    pub depth: usize,
    pub has_children: bool,
}

const ROW_HEIGHT: f32 = 22.0;
const INDENT: f32 = 14.0;

/// Flattens the hierarchy into visible rows. With a filter, matches are shown with their
/// ancestors and everything is expanded.
pub(crate) fn collect_rows(
    scene: &Scene,
    filter: &str,
    collapsed: &std::collections::HashSet<EntityId>,
    rows: &mut Vec<Row>,
) {
    fn visit(
        scene: &Scene,
        id: EntityId,
        depth: usize,
        filter: &str,
        collapsed: &std::collections::HashSet<EntityId>,
        rows: &mut Vec<Row>,
    ) -> bool {
        let Some(children) = scene.children(id) else { return false };
        let at = rows.len();
        rows.push(Row { id, depth, has_children: !children.is_empty() });
        let mut found =
            filter.is_empty() || scene.name(id).is_some_and(|n| n.to_lowercase().contains(filter));
        if !filter.is_empty() || !collapsed.contains(&id) {
            for &child in children.iter() {
                found |= visit(scene, child, depth + 1, filter, collapsed, rows);
            }
        }
        if !found {
            rows.truncate(at);
        }
        found
    }
    rows.clear();
    let filter = filter.trim().to_lowercase();
    for &root in scene.roots() {
        visit(scene, root, 0, &filter, collapsed, rows);
    }
}

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let scene = cx.bus.scene();
    ui.horizontal(|ui| {
        ui.menu_button("+ Add", |ui| add_menu(ui, state));
        ui.add(
            TextEdit::singleline(&mut state.outliner_filter)
                .hint_text("Search")
                .desired_width(f32::INFINITY),
        );
    });
    ui.add_space(2.0);

    let mut rows = std::mem::take(&mut state.outliner_rows);
    collect_rows(scene, &state.outliner_filter, &state.collapsed, &mut rows);
    if rows.is_empty() {
        ui.add_space(12.0);
        ui.vertical_centered(|ui| {
            ui.weak(if scene.is_empty() {
                "This scene is empty. Use Add to create something."
            } else {
                "Nothing matches your search."
            });
        });
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    ScrollArea::vertical().auto_shrink([false, false]).show_rows(
        ui,
        ROW_HEIGHT,
        rows.len(),
        |ui, range| {
            for row in &rows[range] {
                show_row(ui, state, scene, *row);
            }
            // The empty space below: click to deselect, drop to make a root.
            let rest = ui.available_rect_before_wrap();
            if rest.height() > 4.0 {
                let response = ui.interact(rest, ui.scope_id().with("rest"), Sense::click());
                if response.clicked() {
                    state.selection = None;
                }
                if let Some(id) = response.dnd_release_payload::<EntityId>()
                    && scene.parent(*id).is_some()
                {
                    state.command(reparent(*id, None));
                }
            }
        },
    );
    state.outliner_rows = rows;
}

fn reparent(id: EntityId, parent: Option<EntityId>) -> EngineCommand {
    EngineCommand::Reparent { id, parent, index: None, keep_world_transform: true }
}

pub fn add_menu(ui: &mut Ui, state: &mut EditorState) {
    let at = state.camera.focus.with_y(0.0);
    let mut add = |ui: &mut Ui, item: AssetItem| {
        if ui.button(item.name()).clicked()
            && let Some(command) = item.spawn_at(at)
        {
            state.command(command);
        }
    };
    for primitive in Primitive::ALL {
        add(ui, AssetItem::Mesh(primitive));
    }
    ui.separator();
    for item in [AssetItem::PointLight, AssetItem::Sun, AssetItem::Camera, AssetItem::Empty] {
        add(ui, item);
    }
    if ui.button("Sound").clicked() {
        let audio_source = Some(AudioSource::default());
        let entity = EntityDesc { audio_source, ..EntityDesc::empty("Sound") };
        let place = Transform::from_translation(at + Vec3::Y);
        state.command(EngineCommand::spawn(entity.at(place)));
    }
}

fn show_row(ui: &mut Ui, state: &mut EditorState, scene: &Scene, row: Row) {
    let Some(name) = scene.name(row.id) else { return };
    let id = row.id;
    let (rect, response) = ui
        .push_id(id.0, |ui| {
            ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click_and_drag())
        })
        .inner;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::TreeItem, true, state.selection == Some(id), &*name)
    });
    response.dnd_set_drag_payload(id);

    let selected = state.selection == Some(id);
    let accepts = |dragged: EntityId| !scene.is_ancestor_or_self(dragged, id);
    let drop_target = response.dnd_hover_payload::<EntityId>().is_some_and(|d| accepts(*d));
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, 4.0, theme::SELECTED);
    } else if response.hovered() {
        painter.rect_filled(rect, 4.0, theme::RAISED);
    }
    if drop_target {
        let stroke = Stroke::new(1.5, theme::ACCENT);
        painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
    }

    let x = rect.left() + 4.0 + row.depth as f32 * INDENT;
    if row.has_children {
        let area = Rect::from_min_size(pos2(x, rect.top()), vec2(INDENT, ROW_HEIGHT));
        let toggle = ui.interact(area, response.id.with("expand"), Sense::click());
        let open = !state.collapsed.contains(&id);
        triangle(&painter, area.center(), open);
        if toggle.clicked() && !state.collapsed.remove(&id) {
            state.collapsed.insert(id);
        }
    }

    let visible = scene.is_visible(id);
    kind_icon(&painter, pos2(x + INDENT + 7.0, rect.center().y), scene, id);

    let eye_area = Rect::from_min_max(pos2(rect.right() - 26.0, rect.top()), rect.max);
    let text_area = Rect::from_min_max(pos2(x + INDENT + 19.0, rect.top()), eye_area.left_bottom());
    let is_renaming = state.renaming.as_ref().is_some_and(|(r, _)| *r == id);
    if is_renaming {
        rename_field(ui, state, text_area, &name);
    } else {
        let color = match (visible, selected) {
            (false, _) => theme::TEXT_WEAK.gamma_multiply(0.7),
            (true, true) => theme::TEXT_STRONG,
            (true, false) => theme::TEXT,
        };
        ui.painter_at(text_area).text(
            text_area.left_center(),
            Align2::LEFT_CENTER,
            &*name,
            FontId::proportional(13.0),
            color,
        );
    }

    let eye = ui
        .interact(eye_area, response.id.with("visible"), Sense::click())
        .on_hover_text(if visible { "Hide" } else { "Show" });
    if !visible || response.contains_pointer() || eye.hovered() {
        let color = if eye.hovered() { theme::TEXT_STRONG } else { theme::TEXT_WEAK };
        eye_icon(&painter, eye_area.center(), visible, color);
    }
    if eye.clicked() {
        state.command(EngineCommand::SetVisible { id, visible: !visible });
    }

    if response.clicked() || response.secondary_clicked() {
        state.selection = Some(id);
    }
    if response.double_clicked() {
        state.renaming = Some((id, name.to_string()));
    }
    if let Some(dragged) = response.dnd_release_payload::<EntityId>()
        && accepts(*dragged)
        && scene.parent(*dragged) != Some(id)
    {
        state.command(reparent(*dragged, Some(id)));
        state.collapsed.remove(&id);
    }
    response.context_menu(|ui| {
        if ui.button("Rename").clicked() {
            state.renaming = Some((id, name.to_string()));
        }
        if ui.button("Duplicate").clicked()
            && let Some(command) = EngineCommand::duplicate(scene, id)
        {
            state.command(command);
        }
        if scene.parent(id).is_some() && ui.button("Move to top level").clicked() {
            state.command(reparent(id, None));
        }
        ui.separator();
        if ui.button("Delete").clicked() {
            state.command(EngineCommand::Delete { id });
        }
    });
}

fn rename_field(ui: &mut Ui, state: &mut EditorState, area: Rect, current: &str) {
    let Some((id, text)) = &mut state.renaming else { return };
    let id = *id;
    let field = ui.put(area, TextEdit::singleline(text).id_salt("rename").char_limit(128));
    let done = field.lost_focus();
    if !field.has_focus() && !done {
        field.request_focus();
    }
    if done {
        let name = text.trim().to_owned();
        state.renaming = None;
        let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
        if !cancelled && !name.is_empty() && name != current {
            state.command(EngineCommand::Rename { id, name });
        }
    }
}

fn triangle(painter: &egui::Painter, c: egui::Pos2, open: bool) {
    let points = if open {
        vec![c + vec2(-4.0, -2.5), c + vec2(4.0, -2.5), c + vec2(0.0, 3.0)]
    } else {
        vec![c + vec2(-2.5, -4.0), c + vec2(3.0, 0.0), c + vec2(-2.5, 4.0)]
    };
    painter.add(egui::Shape::convex_polygon(points, theme::TEXT_WEAK, Stroke::NONE));
}

fn kind_icon(painter: &egui::Painter, c: egui::Pos2, scene: &Scene, id: EntityId) {
    let line = |color| Stroke::new(1.4, color);
    if scene.light(id).is_some() {
        let color = Color32::from_rgb(245, 208, 96);
        painter.circle_filled(c, 2.8, color);
        for i in 0..8 {
            let d = egui::Vec2::angled(i as f32 * std::f32::consts::TAU / 8.0);
            painter.line_segment([c + d * 4.3, c + d * 6.2], line(color));
        }
    } else if scene.camera(id).is_some() {
        let color = Color32::from_rgb(120, 180, 240);
        let body = Rect::from_center_size(c - vec2(1.5, 0.0), vec2(8.0, 6.5));
        painter.rect_stroke(body, 1.0, line(color), egui::StrokeKind::Middle);
        painter.add(egui::Shape::convex_polygon(
            vec![c + vec2(2.8, 0.0), c + vec2(6.0, -3.0), c + vec2(6.0, 3.0)],
            color,
            Stroke::NONE,
        ));
    } else if scene.has_mesh(id) {
        let color = theme::ACCENT;
        let top = [vec2(0.0, -6.0), vec2(5.2, -3.0), vec2(0.0, 0.0), vec2(-5.2, -3.0)];
        painter.add(egui::Shape::closed_line(top.map(|v| c + v).to_vec(), line(color)));
        for [a, b] in [
            [vec2(-5.2, -3.0), vec2(-5.2, 3.0)],
            [vec2(5.2, -3.0), vec2(5.2, 3.0)],
            [vec2(0.0, 0.0), vec2(0.0, 6.0)],
            [vec2(-5.2, 3.0), vec2(0.0, 6.0)],
            [vec2(5.2, 3.0), vec2(0.0, 6.0)],
        ] {
            painter.line_segment([c + a, c + b], line(color));
        }
    } else if scene.audio_source(id).is_some() {
        let color = Color32::from_rgb(130, 205, 180);
        let speaker = [vec2(-5.5, -2.0), vec2(-3.0, -2.0), vec2(0.5, -5.0)];
        let mirrored = speaker.iter().rev().map(|v| vec2(v.x, -v.y));
        let outline = speaker.into_iter().chain(mirrored).map(|v| c + v).collect();
        painter.add(egui::Shape::closed_line(outline, line(color)));
        for (x, y) in [(2.8, 2.2), (5.2, 4.2)] {
            painter.line_segment([c + vec2(x, -y), c + vec2(x, y)], line(color));
        }
    } else {
        for d in [vec2(5.0, 0.0), vec2(0.0, 5.0)] {
            painter.line_segment([c - d, c + d], line(theme::TEXT_WEAK));
        }
    }
}

fn eye_icon(painter: &egui::Painter, c: egui::Pos2, open: bool, color: Color32) {
    let stroke = Stroke::new(1.3, color);
    let curve = |sign: f32| {
        (0..=8)
            .map(|i| {
                let t = i as f32 / 8.0;
                c + vec2(-6.0 + 12.0 * t, sign * 4.0 * (t * std::f32::consts::PI).sin())
            })
            .collect::<Vec<_>>()
    };
    painter.add(egui::Shape::line(curve(1.0), stroke));
    if open {
        painter.add(egui::Shape::line(curve(-1.0), stroke));
        painter.circle_filled(c, 1.8, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_core::{CommandBus, CommandSource, EntityDesc};
    use std::collections::HashSet;

    #[test]
    fn rows_respect_collapsing_and_search() {
        let mut bus = CommandBus::default();
        let mut add = |name: &str, parent| {
            let entity = EntityDesc::empty(name);
            let command = EngineCommand::Spawn { id: None, parent, index: None, entity };
            bus.dispatch(CommandSource::Editor, command).unwrap().created[0]
        };
        let house = add("House", None);
        let door = add("Door", Some(house));
        let handle = add("Handle", Some(door));
        let tree = add("Tree", None);
        let rows = |filter: &str, collapsed: &[EntityId]| {
            let collapsed: HashSet<_> = collapsed.iter().copied().collect();
            let mut rows = Vec::new();
            collect_rows(bus.scene(), filter, &collapsed, &mut rows);
            rows.iter().map(|r| (r.id, r.depth)).collect::<Vec<_>>()
        };
        assert_eq!(rows("", &[]), [(house, 0), (door, 1), (handle, 2), (tree, 0)]);
        assert_eq!(rows("", &[door]), [(house, 0), (door, 1), (tree, 0)]);
        // A match inside a collapsed branch is still found, together with its ancestors.
        assert_eq!(rows(" HANDLE ", &[house]), [(house, 0), (door, 1), (handle, 2)]);
        assert_eq!(rows("zzz", &[]), []);
    }
}
