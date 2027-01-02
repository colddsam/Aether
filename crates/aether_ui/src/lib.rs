//! The editor interface. It reads the scene and its own [`EditorState`], and never edits the
//! scene: everything the user does is queued as a [`UiAction`] for the application to run.

mod animation_section;
mod assets;
mod audio_section;
mod blend_section;
mod blender_section;
mod console;
mod debug_overlay;
mod export_window;
mod gizmo;
mod inspector;
mod lab_panel;
mod lamp_keys;
mod layout;
mod logic_nodes;
mod node_canvas;
mod outliner;
mod physics_section;
mod profiler;
mod script_editor;
mod script_section;
mod state;
mod studio;
mod theme;
mod timeline;
mod top_bar;
mod usd_section;
mod viewport;

pub use aether_game::PlayState;
pub use animation_section::ClipPreview;
pub use export_window::{ExportForm, ExportState, ExportTarget, ExportView};
pub use lab_panel::{LabPhase, LabProfile, LabRun, LabSetup, LabView};
pub use layout::EditorUi;
pub use state::{
    BlenderStatus, DebugLines, EditorMode, EditorState, FrameTimes, LinkedFile, McpStatus,
    ModelExport, PendingStep, UiAction, UiContext,
};
pub use studio::{Posing, StudioMode};
pub use theme::apply as apply_theme;
