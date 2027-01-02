//! The 3D Studio: modeling, sculpting, UVs, rigging and node materials.

mod modal;
pub(crate) mod nodes;
mod pose;
mod rigging;
mod scene_tools;
pub(crate) mod shelf;
mod tying;
pub(crate) mod uv_editor;

use aether_core::dcc::sculpt::{Brush, BrushKind, Falloff, SculptSurface};
use aether_core::dcc::{DccOp, Picker, ScreenView, SelectAction, SelectMode};
use aether_core::glam::{Affine3A, Mat4, Vec2, Vec3};
use aether_core::{CommandBus, DccCommand, EngineCommand, EntityId, Scene};
use aether_render::{EditOverlay, WeightOverlay};

use crate::gizmo::Projector;
use crate::state::{EditorMode, EditorState, UiAction, UiContext};

pub(crate) use modal::Tool;
pub use pose::Posing;
pub(crate) use scene_tools::viewport;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StudioMode {
    #[default]
    Object,
    Edit,
    Sculpt,
    Uv,
    /// Bones, and how they move the mesh.
    Rig,
}

impl StudioMode {
    pub const ALL: [Self; 5] = [Self::Object, Self::Edit, Self::Sculpt, Self::Uv, Self::Rig];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Object => "Object",
            Self::Edit => "Edit",
            Self::Sculpt => "Sculpt",
            Self::Uv => "UV",
            Self::Rig => "Rig",
        }
    }
}

/// The latest operator, whose settings can still be changed.
struct Adjustable {
    entity: EntityId,
    op: DccOp,
    gesture: u64,
    /// Any later change of the scene ends the chance to adjust.
    revision: u64,
}

pub struct Studio {
    mode: StudioMode,
    x_ray: bool,
    picker: Option<(EntityId, Picker)>,
    modal: Option<modal::Modal>,
    adjustable: Option<Adjustable>,
    /// Why the latest edit was refused.
    message: Option<String>,
    /// Where a selection rectangle began.
    box_start: Option<egui::Pos2>,
    /// The current press already confirmed or cancelled an operator.
    press_used: bool,

    /// The radius is in world units.
    brush: Brush,
    surface: Option<(EntityId, SculptSurface)>,
    /// Plane on which a grab stroke moves, in local space.
    grab_plane: Option<(Vec3, Vec3)>,
    voxel_size: f32,
    rig: rigging::RigTools,

    margin: f32,
    /// The set of UVs that is shown and unwrapped.
    uv_set: u32,
    pub(crate) nodes: nodes::NodeEditor,
    pub(crate) uv_editor: uv_editor::UvEditor,
}

impl Default for Studio {
    fn default() -> Self {
        Self {
            mode: StudioMode::default(),
            x_ray: false,
            picker: None,
            modal: None,
            adjustable: None,
            message: None,
            box_start: None,
            press_used: false,
            brush: Brush {
                kind: BrushKind::Draw,
                radius: 0.15,
                strength: 0.5,
                falloff: Falloff::Smooth,
                invert: false,
                symmetry: [false; 3],
            },
            surface: None,
            grab_plane: None,
            voxel_size: 0.04,
            rig: rigging::RigTools::default(),
            margin: 0.01,
            uv_set: 0,
            nodes: nodes::NodeEditor::default(),
            uv_editor: uv_editor::UvEditor::default(),
        }
    }
}

impl Studio {
    /// True while clicks belong to an operator and must not move the camera.
    pub(crate) fn takes_pointer(&self) -> bool {
        self.modal.is_some() || self.press_used
    }
}

/// Messages and the settings of the latest operator, on top of the viewport.
pub(crate) fn scene_overlays(
    ui: &mut egui::Ui,
    state: &mut EditorState,
    cx: &UiContext<'_>,
    rect: egui::Rect,
) {
    scene_tools::hint(ui, state, rect);
    scene_tools::adjust_panel(ui, state, cx, rect);
    pose::timeline(ui, state, cx.bus.scene(), rect);
}

