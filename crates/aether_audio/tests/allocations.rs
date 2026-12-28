//! The mixer runs on a thread that must never wait, so it may not allocate or free memory.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use aether_audio::{AudioEngine, Clip, Emitter, Listener, Playable, space::place};
use aether_core::glam::Vec3;
use aether_core::{AudioSettings, AudioSource, SynthPreset};

struct Counting;
static CALLS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: everything is passed on to the system's allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        CALLS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

// The only test here: others would count along.
#[test]
fn mixing_neither_allocates_nor_frees() {
    let (mut engine, mut mixer) = AudioEngine::new(48_000);
    let emitter = Emitter { position: Vec3::ONE, velocity: Vec3::X };
    let mut out = vec![0.0; 960];
    let mut calls = 0;
    let mut heard = false;
    for frame in 0..600 {
        let clip = Clip::new(44_100, 2, vec![0.1; 4410]).unwrap();
        let place = place(&AudioSource::default(), emitter, &Listener::default());
        let handle = engine.play(Playable::Clip(Arc::new(clip)), frame % 3 == 0, place);
        engine.play(Playable::Patch(SynthPreset::Impact.patch()), false, place);
        if let Some(handle) = handle.filter(|_| frame % 5 == 0) {
            engine.stop(handle);
        }
        engine
            .set(AudioSettings { reverb_seconds: 1.0 + frame as f32 * 0.01, ..Default::default() });
        engine.pause(frame % 50 > 45);

        let before = CALLS.load(Ordering::Relaxed);
        mixer.fill(&mut out, 2);
        calls += CALLS.load(Ordering::Relaxed) - before;
        heard |= out.iter().any(|s| *s != 0.0);
        engine.update();
    }
    assert!(heard);
    assert_eq!(calls, 0);
}

#[test]
#[ignore = "needs a sound card, and is heard"]
fn the_sound_card_opens_in_the_background() {
    let mut bus = aether_core::CommandBus::default();
    let mut entity = aether_core::EntityDesc::empty("Sound");
    entity.audio_source = Some(aether_core::AudioSource { volume: 0.2, ..Default::default() });
    bus.dispatch(aether_core::CommandSource::Editor, aether_core::EngineCommand::spawn(entity))
        .unwrap();
    let mut audio = aether_audio::Audio::default();
    let begin = std::time::Instant::now();
    audio.start(&bus);
    assert!(begin.elapsed().as_millis() < 50, "it must not hold up the window");
    let mut heard = false;
    let mut last = 0;
    while begin.elapsed().as_secs() < 5 {
        audio.update(&bus, aether_core::Transform::default(), 0.01);
        assert_eq!(audio.take_problems().next(), None);
        last = audio.count();
        heard |= last > 0;
        if heard && last == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(heard && last == 0, "it starts and, as the card asks for samples, it also ends");
}
