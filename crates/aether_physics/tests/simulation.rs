mod common;

use std::f32::consts::FRAC_PI_2;

use aether_core::glam::{Quat, Vec3};
use aether_core::interchange::{SoftRecording, Stopped, WantedRecording};
use aether_core::*;
use aether_physics::*;
use common::*;

fn id(id: u64) -> EntityId {
    EntityId(id)
}

fn joined(mut entity: EntityDesc, joint: Joint) -> EntityDesc {
    entity.joint = Some(joint);
    entity
}

fn free(body: Body) -> Body {
    Body { linear_damping: 0.0, angular_damping: 0.0, ..body }
}

#[test]
fn a_fall_keeps_its_energy_and_a_perfect_bounce_comes_back() {
    let ball = Body { restitution: 1.0, ..free(Body::default()) };
    let entity = shape(Primitive::Sphere, Vec3::Y * 5.0).with_body(ball);
    let mut sim = Sim::new(vec![ground(), entity]);
    let before = sim.physics.world.energy();
    sim.run(0.9);
    let falling = sim.physics.world.energy();
    assert!((falling / before - 1.0).abs() < 0.01, "{before} {falling}");
    let mut highest = 0.0f32;
    for _ in 0..150 {
        sim.run(TICK);
        if sim.physics.world.bodies.velocity[sim.index(2)].y > 0.0 {
            highest = highest.max(sim.at(2).y);
        }
    }
    assert!((4.8..5.15).contains(&highest), "{highest}");
}

#[test]
fn pendulums_and_spinning_bodies_keep_their_energy() {
    let rod = JointKind::Distance { length: None, rope: false };
    // A weight on a rod, and one that turns around a point of its own.
    for kind in [rod, JointKind::Spherical] {
        let weight = shape(Primitive::Sphere, Vec3::new(2.0, 5.0, 0.0));
        let mut joint = Joint { other_anchor: Vec3::Y * 5.0, ..Joint::new(kind) };
        if kind != rod {
            joint.anchor = Vec3::X * -2.0;
        }
        let mut sim = Sim::new(vec![joined(weight.with_body(free(Body::default())), joint)]);
        let world = &mut sim.physics.world;
        // Measured from the lowest point.
        let mass = 1.0 / world.bodies.inverse_mass[1];
        let height = |world: &PhysicsWorld| world.energy() - mass * 9.81 * 3.0;
        let before = height(world);
        let mut range = [1.0f32; 2];
        for _ in 0..600 {
            world.tick();
            let share = height(world) / before;
            range = [range[0].min(share), range[1].max(share)];
        }
        println!("{}: from {:.3} to {:.3} of its energy", kind.name(), range[0], range[1]);
        assert!(range[0] > 0.98 && range[1] < 1.02, "{range:?}");
    }

    // A long box that spins around its middle axis tumbles, but gains nothing.
    let still = PhysicsSettings { gravity: Vec3::ZERO, ..PhysicsSettings::default() };
    let size = Transform::IDENTITY.with_scale(Vec3::new(0.2, 1.0, 2.0));
    let entity = shape(Primitive::Cube, Vec3::ZERO).at(size).with_body(free(Body::default()));
    let mut sim = Sim::with_settings(still, vec![entity]);
    let index = sim.index(1);
    sim.physics.world.set_spin(index, Vec3::new(0.05, 6.0, 0.0));
    let before = sim.physics.world.energy();
    let mut turned = false;
    for _ in 0..600 {
        sim.physics.world.tick();
        let share = sim.physics.world.energy() / before;
        assert!((0.8..1.02).contains(&share), "{share}");
        turned |= (sim.physics.pose(id(1)).unwrap().1 * Vec3::Y).y < -0.8;
    }
    assert!(turned, "it flips over");
}

#[test]
fn five_stacked_boxes_come_to_rest() {
    let mut entities = vec![ground()];
    entities.extend((0..5).map(|i| shape(Primitive::Cube, Vec3::Y * (0.5 + i as f32 * 1.01))));
    let mut sim = Sim::new(entities);
    sim.run(1.0);
    // Nothing trembles after the first second.
    let before: Vec<Vec3> = (2..7).map(|i| sim.at(i)).collect();
    for _ in 0..60 {
        sim.run(TICK);
        for i in 2..7 {
            assert!(sim.speed(i) < 0.02, "{i}: {}", sim.speed(i));
        }
    }
    for (i, before) in before.into_iter().enumerate() {
        let now = sim.at(i as u64 + 2);
        assert!(now.distance(before) < 0.002, "{i}: {before} {now}");
        assert!(now.distance(Vec3::Y * (0.5 + i as f32)) < 0.01, "{i}: {now}");
    }
    sim.run(1.0);
    let world = &sim.physics.world;
    assert!((2..7).all(|i| world.bodies.asleep[sim.index(i)]), "they sleep");
    // Taking the lowest one away wakes the rest.
    sim.bus.dispatch(CommandSource::Editor, EngineCommand::Delete { id: id(2) }).unwrap();
    sim.run(1.0);
    assert!((sim.at(3).y - 0.5).abs() < 0.02, "{}", sim.at(3));
}

