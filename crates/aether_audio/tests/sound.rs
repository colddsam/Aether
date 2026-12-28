//! Mixes sounds without a sound card and measures the samples.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;

use aether_audio::space::{attenuation, ear_delay, place};
use aether_audio::*;
use aether_core::glam::{Quat, Vec3};
use aether_core::*;

const RATE: u32 = 48_000;

fn dry() -> AudioSettings {
    AudioSettings { reverb: 0.0, ..AudioSettings::default() }
}

fn sine(hertz: f32, seconds: f32) -> Arc<Clip> {
    let count = (seconds * RATE as f32) as usize;
    let samples = (0..count).map(|i| (i as f32 / RATE as f32 * hertz * TAU).sin() * 0.5).collect();
    Arc::new(Clip::new(RATE, 1, samples).unwrap())
}

fn mix(mixer: &mut Mixer, seconds: f32) -> [Vec<f32>; 2] {
    let mut out = vec![0.0; (seconds * RATE as f32) as usize * 2];
    // An odd size, as devices do not care about the mixer's blocks.
    out.chunks_mut(2 * 333).for_each(|part| mixer.fill(part, 2));
    [0, 1].map(|side| out.iter().skip(side).step_by(2).copied().collect())
}

fn power(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Pitch in Hz, from how often the wave crosses zero upwards.
fn pitch(samples: &[f32]) -> f32 {
    let mut crossings = samples
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
        .map(|(i, w)| i as f32 - w[0] / (w[1] - w[0]));
    let first = crossings.next().unwrap();
    let (count, last) = crossings.fold((0, first), |(n, _), at| (n + 1, at));
    count as f32 * RATE as f32 / (last - first)
}

fn flat(volume: f32) -> Place {
    let source = AudioSource { spatial: false, reverb: 0.0, volume, ..AudioSource::default() };
    place(&source, Emitter::default(), &Listener::default())
}

fn from(position: Vec3) -> Place {
    let source = AudioSource { reverb: 0.0, ..AudioSource::default() };
    let emitter = Emitter { position, velocity: Vec3::ZERO };
    place(&source, emitter, &Listener::default())
}

fn engine() -> (AudioEngine, Mixer) {
    let (mut engine, mixer) = AudioEngine::new(RATE);
    engine.set(dry());
    (engine, mixer)
}

fn wav(
    spec: hound::WavSpec,
    write: impl Fn(&mut hound::WavWriter<&mut std::io::Cursor<Vec<u8>>>),
) -> Vec<u8> {
    let mut file = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut file, spec).unwrap();
    write(&mut writer);
    writer.finalize().unwrap();
    file.into_inner()
}

#[test]
fn files_are_decoded() {
    use hound::SampleFormat::{Float, Int};
    let spec = |channels, bits_per_sample, sample_format| hound::WavSpec {
        channels,
        sample_rate: 22_050,
        bits_per_sample,
        sample_format,
    };
    let clip = Clip::from_file(&wav(spec(1, 16, Int), |w| {
        (0..100).for_each(|i| w.write_sample(i * 300i32).unwrap());
    }))
    .unwrap();
    assert_eq!((clip.sample_rate, clip.channels, clip.frames()), (22_050, 1, 100));
    for (bits, format) in [(8, Int), (24, Int), (32, Int), (32, Float)] {
        let data = wav(spec(2, bits, format), |w| {
            for _ in 0..50 {
                if format == Float {
                    w.write_sample(0.5f32).unwrap();
                    w.write_sample(-0.25f32).unwrap();
                } else {
                    let half = 1i32 << (bits - 2);
                    w.write_sample(half).unwrap();
                    w.write_sample(-half / 2).unwrap();
                }
            }
        });
        let expected = Clip::new(22_050, 2, [0.5, -0.25].repeat(50)).unwrap();
        assert_eq!(Clip::from_file(&data).unwrap(), expected, "{bits} {format:?}");
    }
    let clip = Clip::from_file(include_bytes!("tone.ogg")).unwrap();
    assert!((clip.seconds() - 0.5).abs() < 0.01, "{}", clip.seconds());
    let (mut engine, mut mixer) = engine();
    engine.play(Playable::Clip(Arc::new(clip)), false, flat(1.0)).unwrap();
    let hertz = pitch(&mix(&mut mixer, 0.45)[0][2000..]);
    assert!((hertz - 440.0).abs() < 1.0, "{hertz}");

    for broken in [&b"RIFF1234WAVEfmt "[..], b"OggS nothing", b"", &wav(spec(1, 16, Int), |_| {})] {
        assert!(Clip::from_file(broken).is_err());
    }
}

