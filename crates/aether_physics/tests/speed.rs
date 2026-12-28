//! Prints how long things take. Run with
//! `cargo test --release -p aether_physics --test speed -- --ignored --nocapture`.

mod common;

use std::time::Instant;

use aether_core::glam::Vec3;
use aether_core::*;
use aether_physics::*;
use common::*;

/// Milliseconds per tick: mean and largest in each second.
fn measure(name: &str, sim: &mut Sim, seconds: u32) {
    let mut line = String::new();
    for _ in 0..seconds {
        let (mut sum, mut most) = (0.0, 0.0f32);
        for _ in 0..60 {
            let start = Instant::now();
            sim.physics.world.tick();
            let ms = start.elapsed().as_secs_f32() * 1000.0;
            sum += ms;
            most = most.max(ms);
        }
        line += &format!(" {:.2}/{most:.2}", sum / 60.0);
    }
    println!("{name}: {line}");
}

#[test]
#[ignore = "only prints"]
fn ticks() {
    for (name, primitive) in [("1000 boxes", Some(Primitive::Cube)), ("1000 mixed", None)] {
        let mut entities = vec![ground()];
        for i in 0..1000 {
            let at = Vec3::new((i % 10) as f32, (i / 100) as f32 * 1.2 + 1.0, (i / 10 % 10) as f32);
            let nudge = Vec3::new((i % 7) as f32, 0.0, (i % 11) as f32) * 0.03;
            entities.push(shape(primitive.unwrap_or(Primitive::ALL[i % 7]), at * 1.1 + nudge));
        }
        let start = Instant::now();
        let mut sim = Sim::new(entities);
        println!("{name}: start {:.1} ms", start.elapsed().as_secs_f32() * 1000.0);
        measure(name, &mut sim, 8);
        let start = Instant::now();
        sim.physics.world.bodies.wake(5);
        sim.physics.show(&mut sim.bus, 0.5).unwrap();
        println!("{name}: into the scene {:.2} ms", start.elapsed().as_secs_f32() * 1000.0);
    }
    let sheet = dcc::Shape::Plane { size: 1.0, divisions: 64 }.build().unwrap();
    let size = Transform::from_translation(Vec3::Y * 2.0).with_scale(Vec3::splat(4.0));
    let mut cloth = EntityDesc::custom_mesh("Cloth", sheet, Material::default()).at(size);
    cloth.soft_body = Some(SoftBody::default());
    let ball = shape(Primitive::Sphere, Vec3::Y * 0.8);
    let mut sim = Sim::new(vec![ground(), ball, cloth]);
    measure("cloth of 4225 points", &mut sim, 4);
}

#[test]
#[ignore = "only prints"]
fn decomposition() {
    for primitive in [Primitive::Torus, Primitive::Sphere] {
        let mesh = primitive.shape().build().unwrap();
        for pieces in [8, 16, 64] {
            let start = Instant::now();
            let count = decompose(&mesh, pieces).len();
            let ms = start.elapsed().as_secs_f32() * 1000.0;
            println!("{primitive:?} into at most {pieces}: {count} pieces in {ms:.1} ms");
        }
    }
}
