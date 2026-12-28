//! Brings small results of the GPU back without waiting for them.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

const IDLE: u8 = 0;
/// The copy is part of a command buffer that was recorded in the last frame.
const COPIED: u8 = 1;
const MAPPING: u8 = 2;
const READY: u8 = 3;

/// One buffer that is filled, read and filled again, so results arrive every few frames.
pub struct Readback {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
}

impl Readback {
    pub fn new(device: &wgpu::Device, label: &str, size: u64) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self { buffer, state: Arc::new(AtomicU8::new(IDLE)) }
    }

    /// Call once per frame, before recording it. Passes on a result that has arrived.
    pub fn collect(&self, read: impl FnOnce(&[u8])) {
        match self.state.load(Ordering::Acquire) {
            COPIED => {
                self.state.store(MAPPING, Ordering::Release);
                let state = self.state.clone();
                self.buffer.map_async(wgpu::MapMode::Read, .., move |result| {
                    state.store(if result.is_ok() { READY } else { IDLE }, Ordering::Release);
                });
            }
            READY => {
                if let Ok(mapped) = self.buffer.get_mapped_range(..) {
                    read(&mapped);
                }
                self.buffer.unmap();
                self.state.store(IDLE, Ordering::Release);
            }
            _ => {}
        }
    }

    /// Copies the start of `from`, unless an earlier result is still on its way. Returns
    /// whether it did.
    pub fn copy(&self, encoder: &mut wgpu::CommandEncoder, from: &wgpu::Buffer) -> bool {
        let idle = self.state.load(Ordering::Acquire) == IDLE;
        if idle {
            encoder.copy_buffer_to_buffer(from, 0, &self.buffer, 0, self.buffer.size());
            self.state.store(COPIED, Ordering::Release);
        }
        idle
    }
}
