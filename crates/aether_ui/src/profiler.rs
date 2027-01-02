//! What the renderer costs and how it is set up.

use aether_core::{EngineCommand, RenderOptions, RenderTier};
use egui::{DragValue, Grid, ProgressBar, RichText, ScrollArea, Slider, Ui};

use crate::inspector::section;
use crate::state::{EditorState, UiContext};
use crate::{theme, viewport};

const MIB: f32 = (1 << 20) as f32;

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        section(ui, "Render settings", |ui| settings(ui, state, cx));
        section(ui, "Frame time", |ui| frame_times(ui, cx));
        section(ui, "Geometry", |ui| geometry(ui, cx));
        section(ui, "Graphics memory", |ui| memory(ui, state, cx));
    });
}

fn rows(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    Grid::new(id).num_columns(2).min_col_width(110.0).spacing([10.0, 5.0]).show(ui, add);
}

fn settings(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let bus = cx.bus;
    let mut options = RenderOptions::default();
    rows(ui, "render settings", |ui| {
        ui.label("Tier");
        ui.menu_button(bus.render_tier().name(), |ui| viewport::render_tiers(ui, state, bus));
        ui.end_row();
        ui.label("Reflected light");
        ui.menu_button(bus.gi_mode().name(), |ui| viewport::gi_modes(ui, state, bus));
        ui.end_row();
        ui.label("Show");
        ui.menu_button(bus.debug_view().name(), |ui| viewport::debug_views(ui, state, bus));
        ui.end_row();
        ui.label("Anti-aliasing");
        let mut taa = bus.render_settings().taa;
        if ui.checkbox(&mut taa, "Temporal").changed() {
            options.taa = Some(taa);
        }
        ui.end_row();
        ui.label("Fog density");
        let mut environment = *bus.scene().environment();
        let slider = Slider::new(&mut environment.fog.density, 0.0..=0.5)
            .update_while_editing(false)
            .max_decimals(3);
        let enabled = bus.render_tier() == RenderTier::Tier2;
        let response = ui.add_enabled(enabled, slider);
        if response.on_disabled_hover_text("Only Tier 2 shows fog").changed() {
            state.edit(EngineCommand::SetEnvironment { environment });
        }
        ui.end_row();
    });
    if options != RenderOptions::default() {
        state.command(EngineCommand::SetRenderOptions { options });
    }
}

fn frame_times(ui: &mut Ui, cx: &UiContext<'_>) {
    rows(ui, "cpu time", |ui| {
        ui.label("Processor");
        ui.label(RichText::new(format!("{:.2} ms", cx.cpu_milliseconds)).monospace());
        ui.end_row();
    });
    let Some(times) = cx.pass_times else {
        ui.weak("This device cannot measure the time on the graphics card.");
        return;
    };
    let total: f32 = times.iter().map(|t| t.milliseconds).sum();
    rows(ui, "gpu times", |ui| {
        ui.label(RichText::new("Graphics card").strong());
        ui.label(RichText::new(format!("{total:.2} ms")).strong().monospace());
        ui.end_row();
        for time in times {
            ui.label(time.name);
            let share = time.milliseconds / total.max(1e-6);
            bar(ui, share, format!("{:.2} ms", time.milliseconds), theme::SELECTED);
            ui.end_row();
        }
    });
}

fn bar(ui: &mut Ui, share: f32, text: String, color: egui::Color32) {
    let text = RichText::new(text).monospace().size(12.0).color(theme::TEXT_STRONG);
    ui.add(ProgressBar::new(share).fill(color).corner_radius(2).desired_height(16.0).text(text));
}

fn geometry(ui: &mut Ui, cx: &UiContext<'_>) {
    let s = cx.stats;
    rows(ui, "geometry", |ui| {
        let mut row = |label: &str, value: String| {
            ui.label(label);
            ui.label(RichText::new(value).monospace());
            ui.end_row();
        };
        row("Draw calls", s.draw_calls.to_string());
        row("Triangles", grouped(s.triangles));
        row("Instances", grouped(s.instances.into()));
        if s.point_lights > 0 {
            row("Lamps", s.point_lights.to_string());
            row("Shadow tiles drawn", s.shadow_tiles_drawn.to_string());
        }
        if s.splats > 0 || s.splats_left_out > 0 {
            row("Splats", grouped(s.splats.into()));
        }
        if cx.bus.render_tier() != RenderTier::Tier0 {
            row("Meshlets drawn", grouped(s.meshlets_drawn.into()));
            row("Meshlets culled", grouped(s.meshlets_culled.into()));
        }
    });
    if s.lights_without_shadow > 0 {
        let text = format!(
            "{} lamps shine through things: there is no room for more shadows. Turn off \
             \"Shadows\" for lamps that do not need them.",
            s.lights_without_shadow
        );
        ui.colored_label(theme::BAD, text);
    }
    if s.splats_left_out > 0 {
        let count = grouped(s.splats_left_out.into());
        let text = format!("{count} splats are not shown: this device has no room for them.");
        ui.colored_label(theme::BAD, text);
    }
    if s.pixels_left_unsorted > 0 {
        let count = grouped(s.pixels_left_unsorted.into());
        let text = format!(
            "{count} pixels of transparent surfaces are not sorted: too many lie behind each other."
        );
        ui.colored_label(theme::BAD, text);
    }
}

fn memory(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let total = cx.memory.iter().map(|m| m.bytes).sum::<u64>() as f32 / MIB;
    let mut budget = cx.bus.render_settings().memory_budget;
    let share = total / budget as f32;
    let color = if share > 1.0 { theme::BAD } else { theme::SELECTED };
    bar(ui, share.min(1.0), format!("{total:.0} of {budget} MiB"), color);
    ui.add_space(4.0);
    rows(ui, "memory", |ui| {
        for part in cx.memory {
            ui.label(part.name);
            let size = format!("{:.1} MiB", part.bytes as f32 / MIB);
            ui.label(RichText::new(size).monospace());
            ui.end_row();
        }
        ui.label("Budget");
        let field = DragValue::new(&mut budget)
            .range(64..=65_536)
            .speed(16)
            .suffix(" MiB")
            .update_while_editing(false);
        if ui.add(field).changed() {
            let options = RenderOptions { memory_budget: Some(budget), ..Default::default() };
            state.edit(EngineCommand::SetRenderOptions { options });
        }
        ui.end_row();
    });
    ui.weak(
        "What the renderer has allocated itself. The budget only sets when this bar turns red.",
    );
}

/// Digits in groups of three.
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() * 4 / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn digits_are_grouped() {
        assert_eq!([0, 999, 1000, 1234567].map(super::grouped), ["0", "999", "1 000", "1 234 567"]);
    }
}