#[test]
fn sounds_come_from_where_they_are() {
    let (mut engine, mut mixer) = engine();
    let handle = engine.play(Playable::Clip(sine(500.0, 9.0)), true, from(Vec3::X)).unwrap();
    let [left, right] = mix(&mut mixer, 1.0);
    let (l, r) = (power(&left[9600..]), power(&right[9600..]));
    assert!(r > l * 3.0, "from the right: {l} and {r}");
    engine.place(handle, from(-Vec3::X));
    mix(&mut mixer, 0.2);
    let [left, right] = mix(&mut mixer, 0.5);
    let (l2, r2) = (power(&left), power(&right));
    assert!((l2 - r).abs() < 0.01 && (r2 - l).abs() < 0.01, "from the left: {l2} and {r2}");
    // From ahead, both ears hear the same, and as much as from the side.
    engine.place(handle, from(-Vec3::Z));
    mix(&mut mixer, 0.2);
    let [left, right] = mix(&mut mixer, 0.5);
    assert!(left.iter().zip(&right).all(|(a, b)| (a - b).abs() < 1e-3));
    let sum = |a: f32, b: f32| (a * a + b * b).sqrt();
    let (ahead, side) = (sum(power(&left), power(&right)), sum(l, r));
    assert!((ahead / side - 1.0).abs() < 0.15, "{ahead} and {side}");
    // Turning the head changes the side.
    let turned = Listener { rotation: Quat::from_rotation_y(FRAC_PI_2), ..Listener::default() };
    let place = place(
        &AudioSource::default(),
        Emitter { position: -Vec3::Z, velocity: Vec3::ZERO },
        &turned,
    );
    assert!(place.gain[1] > place.gain[0] * 2.0, "{place:?}");
}

#[test]
fn the_far_ear_hears_later() {
    // A single loud sample shows the delay.
    let mut samples = vec![0.0; 4800];
    samples[1000] = 1.0;
    let (mut engine, mut mixer) = engine();
    let clip = Arc::new(Clip::new(RATE, 1, samples).unwrap());
    engine.play(Playable::Clip(clip), false, from(Vec3::X * 2.0)).unwrap();
    let sides = mix(&mut mixer, 0.1);
    let [left, right] = sides.map(|side| {
        (0..side.len()).max_by(|&a, &b| side[a].abs().total_cmp(&side[b].abs())).unwrap()
    });
    let expected = ear_delay(FRAC_PI_2) * RATE as f32;
    assert_eq!(right, 1000);
    assert!(((left - right) as f32 - expected).abs() < 1.5, "{} not {expected}", left - right);
    assert!((0.0006..0.0007).contains(&ear_delay(FRAC_PI_2)));
}

#[test]
fn loudness_falls_with_the_distance() {
    assert_eq!(attenuation(0.5, 1.0, 50.0), 1.0);
    assert!((attenuation(2.0, 1.0, 50.0) - 0.5).abs() < 0.001);
    assert!((attenuation(4.0, 1.0, 1000.0) - 0.25).abs() < 0.001);
    assert_eq!(attenuation(50.0, 1.0, 50.0), 0.0);
    let steps: Vec<_> = (0..200).map(|i| attenuation(i as f32 * 0.3, 1.0, 50.0)).collect();
    assert!(steps.is_sorted_by(|a, b| a >= b));
}

