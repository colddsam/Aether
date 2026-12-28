//! Audio components in the inspector, and the scene's sound settings.

use aether_core::{
    AudioListener, AudioSettings, AudioSource, EngineCommand, EntityId, Patch, Scene, Sound,
    SynthPreset, Wave,
};
use egui::{ComboBox, Slider, Ui};

use crate::inspector::{check, choice, number, properties, section, slider};
use crate::state::{EditorState, UiAction, UiContext};

pub fn show(ui: &mut Ui, state: &mut EditorState, cx: &UiContext<'_>, id: EntityId) {
    let scene = cx.bus.scene();
    if let Some(source) = scene.audio_source(id) {
        section(ui, "Audio source", |ui| source_section(ui, state, scene, id, source));
    }
    if let Some(listener) = scene.audio_listener(id) {
        section(ui, "Audio listener", |ui| {
            let mut new = listener;
            let mut changed = false;
            properties(ui, "audio listener", |ui| {
                changed |= slider(ui, "Volume", &mut new.volume, 0.0..=2.0);
            });
            ui.weak("Hears the scene from here instead of from the camera.");
            if changed {
                state.edit(EngineCommand::SetAudioListener { id, audio_listener: Some(new) });
            }
            if ui.small_button("Remove listener").clicked() {
                state.command(EngineCommand::SetAudioListener { id, audio_listener: None });
            }
        });
    }
}

/// Entries of the "Add component" menu.
pub fn add_menu(ui: &mut Ui, state: &mut EditorState, scene: &Scene, id: EntityId) {
    if scene.audio_source(id).is_none() && ui.button("Audio source").clicked() {
        let audio_source = Some(AudioSource::default());
        state.command(EngineCommand::SetAudioSource { id, audio_source });
    }
    if scene.audio_listener(id).is_none() && ui.button("Audio listener").clicked() {
        let audio_listener = Some(AudioListener::default());
        state.command(EngineCommand::SetAudioListener { id, audio_listener });
    }
}

fn source_section(
    ui: &mut Ui,
    state: &mut EditorState,
    scene: &Scene,
    id: EntityId,
    current: AudioSource,
) {
    let mut source = current;
    let mut changed = false;
    ui.horizontal(|ui| {
        let selected = match source.sound {
            Sound::Clip { clip } => {
                scene.sound(clip).map_or("Missing", |sound| sound.name.as_str())
            }
            Sound::Synth { preset } => preset.name(),
            Sound::Patch { .. } => "Own patch",
        };
        ComboBox::from_id_salt("sound").selected_text(selected).show_ui(ui, |ui| {
            for (clip, sound) in scene.sounds() {
                let value = Sound::Clip { clip };
                changed |= ui.selectable_value(&mut source.sound, value, &sound.name).changed();
            }
            ui.weak("Synthesized");
            for preset in SynthPreset::ALL {
                let value = Sound::Synth { preset };
                changed |= ui.selectable_value(&mut source.sound, value, preset.name()).changed();
            }
        });
        if ui.button("File\u{2026}").on_hover_text("Use a .wav or .ogg file").clicked() {
            state.actions.push(UiAction::OpenSound(id));
        }
        if ui.button("Listen").clicked() {
            state.actions.push(UiAction::PreviewSound(source));
        }
    });
    if let Sound::Synth { preset } = source.sound
        && ui.small_button("Edit as own patch").clicked()
    {
        source.sound = Sound::Patch { patch: preset.patch() };
        changed = true;
    }
    if let Sound::Patch { patch } = &mut source.sound {
        changed |= patch_settings(ui, patch);
    }
    properties(ui, "audio source", |ui| {
        changed |= slider(ui, "Volume", &mut source.volume, 0.0..=2.0);
        changed |= slider(ui, "Pitch", &mut source.pitch, 0.25..=4.0);
        changed |= check(ui, "Loop", &mut source.looped, "Starts over at the end");
        let hint = "Otherwise a script has to start it";
        changed |= check(ui, "Start with Play", &mut source.autoplay, hint);
        let hint = "Otherwise it is equally loud everywhere, like music";
        changed |= check(ui, "In space", &mut source.spatial, hint);
        if source.spatial {
            changed |= number(ui, "Full volume to", &mut source.min_distance, 0.05, 0.01, " m");
            changed |= number(ui, "Silent from", &mut source.max_distance, 0.5, 0.02, " m");
            changed |= slider(ui, "Doppler", &mut source.doppler, 0.0..=3.0);
        }
        changed |= slider(ui, "Reverb", &mut source.reverb, 0.0..=1.0);
    });
    if changed {
        source.max_distance = source.max_distance.max(source.min_distance * 1.01);
        let audio_source = Some(source);
        state.edit(EngineCommand::SetAudioSource { id, audio_source });
    }
    if ui.small_button("Remove source").clicked() {
        state.command(EngineCommand::SetAudioSource { id, audio_source: None });
    }
}

