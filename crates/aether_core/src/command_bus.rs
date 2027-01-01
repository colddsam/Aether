//! Owns the scene, executes commands, and keeps undo/redo history plus an activity log.

use std::collections::VecDeque;

use aether_asset::rig::Property;
use aether_asset::{ImageId, NodeId};
use glam::{Affine3A, Quat, Vec3};

use crate::animation::RigId;
use crate::audio::SoundId;
use crate::command::{CommandError, EngineCommand};
use crate::components::EntityId;
use crate::document::{SceneDocument, script_records};
use crate::layers::LayersId;
use crate::links::LinkId;
use crate::materials::GraphId;
use crate::render_settings::*;
use crate::scene::{Scene, SceneError};
use crate::scripts::{ScriptId, ScriptRecord};
use crate::splats::SplatId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandSource {
    Editor,
    Console,
    Agent,
    /// A gameplay script of the scene.
    Script,
    System,
}

impl CommandSource {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::Console => "Console",
            Self::Agent => "Agent",
            Self::Script => "Script",
            Self::System => "System",
        }
    }
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub sequence: u64,
    pub source: CommandSource,
    pub message: String,
    pub is_error: bool,
    /// Number of merged edits (more than 1 for a drag).
    pub count: u32,
}

/// What a successful command did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandReport {
    /// IDs of the entities the command created, in order.
    pub created: Vec<EntityId>,
    pub graphs: Vec<GraphId>,
    /// Nodes added to material graphs.
    pub nodes: Vec<NodeId>,
    pub images: Vec<ImageId>,
    pub splats: Vec<SplatId>,
    pub layers: Vec<LayersId>,
    pub links: Vec<LinkId>,
    pub sounds: Vec<SoundId>,
    pub scripts: Vec<ScriptId>,
    pub rigs: Vec<RigId>,
}

struct HistoryEntry {
    /// Identifies the scene state right after this entry; changes when a drag extends it.
    state: u64,
    forward: EngineCommand,
    inverse: EngineCommand,
    gesture: Option<u64>,
    /// Approximate memory held by the two commands.
    bytes: usize,
}

#[derive(Default)]
struct History {
    undo: VecDeque<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    /// State before the oldest undo entry.
    base_state: u64,
}

impl History {
    fn state(&self) -> u64 {
        self.undo.back().map_or(self.base_state, |e| e.state)
    }
}

struct PlaySession {
    document: SceneDocument,
    history: History,
}

/// Writes what physics and scripts moved. Handed out by [`CommandBus::simulate`].
pub struct Simulated<'a> {
    scene: &'a mut Scene,
}

impl Simulated<'_> {
    /// Moves an entity to a place in the world, keeping its scale.
    pub fn place(&mut self, id: EntityId, position: Vec3, rotation: Quat) {
        self.scene.place(id, position, rotation);
    }

    /// Bends the triangles of an editable mesh. `points` are in the entity's own space, and
    /// `point_of` has the index of one for each render vertex.
    pub fn deform(&mut self, id: EntityId, points: &[Vec3], point_of: &[u32]) {
        self.scene.deform(id, points, point_of);
    }

    /// Takes back what [`Self::deform`] did to a mesh.
    pub fn restore(&mut self, id: EntityId) {
        self.scene.restore_shape(id);
    }

    /// Says where the bone is that an entity hangs on, in the space of its animator.
    pub fn attach(&mut self, id: EntityId, place: Affine3A) {
        self.scene.set_bone_place(id, Some(place));
    }

    /// Shows the light and camera of an entity as clips have them: by setting, the value times
    /// the share that clips have in it, and that share in the last place.
    pub fn light(&mut self, id: EntityId, given: impl Iterator<Item = (Property, [f32; 4])>) {
        self.scene.show_settings(id, given);
    }
}

/// Bends meshes for display while the scene is edited. Handed out by [`CommandBus::preview`].
pub struct Preview<'a> {
    scene: &'a mut Scene,
}

