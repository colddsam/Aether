//! Translate, rotate and scale handles: hit testing, drag math and painting.

use aether_core::glam::{Affine3A, Mat4, Quat, Vec2, Vec3};
use aether_core::picking::Ray;
use aether_core::{EntityId, Transform};
use aether_render::CameraView;
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2};

use crate::theme;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GizmoTool {
    Select,
    #[default]
    Translate,
    Rotate,
    Scale,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GizmoSpace {
    #[default]
    World,
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Axis(usize),
    /// Moves in the plane perpendicular to this axis.
    Plane(usize),
    Ring(usize),
    Center,
}

const AXIS_PIXELS: f32 = 92.0;
const GRAB_PIXELS: f32 = 8.0;
const PLANE_RANGE: (f32, f32) = (0.28, 0.5);
const RING_SEGMENTS: usize = 64;

pub const TRANSLATE_SNAP: f32 = 0.5;
pub const ROTATE_SNAP_DEGREES: f32 = 15.0;
pub const SCALE_SNAP: f32 = 0.1;

/// The viewport's projection between world and screen.
#[derive(Clone, Copy)]
pub struct Projector {
    pub view: CameraView,
    pub rect: Rect,
    view_proj: Mat4,
}

impl Projector {
    pub fn new(view: CameraView, rect: Rect) -> Self {
        Self { view, rect, view_proj: view.view_proj(rect.aspect_ratio()) }
    }

    pub fn screen_position(&self, world: Vec3) -> Option<Pos2> {
        let clip = self.view_proj * world.extend(1.0);
        // Only points in front of the near plane.
        let is_ahead = if self.view.is_flat() { clip.z < 1.0 } else { clip.w > self.view.near };
        is_ahead.then(|| {
            let ndc = clip.truncate() / clip.w;
            pos2(
                self.rect.left() + (ndc.x * 0.5 + 0.5) * self.rect.width(),
                self.rect.top() + (0.5 - ndc.y * 0.5) * self.rect.height(),
            )
        })
    }

    pub fn ray(&self, screen: Pos2) -> Ray {
        let p = (screen - self.rect.min) / self.rect.size();
        self.view.ray(Vec2::new(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0), self.rect.aspect_ratio())
    }

    /// World length that covers `pixels` at this position.
    pub fn world_size(&self, at: Vec3, pixels: f32) -> f32 {
        let depth = (at - self.view.eye).dot(self.view.forward()).max(self.view.near);
        self.view.half_height(depth) * 2.0 * pixels / self.rect.height()
    }
}

/// What the gizmo is attached to.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub id: EntityId,
    pub local: Transform,
    /// World transform of the parent.
    pub parent: Affine3A,
}

impl Target {
    fn world_rotation(&self) -> Quat {
        self.parent_rotation() * self.local.rotation
    }
    fn parent_rotation(&self) -> Quat {
        self.parent.to_scale_rotation_translation().1
    }
    fn origin(&self) -> Vec3 {
        self.parent.transform_point3(self.local.translation)
    }
    fn is_editable(&self) -> bool {
        self.parent.matrix3.determinant().abs() > 1e-9
    }
}

/// Handle positions for one frame.
#[derive(Clone, Copy)]
struct Placement {
    origin: Vec3,
    axes: [Vec3; 3],
    size: f32,
}

impl Placement {
    fn new(target: &Target, tool: GizmoTool, space: GizmoSpace, projector: &Projector) -> Self {
        let origin = target.origin();
        // Scale is stored per local axis, so its handles are always local.
        let rotation = match (tool, space) {
            (GizmoTool::Scale, _) | (_, GizmoSpace::Local) => target.world_rotation(),
            _ => Quat::IDENTITY,
        };
        Self {
            origin,
            axes: Vec3::AXES.map(|a| rotation * a),
            size: projector.world_size(origin, AXIS_PIXELS),
        }
    }

    fn towards_eye(&self, projector: &Projector) -> Vec3 {
        projector.view.towards_viewer(self.origin)
    }

