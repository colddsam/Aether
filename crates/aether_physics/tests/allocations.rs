//! Ticks must not allocate once the world has settled into its size.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use aether_core::glam::Vec3;
use aether_core::*;
use common::*;

struct Counting;

thread_local! {
    static COUNT: Cell<u64> = const { Cell::new(0) };
}

fn count() {
    let _ = COUNT.try_with(|c| c.set(c.get() + 1));
}

// SAFETY: every call goes on to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(pointer, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn ticks_do_not_allocate() {
    let mut entities = vec![ground()];
    for i in 0..200 {
        let at =
            Vec3::new((i % 6) as f32 * 1.1, 1.0 + (i / 36) as f32 * 1.2, (i / 6 % 6) as f32 * 1.1);
        entities.push(shape(Primitive::ALL[i % 7], at));
    }
    let mut cloth = EntityDesc::mesh(Primitive::Plane, Material::default());
    cloth.transform = Transform::from_translation(Vec3::Y * 9.0).with_scale(Vec3::splat(4.0));
    cloth.soft_body = Some(SoftBody::default());
    entities.push(cloth);
    let mut walker =
        EntityDesc::empty("Walker").at(Transform::from_translation(Vec3::new(-2.0, 1.0, 1.0)));
    walker.character = Some(Character::default());
    entities.push(walker);
    let mut sim = Sim::new(entities);
    sim.physics.walk(EntityId(203), Vec3::X);
    let mut touches = Vec::with_capacity(4096);
    let world = &mut sim.physics.world;
    let mut counted = Vec::new();
    for _ in 0..8 {
        let before = COUNT.with(Cell::get);
        for _ in 0..60 {
            world.tick();
            world.take_touches(&mut touches);
        }
        counted.push(COUNT.with(Cell::get) - before);
    }
    println!("allocations per second of simulation: {counted:?}");
    assert_eq!(counted[4..], [0; 4], "{counted:?}");
}
