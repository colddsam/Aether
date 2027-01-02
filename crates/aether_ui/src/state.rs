//! Editor-only state (selection, camera, tools) and the actions the interface can request.

use std::collections::HashSet;

use aether_core::dcc::NodeId;
use aether_core::glam::{Quat, Vec3};
use aether_core::{
    AudioSource, CommandBus, CommandError, CommandReport, CommandSource, EngineCommand, EntityId,
    GraphId, Scene, ScriptId,
};
use aether_render::{CameraView, EditorCamera, FrameStats, MemoryUse, Msaa, PassTime};

use aether_animation::Animations;
use aether_game::PlayState;
use aether_physics::Physics;
use aether_script::Scripts;

use crate::gizmo::{GizmoSpace, GizmoState, GizmoTool};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorMode {
    #[default]
    Manual,
    Studio,
    AgentFirst,
}

impl EditorMode {
    pub const ALL: [Self; 3] = [Self::Manual, Self::Studio, Self::AgentFirst];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::Studio => "3D Studio",
            Self::AgentFirst => "Agent-First",
        }
    }
}

/// Something that must wait until unsaved changes are dealt with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingStep {
    NewScene,
    OpenScene,
    Quit,
}

/// A request from the interface to the application.
#[derive(Clone, Debug, PartialEq)]
pub enum UiAction {
    /// Dispatch a command. Commands sharing a gesture merge into one undo step.
    Command {
        command: Box<EngineCommand>,
        gesture: Option<u64>,
        from_console: bool,
    },
    /// Take back a gesture that the user cancelled.
    CancelGesture(u64),
    /// Write a line to the activity log.
    Note {
        message: String,
        is_error: bool,
    },
    Request(PendingStep),
    /// The user answered the unsaved-changes prompt.
    SaveThen(PendingStep),
    DiscardThen(PendingStep),
    Save,
    SaveAs,
    /// Add the contents of a file of another 3D program to the scene.
    ImportModel,
    /// Add a capture made of Gaussian splats, from a `.ply` or `.splat` file.
    ImportSplats,
    /// Write the entity with its children, or the whole scene, for other 3D programs.
    ExportModel {
        root: Option<EntityId>,
        format: aether_interchange::Format,
        /// With notes for the connector in Unreal. Only for `.glb` files.
        for_unreal: bool,
    },
    /// Load a picture into an image node.
    OpenImage {
        graph: GraphId,
        node: NodeId,
    },
    /// Let an entity play a `.wav` or `.ogg` file.
    OpenSound(EntityId),
    /// Play a sound once, to hear what it is like.
    PreviewSound(AudioSource),
    SetPlay(PlayState),
    /// Run this many ticks and pause.
    Step(u32),
    SetMcpHttp(bool),
    /// Let the add-on in Blender connect, or stop that.
    SetBlenderLink(bool),
    /// Take over a package that the add-on saved as a file.
    OpenBlenderPackage,
    /// Choose a file of another program and keep it linked.
    LinkFile,
    /// Read a linked file again.
    Reimport(aether_core::LinkId),
    /// The user chose the program that reads files of Blender.
    SetBlenderProgram(String),
    /// Decide about something that was changed here and in Blender, or about all of it.
    ResolveLink {
        id: Option<String>,
        side: aether_interchange::link::Side,
    },
    /// Look for the tools that exports need.
    CheckExportTools,
    Export(Box<crate::ExportForm>),
    /// Stops the export or the test that is running.
    CancelExport,
    /// Stops the export for another program that is running.
    CancelModelExport,
    /// Look for the virtual devices that games can be tested on.
    CheckLab,
    RunLab {
        profiles: Vec<&'static str>,
        seconds: u32,
    },
    /// Ask Google for the terms of its Android tools, to show them.
    LoadLicence,
    /// The user has read and accepted them.
    AcceptLicence,
    /// Delete everything that was installed for virtual devices.
    RemoveTools,
}

#[derive(Clone, Debug, Default)]
pub struct McpStatus {
    /// False in a browser, which cannot host a server.
    pub available: bool,
    pub stdio: bool,
    pub http_url: Option<String>,
}

