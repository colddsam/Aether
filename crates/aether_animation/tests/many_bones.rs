//! Up to eight bones move a point, and each of them counts.

use aether_animation::pose::{Work, bend};
use aether_core::asset::rig::*;
use aether_core::glam::{Affine3A, Quat, Vec3};

#[test]
fn points_follow_all_of_their_bones() {
    let places: Vec<Affine3A> = (0..8)
        .map(|i| {
            let turn = Quat::from_rotation_z(i as f32 * 0.3);
            Affine3A::from_rotation_translation(turn, Vec3::new(i as f32, 0.5 * i as f32, 1.0))
        })
        .collect();
    let points: Vec<Vec3> = (0..8).map(|i| Vec3::new(1.0, i as f32, -0.5)).collect();
    // Point n follows n + 1 bones.
    let share = |bone: usize| 1.0 + bone as f32;
    let weights = (0..8usize).map(|n| {
        let mut all: Vec<(u16, f32)> = (0..=n).map(|b| (b as u16, share(b))).collect();
        PointWeights::new(&mut all)
    });
    let skin = Skin {
        name: "Skin".into(),
        bones: (0..8).collect(),
        binds: vec![Affine3A::IDENTITY; 8],
        to_mesh: Affine3A::IDENTITY,
        ties: Ties { weights: weights.collect(), shifts: vec![] },
    };
    let mut work = Work::default();
    bend(&skin, &skin.ties, Some(&places), &[], &points, &mut work);
    for (n, (from, to)) in points.iter().zip(&work.points).enumerate() {
        let sum: f32 = (0..=n).map(share).sum();
        let wanted: Vec3 =
            (0..=n).map(|b| places[b].transform_point3(*from) * (share(b) / sum)).sum();
        assert!(to.abs_diff_eq(wanted, 1e-3), "{n}: {to} is not {wanted}");
    }
}
