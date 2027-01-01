//! Sound output: the system's default device, or Web Audio in a browser.

use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

/// Plays sound until it is dropped.
pub struct AudioOutput {
    #[cfg(not(target_arch = "wasm32"))]
    _stream: cpal::Stream,
    #[cfg(target_arch = "wasm32")]
    _stream: std::rc::Rc<cpal::Stream>,
    pub sample_rate: u32,
    error: Arc<Mutex<Option<String>>>,
}

impl AudioOutput {
    /// Opens the default device. `make` gets the sample rate and returns what fills the buffers:
    /// it is called with samples whose channels take turns, and with the number of channels. On
    /// desktop that happens on a thread that must never wait.
    ///
    /// Browsers stay silent until the user has clicked on the page or pressed a key.
    pub fn open<F>(make: impl FnOnce(u32) -> F) -> Result<Self, String>
    where
        F: FnMut(&mut [f32], usize) + Send + 'static,
    {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| "there is no audio device".to_owned())?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let format = config.sample_format();
        let config = config.config();
        let fill = make(config.sample_rate);
        let error = Arc::new(Mutex::new(None));
        let build = match format {
            SampleFormat::F32 => build::<f32, F>,
            SampleFormat::F64 => build::<f64, F>,
            SampleFormat::I16 => build::<i16, F>,
            SampleFormat::I24 => build::<cpal::I24, F>,
            SampleFormat::I32 => build::<i32, F>,
            SampleFormat::U8 => build::<u8, F>,
            SampleFormat::U16 => build::<u16, F>,
            other => return Err(format!("the audio device wants {other} samples")),
        };
        let stream = build(&device, config, fill, error.clone()).map_err(|e| e.to_string())?;
        #[cfg(not(target_arch = "wasm32"))]
        stream.play().map_err(|e| e.to_string())?;
        #[cfg(target_arch = "wasm32")]
        let stream = play_when_allowed(stream, error.clone())?;
        Ok(Self { _stream: stream, sample_rate: config.sample_rate, error })
    }

    /// Why the output stopped, for example because its device was unplugged.
    pub fn error(&self) -> Option<String> {
        self.error.lock().ok()?.clone()
    }
}

/// Starts a stream as soon as the browser allows sound. cpal would ask for that as well, but it
/// forgets the answer: if nobody ever clicks, the browser says no when the stream closes, and an
/// answer that nobody hears is an error of the page.
#[cfg(target_arch = "wasm32")]
fn play_when_allowed(
    stream: cpal::Stream,
    error: Arc<Mutex<Option<String>>>,
) -> Result<std::rc::Rc<cpal::Stream>, String> {
    let cpal::platform::StreamInner::WebAudio(inner) = stream.as_inner();
    let allowed = inner.audio_context().resume();
    let allowed = allowed.map_err(|_| "the browser refuses to play sound".to_owned())?;
    let stream = std::rc::Rc::new(stream);
    let waiting = std::rc::Rc::downgrade(&stream);
    wasm_bindgen_futures::spawn_local(async move {
        let is_allowed = wasm_bindgen_futures::JsFuture::from(allowed).await.is_ok();
        // Gone if the sound was closed in the meantime.
        let Some(stream) = waiting.upgrade().filter(|_| is_allowed) else { return };
        if let Err(e) = stream.play()
            && let Ok(mut error) = error.lock()
        {
            *error = Some(e.to_string());
        }
    });
    Ok(stream)
}

fn build<T, F>(
    device: &cpal::Device,
    config: StreamConfig,
    mut fill: F,
    error: Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
    F: FnMut(&mut [f32], usize) + Send + 'static,
{
    use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
    let channels = usize::from(config.channels.max(1));
    // Whole frames of any usual channel count fit, and nothing is allocated later.
    let mut mixed = [0.0f32; 1024];
    let most = mixed.len() / channels * channels;
    device.build_output_stream(
        config,
        move |out: &mut [T], _| {
            for part in out.chunks_mut(most) {
                let mixed = &mut mixed[..part.len()];
                fill(mixed, channels);
                for (out, &sample) in part.iter_mut().zip(&*mixed) {
                    *out = T::from_sample(sample);
                }
            }
        },
        // Only called when something goes wrong.
        move |e| {
            if !matches!(e.kind(), DeviceChanged | RealtimeDenied | Xrun)
                && let Ok(mut error) = error.lock()
            {
                *error = Some(e.to_string());
            }
        },
        None,
    )
}