/// The link to Blender.
#[derive(Clone, Debug, Default)]
pub struct BlenderStatus {
    /// False in a browser, which cannot host a server.
    pub available: bool,
    pub port: Option<u16>,
    /// The program that follows changes at the moment.
    pub listener: Option<String>,
    pub last: Option<aether_interchange::link::Report>,
    /// What was changed on both sides and waits for a decision.
    pub conflicts: Vec<aether_interchange::link::Conflict>,
    pub files: Vec<LinkedFile>,
    /// Name of the file that is being read.
    pub reading: Option<String>,
    /// The program that reads files of Blender.
    pub program: Option<String>,
    /// One that was found, in case none is chosen.
    pub found_program: Option<String>,
}

/// A file of another program that the scene is linked with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedFile {
    pub link: aether_core::LinkId,
    pub name: String,
    pub path: String,
    /// Such as "changed", in words for the user.
    pub state: &'static str,
    pub is_changed: bool,
    pub is_blend: bool,
}

/// Recent frame times.
#[derive(Clone, Debug)]
pub struct FrameTimes {
    seconds: [f32; Self::CAPACITY],
    next: usize,
    len: usize,
}

impl Default for FrameTimes {
    fn default() -> Self {
        Self { seconds: [0.0; Self::CAPACITY], next: 0, len: 0 }
    }
}

impl FrameTimes {
    pub const CAPACITY: usize = 240;

    pub fn push(&mut self, seconds: f32) {
        self.seconds[self.next] = seconds;
        self.next = (self.next + 1) % Self::CAPACITY;
        self.len = (self.len + 1).min(Self::CAPACITY);
    }
    /// Oldest first.
    pub fn iter(&self) -> impl Iterator<Item = f32> + '_ {
        let start = (self.next + Self::CAPACITY - self.len) % Self::CAPACITY;
        (0..self.len).map(move |i| self.seconds[(start + i) % Self::CAPACITY])
    }
    pub fn average(&self) -> f32 {
        if self.len == 0 { 0.0 } else { self.iter().sum::<f32>() / self.len as f32 }
    }
    /// Mean of the slowest 1% of frames (at least one).
    pub fn slowest_percent(&self) -> f32 {
        let mut sorted = self.seconds;
        let sorted = &mut sorted[..self.len];
        sorted.sort_unstable_by(|a, b| b.total_cmp(a));
        let count = self.len.div_ceil(100);
        if count == 0 { 0.0 } else { sorted[..count].iter().sum::<f32>() / count as f32 }
    }
}

/// Read-only data the interface shows.
/// An export for another program that is running.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelExport<'a> {
    pub name: &'a str,
    /// From 0 to 1. Only recordings of soft bodies take long enough to tell.
    pub share: f32,
    /// It was cancelled, and ends soon.
    pub stopping: bool,
    /// How many others follow it.
    pub waiting: usize,
}

pub struct UiContext<'a> {
    pub bus: &'a CommandBus,
    pub stats: FrameStats,
    /// GPU time of each pass, if the device can measure it.
    pub pass_times: Option<&'a [PassTime]>,
    /// Time the processor takes to prepare the viewport.
    pub cpu_milliseconds: f32,
    pub memory: [MemoryUse; 6],
    pub frame_times: &'a FrameTimes,
    pub viewport_texture: egui::TextureId,
    pub mcp: &'a McpStatus,
    pub blender: &'a BlenderStatus,
    pub play: PlayState,
    pub play_seconds: f32,
    pub file_name: &'a str,
    pub adapter: &'a str,
    pub scripts: &'a Scripts,
    pub physics: &'a Physics,
    pub animations: &'a Animations,
    /// Why the material graph of the selection cannot be shown.
    pub graph_error: Option<&'a str>,
    pub model_export: Option<ModelExport<'a>>,
    /// `None` where games cannot be exported, as in a browser.
    pub export: Option<&'a crate::ExportView>,
    /// `None` where games cannot be tested, as in a browser.
    pub lab: Option<&'a crate::LabView>,
}

/// Which helper lines the viewport shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DebugLines {
    /// Green while awake, grey while asleep, blue if fixed and yellow for sensors.
    pub colliders: bool,
    pub contacts: bool,
    /// Raycasts of scripts.
    pub rays: bool,
    /// Where sounds have their full volume, and where they end.
    pub sounds: bool,
    /// Bones of animated models.
    pub bones: bool,
}

