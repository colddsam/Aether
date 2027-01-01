//! Camera views, and the orbit/fly camera used by the editor viewport.

use aether_core::glam::{Affine3A, EulerRot, Mat4, Quat, Vec2, Vec3, Vec4};
use aether_core::picking::Ray;
use aether_core::{Aabb, Camera};

/// Where to look from. Depth is reversed: 1 at the near plane, and 0 at the far plane or at
/// infinity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraView {
    pub eye: Vec3,
    pub rotation: Quat,
    /// Vertical field of view in radians.
    pub fov_y: f32,
    pub near: f32,
    pub far: Option<f32>,
    /// Metres from the bottom to the top of an orthographic view, which has no angle.
    pub ortho_height: Option<f32>,
}

impl CameraView {
    pub fn looking_at(eye: Vec3, target: Vec3, fov_y: f32, near: f32) -> Self {
        let forward = (target - eye).try_normalize().unwrap_or(Vec3::NEG_Z);
        let pitch = forward.y.clamp(-1.0, 1.0).asin();
        // Looking straight up or down leaves yaw undefined; atan2 then returns 0.
        let yaw = (-forward.x).atan2(-forward.z);
        let rotation = Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0);
        Self { eye, rotation, fov_y, near, far: None, ortho_height: None }
    }

    /// The view of a scene camera entity; its scale is ignored.
    pub fn from_entity(world: &Affine3A, camera: &Camera) -> Self {
        let (_, rotation, eye) = world.to_scale_rotation_translation();
        Self {
            eye,
            rotation,
            fov_y: camera.fov_y_degrees.to_radians(),
            near: camera.near,
            far: camera.far,
            ortho_height: camera.ortho_height,
        }
    }

    pub fn is_flat(&self) -> bool {
        self.ortho_height.is_some()
    }

    /// The far plane, if the view has an end.
    pub fn end(&self) -> Option<f32> {
        self.far.or(self.ortho_height.map(|_| Camera::FLAT_FAR))
    }

    /// Half of the height that is seen at a distance.
    pub fn half_height(&self, distance: f32) -> f32 {
        self.ortho_height.map_or_else(|| distance * (self.fov_y * 0.5).tan(), |h| h * 0.5)
    }

    /// Unit vector from a point to the viewer.
    pub fn towards_viewer(&self, from: Vec3) -> Vec3 {
        let back = -self.forward();
        if self.is_flat() { back } else { (self.eye - from).normalize_or(back) }
    }

    /// Two numbers that turn stored depth into distance: for an orthographic view it is
    /// `x - depth * y`, and otherwise `y / (depth - x)`.
    pub(crate) fn depth_scale(&self) -> [f32; 2] {
        match (self.end(), self.is_flat()) {
            (Some(far), true) => [far, far - self.near],
            (Some(far), false) => {
                [-self.near / (far - self.near), self.near * far / (far - self.near)]
            }
            (None, _) => [0.0, self.near],
        }
    }

    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }
    pub fn right(&self) -> Vec3 {
        self.rotation * Vec3::X
    }
    pub fn up(&self) -> Vec3 {
        self.rotation * Vec3::Y
    }

    pub fn view(&self) -> Mat4 {
        Mat4::from_rotation_translation(self.rotation, self.eye).inverse()
    }

    pub fn projection(&self, aspect: f32) -> Mat4 {
        let [a, b] = self.depth_scale();
        if let Some(height) = self.ortho_height {
            let y = 2.0 / height;
            return Mat4::from_cols(
                Vec4::new(y / aspect, 0.0, 0.0, 0.0),
                Vec4::new(0.0, y, 0.0, 0.0),
                Vec4::new(0.0, 0.0, 1.0 / b, 0.0),
                Vec4::new(0.0, 0.0, a / b, 1.0),
            );
        }
        let y = 1.0 / (self.fov_y * 0.5).tan();
        Mat4::from_cols_array(&[
            y / aspect,
            0.0,
            0.0,
            0.0, //
            0.0,
            y,
            0.0,
            0.0, //
            0.0,
            0.0,
            0.0 - a,
            -1.0, //
            0.0,
            0.0,
            b,
            0.0,
        ])
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }

    /// World ray through a point given in normalized device coordinates (y up).
    pub fn ray(&self, ndc: Vec2, aspect: f32) -> Ray {
        if let Some(height) = self.ortho_height {
            let place = self.right() * (ndc.x * aspect) + self.up() * ndc.y;
            return Ray { origin: self.eye + place * (height * 0.5), direction: self.forward() };
        }
        let half = (self.fov_y * 0.5).tan();
        let direction = Vec3::new(ndc.x * half * aspect, ndc.y * half, -1.0);
        Ray { origin: self.eye, direction: (self.rotation * direction).normalize() }
    }
}

/// Orbits around a focus point, or flies freely; both share one state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorCamera {
    pub focus: Vec3,
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub fov_y: f32,
    pub fly_speed: f32,
}

impl Default for EditorCamera {
    fn default() -> Self {
        Self {
            focus: Vec3::new(0.0, 0.6, 0.0),
            distance: 9.0,
            yaw: 0.65,
            pitch: -0.38,
            fov_y: 50f32.to_radians(),
            fly_speed: 6.0,
        }
    }
}

impl EditorCamera {
    const MAX_PITCH: f32 = 1.55;