#[test]
fn friction_decides_what_slides_down_a_slope() {
    // 25 degrees: holds above a friction of 0.466.
    let tilt = Quat::from_rotation_z(-25f32.to_radians());
    let slope = Transform { rotation: tilt, ..Transform::IDENTITY }.with_scale(Vec3::splat(40.0));
    let slope = ground().at(slope);
    let on = |z: f32, grip: f32| {
        let at =
            Transform::from_translation(Vec3::Z * z + tilt * Vec3::Y * 0.5).with_rotation(tilt);
        let body = Body { friction: grip, static_friction: grip, ..Body::default() };
        shape(Primitive::Cube, Vec3::ZERO).at(at).with_body(body)
    };
    // The slope has the same friction as each box on average.
    let mut slopes = slope;
    slopes.body = Some(Body { friction: 0.5, static_friction: 0.5, ..Body::fixed() });
    let mut sim = Sim::new(vec![slopes, on(-5.0, 0.6), on(5.0, 0.2)]);
    sim.run(2.0);
    assert!(sim.at(2).with_z(0.0).distance(tilt * Vec3::Y * 0.5) < 0.02, "{}", sim.at(2));
    // Slides with g (sin - 0.35 cos).
    let (sin, cos) = 25f32.to_radians().sin_cos();
    let expected = 0.5 * 9.81 * (sin - 0.35 * cos) * 4.0;
    let way = sim.at(3).with_z(0.0).distance(tilt * Vec3::Y * 0.5);
    assert!((way / expected - 1.0).abs() < 0.08, "{way} {expected}");
}

#[test]
fn every_shape_rests_on_every_kind_of_ground() {
    for collider in [Collider::Auto, Collider::Mesh] {
        for primitive in Primitive::ALL {
            let mut ground = ground();
            ground.body = Some(Body { collider, ..Body::fixed() });
            let mut sim = Sim::new(vec![ground, shape(primitive, Vec3::new(0.3, 1.2, 0.2))]);
            sim.run(6.0);
            let at = sim.at(2);
            assert!((0.0..0.52).contains(&at.y), "{primitive:?} on {collider:?}: {at}");
            assert!(sim.speed(2) < 0.05, "{primitive:?} on {collider:?}: {}", sim.speed(2));
        }
    }
}

#[test]
fn rays_find_the_nearest_body() {
    let mut sensor = shape(Primitive::Cube, Vec3::Y * 8.0);
    sensor.body = Some(Body { sensor: true, ..Body::fixed() });
    let torus = shape(Primitive::Torus, Vec3::new(10.0, 0.0, 0.0)).with_body(Body::fixed());
    let box_ = shape(Primitive::Cube, Vec3::Y * 3.0).with_body(Body::fixed());
    let sim = Sim::new(vec![ground(), box_, sensor, torus]);
    let ray = |from: Vec3, reach, ignore| sim.physics.raycast(from, Vec3::NEG_Y, reach, ignore);
    let hit = ray(Vec3::Y * 10.0, 100.0, None).unwrap();
    assert_eq!(hit.entity, id(2));
    assert!((hit.distance - 6.5).abs() < 1e-4 && hit.normal.abs_diff_eq(Vec3::Y, 1e-4));
    assert!(hit.point.abs_diff_eq(Vec3::Y * 3.5, 1e-4));
    assert!(ray(Vec3::Y * 10.0, 6.0, None).is_none());
    assert_eq!(ray(Vec3::Y * 10.0, 100.0, Some(id(2))).unwrap().entity, id(1));
    // Through the hole of a ring, and onto it.
    assert_eq!(ray(Vec3::new(10.0, 5.0, 0.0), 100.0, None).unwrap().entity, id(1));
    let on_ring = ray(Vec3::new(10.375, 5.0, 0.0), 100.0, None).unwrap();
    assert!(on_ring.entity == id(4) && (on_ring.distance - 4.875).abs() < 0.01, "{on_ring:?}");
}

