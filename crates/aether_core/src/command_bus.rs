//! Owns the scene, executes commands, and keeps undo/redo history plus an activity log.

use std::collections::VecDeque;

use aether_dcc::{ImageId, NodeId};

use crate::command::{CommandError, EngineCommand};
use crate::components::EntityId;
use crate::document::SceneDocument;
use crate::materials::GraphId;
use crate::scene::{Scene, SceneError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandSource {
    Editor,
    Console,
    Agent,
    System,
}

impl CommandSource {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::Console => "Console",
            Self::Agent => "Agent",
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

pub struct CommandBus {
    scene: Scene,
    history: History,
    history_limit: usize,
    history_bytes: usize,
    next_state: u64,
    saved_state: u64,
    revision: u64,
    log: VecDeque<LogEntry>,
    next_sequence: u64,
    play: Option<PlaySession>,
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
            revision: 0,
            log: VecDeque::new(),
            next_sequence: 0,
            play: None,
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

    pub fn scene(&self) -> &Scene {
        &self.scene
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
    /// The document to save: while playing, the scene as it was before play began.
    pub fn document(&self) -> SceneDocument {
        match &self.play {
            Some(play) => play.document.clone(),
            None => SceneDocument::capture(&self.scene),
        }
    }
    /// Identifies the state that [`Self::document`] returns, for [`Self::mark_saved_at`].
    pub fn save_point(&self) -> u64 {
        self.play.as_ref().map_or(&self.history, |p| &p.history).state()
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

    /// Leaves play mode and restores the scene and undo history from before it.
    pub fn end_play(&mut self) -> Result<(), CommandError> {
        if let Some(play) = self.play.take() {
            match play.document.build() {
                Ok(scene) => self.scene = scene,
                Err(error) => {
                    self.play = Some(play);
                    return Err(error.into());
                }
            }
            self.history = play.history;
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

    fn take_state(&mut self) -> u64 {
        let state = self.next_state;
        self.next_state += 1;
        state
    }

    fn changed(&mut self) {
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
        let base_state = self.take_state();
        self.history = History { base_state, ..History::default() };
        self.saved_state = base_state;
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