#[test]
fn movement_changes_the_pitch() {
    let source = AudioSource { reverb: 0.0, ..AudioSource::default() };
    let heard = |emitter: Vec3, listener: Vec3| {
        let (mut engine, mut mixer) = engine();
        let emitter = Emitter { position: -Vec3::Z * 2.0, velocity: emitter };
        let listener = Listener { velocity: listener, ..Listener::default() };
        let place = place(&source, emitter, &listener);
        engine.play(Playable::Clip(sine(1000.0, 2.0)), false, place).unwrap();
        pitch(&mix(&mut mixer, 1.0)[0][4800..])
    };
    // A source that comes closer at 34.3 m/s, one that leaves, and a moving listener.
    for (hertz, expected) in [
        (heard(Vec3::Z * 34.3, Vec3::ZERO), 1000.0 / 0.9),
        (heard(-Vec3::Z * 34.3, Vec3::ZERO), 1000.0 / 1.1),
        (heard(Vec3::ZERO, -Vec3::Z * 34.3), 1100.0),
        (heard(Vec3::X * 34.3, Vec3::ZERO), 1000.0),
    ] {
        assert!((hertz - expected).abs() < 2.0, "{hertz} not {expected}");
    }
}

#[test]
fn synthesized_sounds_follow_their_patch() {
    let patch = Patch {
        frequency: 300.0,
        end_frequency: 300.0,
        attack: 0.1,
        decay: 0.1,
        sustain: 0.5,
        duration: 0.6,
        release: 0.2,
        tone: 0.5,
        ..Patch::default()
    };
    for wave in Wave::ALL {
        let (mut engine, mut mixer) = engine();
        let sound = Playable::Patch(Patch { wave, ..patch });
        let handle = engine.play(sound, false, flat(1.0)).unwrap();
        let [out, _] = mix(&mut mixer, 1.0);
        let at = |from: f32, to: f32| {
            power(&out[(from * RATE as f32) as usize..(to * RATE as f32) as usize])
        };
        assert!((pitch(&out[14_400..28_000]) - 300.0).abs() < 1.0);
        assert!(at(0.0, 0.02) < at(0.09, 0.11) * 0.3, "{wave:?}: attack");
        assert!((at(0.3, 0.5) / at(0.09, 0.11) - 0.5).abs() < 0.05, "{wave:?}: sustain");
        assert!(at(0.72, 0.8) < at(0.3, 0.5) * 0.3, "{wave:?}: release");
        assert_eq!(at(0.85, 1.0), 0.0, "{wave:?} ends");
        engine.update();
        assert!(!engine.is_playing(handle));
    }
    // Every preset can be heard and stays in range. Only looped ones go on.
    for preset in SynthPreset::ALL {
        for looped in [false, true] {
            let (mut engine, mut mixer) = engine();
            let sound = Playable::Patch(preset.patch());
            engine.play(sound, looped, flat(1.0)).unwrap();
            let [out, _] = mix(&mut mixer, 3.5);
            let peak = out.iter().fold(0.0f32, |a, b| a.max(b.abs()));
            assert!((0.05..=1.0).contains(&peak), "{preset:?}: {peak}");
            engine.update();
            assert_eq!(engine.count(), usize::from(looped), "{preset:?}");
        }
    }
}

#[test]
fn reverb_fades_in_the_set_time() {
    let mut samples = vec![0.0; 480];
    samples[0] = 4.0;
    for seconds in [0.4, 1.5] {
        let (mut engine, mut mixer) = AudioEngine::new(RATE);
        engine.set(AudioSettings {
            reverb: 1.0,
            reverb_seconds: seconds,
            reverb_damping: 0.0,
            volume: 1.0,
        });
        // Lets the settings settle.
        mix(&mut mixer, 0.5);
        let place = Place { gain: [0.0; 2], reverb: 1.0, ..flat(1.0) };
        let clip = Arc::new(Clip::new(RATE, 1, samples.clone()).unwrap());
        engine.play(Playable::Clip(clip), false, place).unwrap();
        let [left, right] = mix(&mut mixer, 2.0);
        // The slope between two windows gives the time for 60 dB.
        let window = |at: f32| {
            let start = (at * RATE as f32) as usize;
            power(&left[start..start + 4800])
        };
        let (early, late) = (window(seconds * 0.2), window(seconds * 0.7));
        let measured = seconds * 0.5 * 60.0 / (20.0 * (early / late).log10());
        assert!((measured / seconds - 1.0).abs() < 0.1, "{measured} not {seconds}");
        assert!(left.iter().zip(&right).any(|(a, b)| (a - b).abs() > 1e-3), "it is wide");
    }
}

