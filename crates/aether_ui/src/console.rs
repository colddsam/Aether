//! Command console and agent activity log.

use aether_core::glam::Vec3;
use aether_core::{CommandSource, EngineCommand, EntityId, LogEntry, Primitive, Scene};
use egui::{Color32, Key, RichText, ScrollArea, TextEdit, Ui};

use crate::assets::AssetItem;
use crate::state::{EditorState, UiAction, UiContext};
use crate::theme;
use aether_game::PlayState;

const HELP: &str = "\
add <cube|sphere|plane|cylinder|cone|torus|capsule|light|sun|camera|empty>
select <name or #id>, delete, duplicate, rename <name>, show, hide, move <x> <y> <z>
undo, redo, play, pause, stop, run <JSON command>";

fn log_line(ui: &mut Ui, entry: &LogEntry) {
    let source_color = match entry.source {
        CommandSource::Agent => theme::ACCENT,
        CommandSource::Console => Color32::from_rgb(120, 180, 240),
        CommandSource::Script => theme::GOOD,
        CommandSource::Editor | CommandSource::System => theme::TEXT_WEAK,
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_sized(
            [52.0, 16.0],
            egui::Label::new(
                RichText::new(entry.source.name()).monospace().size(12.0).color(source_color),
            )
            .halign(egui::Align::Min),
        );
        let color = if entry.is_error { theme::BAD } else { theme::TEXT };
        ui.label(RichText::new(&entry.message).monospace().size(12.0).color(color));
        if entry.count > 1 {
            ui.label(
                RichText::new(format!("x{}", entry.count))
                    .monospace()
                    .size(12.0)
                    .color(theme::TEXT_WEAK),
            );
        }
    });
}

fn log(ui: &mut Ui, cx: &UiContext<'_>, height: f32, keep: impl Fn(&LogEntry) -> bool) -> bool {
    let mut any = false;
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(height)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for entry in cx.bus.log().iter().filter(|e| keep(e)) {
                any = true;
                log_line(ui, entry);
            }
            if !any {
                ui.weak("Nothing yet.");
            }
        });
    any
}

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    log(ui, cx, (ui.available_height() - 32.0).max(20.0), |_| true);
    let field = ui.add(
        TextEdit::singleline(&mut state.console_input)
            .font(egui::TextStyle::Monospace)
            .hint_text("Type a command, or help")
            .desired_width(f32::INFINITY),
    );
    if field.has_focus() {
        let step = ui.input(|i| {
            i32::from(i.key_pressed(Key::ArrowDown)) - i32::from(i.key_pressed(Key::ArrowUp))
        });
        if step != 0 {
            let last = state.console_history.len();
            state.console_cursor =
                state.console_cursor.saturating_add_signed(step as isize).min(last);
            state.console_input =
                state.console_history.get(state.console_cursor).cloned().unwrap_or_default();
        }
    }
    if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        field.request_focus();
        let input = std::mem::take(&mut state.console_input);
        let input = input.trim();
        if !input.is_empty() {
            if state.console_history.last().map(String::as_str) != Some(input) {
                state.console_history.push(input.to_owned());
            }
            state.console_cursor = state.console_history.len();
            run(state, cx.bus.scene(), input);
        }
    }
}

pub fn agent_activity(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>) {
    let mcp = cx.mcp;
    if !mcp.available {
        ui.label("The MCP server needs the desktop app: a web page cannot accept connections.");
    } else {
        ui.horizontal_wrapped(|ui| {
            let mut enabled = mcp.http_url.is_some();
            if ui.checkbox(&mut enabled, "MCP server over HTTP").changed() {
                state.actions.push(UiAction::SetMcpHttp(enabled));
            }
            if mcp.stdio {
                ui.label(RichText::new("stdio connected at launch").color(theme::GOOD));
            }
        });
        if let Some(url) = &mcp.http_url {
            ui.horizontal(|ui| {
                ui.label(RichText::new(url).monospace().color(theme::GOOD));
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(url.clone());
                }
            });
            ui.weak("Any program on this computer can edit the open scene while this is on.");
        } else if !mcp.stdio {
            ui.weak("Turn this on to let an MCP client inspect and edit the open scene.");
        }
    }
    ui.separator();
    log(ui, cx, ui.available_height(), |e| e.source == CommandSource::Agent);
}

fn find(scene: &Scene, target: &str) -> Result<EntityId, String> {
    if let Some(number) = target.strip_prefix('#') {
        return number
            .parse()
            .map(EntityId)
            .ok()
            .filter(|&id| scene.contains(id))
            .ok_or_else(|| format!("There is no entity {target}"));
    }
    let records = scene.records();
    records
        .iter()
        .find(|r| r.entity.name == target)
        .or_else(|| records.iter().find(|r| r.entity.name.eq_ignore_ascii_case(target)))
        .map(|r| r.id)
        .ok_or_else(|| format!("There is no entity named {target}"))
}

