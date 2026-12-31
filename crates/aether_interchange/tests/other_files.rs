//! Motion capture, point clouds, materials and images.

mod common;

use aether_core::glam::Vec3;
use aether_core::*;
use aether_interchange::textures::{self, TextureFormat};
use aether_interchange::{Format, Source, no_files, read};
use common::*;

#[test]
fn bvh_moves_joints_in_the_order_of_its_channels() {
    let text = "HIERARCHY\nROOT Hips\n{\n OFFSET 0 0 0\n CHANNELS 6 Xposition Yposition Zposition \
        Zrotation Xrotation Yrotation\n JOINT Chest\n {\n OFFSET 0 1 0\n CHANNELS 3 Zrotation \
        Xrotation Yrotation\n End Site\n {\n OFFSET 0 1 0\n }\n }\n}\nMOTION\nFrames: 2\nFrame \
        Time: 0.5\n0 1 0 0 0 0 0 0 0\n2 1 0 90 0 0 0 90 0\n";
    let source = Source { name: "walk.bvh", data: text.as_bytes(), files: &no_files };
    let model = read(Format::Bvh, &source).unwrap();
    assert_eq!(model.nodes.len(), 2);
    let mut poses = [model.nodes[0].pose, model.nodes[1].pose];
    model.clips[0].channels.iter().for_each(|(n, c)| c.apply(0.5, &mut poses[*n]));
    let chest = poses[0].affine() * poses[1].affine();
    let near = |a: Vec3, b: Vec3| assert!(a.abs_diff_eq(b, 1e-5), "{a} {b}");
    // The hips turn Y to -X, and then the chest turns its own Z to -Y, which is X.
    near(chest.transform_point3(Vec3::ZERO), Vec3::new(1.0, 1.0, 0.0));
    near(chest.transform_vector3(Vec3::Z), Vec3::X);

    // Bones alone are kept in the scene, so that their clips can be copied.
    let mut bus = CommandBus::default();
    let out = aether_interchange::import(bus.scene(), Format::Bvh, &source).unwrap();
    run(&mut bus, out.command);
    let rig = bus.scene().rigs().next().unwrap().1;
    assert_eq!((rig.rig.bones.len(), rig.rig.clips.len()), (2, 1));
    let again = through(&bus, Format::Bvh);
    let rig = bus.scene().rigs().next().unwrap().1.rig.clone();
    let new = again.scene().rigs().next().unwrap().1.rig.clone();
    assert_eq!(new.bones.len(), 2);
    for t in [0.0, 0.25, 0.5] {
        let end = |rig: &asset::Rig| {
            let mut poses: Vec<_> = rig.bones.iter().map(|b| b.rest).collect();
            let channels = rig.clips[0].channels().iter();
            channels.for_each(|c| c.apply(t, &mut poses[usize::from(c.bone)]));
            (poses[0].affine() * poses[1].affine()).transform_point3(Vec3::ONE)
        };
        assert!(end(&rig).abs_diff_eq(end(&new), 2e-3), "{t}: {} {}", end(&rig), end(&new));
    }
}

#[test]
fn point_clouds_come_back() {
    let dots: Vec<Splat> = (0..500)
        .map(|i| {
            let p = Vec3::new((i % 10) as f32, (i / 100) as f32, (i / 10 % 10) as f32) * 0.5;
            Splat::new(p, Vec3::splat(0.01), glam::Quat::IDENTITY, [i as u8, 10, 200, 255])
        })
        .collect();
    let mut bus = CommandBus::default();
    let id = SplatId(bus.scene().next_asset_id());
    let cloud = SplatCloud::new(dots.clone()).unwrap();
    run(&mut bus, EngineCommand::AddSplats { id: Some(id), name: "Scan".into(), cloud });
    let entity = EntityDesc { splats: Some(id), ..EntityDesc::empty("Scan") };
    spawn(&mut bus, None, entity);
    for format in [Format::Las, Format::Laz, Format::Ply] {
        let model = model(&through(&bus, format));
        let i = model.nodes.iter().position(|n| n.splats.is_some()).unwrap();
        let new = model.nodes[i].splats.as_ref().unwrap().splats();
        assert_eq!(new.len(), 500, "{format:?}");
        for (a, b) in dots.iter().zip(new) {
            let b_place = place_of(&model, i).transform_point3(b.position.into());
            assert!(b_place.abs_diff_eq(a.position.into(), 1e-3), "{format:?}");
            assert_eq!(a.color, b.color);
        }
    }
}

#[test]
fn far_point_clouds_keep_their_detail() {
    let text = "ply\nformat ascii 1.0\nelement vertex 3\nproperty double x\nproperty double y
property double z\nend_header\n500000.01 4000000.02 1\n500000.02 4000000.03 1\n500001 4000001 1\n";
    let source = Source { name: "a.ply", data: text.as_bytes(), files: &no_files };
    let model = read(Format::Ply, &source).unwrap();
    let splats = model.nodes[0].splats.as_ref().unwrap().splats();
    let step = splats[1].position[0] - splats[0].position[0];
    assert!((step - 0.01).abs() < 1e-5, "{step}");
    assert!(model.warnings[0].contains("moved"), "{:?}", model.warnings);
}

