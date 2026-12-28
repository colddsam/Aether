//! Decodes sound files.

use std::io::Cursor;

/// A decoded sound with one or two channels.
#[derive(Debug, PartialEq)]
pub struct Clip {
    pub sample_rate: u32,
    pub channels: usize,
    /// The channels' samples take turns.
    samples: Box<[f32]>,
}

/// Ten minutes in stereo, which take about 460 MB.
const MOST_SAMPLES: usize = 48_000 * 2 * 600;

impl Clip {
    /// Keeps the first two channels.
    pub fn new(sample_rate: u32, channels: usize, samples: Vec<f32>) -> Result<Self, String> {
        if !(1_000..=768_000).contains(&sample_rate) || channels == 0 {
            return Err(format!("{channels} channels at {sample_rate} Hz cannot be played"));
        }
        let samples: Vec<f32> = match channels {
            1 | 2 => samples,
            _ => samples.chunks_exact(channels).flat_map(|frame| [frame[0], frame[1]]).collect(),
        };
        let channels = channels.min(2);
        if samples.len() < channels {
            return Err("the file has no sound".to_owned());
        }
        // Files may hold anything, and one bad number would silence the reverb for good.
        let clean = |v: f32| if v.is_finite() { v.clamp(-8.0, 8.0) } else { 0.0 };
        Ok(Self { sample_rate, channels, samples: samples.into_iter().map(clean).collect() })
    }

    /// Decodes a `.wav` or Ogg Vorbis file.
    pub fn from_file(data: &[u8]) -> Result<Self, String> {
        if data.starts_with(b"OggS") { from_ogg(data) } else { from_wav(data) }
    }

    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }
    pub fn seconds(&self) -> f32 {
        self.frames() as f32 / self.sample_rate as f32
    }

    fn at(&self, frame: isize, looped: bool) -> [f32; 2] {
        let frames = self.frames() as isize;
        let frame = if looped { frame.rem_euclid(frames) } else { frame };
        if !(0..frames).contains(&frame) {
            return [0.0; 2];
        }
        let start = frame as usize * self.channels;
        [self.samples[start], self.samples[start + self.channels - 1]]
    }

    /// The left and right sample between two frames, on a smooth curve through four of them.
    pub(crate) fn sample(&self, position: f64, looped: bool) -> [f32; 2] {
        let first = position.floor();
        let t = (position - first) as f32;
        let [a, b, c, d] = [-1, 0, 1, 2].map(|k| self.at(first as isize + k, looped));
        [0, 1].map(|side| {
            let (a, b, c, d) = (a[side], b[side], c[side], d[side]);
            let slope = 0.5 * (c - a);
            let bend = a - 2.5 * b + 2.0 * c - 0.5 * d;
            let twist = 0.5 * (d - a) + 1.5 * (b - c);
            ((twist * t + bend) * t + slope) * t + b
        })
    }
}

fn from_wav(data: &[u8]) -> Result<Clip, String> {
    let error = |e: hound::Error| format!("the .wav file cannot be read: {e}");
    let reader = hound::WavReader::new(Cursor::new(data)).map_err(error)?;
    let spec = reader.spec();
    if reader.len() as usize > MOST_SAMPLES {
        return Err("the sound is longer than 10 minutes".to_owned());
    }
    let samples: Result<Vec<f32>, _> = match spec.sample_format {
        hound::SampleFormat::Float => reader.into_samples::<f32>().collect(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample.max(1) - 1)) as f32;
            reader.into_samples::<i32>().map(|s| s.map(|s| s as f32 * scale)).collect()
        }
    };
    Clip::new(spec.sample_rate, usize::from(spec.channels), samples.map_err(error)?)
}

fn from_ogg(data: &[u8]) -> Result<Clip, String> {
    let error = |e| format!("the .ogg file cannot be read, only Vorbis works: {e}");
    let mut reader = lewton::inside_ogg::OggStreamReader::new(Cursor::new(data)).map_err(error)?;
    let (rate, channels) =
        (reader.ident_hdr.audio_sample_rate, usize::from(reader.ident_hdr.audio_channels));
    let mut samples = Vec::new();
    while let Some(packet) = reader
        .read_dec_packet_generic::<lewton::samples::InterleavedSamples<f32>>()
        .map_err(error)?
    {
        samples.extend_from_slice(&packet.samples);
        if samples.len() > MOST_SAMPLES {
            return Err("the sound is longer than 10 minutes".to_owned());
        }
    }
    Clip::new(rate, channels, samples)
}