pub struct EditorState {
    pub selection: Option<EntityId>,
    pub mode: EditorMode,
    pub camera: EditorCamera,
    pub msaa: Msaa,
    pub show_grid: bool,
    pub show_stats: bool,
    /// Redraw continuously, so frame statistics are meaningful.
    pub realtime: bool,
    /// Set while the unsaved-changes prompt is open.
    pub confirm: Option<PendingStep>,
    /// True while the export window is open.
    pub show_export: bool,
    pub show_blender: bool,
    /// What the user typed as the program of Blender.
    pub(crate) blender_program: Option<String>,
    pub(crate) export: Option<crate::ExportForm>,
    /// The file that the suggested title comes from.
    pub(crate) export_title_of: String,
    pub(crate) lab: crate::lab_panel::LabForm,
    /// Reading a file for its variants takes too long to do in every frame.
    pub(crate) variants: Option<crate::usd_section::Known>,
    /// Size the viewport wants to be rendered at, in physical pixels.
    pub viewport_pixels: [u32; 2],
    /// True while the user is dragging or flying in the viewport.
    pub interacting: bool,
    pub actions: Vec<UiAction>,
    pub debug: DebugLines,
    /// A clip that the viewport shows while the scene is edited.
    pub preview: Option<crate::ClipPreview>,
    /// Look through the scene's camera instead of the editor's.
    pub game_camera: bool,
    /// While playing, keys go to scripts and not to the editor.
    pub game_keys: bool,

    pub(crate) script: crate::script_editor::ScriptEditor,
    /// A script that the panel should show.
    pub(crate) open_script: Option<ScriptId>,
    /// Bring the script panel to the front.
    pub(crate) show_script: bool,
    pub(crate) tool: GizmoTool,
    pub(crate) space: GizmoSpace,
    pub(crate) gizmo: GizmoState,
    pub(crate) flying: bool,
    pub(crate) was_playing: bool,
    gesture: u64,
    gesture_active: bool,
    operator_gestures: u64,
    pub(crate) studio: crate::studio::Studio,
    pub(crate) lamp_keys: crate::lamp_keys::LampKeys,
    pub(crate) outliner_filter: String,
    pub(crate) outliner_rows: Vec<crate::outliner::Row>,
    pub(crate) collapsed: HashSet<EntityId>,
    /// Entity whose name is being edited in the outliner, and the text so far.
    pub(crate) renaming: Option<(EntityId, String)>,
    pub(crate) name_edit: Option<(EntityId, String)>,
    /// Euler angles as typed, kept so they do not jump when converted from the quaternion.
    pub(crate) euler: Option<(EntityId, Quat, Vec3)>,
    pub(crate) asset_filter: String,
    pub(crate) console_input: String,
    pub(crate) console_history: Vec<String>,
    pub(crate) console_cursor: usize,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            selection: None,
            mode: EditorMode::default(),
            camera: EditorCamera::default(),
            msaa: Msaa::default(),
            show_grid: true,
            show_stats: true,
            realtime: true,
            confirm: None,
            show_export: false,
            show_blender: false,
            blender_program: None,
            export: None,
            export_title_of: String::new(),
            lab: crate::lab_panel::LabForm::default(),
            variants: None,
            viewport_pixels: [1, 1],
            interacting: false,
            actions: Vec::new(),
            debug: DebugLines::default(),
            preview: None,
            game_camera: false,
            game_keys: false,
            script: crate::script_editor::ScriptEditor::default(),
            open_script: None,
            show_script: false,
            tool: GizmoTool::Translate,
            space: GizmoSpace::World,
            gizmo: GizmoState::default(),
            flying: false,
            was_playing: false,
            gesture: 0,
            gesture_active: false,
            operator_gestures: 0,
            studio: crate::studio::Studio::default(),
            lamp_keys: crate::lamp_keys::LampKeys::default(),
            outliner_filter: String::new(),
            outliner_rows: Vec::new(),
            collapsed: HashSet::new(),
            renaming: None,
            name_edit: None,
            euler: None,
            asset_filter: String::new(),
            console_input: String::new(),
            console_history: Vec::new(),
            console_cursor: 0,
        }
    }
}