#[test]
fn joints_hold() {
    let at = Vec3::Y * 10.0;
    let hung = |x: f32, kind| {
        let anchor = Vec3::new(-0.5, 0.5, 0.0);
        let cube = shape(Primitive::Cube, at + Vec3::X * x);
        joined(cube, Joint { anchor, ..Joint::new(kind) })
    };
    let hinge = |limits| JointKind::Revolute { axis: Vec3::Z, limits };
    let mut entities = vec![
        hung(0.0, JointKind::Fixed),
        hung(5.0, JointKind::Spherical),
        hung(10.0, hinge(None)),
        hung(15.0, hinge(Some([-30.0, 0.0]))),
    ];
    let rope = JointKind::Distance { length: Some(2.0), rope: true };
    let place = at + Vec3::X * 20.0;
    let mut hanging =
        joined(shape(Primitive::Sphere, place), Joint { other_anchor: place, ..Joint::new(rope) });
    entities.push(hanging.clone());
    // Hangs from the one above, ten in a row.
    for i in 6..16u64 {
        hanging = shape(Primitive::Sphere, at + Vec3::new(25.0, (6 - i as i64) as f32, 0.0));
        let anchor = Vec3::Y * 0.5;
        let other = (i > 6).then_some(id(i - 1));
        entities.push(joined(hanging, Joint { anchor, other, ..Joint::new(JointKind::Spherical) }));
    }
    let mut sim = Sim::new(entities);
    let mut lowest_turn = 0.0f32;
    for _ in 0..240 {
        sim.run(TICK);
        assert!(sim.at(1).distance(at) < 0.02, "{}", sim.at(1));
        for i in [2, 3, 4] {
            let (position, rotation) = sim.physics.pose(id(i)).unwrap();
            let anchor = position + rotation * Vec3::new(-0.5, 0.5, 0.0);
            let wanted = at + Vec3::new((i as f32 - 1.0) * 5.0 - 0.5, 0.5, 0.0);
            assert!(anchor.distance(wanted) < 0.03, "{i}: {anchor} {wanted}");
            if i > 2 {
                assert!((rotation * Vec3::Z).z > 0.999, "{i} stays on its hinge");
            }
            if i == 4 {
                lowest_turn = lowest_turn.min((rotation * Vec3::X).y);
            }
        }
        assert!(sim.at(5).distance(place) < 2.03);
    }
    assert!((lowest_turn + 0.5).abs() < 0.05, "stops at 30 degrees: {lowest_turn}");
    assert!((sim.at(15) - (at + Vec3::new(25.0, -9.0, 0.0))).length() < 0.1, "{}", sim.at(15));
}

#[test]
fn a_spring_gives_way_as_much_as_it_should() {
    let kind = JointKind::Distance { length: Some(1.0), rope: false };
    let joint =
        Joint { compliance: 0.002, damping: 3.0, other_anchor: Vec3::Y * 9.0, ..Joint::new(kind) };
    let ball = shape(Primitive::Sphere, Vec3::Y * 8.0);
    let body = Body { mass: Some(10.0), ..Body::default() };
    let mut sim = Sim::new(vec![joined(ball.with_body(body), joint)]);
    sim.run(8.0);
    // Hooke: 98.1 N * 0.002 m/N.
    assert!((sim.at(1).y - (8.0 - 0.196)).abs() < 0.01, "{}", sim.at(1));
}

#[test]
fn hollow_bodies_fit_over_a_post() {
    // A ring that falls onto a post; its convex hull would land on top.
    let size = Transform::from_translation(Vec3::Y * 3.0).with_scale(Vec3::splat(2.0));
    let ring = shape(Primitive::Torus, Vec3::ZERO).at(size);
    let mut post = shape(Primitive::Cylinder, Vec3::ZERO).with_body(Body::fixed());
    post.transform = Transform::from_translation(Vec3::Y).with_scale(Vec3::new(0.5, 2.0, 0.5));
    let mut sim = Sim::new(vec![ground(), ring, post]);
    sim.run(3.0);
    assert!(sim.at(2).y < 0.4, "{}", sim.at(2));
}

#[test]
fn touching_is_reported_once_and_sensors_let_through() {
    let mut gate = shape(Primitive::Cube, Vec3::Y * 3.0);
    gate.body = Some(Body { sensor: true, ..Body::fixed() });
    let ball = shape(Primitive::Sphere, Vec3::Y * 6.0);
    let mut sim = Sim::new(vec![ground(), gate, ball]);
    let (mut all, mut some) = (Vec::new(), Vec::new());
    for _ in 0..180 {
        sim.run(TICK);
        sim.physics.take_touches(&mut some);
        all.append(&mut some);
    }
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(all[0].sensor && all[0].entities.contains(&id(2)) && all[0].entities.contains(&id(3)));
    let hit = all[1];
    assert!(!hit.sensor && hit.entities.contains(&id(1)) && hit.point.y.abs() < 0.05);
    // 0.5236 m³ at 500 kg/m³, at about 10.3 m/s.
    assert!((1500.0..3500.0).contains(&hit.impulse), "{hit:?}");
}

fn walker(at: Vec3) -> EntityDesc {
    let mut entity = EntityDesc::empty("Walker").at(Transform::from_translation(at));
    entity.character = Some(Character::default());
    entity
}