    fn plane_corners(&self, normal: usize) -> [Vec3; 4] {
        let (u, v) = (self.axes[(normal + 1) % 3], self.axes[(normal + 2) % 3]);
        let (a, b) = PLANE_RANGE;
        [(a, a), (b, a), (b, b), (a, b)].map(|(x, y)| self.origin + (u * x + v * y) * self.size)
    }

    fn ring_point(&self, axis: usize, step: usize) -> Vec3 {
        let (u, v) = (self.axes[(axis + 1) % 3], self.axes[(axis + 2) % 3]);
        let (sin, cos) = (step as f32 / RING_SEGMENTS as f32 * std::f32::consts::TAU).sin_cos();
        self.origin + (u * cos + v * sin) * self.size
    }

    /// Axes seen almost end-on cannot be dragged sensibly, so they are hidden.
    fn axis_usable(&self, axis: usize, projector: &Projector) -> bool {
        self.axes[axis].dot(self.towards_eye(projector)).abs() < 0.985
    }
    fn plane_usable(&self, axis: usize, projector: &Projector) -> bool {
        self.axes[axis].dot(self.towards_eye(projector)).abs() > 0.15
    }

    fn hit(&self, tool: GizmoTool, projector: &Projector, pointer: Pos2) -> Option<Handle> {
        let center = projector.screen_position(self.origin)?;
        let mut best: Option<(f32, Handle)> = None;
        let mut offer = |distance: f32, handle| {
            if distance <= GRAB_PIXELS && best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, handle));
            }
        };
        match tool {
            GizmoTool::Select => return None,
            GizmoTool::Rotate => {
                let eye = self.towards_eye(projector);
                for axis in 0..3 {
                    for i in 0..RING_SEGMENTS {
                        let (a, b) = (self.ring_point(axis, i), self.ring_point(axis, i + 1));
                        if (a - self.origin).dot(eye) < -0.05 * self.size {
                            continue;
                        }
                        if let (Some(a), Some(b)) =
                            (projector.screen_position(a), projector.screen_position(b))
                        {
                            offer(segment_distance(pointer, a, b), Handle::Ring(axis));
                        }
                    }
                }
            }
            GizmoTool::Translate | GizmoTool::Scale => {
                if center.distance(pointer) <= GRAB_PIXELS + 2.0 {
                    return Some(Handle::Center);
                }
                for axis in 0..3 {
                    let tip = projector.screen_position(self.origin + self.axes[axis] * self.size);
                    if let Some(tip) = tip
                        && self.axis_usable(axis, projector)
                    {
                        offer(segment_distance(pointer, center, tip), Handle::Axis(axis));
                    }
                    if tool == GizmoTool::Translate
                        && self.plane_usable(axis, projector)
                        && let Some(quad) = screen_points(projector, &self.plane_corners(axis))
                        && in_convex(pointer, &quad)
                    {
                        offer(1.0, Handle::Plane(axis));
                    }
                }
            }
        }
        best.map(|(_, handle)| handle)
    }
}

/// A drag in progress. All results are computed from the starting state, so errors do not
/// accumulate.
#[derive(Clone, Copy)]
struct Drag {
    handle: Handle,
    tool: GizmoTool,
    target: Target,
    placement: Placement,
    start_pointer: Pos2,
    start_ray: Ray,
    /// For rings seen edge-on: the screen direction that turns them.
    edge_direction: Option<egui::Vec2>,
}

impl Drag {
    fn new(
        handle: Handle,
        tool: GizmoTool,
        target: Target,
        placement: Placement,
        projector: &Projector,
        pointer: Pos2,
    ) -> Self {
        let edge_direction = match handle {
            Handle::Ring(axis) => {
                let eye = placement.towards_eye(projector);
                let axis = placement.axes[axis];
                (axis.dot(eye).abs() < 0.2)
                    .then(|| {
                        let tangent = axis.cross(eye).normalize_or_zero() * placement.size;
                        let a = projector.screen_position(placement.origin)?;
                        let b = projector.screen_position(placement.origin + tangent)?;
                        Some((b - a).normalized())
                    })
                    .flatten()
            }
            _ => None,
        };
        Self {
            handle,
            tool,
            target,
            placement,
            start_pointer: pointer,
            start_ray: projector.ray(pointer),
            edge_direction,
        }
    }