/// How a mesh appears in the viewport, in interface points.
fn screen_view(projector: &Projector, to_world: &Affine3A) -> ScreenView {
    let size = projector.rect.size();
    ScreenView {
        to_clip: projector.view.view_proj(projector.rect.aspect_ratio()) * Mat4::from(*to_world),
        eye: to_world.inverse().transform_point3(projector.view.eye),
        size: Vec2::new(size.x, size.y),
    }
}

/// Operators whose settings the panel in the viewport can change afterwards.
fn is_adjustable(op: &DccOp) -> bool {
    matches!(
        op,
        DccOp::Transform { .. }
            | DccOp::Extrude { .. }
            | DccOp::Inset { .. }
            | DccOp::Bevel { .. }
            | DccOp::LoopCut { .. }
            | DccOp::MergeByDistance { .. }
            | DccOp::Subdivide { .. }
            | DccOp::VoxelRemesh { .. }
            | DccOp::SetShading { .. }
            | DccOp::Unwrap { .. }
    )
}

impl EditorState {
    pub fn studio_mode(&self) -> StudioMode {
        self.studio.mode
    }

    /// The mesh that studio tools work on, outside object mode.
    fn studio_mesh(&self) -> Option<EntityId> {
        (self.mode == EditorMode::Studio && self.studio.mode != StudioMode::Object)
            .then_some(self.selection)?
    }

    /// Editing marks to draw in the viewport.
    pub fn overlay(&self, pixels_per_point: f32) -> Option<EditOverlay> {
        let entity = self.studio_mesh()?;
        matches!(self.studio.mode, StudioMode::Edit | StudioMode::Uv).then_some(EditOverlay {
            entity,
            x_ray: self.studio.x_ray,
            pixels_per_point,
        })
    }

    /// The bone whose weights to show in the viewport, while they are painted.
    pub fn weight_overlay(&self, scene: &Scene) -> Option<WeightOverlay> {
        let entity = self.studio_mesh().filter(|_| self.studio.mode == StudioMode::Rig)?;
        Some(WeightOverlay { entity, bone: rigging::shown_bone(self, scene, entity)? })
    }

    /// The entity to outline: none while its mesh is edited.
    pub fn outlined(&self) -> Option<EntityId> {
        self.selection.filter(|_| self.studio_mesh().is_none())
    }

    /// The working copy of the mesh that is being sculpted.
    pub fn sculpted(&self) -> Option<(EntityId, &SculptSurface)> {
        let id = self.studio_mesh().filter(|_| self.studio.mode == StudioMode::Sculpt)?;
        self.studio.surface.as_ref().filter(|(of, _)| *of == id).map(|(of, s)| (*of, s))
    }

    /// Leaves modes whose mesh is gone, for example after undo.
    pub(crate) fn begin_studio_frame(&mut self, ctx: &egui::Context, bus: &CommandBus) {
        let scene = bus.scene();
        tying::go_on(ctx, self, bus);
        if self.mode != EditorMode::Studio {
            self.studio.modal = None;
            self.studio.surface = None;
            self.studio.rig.leave();
            return;
        }
        let editable = self.selection.is_some_and(|id| scene.editable_mesh(id).is_some());
        if self.studio.mode != StudioMode::Object && !editable {
            self.studio.mode = StudioMode::Object;
            self.studio.modal = None;
        }
        if self.studio.mode != StudioMode::Sculpt {
            self.studio.surface = None;
        }
        if self.studio.mode != StudioMode::Rig {
            self.studio.rig.leave();
        }
    }