fn patch_settings(ui: &mut Ui, patch: &mut Patch) -> bool {
    let mut changed = false;
    let hertz = |ui: &mut Ui, label: &str, value: &mut f32| {
        ui.label(label);
        ui.spacing_mut().slider_width = (ui.available_width() - 80.0).max(60.0);
        let slider = Slider::new(value, 20.0..=20_000.0).logarithmic(true).max_decimals(0);
        let changed = ui.add(slider.suffix(" Hz").update_while_editing(false)).changed();
        ui.end_row();
        changed
    };
    properties(ui, "patch", |ui| {
        changed |= choice(ui, "Wave", &mut patch.wave, &Wave::ALL, Wave::name);
        changed |= slider(ui, "Tone", &mut patch.tone, 0.0..=1.0);
        changed |= slider(ui, "Noise", &mut patch.noise, 0.0..=1.0);
        changed |= hertz(ui, "Pitch", &mut patch.frequency);
        changed |= hertz(ui, "Pitch at end", &mut patch.end_frequency);
        changed |= hertz(ui, "Filter", &mut patch.cutoff);
        changed |= hertz(ui, "Filter at end", &mut patch.end_cutoff);
        changed |= slider(ui, "Resonance", &mut patch.resonance, 0.0..=1.0);
        changed |= slider(ui, "Attack (s)", &mut patch.attack, 0.0..=2.0);
        changed |= slider(ui, "Decay (s)", &mut patch.decay, 0.0..=2.0);
        changed |= slider(ui, "Sustain", &mut patch.sustain, 0.0..=1.0);
        changed |= slider(ui, "Release (s)", &mut patch.release, 0.0..=2.0);
        changed |= slider(ui, "Length (s)", &mut patch.duration, 0.0..=5.0);
    });
    changed
}

/// Settings of the whole scene.
pub fn settings(
    ui: &mut Ui,
    state: &mut EditorState,
    scene: &Scene,
    audio: &mut AudioSettings,
) -> bool {
    let mut changed = false;
    properties(ui, "audio", |ui| {
        changed |= slider(ui, "Volume", &mut audio.volume, 0.0..=2.0);
        changed |= slider(ui, "Reverb", &mut audio.reverb, 0.0..=2.0);
        changed |= slider(ui, "Fade time (s)", &mut audio.reverb_seconds, 0.1..=10.0);
        changed |= slider(ui, "Softness", &mut audio.reverb_damping, 0.0..=1.0);
    });
    for (id, sound) in scene.sounds() {
        ui.horizontal(|ui| {
            ui.label(&sound.name);
            ui.weak(format!("{:.0} KB", sound.file.data().len() as f32 / 1024.0));
            if ui.small_button("Remove").on_hover_text("Remove the file from the scene").clicked() {
                state.command(EngineCommand::RemoveSound { id });
            }
        });
    }
    changed
}