    /// The new local transform, or `None` if the pointer is somewhere meaningless.
    fn update(&self, projector: &Projector, pointer: Pos2, snap: bool) -> Option<Transform> {
        let ray = projector.ray(pointer);
        let Placement { origin, axes, size } = self.placement;
        let moved = pointer - self.start_pointer;
        let mut local = self.target.local;
        match (self.tool, self.handle) {
            (GizmoTool::Translate, handle) => {
                let delta = match handle {
                    Handle::Axis(i) => {
                        let distance = along_axis(&ray, origin, axes[i])?
                            - along_axis(&self.start_ray, origin, axes[i])?;
                        axes[i] * snapped(distance, TRANSLATE_SNAP, snap)
                    }
                    Handle::Plane(i) => {
                        let delta = on_plane(&ray, origin, axes[i])?
                            - on_plane(&self.start_ray, origin, axes[i])?;
                        [(i + 1) % 3, (i + 2) % 3]
                            .map(|a| axes[a] * snapped(delta.dot(axes[a]), TRANSLATE_SNAP, snap))
                            .iter()
                            .sum()
                    }
                    _ => {
                        let normal = projector.view.forward();
                        let delta = on_plane(&ray, origin, normal)?
                            - on_plane(&self.start_ray, origin, normal)?;
                        delta.to_array().map(|v| snapped(v, TRANSLATE_SNAP, snap)).into()
                    }
                };
                local.translation = self.target.parent.inverse().transform_point3(origin + delta);
            }
            (GizmoTool::Rotate, Handle::Ring(i)) => {
                let axis = axes[i];
                let angle = match self.edge_direction {
                    Some(direction) => moved.dot(direction) / AXIS_PIXELS,
                    None => {
                        let from = on_plane(&self.start_ray, origin, axis)? - origin;
                        let to = on_plane(&ray, origin, axis)? - origin;
                        axis.dot(from.cross(to)).atan2(from.dot(to))
                    }
                };
                let angle = snapped(angle, ROTATE_SNAP_DEGREES.to_radians(), snap);
                let parent = self.target.parent_rotation();
                let turn = parent.inverse() * Quat::from_axis_angle(axis, angle) * parent;
                local.rotation = (turn * local.rotation).normalize();
            }
            (GizmoTool::Scale, Handle::Axis(i)) => {
                let distance = along_axis(&ray, origin, axes[i])?
                    - along_axis(&self.start_ray, origin, axes[i])?;
                local.scale[i] *= scale_factor(distance / size, snap);
            }
            (GizmoTool::Scale, Handle::Center) => {
                local.scale *= scale_factor((moved.x - moved.y) / AXIS_PIXELS, snap);
            }
            _ => return None,
        }
        (local.translation.is_finite() && local.rotation.is_finite() && local.scale.is_finite())
            .then_some(local)
    }
}

pub fn snapped(value: f32, step: f32, snap: bool) -> f32 {
    if snap { (value / step).round() * step } else { value }
}

/// Stays above zero: a zero scale could not be scaled back up.
fn scale_factor(delta: f32, snap: bool) -> f32 {
    snapped(1.0 + delta, SCALE_SNAP, snap).max(0.01)
}

/// Position along an axis line of the point nearest to the ray.
pub fn along_axis(ray: &Ray, origin: Vec3, axis: Vec3) -> Option<f32> {
    let w = origin - ray.origin;
    let b = axis.dot(ray.direction);
    let denominator = 1.0 - b * b;
    (denominator > 1e-3).then(|| (b * ray.direction.dot(w) - axis.dot(w)) / denominator)
}

pub fn on_plane(ray: &Ray, origin: Vec3, normal: Vec3) -> Option<Vec3> {
    (ray.direction.dot(normal).abs() > 0.02).then_some(())?;
    Some(ray.at(ray.hit_plane(origin, normal)?))
}

fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

fn in_convex(p: Pos2, polygon: &[Pos2; 4]) -> bool {
    let side = |i: usize| {
        let (a, b) = (polygon[i], polygon[(i + 1) % 4]);
        (b - a).rot90().dot(p - a) >= 0.0
    };
    (1..4).all(|i| side(i) == side(0))
}