fn block(at: Vec3, size: Vec3) -> EntityDesc {
    let transform = Transform::from_translation(at).with_scale(size);
    shape(Primitive::Cube, at).at(transform).with_body(Body::fixed())
}

#[test]
fn characters_climb_steps_and_stop_at_walls() {
    let mut entities = vec![ground(), walker(Vec3::Y * 1.5)];
    // Three steps of 25 cm, then a wall.
    entities.extend((1..4).map(|i| {
        let height = i as f32 * 0.25;
        block(Vec3::new(1.0 + i as f32, height * 0.5, 0.0), Vec3::new(1.0, height, 4.0))
    }));
    entities.push(block(Vec3::new(5.0, 1.0, 0.0), Vec3::new(1.0, 2.0, 4.0)));
    let mut sim = Sim::new(entities);
    sim.run(1.0);
    assert!((sim.at(2).y - 0.9).abs() < 0.03 && sim.physics.is_grounded(id(2)), "{}", sim.at(2));
    sim.physics.walk(id(2), Vec3::X * 2.0);
    sim.run(4.0);
    let at = sim.at(2);
    assert!((at.y - 1.65).abs() < 0.03, "on the last step: {at}");
    assert!((at.x - 4.2).abs() < 0.05, "at the wall: {at}");
    // Walks along the wall when it goes into it at an angle.
    sim.physics.walk(id(2), Vec3::new(2.0, 0.0, 1.0));
    sim.run(1.0);
    assert!((sim.at(2).z - 1.0).abs() < 0.1, "{}", sim.at(2));
    // Down again.
    sim.physics.walk(id(2), Vec3::X * -2.0);
    for _ in 0..90 {
        sim.run(TICK);
        assert!(sim.physics.is_grounded(id(2)), "{}", sim.at(2));
    }
    // Jumps v²/2g high.
    sim.physics.walk(id(2), Vec3::Y * 4.0);
    let floor = sim.at(2).y;
    let mut highest = 0.0f32;
    for _ in 0..60 {
        sim.run(TICK);
        highest = highest.max(sim.at(2).y - floor);
    }
    assert!((highest - 0.815).abs() < 0.08, "{highest}");
    assert!(sim.physics.is_grounded(id(2)));
}

#[test]
fn characters_only_climb_slopes_that_are_not_too_steep() {
    let slope = |z: f32, degrees: f32| {
        let turn = Quat::from_rotation_z(degrees.to_radians());
        // Its upper side begins at the origin.
        let at = Vec3::Z * z + turn * Vec3::new(5.0, -0.5, 0.0);
        let size = Vec3::new(10.0, 1.0, 4.0);
        block(at, size).at(Transform::from_translation(at).with_rotation(turn).with_scale(size))
    };
    let start = |z| walker(Vec3::new(-1.5, 0.95, z));
    let entities = vec![ground(), start(0.0), start(10.0), slope(0.0, 35.0), slope(10.0, 60.0)];
    let mut sim = Sim::new(entities);
    sim.run(0.5);
    for i in [2, 3] {
        sim.physics.walk(id(i), Vec3::X * 2.0);
    }
    sim.run(2.5);
    assert!(sim.at(2).y > 2.0, "{}", sim.at(2));
    assert!(sim.at(3).y < 1.3 && sim.at(3).x < 0.5, "{}", sim.at(3));
    // Stands still on the slope.
    sim.physics.walk(id(2), Vec3::ZERO);
    sim.run(0.2);
    let before = sim.at(2);
    sim.run(2.0);
    assert!(sim.at(2).distance(before) < 0.02, "{before} {}", sim.at(2));
}

#[test]
fn characters_push_boxes_and_ride_lifts() {
    let lift = Transform::from_translation(Vec3::new(0.0, 0.1, 10.0));
    let lift = lift.with_scale(Vec3::new(3.0, 0.2, 3.0));
    let kinematic = Body { kind: BodyKind::Kinematic, ..Body::default() };
    let light = Body { mass: Some(10.0), ..Body::default() };
    let mut sim = Sim::new(vec![
        ground(),
        walker(Vec3::new(0.0, 0.95, 0.0)),
        shape(Primitive::Cube, Vec3::new(1.5, 0.5, 0.0)).with_body(light),
        walker(Vec3::new(0.0, 1.15, 10.0)),
        shape(Primitive::Cube, Vec3::ZERO).at(lift).with_body(kinematic),
        shape(Primitive::Cube, Vec3::new(1.0, 0.7, 10.0)),
    ]);
    sim.physics.walk(id(2), Vec3::X * 1.5);
    sim.run(2.0);
    assert!(sim.at(3).x > 2.0, "{}", sim.at(3));
    for i in 0..120 {
        let height = 0.1 + (i + 1) as f32 / 60.0;
        sim.physics.set_pose(id(5), Vec3::new(0.0, height, 10.0), Quat::IDENTITY);
        sim.run(TICK);
    }
    assert!((sim.at(5).y - 2.1).abs() < 1e-3);
    assert!((sim.at(4).y - 3.1).abs() < 0.05, "{}", sim.at(4));
    assert!((sim.at(6).y - 2.7).abs() < 0.05, "{}", sim.at(6));
}

