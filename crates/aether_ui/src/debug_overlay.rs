//! Lines over the viewport that show what physics, animation, scripts and sounds work with.

use aether_core::Animator;
use aether_core::glam::{Quat, Vec3};
use aether_physics::Motion;
use egui::{Color32, Painter, Stroke};

use crate::gizmo::Projector;
use crate::state::{EditorState, UiContext};

/// More lines than this would only be a blur, and slow.
const MOST_LINES: usize = 30_000;

const AWAKE: Color32 = Color32::from_rgb(90, 220, 110);
const ASLEEP: Color32 = Color32::from_rgb(140, 145, 155);
const FIXED: Color32 = Color32::from_rgb(80, 125, 170);
const SENSOR: Color32 = Color32::from_rgb(230, 200, 80);
const CONTACT: Color32 = Color32::from_rgb(255, 120, 60);
const RAY_HIT: Color32 = Color32::from_rgb(240, 80, 120);
const RAY_MISS: Color32 = Color32::from_rgb(200, 150, 230);
const SOUND: Color32 = Color32::from_rgb(100, 190, 255);
const BONE: Color32 = Color32::from_rgb(255, 235, 150);

struct Lines<'a> {
    painter: &'a Painter,
    projector: &'a Projector,
    left: usize,
}

impl Lines<'_> {
    fn line(&mut self, a: Vec3, b: Vec3, color: Color32) {
        if self.left == 0 {
            return;
        }
        let ends = (self.projector.screen_position(a), self.projector.screen_position(b));
        if let (Some(a), Some(b)) = ends
            && self.painter.clip_rect().intersects(egui::Rect::from_two_pos(a, b))
        {
            self.left -= 1;
            self.painter.line_segment([a, b], Stroke::new(1.0, color));
        }
    }

    fn sphere(&mut self, center: Vec3, radius: f32, color: Color32) {
        for turn in [
            Quat::IDENTITY,
            Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        ] {
            let at = |i: u32| {
                let angle = i as f32 / 32.0 * std::f32::consts::TAU;
                center + turn * Vec3::new(angle.cos(), angle.sin(), 0.0) * radius
            };
            (0..32).for_each(|i| self.line(at(i), at(i + 1), color));
        }
    }
}

pub fn paint(painter: &Painter, state: &EditorState, cx: &UiContext<'_>, projector: &Projector) {
    let mut lines = Lines { painter, projector, left: MOST_LINES };
    let show = state.debug;
    if show.sounds {
        let scene = cx.bus.scene();
        for id in scene.audio_sources() {
            let (Some(source), Some(world)) = (scene.audio_source(id), scene.world_transform(id))
            else {
                continue;
            };
            if source.spatial {
                let center = world.translation.into();
                lines.sphere(center, source.min_distance, SOUND);
                lines.sphere(center, source.max_distance, SOUND.gamma_multiply(0.35));
            }
        }
    }
    if show.bones {
        bones(&mut lines, cx);
    }
    if show.contacts {
        for contact in cx.physics.world.contact_points() {
            let size = projector.world_size(contact.point, 22.0);
            lines.line(contact.point, contact.point + contact.normal * size, CONTACT);
            if let Some(at) = projector.screen_position(contact.point) {
                painter.circle_filled(at, 2.0, CONTACT);
            }
        }
    }
    if show.rays {
        for ray in cx.scripts.rays() {
            lines.line(ray.from, ray.to, if ray.hit { RAY_HIT } else { RAY_MISS });
            if ray.hit
                && let Some(at) = projector.screen_position(ray.to)
            {
                painter.circle_filled(at, 3.0, RAY_HIT);
            }
        }
    }
    if show.colliders {
        cx.physics.for_each_shape(|shape| {
            let color = match shape {
                s if s.sensor => SENSOR,
                s if s.motion == Motion::Static => FIXED,
                s if s.asleep => ASLEEP,
                _ => AWAKE,
            };
            shape.outline(|a, b| lines.line(a, b, color));
        });
    }
}

/// A line from each bone to its parent.
fn bones(lines: &mut Lines<'_>, cx: &UiContext<'_>) {
    let scene = cx.bus.scene();
    let mut animators = Vec::new();
    scene.collect_with::<Animator>(&mut animators);
    for id in animators {
        let (Some(animator), Some(world)) = (scene.animator(id), scene.world_transform(id)) else {
            continue;
        };
        let Some(asset) = scene.rig(animator.rig) else { continue };
        let rest;
        let places = match cx.animations.bones(id) {
            Some(places) => places,
            None => {
                rest = asset.rig.rest_places();
                &rest
            }
        };
        let at = |bone: usize| (world * places[bone]).translation.into();
        for (i, bone) in asset.rig.bones.iter().enumerate() {
            if let Some(parent) = bone.parent {
                lines.line(at(parent.into()), at(i), BONE);
            }
        }
    }
}