fn screen_points<const N: usize>(projector: &Projector, points: &[Vec3; N]) -> Option<[Pos2; N]> {
    let mut out = [Pos2::ZERO; N];
    for (o, p) in out.iter_mut().zip(points) {
        *o = projector.screen_position(*p)?;
    }
    Some(out)
}

#[derive(Default)]
pub struct GizmoState {
    drag: Option<Drag>,
    hovered: Option<Handle>,
}

/// Pointer state relevant to the gizmo.
#[derive(Clone, Copy, Default)]
pub struct GizmoInput {
    /// Pointer position, if it is over the viewport or dragging from it.
    pub pointer: Option<Pos2>,
    /// The primary button went down here; the drag threshold has passed or not.
    pub press_origin: Option<Pos2>,
    pub drag_started: bool,
    pub down: bool,
    pub snap: bool,
}

impl GizmoState {
    /// True if the pointer is on a handle or dragging one, so clicks are not selections.
    pub fn is_active(&self) -> bool {
        self.drag.is_some() || self.hovered.is_some()
    }
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Handles input; returns the entity's new local transform while a handle is dragged.
    pub fn update(
        &mut self,
        target: Option<Target>,
        tool: GizmoTool,
        space: GizmoSpace,
        projector: &Projector,
        input: GizmoInput,
    ) -> Option<Transform> {
        let target = target.filter(Target::is_editable);
        // Stop if the button is up or the entity was deselected or deleted meanwhile.
        if !input.down || self.drag.is_some_and(|d| target.is_none_or(|t| t.id != d.target.id)) {
            self.drag = None;
        }
        let Some(target) = target else {
            self.hovered = None;
            return None;
        };
        if let (Some(drag), Some(pointer)) = (&self.drag, input.pointer) {
            return drag.update(projector, pointer, input.snap).filter(|new| *new != target.local);
        }
        let placement = Placement::new(&target, tool, space, projector);
        if input.drag_started
            && let Some(origin) = input.press_origin
            && let Some(handle) = placement.hit(tool, projector, origin)
        {
            self.hovered = Some(handle);
            self.drag = Some(Drag::new(handle, tool, target, placement, projector, origin));
        } else if !input.down {
            self.hovered = input.pointer.and_then(|p| placement.hit(tool, projector, p));
        }
        None
    }