fn cloth(at: Vec3, soft: SoftBody) -> EntityDesc {
    let size = Transform::from_translation(at).with_scale(Vec3::splat(2.0));
    let mut entity = EntityDesc::mesh(Primitive::Plane, Material::default()).at(size);
    entity.soft_body = Some(soft);
    entity
}

/// Points of a soft body in the world, as the scene shows them.
fn shown(sim: &mut Sim, soft: u64) -> Vec<Vec3> {
    sim.physics.show(&mut sim.bus, 1.0).unwrap();
    let scene = sim.bus.scene();
    let world = scene.world_transform(id(soft)).unwrap();
    let mesh = scene.render_mesh(id(soft)).unwrap();
    mesh.positions.iter().map(|&p| world.transform_point3(p)).collect()
}

#[test]
fn cloth_hangs_from_its_corners_and_lies_over_a_ball() {
    let pinned = SoftBody { pins: Pins::Corners, ..SoftBody::default() };
    let ball = shape(Primitive::Sphere, Vec3::new(10.0, 0.5, 0.0)).with_body(Body::fixed());
    let mut sim = Sim::new(vec![
        ground(),
        cloth(Vec3::Y * 3.0, pinned),
        ball,
        cloth(Vec3::new(10.0, 1.5, 0.0), SoftBody::default()),
    ]);
    sim.run(3.0);
    let points = shown(&mut sim, 2);
    for corner in [Vec3::new(1.0, 3.0, 1.0), Vec3::new(-1.0, 3.0, 1.0)] {
        assert!(points.iter().any(|p| p.distance(corner) < 1e-3), "{corner} is held");
    }
    let lowest = points.iter().map(|p| p.y).fold(f32::MAX, f32::min);
    assert!((1.7..2.95).contains(&lowest), "sags but hardly stretches: {lowest}");

    let middle = Vec3::new(10.0, 0.5, 0.0);
    let points = shown(&mut sim, 4);
    let nearest = points.iter().map(|p| p.distance(middle)).fold(f32::MAX, f32::min);
    assert!((0.5..0.53).contains(&nearest), "{nearest}");
    assert!(points.iter().all(|p| p.y > 0.0 && p.distance(middle) < 1.6));
    let highest = points.iter().map(|p| p.y).fold(f32::MIN, f32::max);
    assert!((highest - 1.02).abs() < 0.02, "{highest}");
    // Playing changed the triangles, not the mesh, and stopping takes everything back.
    sim.bus.end_play().unwrap();
    assert_eq!(sim.bus.scene().mesh(id(2)), Some(Primitive::Plane.into()));
}

#[test]
fn jelly_keeps_its_volume_and_carries_a_box() {
    for primitive in [Primitive::Cube, Primitive::Sphere] {
        let mut jelly = EntityDesc::mesh(primitive, Material::default())
            .at(Transform::from_translation(Vec3::Y * 0.6));
        jelly.soft_body = Some(SoftBody { mass: 50.0, bend: 0.0001, ..SoftBody::default() });
        let size = Transform::from_translation(Vec3::Y * 1.5).with_scale(Vec3::splat(0.4));
        let body = Body { mass: Some(3.0), ..Body::default() };
        let load = shape(Primitive::Cube, Vec3::ZERO).at(size).with_body(body);
        let mut sim = Sim::new(vec![ground(), jelly, load]);
        let volume = |sim: &Sim| {
            let points = &sim.physics.world.soft_points(0);
            Hull::new(points).unwrap().volume()
        };
        let before = volume(&sim);
        sim.run(3.0);
        let after = volume(&sim);
        assert!((0.9..1.2).contains(&(after / before)), "{primitive:?}: {before} {after}");
        // It rolls off the round one sooner or later.
        let height = sim.at(3).y;
        assert!(primitive == Primitive::Sphere || (1.0..1.4).contains(&height), "{height}");
    }
}