impl Preview<'_> {
    /// Like [`Simulated::deform`].
    pub fn deform(&mut self, id: EntityId, points: &[Vec3], point_of: &[u32]) {
        self.scene.deform(id, points, point_of);
    }

    /// Shows a mesh in its own shape again.
    pub fn restore(&mut self, id: EntityId) {
        self.scene.restore_shape(id);
    }

    /// Like [`Simulated::attach`], or back to where the bone rests.
    pub fn attach(&mut self, id: EntityId, place: Option<Affine3A>) {
        self.scene.set_bone_place(id, place);
        if place.is_none() {
            self.scene.hide_settings(id);
        }
    }

    /// Like [`Simulated::light`]. [`Self::attach`] without a place takes it back.
    pub fn light(&mut self, id: EntityId, given: impl Iterator<Item = (Property, [f32; 4])>) {
        self.scene.show_settings(id, given);
    }
}

/// Updates scripts from before play mode with what they do now, and adds new ones.
fn keep_scripts(old: &mut Vec<ScriptRecord>, now: Vec<ScriptRecord>) {
    for script in now {
        if let Some(old) = old.iter_mut().find(|s| s.id == script.id) {
            old.source = script.source;
        } else if !old.iter().any(|s| s.name.eq_ignore_ascii_case(&script.name)) {
            old.push(script);
        }
    }
}

pub struct CommandBus {
    scene: Scene,
    history: History,
    history_limit: usize,
    history_bytes: usize,
    next_state: u64,
    saved_state: u64,
    scenes_opened: u64,
    revision: u64,
    /// How often anything but [`Self::simulate`] changed the scene.
    edits: u64,
    log: VecDeque<LogEntry>,
    next_sequence: u64,
    play: Option<PlaySession>,
    render_settings: RenderSettings,
    render_support: RenderSupport,
    adapts: bool,
}

impl Default for CommandBus {
    fn default() -> Self {
        Self::new(Scene::default())
    }
}

const LOG_LIMIT: usize = 500;

/// Undo snapshots of large meshes add up, and a browser tab has at most 4 GB in total.
const DEFAULT_HISTORY_BYTES: usize = if cfg!(target_arch = "wasm32") { 256 << 20 } else { 1 << 30 };

impl CommandBus {
    pub fn new(mut scene: Scene) -> Self {
        scene.refresh();
        Self {
            scene,
            history: History::default(),
            history_limit: 1000,
            history_bytes: DEFAULT_HISTORY_BYTES,
            next_state: 1,
            saved_state: 0,
            scenes_opened: 0,
            revision: 0,
            edits: 0,
            log: VecDeque::new(),
            next_sequence: 0,
            play: None,
            render_settings: RenderSettings::default(),
            render_support: RenderSupport::default(),
            adapts: false,
        }
    }

    pub fn with_history_limit(mut self, limit: usize) -> Self {
        self.history_limit = limit.max(1);
        self
    }

    /// Drops the oldest undo steps once the history holds more than about this much memory.
    /// The latest step is always kept.
    pub fn with_history_bytes(mut self, bytes: usize) -> Self {
        self.history_bytes = bytes;
        self
    }