#[test]
fn starts_stops_and_pauses_do_not_click() {
    // The largest step between two samples of the sound itself.
    let smooth = 100.0 / RATE as f32 * TAU;
    let clicks = |out: &[f32]| out.windows(2).any(|w| (w[1] - w[0]).abs() > smooth * 1.5);
    let (mut engine, mut mixer) = engine();
    let handle = engine.play(Playable::Clip(sine(100.0, 1.0)), true, flat(1.0)).unwrap();
    let mut out = mix(&mut mixer, 1.503)[0].clone();
    engine.pause(true);
    out.extend(&mix(&mut mixer, 0.2)[0]);
    assert_eq!(out.last(), Some(&0.0), "paused");
    engine.pause(false);
    out.extend(&mix(&mut mixer, 0.3)[0]);
    assert!(power(&out[out.len() - 4800..]) > 0.3, "goes on");
    engine.place(handle, flat(0.2));
    out.extend(&mix(&mut mixer, 0.2)[0]);
    engine.stop(handle);
    out.extend(&mix(&mut mixer, 0.2)[0]);
    assert_eq!(out.last(), Some(&0.0), "stopped");
    assert!(!clicks(&out));
}

#[test]
fn many_sounds_share_the_voices_and_come_back() {
    let (mut engine, mut mixer) = engine();
    let clip = sine(200.0, 1.0);
    let quiet = engine.play(Playable::Clip(clip.clone()), true, flat(0.001)).unwrap();
    for _ in 1..MAX_VOICES {
        engine.play(Playable::Clip(clip.clone()), true, flat(0.1)).unwrap();
    }
    assert!(engine.play(Playable::Clip(clip.clone()), true, flat(0.0001)).is_none());
    assert!(engine.play(Playable::Clip(clip.clone()), true, flat(1.0)).is_some());
    assert!(!engine.is_playing(quiet));
    assert_eq!(engine.count(), MAX_VOICES);
    // Loud sums stay in range.
    assert!(mix(&mut mixer, 0.5)[0].iter().all(|s| s.abs() <= 1.0));
    engine.stop_all();
    // Without an audio thread that takes them, sounds never pile up.
    for _ in 0..5000 {
        engine.play(Playable::Clip(clip.clone()), false, flat(1.0));
        engine.update();
    }
    mix(&mut mixer, 1.5);
    engine.update();
    mix(&mut mixer, 1.5);
    engine.update();
    assert_eq!(engine.count(), 0);
    assert_eq!(Arc::strong_count(&clip), 1, "ended sounds return to the main thread");
}

fn add(bus: &mut CommandBus, entity: EntityDesc) -> EntityId {
    bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap().created[0]
}