    pub(crate) fn set_studio_mode(&mut self, mode: StudioMode, scene: &Scene) {
        if mode == self.studio.mode {
            return;
        }
        self.studio.message = None;
        if mode != StudioMode::Object {
            let Some(id) = self.selection.filter(|&id| scene.has_mesh(id)) else {
                self.studio.message = Some("Select an object with a mesh first.".to_owned());
                return;
            };
            let wanted = match mode {
                // Seams are edges.
                StudioMode::Uv => Some(SelectMode::Edge),
                _ => None,
            };
            let current = scene.editable_mesh(id).map(|m| m.mode());
            // The first edit also turns a primitive into an editable mesh.
            if current.is_none() || wanted.is_some_and(|w| Some(w) != current) {
                let mode = wanted.unwrap_or(SelectMode::Vertex);
                self.mesh_op(id, DccOp::Select(SelectAction::Mode { mode }));
            }
        }
        self.studio.modal = None;
        self.studio.mode = mode;
    }

    /// Queues a mesh operator as its own undo step.
    fn mesh_op(&mut self, id: EntityId, op: DccOp) {
        let command = Box::new(EngineCommand::Dcc(DccCommand { id, op }));
        let gesture = Some(self.new_gesture());
        self.actions.push(UiAction::Command { command, gesture, from_console: false });
    }

    /// Queues an operator on the mesh being edited.
    fn edit_mesh(&mut self, op: DccOp) {
        if let Some(id) = self.selection {
            self.mesh_op(id, op);
        }
    }

    pub(crate) fn start_tool(&mut self, tool: Tool, scene: &Scene) {
        self.finish_modal();
        self.studio.message = None;
        let Some(id) = self.selection else {
            self.studio.message = Some("Select an object first.".to_owned());
            return;
        };
        let gesture = self.new_gesture();
        let whole = self.studio.mode == StudioMode::Object;
        match modal::Modal::new(tool, scene, id, whole, gesture) {
            Ok(modal) => self.studio.modal = Some(modal),
            Err(message) => self.studio.message = Some(sentence(message)),
        }
    }

    fn finish_modal(&mut self) {
        self.studio.modal = None;
    }

    fn cancel_modal(&mut self) {
        if let Some(modal) = self.studio.modal.take()
            && !modal.is_empty()
        {
            self.actions.push(UiAction::CancelGesture(modal.gesture));
        }
    }

    /// Keeps the studio in step with what a command did. Called by [`Self::dispatch`].
    pub(crate) fn studio_after(
        &mut self,
        bus: &CommandBus,
        edit: Option<(EntityId, DccOp)>,
        stroke: Option<EntityId>,
        gesture: Option<u64>,
        error: Option<String>,
    ) {
        let studio = &mut self.studio;
        if let Some(id) = stroke {
            // The surface already shows the stroke; anything else would be out of step.
            let mesh = bus.scene().editable_mesh(id);
            match (&mut studio.surface, mesh, &error) {
                (Some((_, surface)), Some(mesh), None) => surface.committed(&mesh),
                _ => studio.surface = None,
            }
        }
        let failed = error.is_some();
        studio.message = error.map(|e| sentence(&e));
        if failed {
            return;
        }
        studio.adjustable = match (edit, gesture) {
            (Some((entity, op)), Some(gesture)) => {
                Some(Adjustable { entity, op, gesture, revision: bus.revision() })
            }
            _ => None,
        };
    }
}

/// Splits what [`EditorState::studio_after`] needs from a command before it runs.
pub(crate) fn inspect_command(
    command: &EngineCommand,
) -> (Option<(EntityId, DccOp)>, Option<EntityId>) {
    match command {
        EngineCommand::Dcc(DccCommand { id, op: DccOp::SculptStroke(_) }) => (None, Some(*id)),
        EngineCommand::Dcc(DccCommand { id, op }) if is_adjustable(op) => {
            (Some((*id, op.clone())), None)
        }
        _ => (None, None),
    }
}

pub(crate) fn sentence(message: &str) -> String {
    let mut chars = message.chars();
    let mut out: String = chars.next().into_iter().flat_map(char::to_uppercase).collect();
    out.push_str(chars.as_str());
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// Shortcuts of the studio. Returns true if no other shortcut may run.
pub(crate) fn shortcuts(ctx: &egui::Context, state: &mut EditorState, cx: &UiContext<'_>) -> bool {
    scene_tools::shortcuts(ctx, state, cx)
}