#[test]
fn runs_repeat_exactly_and_poses_reach_the_scene() {
    let run = || {
        let mut entities = vec![ground()];
        for i in 0..60 {
            let at = Vec3::new((i % 5) as f32 * 0.7, 1.0 + (i / 5) as f32, (i % 3) as f32 * 0.6);
            let turn = Quat::from_rotation_x(i as f32);
            let transform = Transform::from_translation(at).with_rotation(turn);
            entities
                .push(shape(Primitive::ALL[i % 7], at).at(transform.with_scale(Vec3::splat(0.6))));
        }
        entities.push(cloth(Vec3::Y * 8.0, SoftBody::default()));
        let mut sim = Sim::new(entities);
        sim.run(2.0);
        sim.physics.show(&mut sim.bus, 1.0).unwrap();
        sim
    };
    let (a, b) = (run(), run());
    for i in 2..62 {
        assert_eq!(a.physics.pose(id(i)), b.physics.pose(id(i)));
        let shown = a.bus.scene().transform(id(i)).unwrap();
        assert!(shown.translation.abs_diff_eq(a.at(i), 1e-5));
        assert!((shown.scale - 0.6).abs().max_element() < 1e-5);
    }
    assert_eq!(a.physics.world.soft_points(0), b.physics.world.soft_points(0));
}

#[test]
fn edits_while_playing_reach_the_simulation() {
    let mut sim = Sim::new(vec![ground(), shape(Primitive::Cube, Vec3::Y * 0.5)]);
    sim.run(1.5);
    sim.physics.show(&mut sim.bus, 1.0).unwrap();
    let send = |sim: &mut Sim, command| sim.bus.dispatch(CommandSource::Editor, command).unwrap();
    let transform = Transform::from_translation(Vec3::new(4.0, 5.0, 0.0));
    send(&mut sim, EngineCommand::SetTransform { id: id(2), transform });
    sim.run(0.5);
    assert!((sim.at(2).y - (5.0 - 0.5 * 9.81 * 0.25)).abs() < 0.1, "{}", sim.at(2));
    assert_eq!(sim.at(2).x, 4.0);
    // Turned into a hovering body it keeps its speed.
    let speed = sim.speed(2);
    let body = Some(Body { gravity_scale: 0.0, linear_damping: 0.0, ..Body::default() });
    send(&mut sim, EngineCommand::SetBody { id: id(2), body });
    sim.run(TICK);
    assert!((sim.speed(2) - speed).abs() < 0.01);
    send(&mut sim, EngineCommand::SetBody { id: id(2), body: None });
    sim.run(TICK);
    assert!(sim.physics.pose(id(2)).is_none());
    let spawned = EngineCommand::spawn(shape(Primitive::Cube, Vec3::Y));
    send(&mut sim, spawned);
    sim.run(1.0);
    assert!((sim.at(3).y - 0.5).abs() < 0.01);
}

#[test]
fn a_child_of_a_moving_body_goes_along() {
    let mut bus = CommandBus::default();
    let send = |bus: &mut CommandBus, parent, entity| {
        bus.dispatch(
            CommandSource::System,
            EngineCommand::Spawn { id: None, parent, index: None, entity },
        )
        .unwrap();
    };
    let turned = Transform::from_translation(Vec3::Y * 5.0)
        .with_rotation(Quat::from_rotation_y(FRAC_PI_2))
        .with_scale(Vec3::splat(2.0));
    send(&mut bus, None, shape(Primitive::Cube, Vec3::ZERO).at(turned));
    let child = EntityDesc::empty("Child").at(Transform::from_translation(Vec3::X));
    send(&mut bus, Some(id(1)), child);
    // A body of its own below a parent that also moves.
    send(&mut bus, Some(id(1)), shape(Primitive::Sphere, Vec3::Y * 2.0));
    bus.begin_play();
    let mut physics = Physics::default();
    physics.start(&mut bus);
    (0..30).for_each(|_| physics.world.tick());
    physics.show(&mut bus, 1.0).unwrap();
    let fallen = physics.pose(id(1)).unwrap().0;
    assert!(fallen.y < 4.0);
    let world = |i| Vec3::from(bus.scene().world_transform(id(i)).unwrap().translation);
    assert!(world(1).abs_diff_eq(fallen, 1e-4));
    assert!(world(2).abs_diff_eq(fallen + Vec3::NEG_Z * 2.0, 1e-3), "{}", world(2));
    assert!(world(3).abs_diff_eq(physics.pose(id(3)).unwrap().0, 1e-3));
    // What the simulation wrote itself is not mistaken for an edit.
    let speed = physics.velocity(id(3)).unwrap();
    physics.sync_moved(bus.scene());
    assert_eq!(physics.velocity(id(3)), Some(speed));
}

/// A row of dominoes and a marble that flies at the first one, `gap` metres from it.
fn dominoes(spacing: f32, gap: f32, restitution: f32) -> Sim {
    let size = Vec3::new(0.1, 1.0, 0.5);
    let mut entities = vec![ground()];
    for i in 0..5 {
        let mut domino = shape(Primitive::Cube, Vec3::new(i as f32 * spacing, 0.5, 0.0));
        domino.transform.scale = size;
        entities.push(domino);
    }
    let mut marble = shape(Primitive::Sphere, Vec3::new(-10.0, 0.8, 0.0));
    marble.transform.scale = Vec3::splat(0.2);
    entities.push(marble.with_body(Body {
        restitution,
        gravity_scale: 0.0,
        ..free(Body::default())
    }));
    let mut sim = Sim::new(entities);
    sim.run(2.0);
    assert!((2..7).all(|i| sim.physics.world.bodies.asleep[sim.index(i)]), "they sleep");
    let marble = sim.index(7);
    let at = Vec3::new(-size.x * 0.5 - 0.1 - gap, 0.8, 0.0);
    sim.physics.world.bodies.teleport(marble, at, Quat::IDENTITY);
    sim
}