    pub fn rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
    }

    pub fn eye(&self) -> Vec3 {
        self.focus - self.rotation() * Vec3::NEG_Z * self.distance
    }

    pub fn view(&self) -> CameraView {
        CameraView {
            eye: self.eye(),
            rotation: self.rotation(),
            fov_y: self.fov_y,
            near: (self.distance * 0.01).clamp(0.01, 0.1),
            far: None,
            ortho_height: None,
        }
    }

    fn turn(&mut self, delta: Vec2) {
        self.yaw = (self.yaw - delta.x).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch - delta.y).clamp(-Self::MAX_PITCH, Self::MAX_PITCH);
    }

    /// Rotates around the focus point by an angle in radians.
    pub fn orbit(&mut self, delta: Vec2) {
        self.turn(delta);
    }

    /// Rotates around the eye, as when flying.
    pub fn look(&mut self, delta: Vec2) {
        let eye = self.eye();
        self.turn(delta);
        self.focus = eye + self.rotation() * Vec3::NEG_Z * self.distance;
    }

    /// Moves so the point under the cursor follows it. `delta` is a fraction of view height.
    pub fn pan(&mut self, delta: Vec2) {
        let height = 2.0 * self.distance * (self.fov_y * 0.5).tan();
        self.focus += self.rotation() * Vec3::new(-delta.x, delta.y, 0.0) * height;
    }

    /// Positive steps move closer.
    pub fn zoom(&mut self, steps: f32) {
        self.distance = (self.distance * 0.85f32.powf(steps)).clamp(0.05, 5_000.0);
    }

    /// Moves in camera space: x right, y up, z backwards.
    pub fn fly(&mut self, direction: Vec3, seconds: f32) {
        self.focus += self.rotation() * direction.clamp_length_max(1.0) * self.fly_speed * seconds;
    }

    /// Centres on a box and backs off until it fits.
    pub fn frame(&mut self, bounds: &Aabb) {
        if !bounds.is_empty() {
            self.focus = bounds.center();
            let radius = bounds.half_size().length().max(0.1);
            self.distance = (radius / (self.fov_y * 0.5).sin() * 1.15).clamp(0.05, 5_000.0);
        }
    }

    pub fn look_along(&mut self, yaw: f32, pitch: f32) {
        self.yaw = yaw.rem_euclid(std::f32::consts::TAU);
        self.pitch = pitch.clamp(-Self::MAX_PITCH, Self::MAX_PITCH);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_and_projection_agree() {
        let view = CameraView::looking_at(Vec3::new(3.0, 4.0, 5.0), Vec3::ZERO, 1.0, 0.1);
        for ndc in [Vec2::ZERO, Vec2::new(0.7, -0.4), Vec2::new(-1.0, 1.0)] {
            let point = view.ray(ndc, 1.6).at(12.0);
            let projected = view.view_proj(1.6).project_point3(point);
            assert!(projected.truncate().abs_diff_eq(ndc, 1e-4), "{projected} vs {ndc}");
            assert!(projected.z > 0.0 && projected.z < 1.0);
        }
        assert!(view.forward().abs_diff_eq(-view.eye.normalize(), 1e-5));
    }

    #[test]
    fn far_planes_and_flat_views_agree_with_their_rays() {
        let plain = CameraView::looking_at(Vec3::new(3.0, 4.0, 5.0), Vec3::ZERO, 1.0, 0.1);
        for view in [
            CameraView { far: Some(40.0), ..plain },
            CameraView { far: Some(40.0), ortho_height: Some(6.0), ..plain },
            CameraView { ortho_height: Some(6.0), ..plain },
        ] {
            let (near, far) = (view.near, view.end().unwrap());
            let [a, b] = view.depth_scale();
            for ndc in [Vec2::ZERO, Vec2::new(0.7, -0.4), Vec2::new(-1.0, 1.0)] {
                let ray = view.ray(ndc, 1.6);
                let along = ray.direction.dot(view.forward());
                for distance in [near, 1.0, 12.0, far] {
                    let point = ray.at(distance / along);
                    let seen = view.view_proj(1.6).project_point3(point);
                    assert!(seen.truncate().abs_diff_eq(ndc, 1e-4), "{seen} vs {ndc}");
                    let back = if view.is_flat() { a - seen.z * b } else { b / (seen.z - a) };
                    assert!((back / distance - 1.0).abs() < 2e-3, "{back} vs {distance}");
                }
                let end = view.view_proj(1.6).project_point3(ray.at(far * 1.01 / along));
                assert!(end.z < 0.0, "what is farther is cut off");
            }
        }
        // Size does not depend on the distance.
        let flat = CameraView { ortho_height: Some(6.0), ..plain };
        assert_eq!((flat.half_height(1.0), flat.half_height(50.0)), (3.0, 3.0));
    }

    #[test]
    fn looking_keeps_the_eye_and_orbiting_keeps_the_focus() {
        let mut camera = EditorCamera::default();
        let eye = camera.eye();
        camera.look(Vec2::new(0.3, -0.2));
        assert!(camera.eye().abs_diff_eq(eye, 1e-4));
        let focus = camera.focus;
        camera.orbit(Vec2::new(1.0, 9.0));
        assert_eq!(camera.focus, focus);
        assert!(camera.pitch.abs() <= EditorCamera::MAX_PITCH);
    }

    #[test]
    fn framing_fits_the_box() {
        let mut camera = EditorCamera::default();
        let bounds = Aabb { min: Vec3::new(9.0, 0.0, 0.0), max: Vec3::new(12.0, 5.0, 1.0) };
        camera.frame(&bounds);
        let view_proj = camera.view().view_proj(1.0);
        for corner in bounds.corners() {
            let p = view_proj.project_point3(corner);
            assert!(p.x.abs() < 1.0 && p.y.abs() < 1.0);
        }
    }
}
