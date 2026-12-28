//! The editor interface. It reads the scene and its own [`EditorState`], and never edits the
//! scene: everything the user does is queued as a [`UiAction`] for the application to run.

mod assets;
mod console;
mod gizmo;
mod inspector;
mod layout;
mod outliner;
mod state;
mod studio;
mod theme;
mod top_bar;
mod viewport;

pub use layout::EditorUi;
pub use state::{
    EditorMode, EditorState, FrameTimes, McpStatus, PendingStep, PlayState, UiAction, UiContext,
};
pub use studio::StudioMode;
pub use theme::apply as apply_theme;
