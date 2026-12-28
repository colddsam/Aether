use aether_core::glam::{Quat, Vec3};
use aether_core::splats::{self, upright};
use aether_core::*;

const SRC: CommandSource = CommandSource::Editor;

/// A capture as training tools write it, with extra properties and a leading element.
fn ply(splats: &[[f32; 14]]) -> Vec<u8> {
    let names = [
        "x", "y", "z", "nx", "f_dc_0", "f_dc_1", "f_dc_2", "f_rest_0", "opacity", "scale_0",
        "scale_1", "scale_2", "rot_0", "rot_1", "rot_2", "rot_3",
    ];
    let mut file = format!(
        "ply\nformat binary_little_endian 1.0\ncomment made by a test\nelement camera 2\n\
         property uchar id\nproperty double time\nelement vertex {}\n",
        splats.len()
    );
    names.iter().for_each(|n| file += &format!("property float {n}\n"));
    let mut file = (file + "end_header\n").into_bytes();
    file.extend([7; 18]);
    for s in splats {
        let [position, rest] = [&s[..3], &s[3..]];
        let all = position.iter().chain(&[9.0]).chain(&rest[..3]).chain(&[9.0]).chain(&rest[3..]);
        all.for_each(|v| file.extend(v.to_le_bytes()));
    }
    file
}

const ONE: [f32; 14] = [1.0, 2.0, 3.0, 1.0, 0.0, -9.0, 2.0, -1.0, 0.0, 1.0, 0.0, 2.0, 0.0, 0.0];

#[test]
fn reads_trained_captures() {
    let mut invisible = ONE;
    invisible[6] = -20.0;
    let mut broken = ONE;
    broken[0] = f32::NAN;
    let cloud = SplatCloud::from_file(&ply(&[ONE, invisible, broken])).unwrap();
    let [splat] = cloud.splats() else { panic!("{cloud:?}") };
    assert_eq!(splat.position, [1.0, 2.0, 3.0]);
    assert!((splat.scale[0] - (-1f32).exp()).abs() < 1e-6 && splat.scale[1] == 1.0);
    // 0.5 + 0.282 is 199 of 255; the opacity of 2 is 0.88.
    assert_eq!(splat.color, [199, 128, 0, 225]);
    // (0, 2, 0, 0) is half a turn about X.
    assert_eq!(splat.rotation, [128, 255, 128, 128]);
}

#[test]
fn unsuitable_files_are_explained() {
    let error = |file: &[u8]| SplatCloud::from_file(file).unwrap_err();
    let good = ply(&[ONE; 3]);
    assert!(
        error(&good[..good.len() - 70]).contains("1 of 3"),
        "{}",
        error(&good[..good.len() - 70])
    );
    let text = |from: &str, to: &str| {
        let at = good.windows(from.len()).position(|w| w == from.as_bytes()).unwrap();
        [&good[..at], to.as_bytes(), &good[at + from.len()..]].concat()
    };
    assert!(error(&text("binary_little_endian", "ascii")).contains("ascii"));
    assert!(error(&text("float scale_0", "float radius")).contains("scale_0"));
    assert!(error(&text("element camera", "element chunk")).contains("compressed"));
    assert!(
        error(&text("element vertex 3", "element vertex 99999999999999999999")).contains("damaged")
    );
    assert!(
        error(&text("element vertex 3", "element vertex 18446744073709551615")).contains("damaged")
    );
    assert!(error(b"").contains("neither"));
    assert!(error(b"not a capture").contains("neither"));
    assert!(error(&[0; 64]).contains("no visible"));
    for end in 0..good.len() {
        let _ = SplatCloud::from_file(&good[..end]);
    }
}

#[test]
fn bounds_leave_out_strays() {
    let at = |x: f32| Splat::new(Vec3::X * x, Vec3::ONE, Quat::IDENTITY, [255; 4]);
    let mut splats: Vec<_> = (0..1000).map(|i| at(i as f32 * 0.001)).collect();
    splats.push(at(5000.0));
    let bounds = SplatCloud::new(splats).unwrap().bounds();
    assert!(bounds.max.x < 1.0 && bounds.min.x < 0.02, "{bounds:?}");
}

#[test]
fn captures_live_in_the_scene() {
    let mut bus = CommandBus::default();
    let command = splats::import(bus.scene(), &ply(&[ONE]), "Garden", upright(), None).unwrap();
    let report = bus.dispatch(SRC, command).unwrap();
    let (entity, capture) = (report.created[0], report.splats[0]);
    assert_eq!(bus.scene().shown_splats(entity), Some(capture));
    // Turned upright.
    let bounds = bus.scene().bounds();
    assert!((bounds.center() - Vec3::new(1.0, -2.0, -3.0)).length() < 1e-5);

    let json = SceneDocument::capture(bus.scene()).to_json().unwrap();
    let loaded = SceneDocument::from_json(&json).unwrap().build().unwrap();
    assert_eq!(loaded.records(), bus.scene().records());
    let clouds = |scene: &Scene| scene.splats().map(|(_, s)| s.cloud.clone()).collect::<Vec<_>>();
    assert_eq!(clouds(&loaded), clouds(bus.scene()));

    // In use, it cannot be removed. Unused, it is not saved.
    let remove = EngineCommand::RemoveSplats { id: capture };
    assert!(bus.dispatch(SRC, remove.clone()).is_err());
    bus.dispatch(SRC, EngineCommand::SetSplats { id: entity, splats: None }).unwrap();
    assert!(SceneDocument::capture(bus.scene()).splats.is_empty());
    bus.dispatch(SRC, remove).unwrap();
    let missing = EngineCommand::SetSplats { id: entity, splats: Some(capture) };
    assert!(bus.dispatch(SRC, missing).is_err());
    for _ in 0..2 {
        bus.dispatch(SRC, EngineCommand::Undo).unwrap();
    }
    assert_eq!(bus.scene().shown_splats(entity), Some(capture));
    // The import is one step.
    bus.dispatch(SRC, EngineCommand::Undo).unwrap();
    assert!(bus.scene().is_empty() && bus.scene().splats().next().is_none());
    bus.dispatch(SRC, EngineCommand::Redo).unwrap();
    assert_eq!(bus.scene().shown_splats(entity), Some(capture));
}
