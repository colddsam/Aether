//! Operators that follow the mouse, as in Blender: start with a key or button, move, then click
//! to confirm or right-click to cancel. X, Y and Z constrain, digits enter an exact value.

use std::sync::Arc;

use aether_core::dcc::{BMesh, BevelAffect, DccOp, Picker, RenderMesh};
use aether_core::glam::{Affine3A, Quat, Vec2, Vec3};
use aether_core::{DccCommand, EngineCommand, EntityId, MeshSource, Scene, Transform};
use egui::{Key, Pos2};

use super::screen_view;
use crate::gizmo::{Projector, along_axis, on_plane, snapped};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Grab,
    Rotate,
    Scale,
    Extrude,
    Inset,
    Bevel,
    LoopCut,
}

impl Tool {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Grab => "Grab",
            Self::Rotate => "Rotate",
            Self::Scale => "Scale",
            Self::Extrude => "Extrude",
            Self::Inset => "Inset",
            Self::Bevel => "Bevel",
            Self::LoopCut => "Loop cut",
        }
    }
    /// Whether the mouse wheel sets a number of segments or cuts.
    const fn counts(self) -> bool {
        matches!(self, Self::Bevel | Self::LoopCut)
    }
}

/// The mesh as it was before a loop cut, to find the edge under the cursor.
struct Uncut {
    mesh: Arc<BMesh>,
    triangles: RenderMesh,
    picker: Picker,
    edge: Option<u32>,
    /// True once the edge is chosen and the mouse slides the cut.
    sliding: bool,
}

pub struct Modal {
    pub tool: Tool,
    pub entity: EntityId,
    pub gesture: u64,
    /// The whole object, or `None` for the selected part of its mesh.
    object: Option<Transform>,
    parent: Affine3A,
    to_world: Affine3A,
    /// World positions and directions.
    pivot: Vec3,
    normal: Vec3,
    start: Option<Pos2>,
    axis: Option<usize>,
    typed: String,
    count: u32,
    uncut: Option<Box<Uncut>>,
    last: Option<EngineCommand>,
}

/// What a frame of input did to the operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Running,
    Confirmed,
    Cancelled,
}

fn mean_scale(m: &Affine3A) -> f32 {
    m.matrix3.determinant().abs().cbrt().max(1e-9)
}

