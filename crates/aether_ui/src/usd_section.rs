//! Variants of imported OpenUSD files in the inspector.

use std::sync::Arc;

use aether_core::{EntityId, Layers, UsdPrim};
use aether_interchange::usd::{self, VariantSet};
use egui::{ComboBox, Ui};

use crate::inspector::{properties, section};
use crate::state::{EditorState, UiAction, UiContext};

/// The variants of a file, and what they were read from.
pub(crate) struct Known {
    layers: Arc<Layers>,
    link: UsdPrim,
    sets: Result<Vec<VariantSet>, String>,
}

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>, id: EntityId) {
    let scene = cx.bus.scene();
    let Some(link) = scene.usd_prim(id) else { return };
    let Some(file) = usd::file_of(scene, id) else { return };
    let source = scene.usd_prim(file).and_then(|l| Some((scene.layers_of(l.layers)?, l)));
    let Some((asset, of_file)) = source else { return };
    let is_known = state
        .variants
        .as_ref()
        .is_some_and(|k| Arc::ptr_eq(&k.layers, &asset.layers) && k.link == of_file);
    if !is_known {
        let sets = usd::variants(scene, file).map_err(|e| e.to_string());
        state.variants = Some(Known { layers: asset.layers.clone(), link: of_file, sets });
    }
    let mut chosen = None;
    section(ui, "OpenUSD", |ui| {
        ui.label(&asset.name);
        ui.weak(&link.prim);
        match state.variants.as_ref().map(|k| &k.sets) {
            Some(Ok(sets)) => {
                // The file shows all, and other entities only their own.
                let shown = sets.iter().filter(|s| id == file || s.prim == link.prim);
                properties(ui, "usd variants", |ui| {
                    for set in shown {
                        ui.label(&set.name).on_hover_text(&set.prim);
                        let current = set.selected.as_deref().unwrap_or_default();
                        ComboBox::from_id_salt((&set.prim, &set.name))
                            .selected_text(current)
                            .show_ui(ui, |ui| {
                                for option in &set.options {
                                    let is_current = option == current;
                                    if ui.selectable_label(is_current, option).clicked()
                                        && !is_current
                                    {
                                        chosen = Some((set.clone(), option.clone()));
                                    }
                                }
                            });
                        ui.end_row();
                    }
                });
            }
            Some(Err(error)) => {
                ui.weak(format!("The layers cannot be read: {error}"));
            }
            None => {}
        }
    });
    let Some((set, option)) = chosen else { return };
    match usd::set_variant(scene, file, &set.prim, &set.name, &option) {
        Ok(new) => {
            state.command(new.command);
            for message in new.warnings {
                state.actions.push(UiAction::Note { message, is_error: false });
            }
        }
        Err(error) => {
            let message = format!("Could not show the variant {option}: {error}");
            state.actions.push(UiAction::Note { message, is_error: true });
        }
    }
}
