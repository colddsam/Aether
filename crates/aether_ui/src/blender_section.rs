//! The link to Blender and other programs: a window for all of it, and what it knows about one entity.

use aether_core::layers::is_inside;
use aether_core::{EngineCommand, EntityId, Link, LinkSource, LinkedKind, Scene};
use aether_interchange::link::{Conflict, Side};
use egui::{RichText, Ui};

use crate::inspector::section;
use crate::state::{EditorState, UiAction, UiContext};
use crate::theme;

/// What a part of a thing is called, such as `transform` or `clip:Walk`.
fn field_name(field: &str) -> String {
    match field.strip_prefix("clip:") {
        Some(clip) => format!("animation {clip}"),
        None if field == "deleted" => "deleted here, changed there".to_owned(),
        None if field == "transform" => "position, rotation or scale".to_owned(),
        None if field == "light" => "light settings".to_owned(),
        None if field == "camera" => "camera settings".to_owned(),
        None if field == "body" => "physics settings".to_owned(),
        None if field == "values" => "settings".to_owned(),
        None => field.to_owned(),
    }
}

/// The program whose version a button stands for.
fn other(cx: &UiContext<'_>) -> String {
    match cx.blender.listener.as_deref() {
        None | Some("") => "Blender's".to_owned(),
        Some(apps) if apps.contains(" and ") => "the other one's".to_owned(),
        Some(app) => format!("{}'s", app.split(' ').next().unwrap_or(app)),
    }
}

/// `driven` says that Blender has to mute something for this side's version.
fn choose(ui: &mut Ui, state: &mut EditorState, other: &str, id: Option<&str>, driven: bool) {
    if driven {
        ui.weak(
            "Something else than keys moves it in Blender. Keeping Aether's mutes that there. \
             It can be given back.",
        );
    }
    ui.horizontal(|ui| {
        for (text, side) in
            [("Keep Aether's".to_owned(), Side::Aether), (format!("Use {other}"), Side::Other)]
        {
            if ui.small_button(text).clicked() {
                state.actions.push(UiAction::ResolveLink { id: id.map(str::to_owned), side });
            }
        }
    });
}

/// Who moves something that constraints, drivers or parents move in Blender, and a way to change
/// that.
pub(crate) fn movement(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId) {
    let Some(driven) = scene.driven(id) else { return };
    let by = driven.by.join(", ");
    let item = scene.links().find_map(|(_, l)| l.link.item_of(id));
    let agreed = item.and_then(|(_, i)| i.agreed.get("driven")).map(|a| a.theirs.as_str());
    if driven.muted {
        let is_done = agreed == Some("aether");
        ui.label(format!("Aether moves it. Muted in Blender: {by}"));
        if !is_done {
            ui.weak("Blender mutes this at the next exchange.");
        }
        let hint = "Blender unmutes all of it and moves this again, as before";
        if ui.button("Give back to Blender").on_hover_text(hint).clicked() {
            state.command(EngineCommand::LeadMovement { id, aether: false });
        }
        return;
    }
    ui.label(format!("Moved in Blender by {by}"));
    if agreed == Some("aether") {
        ui.weak("Blender unmutes this at the next exchange.");
    }
    if driven.locked {
        ui.weak("Aether cannot take over, because its own keys or a library also move it there.");
        return;
    }
    ui.weak("It follows Blender, so its place and keys are locked here.");
    let hint = "Mutes this in Blender and turns the movement into keys. Nothing is deleted, and \
                it can be given back";
    if ui.button("Take over").on_hover_text(hint).clicked() {
        state.command(EngineCommand::LeadMovement { id, aether: true });
    }
}

pub fn window(ctx: &egui::Context, state: &mut EditorState, cx: &UiContext<'_>) {
    if !state.show_blender {
        return;
    }
    let mut is_open = true;
    egui::Window::new("Blender link")
        .open(&mut is_open)
        .default_width(380.0)
        // Without this it would hide the menus.
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .collapsible(false)
        .show(ctx, |ui| content(ui, state, cx));
    state.show_blender = is_open;
}

fn content(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let link = cx.blender;
    if link.available {
        let mut is_on = link.port.is_some();
        if ui.checkbox(&mut is_on, "Let Blender connect").changed() {
            state.actions.push(UiAction::SetBlenderLink(is_on));
        }
        match (&link.listener, link.port) {
            (Some(app), _) => {
                let app = if app.is_empty() { "Blender" } else { app };
                ui.label(RichText::new(format!("{app} follows changes")).color(theme::GOOD));
            }
            (None, Some(port)) => {
                ui.weak(format!("Waiting for Blender on 127.0.0.1, port {port}"));
            }
            (None, None) => {
                ui.weak(
                    "Turn this on, then use the Aether tab in Blender's sidebar. It needs the \
                     Aether add-on. Unity connects with its package, under Window > Aether. \
                     Only programs of yours on this computer can connect.",
                );
            }
        }
    } else {
        ui.label("The live link needs the desktop app: a web page cannot accept connections.");
    }
    if ui.button("Open a file from an add-on\u{2026}").clicked() {
        state.actions.push(UiAction::OpenBlenderPackage);
    }
    files(ui, state, cx);
    if let Some(last) = &link.last {
        ui.separator();
        ui.label(format!(
            "Last update: {} added, {} changed, {} removed",
            last.added, last.changed, last.removed
        ));
        egui::ScrollArea::vertical().id_salt("link warnings").max_height(120.0).show(ui, |ui| {
            for warning in &last.warnings {
                ui.weak(warning);
            }
        });
    }
    if link.conflicts.is_empty() {
        return;
    }
    ui.separator();
    ui.label(RichText::new("Changed on both sides").strong().color(theme::TEXT_STRONG));
    ui.weak("Nothing was overwritten. Choose what to keep.");
    egui::ScrollArea::vertical().id_salt("link conflicts").max_height(260.0).show(ui, |ui| {
        for (id, name, fields, driven) in grouped(&link.conflicts) {
            ui.add_space(4.0);
            ui.label(format!("{name}: {fields}"));
            choose(ui, state, &other(cx), Some(id), driven);
        }
    });
    if link.conflicts.len() > 1 {
        ui.separator();
        ui.label("All of them");
        choose(ui, state, &other(cx), None, link.conflicts.iter().any(|c| c.driven));
    }
}

