//! Synthesized sounds as files, for programs that cannot make them.

use std::io::Cursor;

use aether_core::{Patch, SoundFile};

use crate::synth::Synth;

const RATE: u32 = 44_100;
/// Seconds of a looped sound, and how long its end blends into its start.
const LOOP: f32 = 2.0;
const BLEND: f32 = 0.25;

/// A `.wav` file with the whole sound. If it is looped, the file is a part of it that can be
/// repeated without a seam, after its pitch has settled. `None` if it cannot be written.
pub fn render(patch: &Patch, looped: bool) -> Option<SoundFile> {
    let rate = RATE as f32;
    let mut synth = Synth::new(*patch, looped, rate, 1);
    let count = |seconds: f32| (seconds * rate).ceil() as usize;
    let samples = if looped {
        let mut before = vec![0.0; count(patch.duration.max(patch.attack + patch.decay))];
        synth.render(&mut before, 1.0);
        // Whole waves, so that the end fits the start.
        let waves = (LOOP * patch.end_frequency).round().max(1.0);
        let (length, blend) = (count(waves / patch.end_frequency), count(BLEND));
        let mut all = vec![0.0; length + blend];
        synth.render(&mut all, 1.0);
        for i in 0..blend {
            let new = i as f32 / blend as f32;
            all[i] = all[i] * new + all[length + i] * (1.0 - new);
        }
        all.truncate(length);
        all
    } else {
        let mut all = vec![0.0; count(patch.duration + patch.release).max(1)];
        synth.render(&mut all, 1.0);
        all
    };
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut out = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut out, spec).ok()?;
    for sample in samples {
        writer.write_sample((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16).ok()?;
    }
    writer.finalize().ok()?;
    SoundFile::new(out.into_inner()).ok()
}

#[cfg(test)]
mod tests {
    use aether_core::SynthPreset;

    use super::*;
    use crate::Clip;

    fn samples(file: &SoundFile) -> Vec<f32> {
        let reader = hound::WavReader::new(Cursor::new(file.data())).unwrap();
        reader.into_samples::<i16>().map(|s| f32::from(s.unwrap()) / 32767.0).collect()
    }

    #[test]
    fn every_ready_made_sound_can_be_a_file() {
        for preset in SynthPreset::ALL {
            for looped in [false, true] {
                let file = render(&preset.patch(), looped).unwrap();
                assert!(Clip::from_file(file.data()).is_ok(), "{preset:?}");
                let loudest = samples(&file).iter().fold(0.0f32, |a, s| a.max(s.abs()));
                // Those that fade to nothing are silent once they only hold their loudness.
                let is_heard = !looped || preset.patch().sustain > 0.0;
                assert!(loudest > 0.02 || !is_heard, "{preset:?} {loudest}");
            }
        }
    }

    #[test]
    fn looped_sounds_have_no_seam() {
        let patch = Patch { frequency: 441.3, end_frequency: 441.3, ..Patch::default() };
        let samples = samples(&render(&patch, true).unwrap());
        let steps = samples.windows(2).map(|s| (s[1] - s[0]).abs());
        let largest = steps.fold(0.0, f32::max);
        let seam = (samples[0] - samples[samples.len() - 1]).abs();
        assert!(seam <= largest * 1.1, "{seam} {largest}");
    }
}
