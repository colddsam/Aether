//! Playing must not allocate once every clip has been shown.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use aether_animation::Animations;
use aether_core::*;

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
fn playing_does_not_allocate() {
    let mut bus = CommandBus::default();
    let root = common::import(&mut bus, &common::arm());
    // A blend tree below the clips, a thing on a bone, and one that pulls it.
    let point = |at, clip| LinePoint { at, node: BlendNode::Clip { clip, speed: 1.0 } };
    let line =
        BlendNode::Line { parameter: "a".into(), points: vec![point(0.0, 0), point(1.0, 1)] };
    let blend_tree = Some(BlendTree {
        parameters: vec![BlendParameter { name: "a".into(), value: 0.0 }],
        root: BlendNode::Layer {
            base: Box::new(line),
            over: Box::new(BlendNode::Clip { clip: 2, speed: 1.0 }),
            weight: Some("a".into()),
            bone: Some(2),
            additive: true,
        },
    });
    let mut run = |command| bus.dispatch(CommandSource::Editor, command).unwrap();
    run(EngineCommand::SetBlendTree { id: root, blend_tree });
    let spawn = EngineCommand::Spawn {
        id: None,
        parent: Some(root),
        index: None,
        entity: EntityDesc::empty("Held"),
    };
    let held = run(spawn).created[0];
    let goal = run(EngineCommand::spawn(EntityDesc::empty("Goal"))).created[0];
    run(EngineCommand::SetIk { id: goal, ik: Some(Ik::new(root, 3)) });
    let mut animator = bus.scene().animator(root).unwrap();
    animator.root_motion = Some(1);
    let attachment = Some(Attachment { rig: animator.rig, bone: 3 });
    let mut run = |command| bus.dispatch(CommandSource::Editor, command).unwrap();
    run(EngineCommand::SetAttachment { id: held, attachment });
    run(EngineCommand::SetAnimator { id: root, animator: Some(animator) });
    bus.begin_play();
    let mut animations = Animations::default();
    animations.start(&bus);
    let mut run = |frames: u32| {
        let before = COUNT.with(Cell::get);
        for i in 0..frames {
            // Up to four clips fade at the same time.
            let clip = Some(i / 4 % 4).filter(|c| *c < 3);
            animations.play(root, clip, true, Some(0.4));
            animations.sync(&bus);
            animations.begin_tick();
            animations.set_parameter(root, "a", (i % 60) as f32 / 60.0);
            animations.tick(1.0 / 60.0);
            animations.take_ways(|_, _| {});
            animations.attach(&mut bus);
            animations.show(&mut bus, 0.5).unwrap();
        }
        COUNT.with(Cell::get) - before
    };
    run(60);
    assert_eq!(run(300), 0);
}