#[test]
fn materialx_keeps_materials() {
    let bus = table();
    let new = through(&bus, Format::MaterialX);
    let (a, b) = (model(&bus), model(&new));
    assert_eq!(a.materials.len(), 2);
    for (name, from) in [("Lid", "Lid"), ("Oak", "Foot")] {
        let of = |m: &aether_interchange::Model, n: &str| {
            m.materials[node(m, n).1.materials[0].unwrap()].values.clone()
        };
        let (a, b) = (of(&a, from), of(&b, name));
        assert!(a.base_color.abs_diff_eq(b.base_color, 1e-4));
        assert!((a.metallic - b.metallic).abs() < 1e-4 && (a.roughness - b.roughness).abs() < 1e-4);
        assert!(
            (a.emissive * a.emissive_strength).abs_diff_eq(b.emissive * b.emissive_strength, 1e-3)
        );
        assert_eq!(a.normal_scale, b.normal_scale);
        assert_eq!(a.textures.base_color.is_some(), b.textures.base_color.is_some());
        assert_eq!(
            a.textures.metallic_roughness.is_some(),
            b.textures.metallic_roughness.is_some()
        );
    }
}

#[test]
fn materialx_networks_are_translated() {
    let text = r#"<?xml version="1.0"?><materialx version="1.38">
      <nodegraph name="NG">
        <input name="tint" type="color3" value="0.5, 0.5, 1.0" />
        <constant name="c" type="color3"><input name="value" type="color3" value="0.4, 0.2, 1" /></constant>
        <multiply name="m" type="color3">
          <input name="in1" type="color3" nodename="c" /><input name="in2" type="color3" interfacename="tint" />
        </multiply>
        <mix name="x" type="float"><input name="fg" type="float" value="1" />
          <input name="bg" type="float" value="0" /><input name="mix" type="float" value="0.25" /></mix>
        <fractal3d name="odd" type="float" />
        <output name="color" type="color3" nodename="m" /><output name="metal" type="float" nodename="x" />
        <output name="odd_out" type="float" nodename="odd" />
      </nodegraph>
      <standard_surface name="S" type="surfaceshader">
        <input name="base" type="float" value="0.5" />
        <input name="base_color" type="color3" nodegraph="NG" output="color" />
        <input name="metalness" type="float" nodegraph="NG" output="metal" />
        <input name="specular_roughness" type="float" nodegraph="NG" output="odd_out" />
        <input name="emission" type="float" value="3" />
      </standard_surface>
      <surfacematerial name="Paint" type="material">
        <input name="surfaceshader" type="surfaceshader" nodename="S" />
      </surfacematerial></materialx>"#;
    let source = Source { name: "a.mtlx", data: text.as_bytes(), files: &no_files };
    let model = read(Format::MaterialX, &source).unwrap();
    let m = &model.materials[0];
    assert_eq!(m.name, "Paint");
    assert!(m.values.base_color.abs_diff_eq(Vec3::new(0.1, 0.05, 0.5), 1e-6), "{m:?}");
    assert_eq!((m.values.metallic, m.values.roughness), (0.25, 0.2));
    assert_eq!((m.values.emissive, m.values.emissive_strength), (Vec3::ONE, 3.0));
    assert!(model.warnings.iter().any(|w| w.contains("fractal3d")), "{:?}", model.warnings);
}

#[test]
fn images_go_through_every_format() {
    let from = image(77);
    let before = from.decode().unwrap();
    for format in TextureFormat::ALL {
        let data = textures::write(&from, format).unwrap();
        let (file, lost) = textures::read(&data).unwrap();
        let after = file.decode().unwrap();
        let far = before.iter().zip(&after).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        // JPEG and BC7 lose a little; HDR shares one exponent between three colours.
        let limit = match format {
            TextureFormat::Png | TextureFormat::Tiff | TextureFormat::Exr => 0,
            TextureFormat::Hdr => 12,
            TextureFormat::Ktx2 => 16,
            TextureFormat::Jpeg => 60,
        };
        assert!(far <= limit, "{format:?}: {far}");
        assert_eq!(
            lost.is_some(),
            !matches!(format, TextureFormat::Png | TextureFormat::Jpeg | TextureFormat::Tiff)
        );
        for at in (0..data.len()).step_by((data.len() / 100).max(1)) {
            let mut wrong = data.clone();
            wrong[at] ^= 0xff;
            let _ = textures::read(&wrong);
            let _ = textures::read(&data[..at]);
        }
    }
}

#[test]
fn faces_with_too_many_corners_are_refused() {
    let open = |corners: usize| {
        let mut text = String::new();
        for i in 0..corners {
            let (y, x) = (i as f64 * std::f64::consts::TAU / corners as f64).sin_cos();
            text += &format!("v {x} {y} 0\n");
        }
        let face: Vec<String> = (1..=corners).map(|i| i.to_string()).collect();
        text += &format!("f {}\n", face.join(" "));
        let source = Source { name: "a.obj", data: text.as_bytes(), files: &no_files };
        aether_interchange::import(CommandBus::default().scene(), Format::Obj, &source).map(|_| ())
    };
    open(2_000).unwrap();
    assert!(open(20_001).unwrap_err().to_string().contains("too many corners"));
}
