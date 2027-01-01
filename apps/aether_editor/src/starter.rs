//! The scene shown at launch.

use aether_core::glam::{EulerRot, Quat, Vec3};
use aether_core::*;

pub fn starter_scene() -> SceneDocument {
    let material = |rgb: [f32; 3], metallic, roughness| Material {
        base_color: Vec3::from(rgb),
        metallic,
        roughness,
        ..Material::default()
    };
    let at = |x, y, z| Transform::from_translation(Vec3::new(x, y, z));
    let turned = |yaw, pitch| Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0);
    let glow = Material {
        base_color: Vec3::new(0.1, 0.05, 0.02),
        emissive: Vec3::new(1.0, 0.45, 0.12),
        emissive_strength: 6.0,
        ..Material::default()
    };
    let point = |rgb: [f32; 3], range| Light {
        kind: LightKind::Point { range },
        color: Vec3::from(rgb),
        intensity: 9.0,
        ..Light::POINT
    };

    // (index of the parent in this list, entity)
    let entities: Vec<(Option<usize>, EntityDesc)> = vec![
        (
            None,
            EntityDesc::light("Sun", Light::SUN)
                .at(at(-4.0, 6.0, 4.0).with_rotation(turned(-0.75, -0.75))),
        ),
        (
            None,
            EntityDesc {
                camera: Some(Camera::default()),
                ..EntityDesc::empty("Main camera")
                    .at(at(4.5, 2.6, 6.5).with_rotation(turned(0.61, -0.25)))
            },
        ),
        (
            None,
            EntityDesc::mesh(Primitive::Cylinder, material([0.3, 0.31, 0.34], 0.0, 0.7))
                .named("Pedestal")
                .at(at(0.0, 0.1, 0.0).with_scale(Vec3::new(3.6, 0.2, 3.6))),
        ),
        (
            None,
            EntityDesc::mesh(Primitive::Sphere, material([1.0, 0.77, 0.34], 1.0, 0.22))
                .named("Gold sphere")
                .at(at(0.0, 0.8, 0.0).with_scale(Vec3::splat(1.2))),
        ),
        (
            None,
            EntityDesc::mesh(Primitive::Torus, material([0.72, 0.05, 0.04], 0.0, 0.3))
                .named("Red ring")
                .at(at(0.0, 0.8, 0.0)
                    .with_rotation(turned(0.4, 0.35))
                    .with_scale(Vec3::splat(2.3))),
        ),
        (
            None,
            EntityDesc::mesh(Primitive::Cube, material([0.05, 0.2, 0.5], 0.0, 0.45))
                .named("Blue crate")
                .at(at(-2.7, 0.5, 0.6).with_rotation(turned(0.5, 0.0))),
        ),
        (
            Some(5),
            EntityDesc::mesh(Primitive::Cone, material([0.85, 0.84, 0.8], 0.0, 0.6))
                .named("Cone")
                .at(at(0.0, 0.85, 0.0).with_scale(Vec3::splat(0.7))),
        ),
        (
            None,
            EntityDesc::mesh(Primitive::Capsule, material([0.56, 0.57, 0.58], 1.0, 0.35))
                .named("Steel capsule")
                .at(at(2.6, 0.75, -0.7).with_scale(Vec3::splat(1.5))),
        ),
        (
            None,
            EntityDesc::mesh(Primitive::Sphere, glow)
                .named("Lamp")
                .at(at(1.9, 0.25, 1.7).with_scale(Vec3::splat(0.4))),
        ),
        (
            Some(8),
            EntityDesc::light("Lamp light", point([1.0, 0.5, 0.18], 7.0)).at(at(0.0, 1.4, 0.0)),
        ),
    ];

    let mut document = SceneDocument::empty("Untitled");
    let mut children = vec![0; entities.len() + 1];
    for (i, (parent, entity)) in entities.into_iter().enumerate() {
        let siblings = &mut children[parent.map_or(0, |p| p + 1)];
        document.entities.push(EntityRecord {
            id: EntityId(i as u64 + 1),
            parent: parent.map(|p| EntityId(p as u64 + 1)),
            index: *siblings,
            entity,
        });
        *siblings += 1;
    }
    document
}

#[cfg(test)]
mod tests {
    #[test]
    fn starter_scene_is_valid() {
        let scene = super::starter_scene().build().unwrap();
        assert_eq!(scene.len(), 10);
        assert_eq!(scene.roots().len(), 8);
    }
}