    /// How many scenes were opened so far. Entities of different scenes can have the same number.
    pub fn scenes_opened(&self) -> u64 {
        self.scenes_opened
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }
    pub fn render_settings(&self) -> RenderSettings {
        self.render_settings
    }
    pub fn render_support(&self) -> &RenderSupport {
        &self.render_support
    }
    /// Called once the graphics device is known.
    pub fn set_render_support(&mut self, support: RenderSupport) {
        self.render_support = support;
    }
    /// For games: what was chosen for the scene is the most that this device does, not the least,
    /// unless the scene asks for the same everywhere. The editor always shows what was chosen.
    pub fn adapt_to_device(&mut self, adapts: bool) {
        self.adapts = adapts;
    }
    fn is_adapting(&self) -> bool {
        self.adapts && self.render_settings.adapt_to_device
    }
    /// The tier in use: the chosen one, if the device has it, or else the automatic one. Scenes
    /// may come from a better computer, and keep what was chosen there.
    pub fn render_tier(&self) -> RenderTier {
        let RenderSupport { automatic, best, .. } = self.render_support;
        let chosen = self.render_settings.tier.filter(|t| *t <= best).unwrap_or(automatic);
        if self.is_adapting() { chosen.min(automatic) } else { chosen }
    }
    /// The debug view in use: the chosen one, if the tier has it.
    pub fn debug_view(&self) -> DebugView {
        let chosen = self.render_settings.debug_view;
        if chosen.works_in(self.render_tier()) { chosen } else { DebugView::Lit }
    }
    /// The kind of global illumination in use; never `Auto`.
    pub fn gi_mode(&self) -> GiMode {
        self.resolve_gi(self.render_settings.gi)
    }
    /// What a kind of global illumination means at the moment; never `Auto`.
    pub fn resolve_gi(&self, mode: GiMode) -> GiMode {
        let is_costly = matches!(mode, GiMode::Sdf | GiMode::Restir);
        let weak = self.is_adapting() && !self.render_support.is_strong();
        let mode = if is_costly && weak { GiMode::Auto } else { mode };
        mode.resolve_on(self.render_tier(), &self.render_support)
    }
    /// Increases whenever the scene changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn log(&self) -> &VecDeque<LogEntry> {
        &self.log
    }
    pub fn undo_label(&self) -> Option<String> {
        self.history.undo.back().map(|e| e.forward.label())
    }
    pub fn redo_label(&self) -> Option<String> {
        self.history.redo.last().map(|e| e.forward.label())
    }
    pub fn undo_depth(&self) -> usize {
        self.history.undo.len()
    }
    pub fn is_playing(&self) -> bool {
        self.play.is_some()
    }

    /// True if there are edits since the last save or load. Edits made while playing do not count.
    pub fn is_dirty(&self) -> bool {
        self.save_point() != self.saved_state
    }
    /// The document to save: while playing, the scene as it was before play began, but with
    /// what scripts do now.
    pub fn document(&self) -> SceneDocument {
        let mut document = match &self.play {
            Some(play) => {
                let mut document = play.document.clone();
                keep_scripts(&mut document.scripts, script_records(&self.scene));
                document
            }
            None => SceneDocument::capture(&self.scene),
        };
        let rendering = self.render_settings.of_scene();
        document.set_rendering((rendering != SceneRendering::default()).then_some(rendering));
        document
    }
    /// Identifies the state that [`Self::document`] returns, for [`Self::mark_saved_at`].
    pub fn save_point(&self) -> u64 {
        let history = self.play.as_ref().map_or(&self.history, |p| &p.history);
        // Rendering settings are saved, but have no place in the history.
        history.state() | self.render_settings.of_scene().code() << 56
    }
    pub fn mark_saved(&mut self) {
        self.saved_state = self.save_point();
    }
    /// Marks an earlier state as saved, so edits made while a save was running stay unsaved.
    pub fn mark_saved_at(&mut self, save_point: u64) {
        self.saved_state = save_point;
    }

    /// Executes a command as its own undo step.
    pub fn dispatch(
        &mut self,
        source: CommandSource,
        command: EngineCommand,
    ) -> Result<CommandReport, CommandError> {
        self.dispatch_gesture(source, command, None)
    }

    /// Executes a command that belongs to a continuous gesture such as a gizmo drag.
    /// Consecutive commands with the same gesture and target merge into one undo step.
    pub fn dispatch_gesture(
        &mut self,
        source: CommandSource,
        command: EngineCommand,
        gesture: Option<u64>,
    ) -> Result<CommandReport, CommandError> {
        let label = command.label();
        match &command {
            EngineCommand::SetRenderTier { tier } => {
                let RenderSupport { best, missing, .. } = &self.render_support;
                if let Some(tier) = tier.filter(|t| t > best) {
                    let error = SceneError::Unavailable(format!("{}: {missing}", tier.name()));
                    self.push_log(source, format!("{label} failed: {error}"), true, false);
                    return Err(error.into());
                }
                self.render_settings.tier = *tier;
                self.push_log(source, label, false, false);
                return Ok(CommandReport::default());
            }
            EngineCommand::SetRenderOptions { options } => {
                let tier = self.render_tier();
                let view = options.debug_view.filter(|v| !v.works_in(tier));
                let gi = options.gi.filter(|gi| gi.needs() > tier);
                let missing = view
                    .map(|v| (format!("the {} view", v.name()), RenderTier::Tier1))
                    .or(gi.map(|gi| (format!("{} illumination", gi.name()), gi.needs())));
                if let Some((what, needed)) = missing {
                    let (needed, tier) = (needed.name(), tier.name());
                    let error = SceneError::Unavailable(format!(
                        "{what} needs {needed} or higher; this is {tier}"
                    ));
                    self.push_log(source, format!("{label} failed: {error}"), true, false);
                    return Err(error.into());
                }
                self.render_settings.apply(options);
                self.push_log(source, label, false, gesture.is_some());
                return Ok(CommandReport::default());
            }
            _ => {}
        }
        let result = match command {
            EngineCommand::Undo => self.undo().map(|l| (format!("Undo: {l}"), false)),
            EngineCommand::Redo => self.redo().map(|l| (format!("Redo: {l}"), false)),
            EngineCommand::LoadScene { scene } => {
                self.load(&scene).map(|()| (label.clone(), false))
            }
            other => match self.execute(other, gesture) {
                Ok((report, merged)) => {
                    self.changed();
                    self.push_log(source, label, false, merged);
                    return Ok(report);
                }
                Err(error) => Err(error.into()),
            },
        };
        match result {
            Ok((message, merged)) => {
                self.changed();
                self.push_log(source, message, false, merged);
                Ok(CommandReport::default())
            }
            Err(error) => {
                // A drag can fail the same way in every frame.
                let repeated = gesture.is_some();
                self.push_log(source, format!("{label} failed: {error}"), true, repeated);
                Err(error)
            }
        }
    }

    /// Adds a line to the activity log without touching the scene.
    pub fn note(&mut self, source: CommandSource, message: impl Into<String>, is_error: bool) {
        self.push_log(source, message.into(), is_error, false);
    }

    /// Starts play mode: later edits are temporary until [`Self::end_play`].
    pub fn begin_play(&mut self) {
        if self.play.is_none() {
            let base_state = self.take_state();
            self.play = Some(PlaySession {
                document: SceneDocument::capture(&self.scene),
                history: std::mem::replace(
                    &mut self.history,
                    History { base_state, ..History::default() },
                ),
            });
            self.push_log(CommandSource::System, "Play started".to_owned(), false, false);
        }
    }

    /// Leaves play mode and restores the scene and undo history from before it. Only what
    /// scripts do stays, as an undo step of its own: tuning them is what play mode is for.
    pub fn end_play(&mut self) -> Result<(), CommandError> {
        if let Some(play) = self.play.take() {
            let scripts = script_records(&self.scene);
            match play.document.build() {
                Ok(scene) => self.scene = scene,
                Err(error) => {
                    self.play = Some(play);
                    return Err(error.into());
                }
            }
            self.history = play.history;
            self.keep_scripts(&play.document, scripts);
            self.changed();
            self.push_log(
                CommandSource::System,
                "Play stopped, scene restored".to_owned(),
                false,
                false,
            );
        }
        Ok(())
    }

    fn keep_scripts(&mut self, before: &SceneDocument, now: Vec<ScriptRecord>) {
        let mut wanted = before.scripts.clone();
        keep_scripts(&mut wanted, now);
        let commands: Vec<_> = wanted
            .into_iter()
            .filter(|s| !before.scripts.contains(s))
            .flat_map(|ScriptRecord { id, name, source }| {
                match before.scripts.iter().find(|s| s.id == id) {
                    Some(_) => vec![EngineCommand::SetScriptSource { id, source }],
                    None => vec![EngineCommand::AddScript { id: Some(id), name, source }],
                }
            })
            .collect();
        if commands.is_empty() {
            return;
        }
        let label = "Keep scripts changed while playing".to_owned();
        let command = EngineCommand::Batch { label, commands };
        if let Err(error) = self.execute(command, None) {
            let message = format!("Could not keep the changed scripts: {error}");
            self.push_log(CommandSource::System, message, true, false);
        }
    }

    fn take_state(&mut self) -> u64 {
        let state = self.next_state;
        self.next_state += 1;
        state
    }

    /// Moves entities as the simulation says. This is the only way to change the scene without
    /// a command: it would take thousands per second, and none could be undone in a useful way.
    /// It works in play mode only, whose end takes everything back.
    pub fn simulate(&mut self, write: impl FnOnce(&mut Simulated<'_>)) -> Result<(), CommandError> {
        if !self.is_playing() {
            return Err(SceneError::NotAllowed("only play mode can simulate").into());
        }
        write(&mut Simulated { scene: &mut self.scene });
        self.revision += 1;
        self.scene.refresh();
        Ok(())
    }

    /// Changes how meshes are shown while the scene is edited. This is not an edit: the document,
    /// the history and unsaved changes stay the same. Play mode has [`Self::simulate`].
    pub fn preview(&mut self, write: impl FnOnce(&mut Preview<'_>)) -> Result<(), CommandError> {
        if self.is_playing() {
            return Err(SceneError::NotAllowed("play mode has no previews").into());
        }
        write(&mut Preview { scene: &mut self.scene });
        self.revision += 1;
        self.scene.update_world_transforms();
        Ok(())
    }

    /// Like [`Self::simulate`] with [`Simulated::place`], but what depends on the position is
    /// brought up to date only by the next call of `simulate`. For scripts that move many things.
    pub fn place(&mut self, id: EntityId, position: Vec3, rotation: Quat) {
        if self.is_playing() {
            self.scene.place(id, position, rotation);
        }
    }

    /// The same for an entity that hangs on a bone: see [`Simulated::attach`].
    pub fn attach(&mut self, id: EntityId, place: Affine3A) {
        if self.is_playing() {
            self.scene.set_bone_place(id, Some(place));
        }
    }

    /// Changes with every edit that did not come from [`Self::simulate`].
    pub fn edits(&self) -> u64 {
        self.edits
    }

    fn changed(&mut self) {
        self.edits += 1;
        self.revision += 1;
        self.scene.refresh();
    }

    fn execute(
        &mut self,
        command: EngineCommand,
        gesture: Option<u64>,
    ) -> Result<(CommandReport, bool), SceneError> {
        if let Some(last) = self.history.undo.back()
            && gesture.is_some()
            && last.gesture == gesture
            && last.forward.is_replaced_by(&command)
        {
            return self.replace_last(command);
        }
        let applied = command.apply(&mut self.scene)?;
        let mut report = CommandReport::default();
        applied.forward.collect_created(&mut report);
        let state = self.take_state();
        self.history.redo.clear();

        if let Some(last) = self.history.undo.back_mut()
            && gesture.is_some()
            && last.gesture == gesture
            && last.forward.is_superseded_by(&applied.forward)
        {
            // Keep the original inverse: undo returns to where the gesture began.
            last.forward = applied.forward;
            last.state = state;
            return Ok((report, true));
        }
        let bytes = applied.forward.heap_bytes() + applied.inverse.heap_bytes();
        self.history.undo.push_back(HistoryEntry {
            state,
            forward: applied.forward,
            inverse: applied.inverse,
            gesture,
            bytes,
        });
        self.trim_history();
        Ok((report, false))
    }

    /// Takes the latest step back and runs `command` in its place.
    fn replace_last(
        &mut self,
        command: EngineCommand,
    ) -> Result<(CommandReport, bool), SceneError> {
        let Some(last) = self.history.undo.back_mut() else {
            return Err(SceneError::NotAllowed("there is nothing to replace"));
        };
        last.inverse.clone().apply(&mut self.scene)?;
        match command.apply(&mut self.scene) {
            Ok(applied) => {
                last.bytes = applied.forward.heap_bytes() + applied.inverse.heap_bytes();
                last.forward = applied.forward;
                last.inverse = applied.inverse;
                last.state = self.next_state;
                self.next_state += 1;
                Ok((CommandReport::default(), true))
            }
            Err(error) => {
                last.forward.clone().apply(&mut self.scene)?;
                Err(error)
            }
        }
    }

    /// Undoes a gesture that is still the latest step, without leaving anything to redo.
    pub fn cancel_gesture(&mut self, gesture: u64) -> Result<(), CommandError> {
        if self.history.undo.back().is_some_and(|e| e.gesture == Some(gesture)) {
            let label = self.undo()?;
            self.history.redo.pop();
            self.changed();
            self.push_log(CommandSource::Editor, format!("Cancelled: {label}"), false, false);
        }
        Ok(())
    }

    fn trim_history(&mut self) {
        let mut bytes: usize = self.history.undo.iter().map(|e| e.bytes).sum();
        while self.history.undo.len() > 1
            && (self.history.undo.len() > self.history_limit || bytes > self.history_bytes)
            && let Some(evicted) = self.history.undo.pop_front()
        {
            bytes -= evicted.bytes;
            self.history.base_state = evicted.state;
        }
    }

    fn undo(&mut self) -> Result<String, CommandError> {
        let mut entry = self
            .history
            .undo
            .pop_back()
            .ok_or(SceneError::NotAllowed("there is nothing to undo"))?;
        entry.gesture = None;
        let label = entry.forward.label();
        match entry.inverse.clone().apply(&mut self.scene) {
            Ok(_) => {
                self.history.redo.push(entry);
                Ok(label)
            }
            Err(error) => {
                self.history.undo.push_back(entry);
                Err(error.into())
            }
        }
    }

    fn redo(&mut self) -> Result<String, CommandError> {
        let entry =
            self.history.redo.pop().ok_or(SceneError::NotAllowed("there is nothing to redo"))?;
        let label = entry.forward.label();
        match entry.forward.clone().apply(&mut self.scene) {
            Ok(_) => {
                self.history.undo.push_back(entry);
                Ok(label)
            }
            Err(error) => {
                self.history.redo.push(entry);
                Err(error.into())
            }
        }
    }

    fn load(&mut self, document: &SceneDocument) -> Result<(), CommandError> {
        if self.is_playing() {
            return Err(SceneError::NotAllowed("stop play mode before loading a scene").into());
        }
        self.scene = document.build()?;
        self.render_settings.take_over(document.rendering.unwrap_or_default());
        self.scenes_opened += 1;
        let base_state = self.take_state();
        self.history = History { base_state, ..History::default() };
        self.mark_saved();
        Ok(())
    }

    fn push_log(&mut self, source: CommandSource, message: String, is_error: bool, merged: bool) {
        if merged
            && let Some(last) = self.log.back_mut()
            && last.source == source
            && last.message == message
        {
            last.count += 1;
            return;
        }
        if self.log.len() == LOG_LIMIT {
            self.log.pop_front();
        }
        self.log.push_back(LogEntry {
            sequence: self.next_sequence,
            source,
            message,
            is_error,
            count: 1,
        });
        self.next_sequence += 1;
    }
}