    pub fn paint(
        &self,
        painter: &Painter,
        target: &Target,
        tool: GizmoTool,
        space: GizmoSpace,
        projector: &Projector,
    ) {
        if tool == GizmoTool::Select || !target.is_editable() {
            return;
        }
        let placement = Placement::new(target, tool, space, projector);
        let Some(center) = projector.screen_position(placement.origin) else { return };
        let active = self.drag.map(|d| d.handle).or(self.hovered);
        let color = |handle: Handle, base: Color32| {
            if active == Some(handle) { Color32::from_rgb(255, 214, 92) } else { base }
        };

        if tool == GizmoTool::Rotate {
            let eye = placement.towards_eye(projector);
            for axis in 0..3 {
                let front = color(Handle::Ring(axis), theme::AXES[axis]);
                for i in 0..RING_SEGMENTS {
                    let (a, b) = (placement.ring_point(axis, i), placement.ring_point(axis, i + 1));
                    let hidden = (a - placement.origin).dot(eye) < -0.05 * placement.size;
                    if let (Some(a), Some(b)) =
                        (projector.screen_position(a), projector.screen_position(b))
                    {
                        let stroke = if hidden {
                            Stroke::new(1.0, front.gamma_multiply(0.25))
                        } else {
                            Stroke::new(2.5, front)
                        };
                        painter.line_segment([a, b], stroke);
                    }
                }
            }
            return;
        }

        if tool == GizmoTool::Translate {
            for axis in 0..3 {
                if placement.plane_usable(axis, projector)
                    && let Some(quad) = screen_points(projector, &placement.plane_corners(axis))
                {
                    let color = color(Handle::Plane(axis), theme::AXES[axis]);
                    painter.add(Shape::convex_polygon(
                        quad.to_vec(),
                        color.gamma_multiply(0.35),
                        Stroke::new(1.0, color),
                    ));
                }
            }
        }
        for axis in 0..3 {
            if !placement.axis_usable(axis, projector) {
                continue;
            }
            let Some(tip) =
                projector.screen_position(placement.origin + placement.axes[axis] * placement.size)
            else {
                continue;
            };
            let color = color(Handle::Axis(axis), theme::AXES[axis]);
            painter.line_segment([center, tip], Stroke::new(3.0, color));
            let direction = (tip - center).normalized();
            let side = direction.rot90();
            let head = if tool == GizmoTool::Translate {
                vec![tip + direction * 12.0, tip + side * 5.5, tip - side * 5.5]
            } else {
                let (d, s) = (direction * 5.0, side * 5.0);
                vec![tip + d + s, tip + d - s, tip - d - s, tip - d + s]
            };
            painter.add(Shape::convex_polygon(head, color, Stroke::NONE));
        }
        let center_color = color(Handle::Center, Color32::from_gray(235));
        painter.circle(center, 5.0, center_color, Stroke::new(1.0, Color32::from_black_alpha(140)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aether_core::glam::Mat3A;

    fn projector() -> Projector {
        let view = CameraView::looking_at(Vec3::new(4.0, 5.0, 8.0), Vec3::ZERO, 0.9, 0.1);
        Projector::new(view, Rect::from_min_size(pos2(100.0, 50.0), egui::vec2(800.0, 600.0)))
    }

    fn target(local: Transform, parent: Transform) -> Target {
        Target { id: EntityId(1), local, parent: parent.affine() }
    }

    /// Grabs the screen position of `from` and drags it to that of `to`.
    fn drag(
        target: Target,
        tool: GizmoTool,
        space: GizmoSpace,
        [from, to]: [Vec3; 2],
        expected: Handle,
        snap: bool,
    ) -> Transform {
        let p = projector();
        let (from, to) = (p.screen_position(from).unwrap(), p.screen_position(to).unwrap());
        let mut state = GizmoState::default();
        let press = GizmoInput {
            pointer: Some(from),
            press_origin: Some(from),
            drag_started: true,
            down: true,
            snap,
        };
        assert_eq!(state.update(Some(target), tool, space, &p, press), None);
        assert_eq!(state.drag.map(|d| d.handle), Some(expected));
        let moved = GizmoInput { pointer: Some(to), drag_started: false, ..press };
        state.update(Some(target), tool, space, &p, moved).expect("a new transform")
    }

    fn axis_size(at: Vec3) -> f32 {
        projector().world_size(at, AXIS_PIXELS)
    }

    #[test]
    fn screen_round_trip() {
        let p = projector();
        let point = Vec3::new(1.0, -0.5, 2.0);
        let ray = p.ray(p.screen_position(point).unwrap());
        let offset = point - ray.origin;
        assert!(offset.cross(ray.direction).length() < 1e-3);
        assert!(p.screen_position(p.view.eye + Vec3::ONE * 5.0).is_none(), "behind the camera");

        // The same without perspective, where sizes do not depend on the distance.
        let view = CameraView { ortho_height: Some(6.0), ..p.view };
        let p = Projector::new(view, p.rect);
        for world in [Vec3::ZERO, view.eye + view.forward() * 30.0] {
            let at = p.screen_position(world).unwrap();
            let ray = p.ray(at);
            let beside = (world - ray.origin).reject_from(ray.direction);
            assert!(beside.length() < 1e-2, "{beside}");
            let pixels = p.rect.height();
            assert!((p.world_size(world, pixels) - 6.0).abs() < 1e-4);
        }
        assert!(p.screen_position(view.eye - view.forward() * 5.0).is_none());
    }

    #[test]
    fn translate_follows_the_pointer_under_a_transformed_parent() {
        let parent = Transform::from_translation(Vec3::new(1.0, 0.0, 0.0))
            .with_rotation(Quat::from_rotation_y(0.7))
            .with_scale(Vec3::new(2.0, 1.0, 0.5));
        let start = target(Transform::from_translation(Vec3::new(0.2, 0.3, 0.1)), parent);
        let origin = start.origin();
        let grab = origin + Vec3::X * axis_size(origin) * 0.8;
        let new = drag(
            start,
            GizmoTool::Translate,
            GizmoSpace::World,
            [grab, grab + Vec3::X * 1.5],
            Handle::Axis(0),
            false,
        );
        let moved = start.parent.transform_point3(new.translation);
        assert!(moved.abs_diff_eq(origin + Vec3::X * 1.5, 1e-2), "{moved} from {origin}");
        assert_eq!((new.rotation, new.scale), (start.local.rotation, start.local.scale));
    }

    #[test]
    fn translate_snaps_and_uses_local_axes() {
        let start = target(
            Transform::IDENTITY.with_rotation(Quat::from_rotation_y(0.6)),
            Transform::IDENTITY,
        );
        let axis = start.local.rotation * Vec3::X;
        let grab = axis * axis_size(Vec3::ZERO) * 0.8;
        let new = drag(
            start,
            GizmoTool::Translate,
            GizmoSpace::Local,
            [grab, grab + axis * 1.1],
            Handle::Axis(0),
            true,
        );
        assert!(new.translation.abs_diff_eq(axis, 1e-3), "1.1 snaps to 1.0: {}", new.translation);
    }

    #[test]
    fn plane_drag_stays_in_the_plane() {
        let start = target(Transform::IDENTITY, Transform::IDENTITY);
        let grab = Vec3::new(1.0, 0.0, 1.0) * axis_size(Vec3::ZERO) * 0.39;
        let to = grab + Vec3::new(0.7, 0.0, -0.4);
        let new = drag(
            start,
            GizmoTool::Translate,
            GizmoSpace::World,
            [grab, to],
            Handle::Plane(1),
            false,
        );
        assert!(new.translation.abs_diff_eq(to - grab, 1e-2), "{}", new.translation);
    }

    #[test]
    fn rotate_turns_by_the_dragged_angle() {
        let parent = Transform::IDENTITY.with_rotation(Quat::from_rotation_x(0.4));
        let start = target(Transform::IDENTITY, parent);
        let radius = axis_size(Vec3::ZERO);
        // Points on the front of the world Y ring, 30 degrees apart.
        let at = |degrees: f32| Quat::from_rotation_y(degrees.to_radians()) * Vec3::Z * radius;
        for (snap, tolerance) in [(false, 0.02), (true, 1e-3)] {
            let new = drag(
                start,
                GizmoTool::Rotate,
                GizmoSpace::World,
                [at(5.0), at(35.0)],
                Handle::Ring(1),
                snap,
            );
            let world = Mat3A::from_quat(parent.rotation * new.rotation);
            let expected =
                Mat3A::from_quat(Quat::from_rotation_y(30f32.to_radians()) * parent.rotation);
            assert!(world.abs_diff_eq(expected, tolerance));
        }
    }

    #[test]
    fn scale_changes_one_axis_and_never_reaches_zero() {
        let start =
            target(Transform::IDENTITY.with_scale(Vec3::new(1.0, 2.0, 3.0)), Transform::IDENTITY);
        let size = axis_size(Vec3::ZERO);
        let grab = Vec3::Y * size * 0.8;
        let scale = |to| {
            drag(start, GizmoTool::Scale, GizmoSpace::World, [grab, to], Handle::Axis(1), false)
                .scale
        };
        let doubled = scale(grab + Vec3::Y * size * 0.5);
        assert!(doubled.abs_diff_eq(Vec3::new(1.0, 3.0, 3.0), 2e-2), "{doubled}");
        assert!(scale(grab - Vec3::Y * size * 3.0).y > 0.0);
    }

    #[test]
    fn drag_ends_when_the_target_disappears() {
        let p = projector();
        let start = target(Transform::IDENTITY, Transform::IDENTITY);
        let grab = p.screen_position(Vec3::X * axis_size(Vec3::ZERO) * 0.8);
        let press = GizmoInput {
            pointer: grab,
            press_origin: grab,
            drag_started: true,
            down: true,
            snap: false,
        };
        let mut state = GizmoState::default();
        let (tool, space) = (GizmoTool::Translate, GizmoSpace::World);
        state.update(Some(start), tool, space, &p, press);
        assert!(state.is_dragging());
        state.update(None, tool, space, &p, GizmoInput { drag_started: false, ..press });
        assert!(!state.is_active());
    }
}
