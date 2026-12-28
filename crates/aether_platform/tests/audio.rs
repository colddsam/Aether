//! Needs a sound card, so it only runs on request:
//! `cargo test -p aether_platform --test audio -- --ignored --nocapture`

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use aether_platform::AudioOutput;

#[test]
#[ignore = "needs a sound card"]
fn the_sound_card_asks_for_samples() {
    let frames = Arc::new(AtomicUsize::new(0));
    let largest = Arc::new(AtomicUsize::new(0));
    let (count, size) = (frames.clone(), largest.clone());
    let output = AudioOutput::open(|_| {
        move |out: &mut [f32], channels: usize| {
            out.fill(0.0);
            count.fetch_add(out.len() / channels, Ordering::Relaxed);
            size.fetch_max(out.len() / channels, Ordering::Relaxed);
        }
    })
    .unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let (frames, rate) = (frames.load(Ordering::Relaxed), output.sample_rate);
    println!("{frames} frames in 1 s at {rate} Hz, at most {largest:?} at once");
    assert!(output.error().is_none());
    assert!((0.8..1.3).contains(&(frames as f32 / rate as f32)));
}
