//! Dark theme shared by egui widgets and the dock.

use egui::{Color32, CornerRadius, Margin, Shadow, Stroke, vec2};

pub const BACKGROUND: Color32 = Color32::from_rgb(20, 21, 24);
pub const PANEL: Color32 = Color32::from_rgb(29, 31, 35);
pub const RAISED: Color32 = Color32::from_rgb(43, 46, 52);
pub const HOVERED: Color32 = Color32::from_rgb(56, 60, 68);
pub const BORDER: Color32 = Color32::from_rgb(50, 53, 60);
pub const TEXT: Color32 = Color32::from_rgb(214, 217, 223);
pub const TEXT_STRONG: Color32 = Color32::from_rgb(245, 246, 248);
pub const TEXT_WEAK: Color32 = Color32::from_rgb(146, 151, 161);
/// Same hue as the selection outline in the viewport.
pub const ACCENT: Color32 = Color32::from_rgb(240, 146, 58);
pub const SELECTED: Color32 = Color32::from_rgb(92, 61, 34);
pub const GOOD: Color32 = Color32::from_rgb(110, 196, 125);
pub const BAD: Color32 = Color32::from_rgb(240, 112, 104);
/// X, Y and Z.
pub const AXES: [Color32; 3] = [
    Color32::from_rgb(235, 82, 96),
    Color32::from_rgb(130, 200, 60),
    Color32::from_rgb(74, 142, 245),
];

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        let v = &mut style.visuals;
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.window_shadow =
            Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(120) };
        v.popup_shadow =
            Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(100) };
        v.extreme_bg_color = BACKGROUND;
        v.faint_bg_color = Color32::from_rgb(33, 35, 40);
        v.weak_text_color = Some(TEXT_WEAK);
        v.selection.bg_fill = SELECTED;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.hyperlink_color = ACCENT;
        v.error_fg_color = BAD;
        v.warn_fg_color = ACCENT;
        v.slider_trailing_fill = true;
        v.indent_has_left_vline = false;
        let radius = CornerRadius::same(4);
        v.window_corner_radius = CornerRadius::same(8);
        v.menu_corner_radius = CornerRadius::same(6);
        for (widget, fill, border, text) in [
            (&mut v.widgets.noninteractive, PANEL, BORDER, TEXT),
            (&mut v.widgets.inactive, RAISED, Color32::TRANSPARENT, TEXT),
            (&mut v.widgets.hovered, HOVERED, BORDER, TEXT_STRONG),
            (&mut v.widgets.active, HOVERED, ACCENT, TEXT_STRONG),
            (&mut v.widgets.open, RAISED, BORDER, TEXT_STRONG),
        ] {
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke = Stroke::new(1.0, border);
            widget.fg_stroke = Stroke::new(1.0, text);
            widget.corner_radius = radius;
            widget.expansion = 0.0;
        }
        let s = &mut style.spacing;
        s.item_spacing = vec2(8.0, 5.0);
        s.button_padding = vec2(8.0, 3.0);
        s.interact_size.y = 22.0;
        s.menu_margin = Margin::same(6);
        s.window_margin = Margin::same(14);
    });
}

pub fn dock(style: &egui::Style) -> egui_dock::Style {
    let mut dock = egui_dock::Style::from_egui(style);
    dock.main_surface_border_stroke = Stroke::NONE;
    dock.separator.width = 3.0;
    dock.separator.color_idle = BACKGROUND;
    dock.separator.color_hovered = HOVERED;
    dock.separator.color_dragged = ACCENT;
    dock.tab_bar.bg_fill = BACKGROUND;
    dock.tab_bar.hline_color = BACKGROUND;
    dock.tab_bar.height = 28.0;
    dock.tab.tab_body.bg_fill = PANEL;
    dock.tab.tab_body.stroke = Stroke::NONE;
    dock.tab.tab_body.inner_margin = Margin::same(8);
    for (tab, fill, text) in [
        (&mut dock.tab.active, PANEL, TEXT_STRONG),
        (&mut dock.tab.focused, PANEL, TEXT_STRONG),
        (&mut dock.tab.active_with_kb_focus, PANEL, ACCENT),
        (&mut dock.tab.focused_with_kb_focus, PANEL, ACCENT),
        (&mut dock.tab.inactive, BACKGROUND, TEXT_WEAK),
        (&mut dock.tab.inactive_with_kb_focus, BACKGROUND, ACCENT),
        (&mut dock.tab.hovered, RAISED, TEXT_STRONG),
    ] {
        tab.bg_fill = fill;
        tab.text_color = text;
        tab.outline_color = Color32::TRANSPARENT;
        tab.corner_radius = CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 };
    }
    dock.overlay.selection_color = ACCENT.gamma_multiply(0.35);
    dock
}
