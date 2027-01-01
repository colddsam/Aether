//! Lets another program judge our FBX files. Needs Blender, named by `AETHER_BLENDER`.

mod common;

use std::process::Command;

use aether_core::glam::{EulerRot, Quat, Vec3};
use aether_core::{EngineCommand, Transform};
use aether_interchange::{Format, export};
use common::{animated, model, models, points_at, run, table};
use serde_json::Value;

fn bounds(points: &[Vec3]) -> [Vec3; 2] {
    let first = [Vec3::INFINITY, Vec3::NEG_INFINITY];
    points.iter().fold(first, |[a, b], p| [a.min(*p), b.max(*p)])
}

fn assert_bounds(found: &Value, points: &[Vec3], what: &str) {
    let expected = bounds(points);
    let found: [[f32; 3]; 2] = serde_json::from_value(found.clone()).unwrap();
    for (a, b) in expected.into_iter().zip(found.map(Vec3::from)) {
        assert!(
            a.distance(b)
                < 2e-3 * (b - a).abs().max_element().max(expected[0].distance(expected[1])),
            "{what}: {b} instead of {a}"
        );
    }
}

#[test]
fn blender_shows_our_fbx_files_as_they_are_here() {
    let Some(blender) = std::env::var_os("AETHER_BLENDER") else {
        eprintln!("SKIPPED: AETHER_BLENDER names no program");
        return;
    };
    let folder = std::env::temp_dir().join(format!("aether-fbx-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (mut arm, table) = (animated(&models::arm()), table());
    // Nothing may count on skeletons that are neither turned nor scaled.
    let place = Transform {
        translation: Vec3::new(0.5, 1.0, -2.0),
        rotation: Quat::from_euler(EulerRot::YXZ, 0.7, -0.4, 0.3),
        scale: Vec3::splat(20.0),
    };
    let id = arm.scene().roots()[0];
    run(&mut arm, EngineCommand::SetTransform { id, transform: place });
    let mut command = Command::new(blender);
    command.args(["--background", "--factory-startup", "--python-exit-code", "3", "--python"]);
    command.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/look_at_fbx.py")).arg("--");
    for (name, bus) in [("arm", &arm), ("table", &table)] {
        let out = export(bus.scene(), None, Format::Fbx, name).unwrap();
        for (file, data) in &out.files {
            std::fs::write(folder.join(file), data).unwrap();
        }
        command.arg(folder.join(&out.files[0].0));
    }
    let out = command.output().unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}\n{errors}");
    let found: Vec<Value> = text
        .lines()
        .filter_map(|l| l.strip_prefix("LOOK "))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let [with_bones, still] = &found[..] else { panic!("{text}\n{errors}") };

    let before = model(&arm);
    let body = &with_bones["meshes"]["Body"];
    assert_bounds(&body["rest"], &points_at(&before, "Body", None), "the arm at rest");
    for clip in &before.clips {
        let name = clip.name.as_str();
        let ends = clip.channels.iter().filter_map(|(_, c)| c.times.last());
        let end = ends.fold(0.0f32, |a, b| a.max(*b));
        assert_bounds(&body[name], &points_at(&before, "Body", Some((name, end))), name);
    }

    let before = model(&table);
    for name in ["Lid", "Foot"] {
        let found = &still["meshes"][name]["rest"];
        assert_bounds(found, &points_at(&before, name, None), name);
    }
    assert_eq!(still["lights"]["Lamp"], "POINT");
    assert_eq!(still["lights"]["Sun"], "SUN");
    assert_eq!(still["cameras"], serde_json::json!(["Eye"]));
}
