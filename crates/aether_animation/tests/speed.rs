//! Measures how long characters take. Run it with
//! `cargo test --release -p aether_animation --test speed -- --ignored --nocapture`.
#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;
use std::time::Instant;

use aether_animation::pose::{self, Pose, Work};
use aether_core::asset::Rig;
use aether_core::asset::rig::*;
use aether_core::glam::{Affine3A, Quat, Vec3};

const BONES: u16 = 64;
const POINTS: usize = 10_000;

#[test]
#[ignore = "only prints"]
fn characters() {
    let bones = (0..BONES).map(|i| Bone {
        name: i.to_string(),
        parent: i.checked_sub(1),
        rest: BonePose { translation: Vec3::Y * 0.03, ..BonePose::IDENTITY },
    });
    let turn = |bone| Channel {
        bone,
        property: Property::Rotation,
        interpolation: Interpolation::Linear,
        times: (0..60).map(|i| i as f32 / 30.0).collect(),
        values: (0..60)
            .flat_map(|i| Quat::from_rotation_x((i as f32 * 0.1).sin() * 0.05).to_array())
            .collect(),
    };
    let weights = (0..POINTS).map(|i| {
        let bone = (i % 61) as u16;
        PointWeights::new(&mut [(bone, 0.4), (bone + 1, 0.3), (bone + 2, 0.2), (bone + 3, 0.1)])
    });
    let skin = Skin {
        name: "Skin".into(),
        bones: (0..BONES).collect(),
        binds: vec![Affine3A::IDENTITY; BONES.into()],
        to_mesh: Affine3A::IDENTITY,
        ties: Ties { weights: weights.collect(), shifts: vec![] },
    };
    let clip = Clip::new("Walk", (0..BONES).map(turn).collect());
    let rig = Arc::new(Rig {
        bones: bones.collect(),
        morphs: vec![],
        skins: vec![skin],
        clips: vec![clip],
    });
    rig.validate().unwrap();
    let points = vec![Vec3::new(0.1, 1.0, 0.1); POINTS];
    let (mut pose, mut places, mut work) = (Pose::default(), vec![], Work::default());
    let mut runs: Vec<[f64; 2]> = (0..300)
        .map(|i| {
            let start = Instant::now();
            pose::sample(&rig, Some(0), i as f32 * 0.006, &[], &mut pose);
            pose::places(&rig, &pose.bones, &mut places);
            let posed = start.elapsed().as_secs_f64();
            let skin = &rig.skins[0];
            pose::bend(skin, &skin.ties, Some(&places), &[], &points, &mut work);
            [posed * 1e6, (start.elapsed().as_secs_f64() - posed) * 1e6]
        })
        .collect();
    for (i, what) in ["pose of 64 bones", "10,000 points"].into_iter().enumerate() {
        runs.sort_by(|a, b| a[i].total_cmp(&b[i]));
        println!("{what}: median {:.1} us, slowest 5% {:.1} us", runs[150][i], runs[285][i]);
    }
    assert!(work.points.iter().all(|p| p.is_finite()));
}