/// The linked files, and the program that reads those of Blender.
fn files(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let link = cx.blender;
    if let Some(name) = &link.reading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Reading {name}"));
        });
    }
    if link.files.is_empty() {
        return;
    }
    ui.separator();
    ui.label(RichText::new("Linked files").strong().color(theme::TEXT_STRONG));
    for file in &link.files {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(&file.name).on_hover_text(&file.path);
            let color = if file.is_changed { theme::ACCENT } else { theme::TEXT_WEAK };
            ui.colored_label(color, file.state);
        });
        let Some(asset) = cx.bus.scene().link(file.link) else { continue };
        let can_read = link.reading.is_none() && !(file.is_blend && link.program.is_none());
        ui.horizontal(|ui| {
            let button = ui.add_enabled(can_read, egui::Button::new("Reimport").small());
            let why = "Choose the program of Blender below";
            if button.on_disabled_hover_text(why).clicked() {
                state.actions.push(UiAction::Reimport(file.link));
            }
            let Some(source) = &asset.link.source else { return };
            let mut automatic = source.automatic;
            let can_change = automatic || is_inside(&source.path);
            let check = egui::Checkbox::new(&mut automatic, "By itself");
            let check = ui.add_enabled(can_change, check);
            let why = "Only for files in the folder of the saved scene";
            if check.on_disabled_hover_text(why).changed() {
                let mut new = (*asset.link).clone();
                new.source = Some(LinkSource { automatic, ..source.clone() });
                state.command(EngineCommand::SetLink { id: file.link, link: new.into() });
            }
            if ui.small_button("Unlink").on_hover_text("Keeps everything in the scene").clicked() {
                state.command(EngineCommand::RemoveLink { id: file.link });
            }
        });
    }
    if !link.files.iter().any(|f| f.is_blend) {
        return;
    }
    ui.add_space(6.0);
    let known = link.program.as_ref().or(link.found_program.as_ref());
    let text = state.blender_program.get_or_insert_with(|| known.cloned().unwrap_or_default());
    ui.weak("Program that reads files of Blender while it is closed");
    ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
    if link.program.as_ref() != Some(text) {
        let text = text.clone();
        let button = egui::Button::new("Use this program").small();
        if ui.add_enabled(!text.trim().is_empty(), button).clicked() {
            state.actions.push(UiAction::SetBlenderProgram(text));
        }
    }
}

/// One line for each thing, since it is decided about as a whole.
fn grouped(conflicts: &[Conflict]) -> Vec<(&str, &str, String, bool)> {
    let mut out: Vec<(&str, &str, String, bool)> = Vec::new();
    for c in conflicts {
        match out.iter_mut().find(|(id, ..)| *id == c.id) {
            Some((.., fields, driven)) => {
                *fields += &format!(", {}", field_name(&c.field));
                *driven |= c.driven;
            }
            None => out.push((&c.id, &c.name, field_name(&c.field), c.driven)),
        }
    }
    out
}

/// The object that an entity belongs to in one of the scene's links.
fn find(link: &Link, id: EntityId) -> Option<(&str, LinkedKind)> {
    link.item_of(id).map(|(id, item)| (id, item.kind))
}

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>, id: EntityId) {
    let scene = cx.bus.scene();
    let found = scene.links().find_map(|(_, l)| find(&l.link, id).map(|f| (l, f)));
    let Some((asset, (item, kind))) = found else { return };
    section(ui, "Link", |ui| {
        let what = if kind == LinkedKind::Collection { "Collection" } else { "Object" };
        ui.label(format!("{what} in {}", asset.name));
        if let Some(source) = &asset.link.source {
            ui.weak(&source.path);
        }
        movement(ui, state, scene, id);
        let rig = format!("{item}/rig");
        let own = |c: &&Conflict| c.id == item || c.id == rig;
        let conflicts: Vec<Conflict> = cx.blender.conflicts.iter().filter(own).cloned().collect();
        for (id, _, fields, driven) in grouped(&conflicts) {
            ui.colored_label(theme::ACCENT, format!("Changed on both sides: {fields}"));
            choose(ui, state, &other(cx), Some(id), driven);
        }
    });
}