#[test]
fn sources_and_listeners_of_a_scene_are_heard() {
    let mut bus = CommandBus::default();
    let environment = Environment { audio: dry(), ..Environment::default() };
    bus.dispatch(CommandSource::Editor, EngineCommand::SetEnvironment { environment }).unwrap();
    let file = SoundFile::new(include_bytes!("tone.ogg").as_slice()).unwrap();
    let sounds = |bus: &mut CommandBus, name: &str, file: SoundFile| {
        let command = EngineCommand::AddSound { id: None, name: name.into(), file };
        bus.dispatch(CommandSource::Editor, command).unwrap().sounds[0]
    };
    let clip = sounds(&mut bus, "Tone", file);
    let broken = SoundFile::new(b"RIFF1234WAVEfmt ".as_slice()).unwrap();
    let broken = sounds(&mut bus, "Broken", broken);
    let source = AudioSource {
        sound: Sound::Clip { clip },
        looped: true,
        reverb: 0.0,
        ..Default::default()
    };
    let at = |x: f32| Transform::from_translation(Vec3::X * x);
    let id = add(
        &mut bus,
        EntityDesc { audio_source: Some(source), ..EntityDesc::empty("Radio") }.at(at(3.0)),
    );
    let failing = AudioSource { sound: Sound::Clip { clip: broken }, ..source };
    add(&mut bus, EntityDesc { audio_source: Some(failing), ..EntityDesc::empty("Broken") });

    let (mut audio, mut mixer) = Audio::offline(RATE);
    let camera = Transform::IDENTITY;
    let step = 1.0 / 60.0;
    let mut run = |audio: &mut Audio, bus: &CommandBus, seconds: f32| {
        let mut out = [Vec::new(), Vec::new()];
        for _ in 0..(seconds / step).round() as u32 {
            audio.update(bus, camera, step);
            for (all, new) in out.iter_mut().zip(mix(&mut mixer, step)) {
                all.extend(new);
            }
        }
        out.map(|side| power(&side[side.len() / 2..]))
    };
    bus.begin_play();
    audio.start(&bus);
    let [left, right] = run(&mut audio, &bus, 0.6);
    assert!(right > left * 2.0 && right > 0.01, "{left} {right}");
    let problems: Vec<_> = audio.take_problems().collect();
    assert!(problems.len() == 1 && problems[0].starts_with("Broken: "), "{problems:?}");

    // A listener takes over from the camera. From its place, the radio is on the left.
    let ears =
        EntityDesc { audio_listener: Some(AudioListener::default()), ..EntityDesc::empty("Ears") };
    let ears = add(&mut bus, ears.at(at(6.0)));
    run(&mut audio, &bus, 0.3);
    let [left, right] = run(&mut audio, &bus, 0.6);
    assert!(left > right * 2.0, "{left} {right}");

    // Coming closer raises the pitch and the loudness.
    bus.simulate(|s| s.place(id, Vec3::X * 5.0, Quat::IDENTITY)).unwrap();
    run(&mut audio, &bus, 0.3);
    let [closer, _] = run(&mut audio, &bus, 0.6);
    assert!(closer > left * 1.5, "{closer} {left}");

    // Sources can be stopped, started and removed while playing, and single sounds added.
    audio.stop_source(id);
    assert_eq!(run(&mut audio, &bus, 0.4), [0.0; 2]);
    audio.play_source(id);
    assert!(run(&mut audio, &bus, 0.4)[0] > 0.0);
    bus.dispatch(CommandSource::Editor, EngineCommand::Delete { id }).unwrap();
    assert_eq!(run(&mut audio, &bus, 0.4), [0.0; 2]);
    assert!(audio.play_clip(bus.scene(), clip, Vec3::X * 7.0, 1.0));
    assert!(audio.play_synth(bus.scene(), SynthPreset::Impact, Vec3::X * 7.0));
    assert_eq!(audio.count(), 2);
    let [left, right] = run(&mut audio, &bus, 0.4);
    assert!(right > left, "{left} {right}");
    run(&mut audio, &bus, 1.0);
    assert_eq!(audio.count(), 0);

    audio.stop();
    bus.end_play().unwrap();
    assert!(!bus.scene().contains(ears));
}

/// Prints how long mixing takes: `cargo test --release -p aether_audio -- --ignored --nocapture`
#[test]
#[ignore = "only prints"]
fn speed() {
    let (mut engine, mut mixer) = AudioEngine::new(RATE);
    let place = Place { reverb: 0.3, ..from(Vec3::ONE) };
    for i in 0..MAX_VOICES {
        let sound = if i % 2 == 0 {
            Playable::Clip(sine(200.0 + i as f32, 5.0))
        } else {
            Playable::Patch(SynthPreset::Engine.patch())
        };
        engine.play(sound, true, place).unwrap();
    }
    let start = std::time::Instant::now();
    mix(&mut mixer, 10.0);
    let share = start.elapsed().as_secs_f32() / 10.0;
    println!("64 sounds take {:.1}% of one core", share * 100.0);
}