fn asset(name: &str) -> Option<AssetItem> {
    Some(match name {
        "light" => AssetItem::PointLight,
        "spot" => AssetItem::SpotLight,
        "area" => AssetItem::AreaLight,
        "sun" => AssetItem::Sun,
        "camera" => AssetItem::Camera,
        "empty" => AssetItem::Empty,
        _ => AssetItem::Mesh(
            Primitive::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(name))?,
        ),
    })
}

fn run(state: &mut EditorState, scene: &Scene, input: &str) {
    match interpret(state, scene, input) {
        Ok(Some(action)) => state.actions.push(action),
        Ok(None) => {}
        Err(message) => state.actions.push(UiAction::Note { message, is_error: true }),
    }
}

fn interpret(
    state: &mut EditorState,
    scene: &Scene,
    input: &str,
) -> Result<Option<UiAction>, String> {
    let (verb, rest) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    let rest = rest.trim();
    let selected = || {
        state
            .selection
            .filter(|&id| scene.contains(id))
            .ok_or_else(|| "Select an entity first".to_owned())
    };
    let command = match verb.to_lowercase().as_str() {
        "help" => {
            return Ok(Some(UiAction::Note { message: HELP.to_owned(), is_error: false }));
        }
        "add" => asset(&rest.to_lowercase())
            .and_then(|item| item.spawn_at(state.camera.focus.with_y(0.0)))
            .ok_or_else(|| format!("Cannot add \"{rest}\". Type help for the list"))?,
        "select" => {
            state.selection = Some(find(scene, rest)?);
            return Ok(None);
        }
        "delete" => EngineCommand::Delete { id: selected()? },
        "duplicate" => EngineCommand::duplicate(scene, selected()?)
            .ok_or_else(|| "Select an entity first".to_owned())?,
        "rename" => EngineCommand::Rename { id: selected()?, name: rest.to_owned() },
        "show" => EngineCommand::SetVisible { id: selected()?, visible: true },
        "hide" => EngineCommand::SetVisible { id: selected()?, visible: false },
        "move" => {
            let id = selected()?;
            let numbers: Vec<f32> =
                rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
            let translation: [f32; 3] =
                numbers.try_into().map_err(|_| "Usage: move <x> <y> <z>".to_owned())?;
            let mut transform = scene.transform(id).unwrap_or_default();
            transform.translation = Vec3::from(translation);
            EngineCommand::SetTransform { id, transform }
        }
        "undo" => EngineCommand::Undo,
        "redo" => EngineCommand::Redo,
        "play" => return Ok(Some(UiAction::SetPlay(PlayState::Playing))),
        "pause" => return Ok(Some(UiAction::SetPlay(PlayState::Paused))),
        "stop" => return Ok(Some(UiAction::SetPlay(PlayState::Stopped))),
        "run" => {
            match serde_json::from_str(rest).map_err(|e| format!("Invalid command: {e}"))? {
                // The File menu asks about unsaved changes first.
                EngineCommand::LoadScene { .. } => {
                    return Err("Use File > Open to load a scene".to_owned());
                }
                command => command,
            }
        }
        _ => return Err(format!("Unknown command \"{verb}\". Type help for the list")),
    };
    Ok(Some(UiAction::Command { command: Box::new(command), gesture: None, from_console: true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_core::CommandBus;

    #[test]
    fn console_commands_become_actions() {
        let mut bus = CommandBus::default();
        let mut state = EditorState::default();
        let mut execute = |state: &mut EditorState, input: &str| -> Result<(), String> {
            let action = interpret(state, bus.scene(), input)?;
            if let Some(UiAction::Command { command, from_console: true, .. }) = action {
                bus.dispatch(CommandSource::Console, *command).map_err(|e| e.to_string())?;
            }
            Ok(())
        };
        for input in ["add cube", "select cube", "rename Big Box", "move 1 2 3", "hide"] {
            execute(&mut state, input).unwrap_or_else(|e| panic!("{input}: {e}"));
        }
        execute(&mut state, r#"run {"type":"set_visible","id":1,"visible":true}"#).unwrap();
        for bad in ["fly", "add banana", "select nobody", "select #42", "move 1 2", "run {}"] {
            assert!(execute(&mut state, bad).is_err(), "{bad}");
        }
        execute(&mut state, "select #1").unwrap();
        let scene = bus.scene();
        let id = state.selection.unwrap();
        assert_eq!(&*scene.name(id).unwrap(), "Big Box");
        assert_eq!(scene.transform(id).unwrap().translation, Vec3::new(1.0, 2.0, 3.0));
        assert!(scene.is_visible(id));
    }
}