#[test]
fn a_fast_marble_hits_sleeping_dominoes_like_waking_ones() {
    // Dominoes apart, and ones that nearly touch.
    for spacing in [0.4, 0.108] {
        for restitution in [0.0, 0.6] {
            for gap in [0.02, 0.1, 0.2, 0.3] {
                let after = |awake: bool, seconds: f32| {
                    let mut sim = dominoes(spacing, gap, restitution);
                    let marble = sim.index(7);
                    if awake {
                        (2..7).for_each(|i| sim.physics.world.bodies.wake(sim.index(i)));
                    }
                    sim.physics.world.set_velocity(marble, Vec3::X * 20.0);
                    sim.run(seconds);
                    sim
                };
                let case = format!("spacing {spacing}, restitution {restitution}, gap {gap}");
                let [slept, woke] = [false, true].map(|awake| after(awake, TICK));
                for i in 2..8 {
                    let [a, b] =
                        [&slept, &woke].map(|s| s.physics.world.bodies.velocity[s.index(i)]);
                    assert!(a.distance(b) < 0.05, "{case}, body {i}: {a} {b}");
                }
                let sim = after(false, 3.0);
                let heights: Vec<f32> = (2..7).map(|i| sim.at(i).y).collect();
                assert!(heights.iter().all(|y| *y < 0.45), "{case}, all fall: {heights:?}");
            }
        }
    }
}

#[test]
fn a_fast_marble_that_misses_lets_dominoes_sleep() {
    let mut sim = dominoes(0.4, 0.2, 0.0);
    let marble = sim.index(7);
    // Along the row, 5 cm beside it.
    let at = Vec3::new(-1.0, 0.8, 0.4);
    sim.physics.world.bodies.teleport(marble, at, Quat::IDENTITY);
    sim.physics.world.set_velocity(marble, Vec3::X * 20.0);
    let before = [2, 3, 4, 5, 6].map(|i| sim.at(i));
    for _ in 0..30 {
        sim.run(TICK);
        assert!((2..7).all(|i| sim.physics.world.bodies.asleep[sim.index(i)]));
    }
    assert!(sim.at(7).x > 5.0);
    assert_eq!(before, [2, 3, 4, 5, 6].map(|i| sim.at(i)));
}

#[test]
fn a_fast_kinematic_body_wakes_what_it_hits() {
    let after = |awake: bool| {
        let mut entities = vec![ground(), shape(Primitive::Cube, Vec3::Y * 0.5)];
        let bat = Body { kind: BodyKind::Kinematic, ..Body::default() };
        entities.push(shape(Primitive::Cube, Vec3::new(-1.2, 0.6, 0.0)).with_body(bat));
        let mut sim = Sim::new(entities);
        sim.run(2.0);
        let (cube, bat) = (sim.index(2), sim.index(3));
        let world = &mut sim.physics.world;
        assert!(world.bodies.asleep[cube]);
        if awake {
            world.bodies.wake(cube);
        }
        world.move_to(bat, Vec3::new(-0.8, 0.6, 0.0), Quat::IDENTITY);
        world.tick();
        world.bodies.velocity[cube]
    };
    let [slept, woke] = [false, true].map(after);
    assert!(woke.x > 5.0 && slept.distance(woke) < 0.05, "{slept} {woke}");
}

fn everything(bodies: &[EntityId]) -> WantedRecording<'_> {
    WantedRecording { bodies, places: usize::MAX }
}

fn record(bus: &CommandBus) -> SoftRecording {
    record_soft_bodies(bus.scene(), &everything(&[EntityId(2)]), &|_| true).unwrap().unwrap()
}