impl Modal {
    /// Starts an operator on an object, or on the selection of its mesh.
    pub fn new(
        tool: Tool,
        scene: &Scene,
        entity: EntityId,
        whole_object: bool,
        gesture: u64,
    ) -> Result<Self, &'static str> {
        let missing = "select an object first";
        let to_world = scene.world_transform(entity).ok_or(missing)?;
        let parent = scene.base_transform(entity);
        let mut modal = Self {
            tool,
            entity,
            gesture,
            object: None,
            parent,
            to_world,
            pivot: to_world.translation.into(),
            normal: Vec3::Y,
            start: None,
            axis: None,
            typed: String::new(),
            count: 1,
            uncut: None,
            last: None,
        };
        if whole_object && scene.is_led_elsewhere(entity) {
            return Err("Blender moves it; take over in the inspector first");
        }
        if whole_object {
            modal.object = Some(scene.transform(entity).ok_or(missing)?);
            if modal.parent.matrix3.determinant().abs() < 1e-9 {
                return Err("the parent is scaled to zero");
            }
            return Ok(modal);
        }
        let mesh = scene.editable_mesh(entity).ok_or("this object has no editable mesh")?;
        if to_world.matrix3.determinant().abs() < 1e-9 {
            return Err("the object is scaled to zero");
        }
        if tool == Tool::LoopCut {
            let Some(MeshSource::Custom(source)) = scene.mesh(entity) else {
                return Err("this object has no editable mesh");
            };
            let triangles = scene.render_mesh(entity).ok_or(missing)?;
            let triangles = RenderMesh::clone(&triangles);
            let picker = Picker::new(&triangles);
            modal.uncut = Some(Box::new(Uncut {
                mesh: source,
                triangles,
                picker,
                edge: None,
                sliding: false,
            }));
            return Ok(modal);
        }
        let center = mesh.selection_center().ok_or("select something first")?;
        if tool == Tool::Inset && mesh.selected_faces().next().is_none() {
            return Err("select the faces to inset first");
        }
        modal.pivot = to_world.transform_point3(center);
        let inverse_transpose = to_world.matrix3.inverse().transpose();
        modal.normal = (inverse_transpose * mesh.selection_normal()).normalize_or(Vec3::Y);
        Ok(modal)
    }

    /// Reads keys and the wheel. Mouse buttons are handled by the viewport.
    pub fn keys(&mut self, ctx: &egui::Context) -> Progress {
        let mut progress = Progress::Running;
        ctx.input_mut(|i| {
            let mut wheel = 0;
            i.events.retain(|event| {
                let egui::Event::Key { key, pressed, .. } = event else {
                    if let egui::Event::MouseWheel { delta, .. } = event {
                        wheel += if delta.y > 0.0 { 1 } else { -i32::from(delta.y < 0.0) };
                    }
                    return !matches!(event, egui::Event::Text(_));
                };
                if !pressed {
                    return true;
                }
                match key {
                    Key::Escape => progress = Progress::Cancelled,
                    Key::Enter | Key::Space => progress = Progress::Confirmed,
                    Key::X | Key::Y | Key::Z => {
                        let axis = [Key::X, Key::Y, Key::Z].iter().position(|k| k == key);
                        self.axis = if self.axis == axis { None } else { axis };
                    }
                    Key::Backspace => {
                        self.typed.pop();
                    }
                    Key::Minus => {
                        self.typed = match self.typed.strip_prefix('-') {
                            Some(rest) => rest.to_owned(),
                            None => format!("-{}", self.typed),
                        };
                    }
                    Key::Period if !self.typed.contains('.') => self.typed.push('.'),
                    _ => {
                        let digits = [
                            Key::Num0,
                            Key::Num1,
                            Key::Num2,
                            Key::Num3,
                            Key::Num4,
                            Key::Num5,
                            Key::Num6,
                            Key::Num7,
                            Key::Num8,
                            Key::Num9,
                        ];
                        if let Some(digit) = digits.iter().position(|k| k == key)
                            && self.typed.len() < 10
                        {
                            self.typed.push(char::from(b'0' + digit as u8));
                        }
                    }
                }
                false
            });
            if self.tool.counts() {
                self.count = self.count.saturating_add_signed(wheel).clamp(1, 64);
                i.smooth_scroll_delta = egui::Vec2::ZERO;
            }
        });
        progress
    }

    /// The first click of a loop cut chooses the edge; every other click confirms.
    pub fn click(&mut self, pointer: Pos2) -> Progress {
        match &mut self.uncut {
            Some(uncut) if uncut.edge.is_none() => Progress::Cancelled,
            Some(uncut) if !uncut.sliding => {
                uncut.sliding = true;
                self.start = Some(pointer);
                Progress::Running
            }
            _ => Progress::Confirmed,
        }
    }

    /// True if confirming would leave an edit that is not visible.
    pub fn is_empty(&self) -> bool {
        self.last.is_none()
    }

    fn typed_value(&self) -> Option<f32> {
        self.typed.parse().ok()
    }

    /// The command for the current pointer position, if it differs from the last one.
    pub fn update(
        &mut self,
        projector: &Projector,
        pointer: Pos2,
        snap: bool,
    ) -> Option<EngineCommand> {
        let start = *self.start.get_or_insert(pointer);
        let command = match self.tool {
            Tool::Grab | Tool::Rotate | Tool::Scale => {
                self.transform(projector, start, pointer, snap)
            }
            _ => self.mesh_operator(projector, start, pointer).map(|op| self.dcc(op)),
        }?;
        if self.last.as_ref() == Some(&command) {
            return None;
        }
        self.last = Some(command.clone());
        Some(command)
    }

    fn dcc(&self, op: DccOp) -> EngineCommand {
        EngineCommand::Dcc(DccCommand { id: self.entity, op })
    }

    fn transform(
        &self,
        projector: &Projector,
        start: Pos2,
        pointer: Pos2,
        snap: bool,
    ) -> Option<EngineCommand> {
        let typed = self.typed_value();
        let mut translation = Vec3::ZERO;
        let mut rotation = Quat::IDENTITY;
        let mut scale = Vec3::ONE;
        match self.tool {
            Tool::Grab => {
                let (from, to) = (projector.ray(start), projector.ray(pointer));
                translation = match (typed, self.axis) {
                    (Some(value), axis) => Vec3::AXES[axis.unwrap_or(0)] * value,
                    (None, Some(axis)) => {
                        let direction = Vec3::AXES[axis];
                        let distance = along_axis(&to, self.pivot, direction)?
                            - along_axis(&from, self.pivot, direction)?;
                        direction * snapped(distance, 0.1, snap)
                    }
                    (None, None) => {
                        let normal = projector.view.forward();
                        let moved = on_plane(&to, self.pivot, normal)?
                            - on_plane(&from, self.pivot, normal)?;
                        moved.map(|v| snapped(v, 0.1, snap))
                    }
                };
            }
            Tool::Rotate => {
                let center = projector.screen_position(self.pivot)?;
                let towards_viewer = -projector.view.forward();
                let axis = self.axis.map_or(towards_viewer, |a| Vec3::AXES[a]);
                let turned = (pointer - center).angle() - (start - center).angle();
                // Angles on screen run clockwise, because Y points down.
                let sign = if axis.dot(towards_viewer) < 0.0 { 1.0 } else { -1.0 };
                let degrees =
                    typed.unwrap_or_else(|| snapped((turned * sign).to_degrees(), 5.0, snap));
                rotation = Quat::from_axis_angle(axis, degrees.to_radians());
            }
            _ => {
                let center = projector.screen_position(self.pivot)?;
                let ratio = pointer.distance(center) / start.distance(center).max(4.0);
                let factor = typed.unwrap_or_else(|| snapped(ratio, 0.1, snap));
                match self.axis {
                    Some(axis) => scale[axis] = factor,
                    None => scale = Vec3::splat(factor),
                }
            }
        }
        // The change is in world space; commands need it in the space they are stored in.
        let frame = if self.object.is_some() { &self.parent } else { &self.to_world };
        let turn = frame.to_scale_rotation_translation().1;
        translation = frame.matrix3.inverse() * translation;
        rotation = (turn.inverse() * rotation * turn).normalize();
        Some(match self.object {
            Some(object) => {
                let transform = Transform {
                    translation: object.translation + translation,
                    rotation: (rotation * object.rotation).normalize(),
                    // Zero would lose the shape for good.
                    scale: (object.scale * scale)
                        .map(|s| if s.abs() < 1e-4 { 1e-4f32.copysign(s) } else { s }),
                };
                EngineCommand::SetTransform { id: self.entity, transform }
            }
            None => self.dcc(DccOp::Transform { translation, rotation, scale, pivot: None }),
        })
    }

    fn mesh_operator(
        &mut self,
        projector: &Projector,
        start: Pos2,
        pointer: Pos2,
    ) -> Option<DccOp> {
        if self.tool == Tool::LoopCut {
            return self.loop_cut(projector, start, pointer);
        }
        let scale = mean_scale(&self.to_world);
        let pixel = projector.world_size(self.pivot, 1.0);
        let center = projector.screen_position(self.pivot).unwrap_or(start);
        // How far the pointer moved towards or away from the selection.
        let spread = || (pointer.distance(center) - start.distance(center)).abs() * pixel / scale;
        let typed = self.typed_value();
        Some(match self.tool {
            Tool::Extrude => {
                let moved = pointer - start;
                let direction = projector
                    .screen_position(self.pivot + self.normal * pixel * 100.0)
                    .map(|tip| (tip - center) / 100.0)
                    // Pointing at the viewer: moving up pulls.
                    .filter(|d| d.length() > 0.15)
                    .unwrap_or(egui::vec2(0.0, -1.0));
                let pixels = moved.dot(direction) / direction.length_sq();
                let distance = typed.unwrap_or(pixels * pixel / scale);
                // The unmoved copy would hide inside the original surface.
                (distance != 0.0 || self.last.is_some()).then_some(DccOp::Extrude {
                    distance,
                    offset: Vec3::ZERO,
                    individual: false,
                })?
            }
            Tool::Inset => {
                let thickness = typed.map_or_else(spread, f32::abs);
                (thickness > 0.0).then_some(DccOp::Inset {
                    thickness,
                    depth: 0.0,
                    individual: false,
                })?
            }
            _ => {
                let width = typed.map_or_else(spread, f32::abs);
                (width > 0.0).then_some(DccOp::Bevel {
                    width,
                    segments: self.count,
                    profile: 0.5,
                    affect: BevelAffect::Edges,
                })?
            }
        })
    }

    fn loop_cut(&mut self, projector: &Projector, start: Pos2, pointer: Pos2) -> Option<DccOp> {
        let typed = self.typed_value();
        let view = screen_view(projector, &self.to_world);
        let uncut = self.uncut.as_mut()?;
        let at = |p: Pos2| {
            let p = p - projector.rect.min;
            Vec2::new(p.x, p.y)
        };
        if !uncut.sliding {
            let Uncut { mesh, triangles, picker, .. } = &**uncut;
            let edge = picker.edge_at(mesh, triangles, &view, at(pointer), 40.0, false);
            uncut.edge = edge.or(uncut.edge);
            let edge = uncut.edge?;
            return Some(DccOp::LoopCut { edge: Some(edge), cuts: self.count, slide: 0.0 });
        }
        let edge = uncut.edge?;
        let slide = typed.unwrap_or_else(|| {
            let ends = uncut
                .mesh
                .edges()
                .find(|(id, _)| aether_core::dcc::index_of(*id) == edge)
                .map_or([Vec3::ZERO; 2], |(_, e)| e.verts().map(|v| uncut.mesh.position(v)));
            let (Some(a), Some(b)) = (view.project(ends[0]), view.project(ends[1])) else {
                return 0.0;
            };
            let along = b - a;
            let moved = at(pointer) - at(start);
            2.0 * moved.dot(along) / along.length_squared().max(1.0)
        });
        let slide = slide.clamp(-0.98, 0.98);
        Some(DccOp::LoopCut { edge: Some(edge), cuts: self.count, slide })
    }

    /// What the operator does now and which keys it understands.
    pub fn hint(&self) -> String {
        let mut text = self.tool.name().to_owned();
        if let Some(axis) = self.axis {
            text += [" along X", " along Y", " along Z"][axis];
        }
        let amount = match &self.last {
            Some(EngineCommand::Dcc(DccCommand { op, .. })) => match op {
                DccOp::Extrude { distance, .. } => format!("{distance:.3}"),
                DccOp::Inset { thickness, .. } => format!("{thickness:.3}"),
                DccOp::Bevel { width, segments, .. } => format!("{width:.3}, {segments} segments"),
                DccOp::LoopCut { cuts, slide, .. } => format!("{cuts} cuts, slide {slide:.2}"),
                _ => String::new(),
            },
            _ => String::new(),
        };
        if !self.typed.is_empty() {
            text += &format!(": {}|", self.typed);
        } else if !amount.is_empty() {
            text += &format!(": {amount}");
        }
        let choosing = self.uncut.as_ref().is_some_and(|u| !u.sliding);
        text += if choosing {
            "   \u{b7}   Click an edge to cut across"
        } else {
            "   \u{b7}   Click to confirm, right-click to cancel"
        };
        text += match self.tool {
            Tool::Grab | Tool::Rotate | Tool::Scale => "   \u{b7}   X Y Z axis, Ctrl snaps",
            Tool::Bevel => "   \u{b7}   Wheel changes segments",
            Tool::LoopCut => "   \u{b7}   Wheel changes cuts",
            _ => "   \u{b7}   Type a value",
        };
        text
    }
}
