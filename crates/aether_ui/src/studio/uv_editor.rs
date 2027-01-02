//! A flat view of how the surface is laid out on its texture.

use aether_core::EntityId;
use aether_core::dcc::uv::UvReport;
use aether_core::dcc::{BMesh, RenderMesh};
use aether_core::glam::Vec2;
use egui::{Color32, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::state::{EditorState, UiContext};
use crate::theme;

/// Larger meshes show only the outlines of their pieces, to keep the interface fast.
const MAX_LINES: usize = 20_000;

struct Layout {
    entity: EntityId,
    uv_set: usize,
    /// Stamps of the shape and the selection it was made from.
    stamps: [u64; 2],
    inner: Vec<[Vec2; 2]>,
    outline: Vec<[Vec2; 2]>,
    selected: Vec<[Vec2; 3]>,
    simplified: bool,
}

impl Layout {
    fn new(entity: EntityId, uv_set: usize, mesh: &BMesh, triangles: &RenderMesh) -> Self {
        let mesh = &*mesh.with_uv_set(uv_set);
        let uvs = uv_set.checked_sub(1).and_then(|i| triangles.more_uvs.get(i));
        let uvs = uvs.unwrap_or(&triangles.uvs);
        let side = |l| {
            let corner = mesh.corner(l)?;
            Some([corner.uv, mesh.corner(corner.next)?.uv])
        };
        let near = |a: Vec2, b: Vec2| a.abs_diff_eq(b, 1e-5);
        let (mut inner, mut outline) = (Vec::new(), Vec::new());
        let simplified = mesh.edge_count() > MAX_LINES;
        for (edge, _) in mesh.edges() {
            let mut sides = mesh.edge_loops(edge).filter_map(side);
            let (first, second) = (sides.next(), sides.next());
            match (first, second) {
                (Some([a, b]), Some([c, d]))
                    if (near(a, c) && near(b, d)) || (near(a, d) && near(b, c)) =>
                {
                    if !simplified {
                        inner.push([a, b]);
                    }
                }
                _ => outline.extend(first.into_iter().chain(second)),
            }
        }
        outline.truncate(MAX_LINES);
        let selected = triangles
            .triangle_indices()
            .zip(&triangles.triangle_faces)
            .filter(|(_, face)| mesh.face(**face).is_some_and(|f| f.selected))
            .take(MAX_LINES)
            .map(|(corners, _)| corners.map(|i| uvs[i]))
            .collect();
        let stamps = [mesh.shape_stamp(), mesh.selection_stamp()];
        Self { entity, uv_set, stamps, inner, outline, selected, simplified }
    }
}

#[derive(Default)]
pub(crate) struct UvEditor {
    layout: Option<Layout>,
    /// Measured for a mesh with this stamp, and one of its sets of UVs.
    pub(super) report: Option<((u64, usize), UvReport)>,
    /// Centre of the view in UV space and its scale in points; `None` fits the square.
    view: Option<(Vec2, f32)>,
}

pub(crate) fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let scene = cx.bus.scene();
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    if rect.width() < 20.0 || rect.height() < 20.0 {
        return;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::BACKGROUND);
    let message = |text: &str| {
        let font = egui::FontId::proportional(13.0);
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, text, font, theme::TEXT_WEAK);
    };
    let editor = &mut state.studio.uv_editor;
    let Some(id) = state.selection.filter(|&id| scene.has_mesh(id)) else {
        message("Select an object with a mesh to see its UV layout.");
        return;
    };
    let (Some(mesh), Some(triangles)) = (scene.editable_mesh(id), scene.render_mesh(id)) else {
        message("Edit this object (Tab) to see its UV layout.");
        return;
    };
    let stamps = [mesh.shape_stamp(), mesh.selection_stamp()];
    let uv_set = (state.studio.uv_set as usize).min(mesh.corner_layers().uv_sets - 1);
    let is_shown = |l: &Layout| (l.entity, l.uv_set, l.stamps) == (id, uv_set, stamps);
    if !editor.layout.as_ref().is_some_and(is_shown) {
        editor.layout = Some(Layout::new(id, uv_set, &mesh, &triangles));
    }

    let fitted = (Vec2::splat(0.5), rect.size().min_elem() * 0.9);
    let (mut center, mut scale) = editor.view.unwrap_or(fitted);
    if response.dragged_by(PointerButton::Primary) || response.dragged_by(PointerButton::Middle) {
        let moved = response.drag_delta() / scale;
        center -= Vec2::new(moved.x, moved.y);
        editor.view = Some((center, scale));
    }
    if response.double_clicked() {
        editor.view = None;
    }
    let scroll = ui.input(|i| i.smooth_scroll_delta().y);
    if let Some(pointer) = response.hover_pos()
        && scroll != 0.0
    {
        let offset = pointer - rect.center();
        let offset = Vec2::new(offset.x, offset.y);
        let zoomed = (scale * 1.003f32.powf(scroll)).clamp(20.0, 50_000.0);
        // What is under the pointer stays there.
        center += offset / scale - offset / zoomed;
        scale = zoomed;
        editor.view = Some((center, scale));
    }
    let at = |uv: Vec2| -> Pos2 {
        let p = (uv - center) * scale;
        rect.center() + vec2(p.x, p.y)
    };

    let square = Rect::from_min_max(at(Vec2::ZERO), at(Vec2::ONE));
    painter.rect_filled(square, 0.0, theme::PANEL);
    let grid = Stroke::new(1.0, Color32::from_white_alpha(10));
    for i in 1..8 {
        let p = at(Vec2::splat(i as f32 / 8.0));
        painter.vline(p.x, square.y_range(), grid);
        painter.hline(square.x_range(), p.y, grid);
    }
    painter.rect_stroke(square, 0.0, Stroke::new(1.0, theme::BORDER), StrokeKind::Outside);

    let Some(layout) = &editor.layout else { return };
    let mut fill = egui::Mesh::default();
    for corners in &layout.selected {
        let first = fill.vertices.len() as u32;
        for &uv in corners {
            fill.colored_vertex(at(uv), theme::ACCENT.gamma_multiply(0.35));
        }
        fill.add_triangle(first, first + 1, first + 2);
    }
    painter.add(fill);
    let lines = |lines: &[[Vec2; 2]], stroke: Stroke| {
        painter.extend(lines.iter().filter_map(|line| {
            let points = line.map(at);
            rect.intersects(Rect::from_two_pos(points[0], points[1]))
                .then_some(Shape::LineSegment { points, stroke })
        }));
    };
    lines(&layout.inner, Stroke::new(1.0, Color32::from_white_alpha(70)));
    lines(&layout.outline, Stroke::new(1.4, Color32::from_rgb(222, 92, 80)));
    let note = if layout.simplified {
        "Only the outlines of the pieces are shown, because the mesh is large"
    } else {
        "Drag to move, scroll to zoom, double-click to show all"
    };
    let font = egui::FontId::proportional(12.0);
    let corner = pos2(rect.left() + 8.0, rect.bottom() - 6.0);
    painter.text(corner, egui::Align2::LEFT_BOTTOM, note, font, theme::TEXT_WEAK);
}
