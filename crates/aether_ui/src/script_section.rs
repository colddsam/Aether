//! The script of an entity in the inspector.

use aether_core::{EngineCommand, EntityId, Scene, ScriptId, ScriptSource, check_script_name};
use egui::{ComboBox, Ui};

use crate::inspector::section;
use crate::state::{EditorState, UiContext};
use crate::theme;

const TEMPLATE: &str = "\
// Variables here belong to each entity. Functions use them as this.speed.
let speed = 2.0;

fn on_start() {
    log.info(`${entity.name} is ready`);
}

// 60 times per second.
fn on_fixed_update(dt) {
}

// Also: fn on_collision_enter(hit) with hit.other, hit.point, hit.normal and hit.impulse,
// and fn on_key_pressed(key).
";

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>, id: EntityId) {
    let scene = cx.bus.scene();
    let Some(current) = scene.script(id) else { return };
    section(ui, "Script", |ui| {
        let mut script = current;
        ui.horizontal(|ui| {
            let name = scene.script_asset(current).map_or("Missing", |s| s.name.as_str());
            ComboBox::from_id_salt("script").selected_text(name).show_ui(ui, |ui| {
                for (other, asset) in scene.scripts() {
                    ui.selectable_value(&mut script, other, &asset.name);
                }
            });
            if ui.button("Edit").clicked() {
                state.open_script = Some(current);
                state.show_script = true;
            }
        });
        if script != current {
            state.command(EngineCommand::SetScript { id, script: Some(script) });
        }
        status(ui, cx, current);
        if ui.small_button("Remove script").on_hover_text("The scene keeps it").clicked() {
            state.command(EngineCommand::SetScript { id, script: None });
        }
    });
}

/// Whether the script works.
pub fn status(ui: &mut Ui, cx: &UiContext<'_>, script: ScriptId) {
    let Some(status) = cx.scripts.status(script) else { return };
    if let Some(error) = &status.compile_error {
        ui.colored_label(theme::BAD, error.to_string());
    } else if let Some(error) = &status.runtime_error {
        ui.colored_label(theme::BAD, format!("Stopped at {error}"));
    } else {
        ui.weak(format!("Compiled in {:.1} ms", status.milliseconds));
    }
}

/// Entries of the "Add component" menu.
pub fn add_menu(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId) {
    if scene.script(id).is_some() {
        return;
    }
    if ui.button("New script").clicked() {
        state.command(create(scene, id, template()));
    }
    if ui.button("New logic graph").clicked() {
        let source = ScriptSource::graph(crate::script_editor::first_graph());
        state.command(create(scene, id, source));
    }
    for (script, asset) in scene.scripts() {
        if ui.button(format!("Script {}", asset.name)).clicked() {
            state.command(EngineCommand::SetScript { id, script: Some(script) });
        }
    }
}

/// A script to start from.
pub fn template() -> ScriptSource {
    ScriptSource::code(TEMPLATE)
}

/// Makes a script that is named after the entity which runs it.
pub fn create(scene: &Scene, id: EntityId, source: ScriptSource) -> EngineCommand {
    let entity = scene.name(id).map(|n| (*n).to_owned()).unwrap_or_default();
    let base = if check_script_name(&entity).is_ok() { entity } else { "Script".to_owned() };
    let taken =
        |name: &str| scene.scripts().any(|(_, script)| script.name.eq_ignore_ascii_case(name));
    let names = std::iter::once(base.clone()).chain((2..).map(|i| format!("{base} {i}")));
    let name = names.into_iter().find(|n| !taken(n)).unwrap_or(base);
    let script = ScriptId(scene.next_asset_id());
    EngineCommand::Batch {
        label: format!("New script {name}"),
        commands: vec![
            EngineCommand::AddScript { id: Some(script), name, source },
            EngineCommand::SetScript { id, script: Some(script) },
        ],
    }
}
