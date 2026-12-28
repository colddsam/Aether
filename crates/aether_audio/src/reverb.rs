//! Reverb made of eight delay lines that feed each other (a feedback delay network).

const LINES: usize = 8;
/// Milliseconds, with few common multiples so echoes do not pile up.
const LENGTHS: [f32; LINES] = [29.7, 37.1, 41.1, 43.7, 53.3, 61.7, 71.9, 79.3];

pub(crate) struct Reverb {
    sample_rate: f32,
    lines: [Line; LINES],
    level: f32,
}

struct Line {
    samples: Box<[f32]>,
    next: usize,
    gain: f32,
    damping: f32,
    low: f32,
}

/// Numbers that fade to nothing get extremely slow to compute with.
fn flush(v: f32) -> f32 {
    if v.abs() < 1e-15 { 0.0 } else { v }
}

impl Reverb {
    pub fn new(sample_rate: f32) -> Self {
        let lines = LENGTHS.map(|milliseconds| {
            let length = ((milliseconds * 0.001 * sample_rate) as usize) | 1;
            let samples = vec![0.0; length].into_boxed_slice();
            Line { samples, next: 0, gain: 0.0, damping: 0.0, low: 0.0 }
        });
        Self { sample_rate, lines, level: 0.0 }
    }

    /// `seconds` until the sound has fallen by 60 dB.
    pub fn set(&mut self, seconds: f32, damping: f32) {
        let mut energy = 0.0;
        for line in &mut self.lines {
            let delay = line.samples.len() as f32 / self.sample_rate;
            line.gain = 10.0f32.powf(-3.0 * delay / seconds);
            line.damping = damping * 0.7;
            energy += line.gain * line.gain / LINES as f32;
        }
        // Long reverbs collect more sound, so they would get louder.
        self.level = (1.0 - energy).max(0.01).sqrt();
    }

    pub fn run(&mut self, input: f32) -> [f32; 2] {
        let mut out = [0.0; LINES];
        for (out, line) in out.iter_mut().zip(&mut self.lines) {
            let sample = line.samples[line.next];
            line.low = flush(sample + (line.low - sample) * line.damping);
            *out = line.low * line.gain;
        }
        // The Householder matrix mixes all lines and neither adds nor removes energy.
        let share = out.iter().sum::<f32>() * (2.0 / LINES as f32);
        let mut sides = [0.0; 2];
        for (i, (line, out)) in self.lines.iter_mut().zip(out).enumerate() {
            let sign = if i % 4 < 2 { 1.0 } else { -1.0 };
            line.samples[line.next] = out - share + input * sign;
            line.next = (line.next + 1) % line.samples.len();
            sides[i % 2] += out * sign;
        }
        sides.map(|s| s * self.level)
    }
}
