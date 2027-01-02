//! Counts heap allocations while rendering. `wgpu` allocates for every pass and binding, so
//! what must hold is that the number does not grow with the scene.
#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

use aether_core::asset::SurfaceMode;
use aether_core::glam::Vec3;
use aether_core::*;
use aether_render::*;
use common::*;

struct Counting;

static COUNT: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call goes on to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNT.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        COUNT.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(pointer, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn crowd(count: usize) -> CommandBus {
    let mut entities = vec![sun()];
    for i in 0..count {
        let at = Vec3::new((i % 32) as f32 - 16.0, (i / 1024) as f32, -((i / 32 % 32) as f32));
        let primitive = Primitive::ALL[i % Primitive::ALL.len()];
        let transform = Transform::from_translation(at).with_scale(Vec3::splat(0.4));
        // Some have holes, and light passes through some.
        let surface = match i % 8 {
            3 => SurfaceMode::Mask { cutoff: 0.5 },
            5 => SurfaceMode::Blend,
            _ => SurfaceMode::Opaque,
        };
        let look = Material { surface, opacity: 0.7, ..material(Vec3::ONE) };
        entities.push(EntityDesc::mesh(primitive, look).at(transform));
        if i % 100 == 0 {
            entities.push(EntityDesc::light("Lamp", Light::POINT).at(transform));
        }
    }
    scene(entities)
}

/// Allocations per frame once everything has settled. The camera moves, so that all lists
/// are made anew.
fn per_frame(tier: RenderTier, count: usize) -> u64 {
    let bus = crowd(count);
    let mut gpu = full_gpu();
    let Gpu { device, queue, renderer } = &mut *gpu;
    let settings = ViewSettings { tier, taa: true, ..ViewSettings::default() };
    let mut target = renderer.create_target(device, [320, 200], settings);
    let mut least = u64::MAX;
    for frame in 0..60 {
        let eye = Vec3::new(frame as f32 * 0.02, 3.0, 8.0);
        let input = FrameInput {
            scene: bus.scene(),
            camera: CameraView::looking_at(eye, Vec3::ZERO, 0.9, 0.1),
            selected: None,
            show_grid: true,
            sculpted: None,
            overlay: None,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let before = COUNT.load(Ordering::Relaxed);
        renderer.render(device, queue, &mut encoder, &mut target, &input);
        let used = COUNT.load(Ordering::Relaxed) - before;
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        if frame >= 30 {
            // Other threads allocate at times too, so the least is the truest.
            least = least.min(used);
        }
    }
    least
}

/// One test, because others would allocate at the same time.
#[test]
fn allocations_do_not_grow_with_the_scene() {
    for tier in RenderTier::ALL {
        let (few, many) = (per_frame(tier, 40), per_frame(tier, 4000));
        println!("{}: {few} allocations with 40 entities, {many} with 4000", tier.name());
        // More uploaded bytes may need another staging buffer or two.
        assert!(many <= few + 40, "{}: {few} allocations became {many}", tier.name());
    }
}