#[test]
fn recordings_of_large_soft_bodies_have_fewer_pictures_or_none() {
    let mut bus = CommandBus::default();
    let mut soft = |primitive| {
        let mut entity = shape(primitive, Vec3::Y * 2.0);
        entity.soft_body = Some(SoftBody::default());
        let command = EngineCommand::spawn(entity);
        bus.dispatch(CommandSource::System, command).unwrap().created[0]
    };
    let bodies = [soft(Primitive::Plane), soft(Primitive::Cube)];
    let all = record_soft_bodies(bus.scene(), &everything(&bodies), &|_| true).unwrap().unwrap();
    let sizes = bodies.map(|id| all.scene.mesh(id).unwrap().triangulate().1.len());
    let (small, large) = (sizes[0].min(sizes[1]), sizes[0].max(sizes[1]));
    let (smaller, larger) = if sizes[0] < sizes[1] { (0, 1) } else { (1, 0) };
    assert!(small < large, "{sizes:?}");

    // (Room, pictures per second, bodies with pictures)
    let both = small + large;
    for (places, rate, count) in [
        (both * 80, 20.0, 2),
        (both * 80 - 1, 10.0, 2),
        (both * 40, 10.0, 2),
        (both * 40 - 1, 5.0, 2),
        (both * 20, 5.0, 2),
        (small * 20, 5.0, 1),
        (small * 20 - 1, 20.0, 0),
    ] {
        let calls = std::cell::Cell::new(0);
        let go_on = |_| {
            calls.set(calls.get() + 1);
            true
        };
        let wanted = WantedRecording { bodies: &bodies, places };
        let recording = record_soft_bodies(bus.scene(), &wanted, &go_on).unwrap().unwrap();
        assert_eq!((recording.rate, recording.shapes.len()), (rate, count), "{places}");
        assert!(recording.shapes.values().all(|p| p.len() == rate as usize * 4));
        let left_out = [(bodies[larger], large), (bodies[smaller], small)];
        assert_eq!(recording.too_large, left_out[..2 - count]);
        // Once before it begins, and once for each tick.
        assert_eq!(calls.get(), if count == 0 { 1 } else { 241 }, "{places}");
        // Every picture is one that the best rate has as well.
        for (id, pictures) in &recording.shapes {
            let step = (20.0 / rate) as usize;
            let same = all.shapes[id].iter().skip(step - 1).step_by(step);
            assert!(same.eq(pictures), "{places}");
        }
    }
    // Only what is wanted counts.
    let wanted = WantedRecording { bodies: &bodies[smaller..=smaller], places: small * 80 };
    let recording = record_soft_bodies(bus.scene(), &wanted, &|_| true).unwrap().unwrap();
    assert_eq!((recording.rate, recording.shapes.len()), (20.0, 1));
    assert!(recording.too_large.is_empty());
}

#[test]
fn recordings_can_be_stopped() {
    let mut sheet = shape(Primitive::Plane, Vec3::Y * 2.0);
    sheet.soft_body = Some(SoftBody::default());
    let mut bus = CommandBus::default();
    let id = bus.dispatch(CommandSource::System, EngineCommand::spawn(sheet)).unwrap().created[0];
    for limit in [0.0, 0.5] {
        let last = std::cell::Cell::new(-1.0);
        let go_on = |share: f32| {
            assert!(share > last.get() && share <= 1.0, "it only grows");
            last.set(share);
            share < limit
        };
        let stopped = record_soft_bodies(bus.scene(), &everything(&[id]), &go_on);
        assert!(stopped.is_err_and(|e| e == Stopped));
        assert_eq!(last.get(), limit);
    }
}

#[test]
fn recordings_of_soft_bodies_are_what_play_shows() {
    let mut sheet = EntityDesc::mesh(Primitive::Plane, Material::default())
        .at(Transform::from_translation(Vec3::Y * 2.0));
    sheet.soft_body = Some(SoftBody { pins: Pins::Corners, ..SoftBody::default() });
    let entities = vec![ground(), sheet, shape(Primitive::Sphere, Vec3::Y * 4.0)];
    let mut bus = CommandBus::default();
    assert!(
        record_soft_bodies(bus.scene(), &everything(&[]), &|_| true).unwrap().is_none(),
        "nothing is soft"
    );
    for entity in entities.clone() {
        bus.dispatch(CommandSource::System, EngineCommand::spawn(entity)).unwrap();
    }
    let before = SceneDocument::capture(bus.scene()).to_json().unwrap();
    let recording = record(&bus);
    assert_eq!(SceneDocument::capture(bus.scene()).to_json().unwrap(), before);
    let pictures = &recording.shapes[&EntityId(2)];
    assert_eq!((recording.shapes.len(), pictures.len(), recording.rate), (1, 80, 20.0));
    assert_eq!(recording.shapes, record(&bus).shapes);

    let mut sim = Sim::new(entities);
    sim.run(4.0);
    let points = shown(&mut sim, 2);
    let (_, point_of) = recording.scene.mesh(EntityId(2)).unwrap().triangulate();
    assert_eq!(points.len(), point_of.len());
    let is_shown = |picture: &[Vec3]| {
        let mut both = points.iter().zip(&point_of);
        both.all(|(at, &p)| at.abs_diff_eq(picture[p as usize] + Vec3::Y * 2.0, 1e-4))
    };
    assert!(is_shown(&pictures[79]));
    assert!(!is_shown(&pictures[0]), "the ball pushes it down");
}
