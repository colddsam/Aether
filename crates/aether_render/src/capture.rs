//! Offscreen rendering to CPU memory (desktop only: it blocks on the GPU).

use std::sync::mpsc::channel;
use std::time::Duration;

use thiserror::Error;

use crate::renderer::{FrameInput, Renderer};
use crate::target::Msaa;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("the GPU did not finish the capture: {0}")]
    Poll(#[from] wgpu::PollError),
    #[error("could not read the captured image back from the GPU")]
    Map,
}

/// Tightly packed 8-bit sRGB RGBA pixels, top row first.
#[derive(Clone, Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }
}

/// Renders one frame at the given size and waits for the pixels.
pub fn capture(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: [u32; 2],
    msaa: Msaa,
    input: &FrameInput<'_>,
) -> Result<Image, CaptureError> {
    let target = renderer.create_target(device, size, msaa);
    let [width, height] = target.size();
    let row = width * 4;
    let padded_row = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("capture"),
        size: u64::from(padded_row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("capture") });
    renderer.render(device, queue, &mut encoder, &target, input);
    encoder.copy_texture_to_buffer(
        target.output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row),
                rows_per_image: None,
            },
        },
        target.output.size(),
    );
    let submission = queue.submit([encoder.finish()]);

    let (sender, receiver) = channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        let _ = sender.send(result);
    });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(10)),
    })?;
    receiver.try_recv().map_err(|_| CaptureError::Map)?.map_err(|_| CaptureError::Map)?;
    let mapped = buffer.get_mapped_range(..).map_err(|_| CaptureError::Map)?;
    let mut rgba = Vec::with_capacity((row * height) as usize);
    for line in mapped.chunks_exact(padded_row as usize) {
        rgba.extend_from_slice(&line[..row as usize]);
    }
    Ok(Image { width, height, rgba })
}