impl EditorState {
    /// What the viewport shows the scene from.
    pub fn view(&self, scene: &Scene) -> CameraView {
        let chosen = self.selection.filter(|&id| scene.camera(id).is_some());
        self.game_camera
            .then(|| chosen.or_else(|| scene.cameras().first().copied()))
            .flatten()
            .and_then(|id| {
                Some(CameraView::from_entity(&scene.world_transform(id)?, &scene.shown_camera(id)?))
            })
            .unwrap_or_else(|| self.camera.view())
    }

    /// Each press of a pointer button starts a new gesture that lasts until its release.
    pub(crate) fn begin_frame(&mut self, ctx: &egui::Context) {
        let (pressed, held) = ctx
            .input(|i| (i.pointer.any_pressed(), i.pointer.any_down() || i.pointer.any_released()));
        if pressed {
            self.gesture += 1;
        }
        self.gesture_active = held;
        self.interacting = false;
    }

    /// Queues a command as its own undo step.
    pub(crate) fn command(&mut self, command: EngineCommand) {
        let command = Box::new(command);
        self.actions.push(UiAction::Command { command, gesture: None, from_console: false });
    }

    /// Queues a command that merges with others from the same pointer drag.
    pub(crate) fn edit(&mut self, command: EngineCommand) {
        let gesture = self.gesture_active.then_some(self.gesture);
        let command = Box::new(command);
        self.actions.push(UiAction::Command { command, gesture, from_console: false });
    }

    /// A gesture that does not end with the pointer button, such as a modal operator.
    pub(crate) fn new_gesture(&mut self) -> u64 {
        self.operator_gestures += 1;
        (1 << 63) | self.operator_gestures
    }

    pub(crate) fn gesture_command(&mut self, command: EngineCommand, gesture: u64) {
        let command = Box::new(command);
        let gesture = Some(gesture);
        self.actions.push(UiAction::Command { command, gesture, from_console: false });
    }

    /// Runs a queued command and brings the interface in step with its result. Failures are
    /// also in the bus's log.
    pub fn dispatch(
        &mut self,
        bus: &mut CommandBus,
        source: CommandSource,
        command: EngineCommand,
        gesture: Option<u64>,
    ) -> Result<CommandReport, CommandError> {
        let (edit, stroke) = crate::studio::inspect_command(&command);
        // What holds the movement is no more than a helper.
        let selects = !matches!(command, EngineCommand::AnimateLamp { .. });
        let result = bus.dispatch_gesture(source, command, gesture);
        if let Ok(report) = &result
            && selects
            && let Some(&first) = report.created.first()
        {
            self.selection = Some(first);
        }
        if self.mode == EditorMode::Studio {
            let error = result.as_ref().err().map(ToString::to_string);
            self.studio_after(bus, edit, stroke, gesture, error);
        }
        result
    }

    pub(crate) fn duplicate_selection(&mut self, bus: &CommandBus) {
        if let Some(command) =
            self.selection.and_then(|id| EngineCommand::duplicate(bus.scene(), id))
        {
            self.command(command);
        }
    }

    pub(crate) fn delete_selection(&mut self) {
        if let Some(id) = self.selection {
            self.command(EngineCommand::Delete { id });
        }
    }

    /// Frames the selection, or the whole scene without one.
    pub(crate) fn focus_selection(&mut self, bus: &CommandBus) {
        let scene = bus.scene();
        let bounds = match self.selection {
            Some(id) => scene
                .subtree(id)
                .iter()
                .filter_map(|r| scene.mesh_bounds(r.id))
                .reduce(|a, b| a.union(&b))
                .or_else(|| {
                    let at = Vec3::from(scene.world_transform(id)?.translation);
                    Some(aether_core::Aabb { min: at - 0.5, max: at + 0.5 })
                }),
            None => Some(scene.bounds()),
        };
        if let Some(bounds) = bounds {
            self.camera.frame(&bounds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_times_wrap_and_summarize() {
        let mut times = FrameTimes::default();
        assert_eq!((times.average(), times.slowest_percent()), (0.0, 0.0));
        for i in 0..1000 {
            times.push(if i % 100 == 99 { 0.05 } else { 0.01 });
        }
        assert_eq!(times.iter().count(), FrameTimes::CAPACITY);
        assert!((times.slowest_percent() - 0.05).abs() < 1e-6);
        assert!(times.average() > 0.01 && times.average() < 0.011);
        assert_eq!(times.iter().last(), Some(0.05));
    }
}
