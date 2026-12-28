//! Measures how long the graphics device takes for each pass, where it can tell.

use crate::readback::Readback;

/// One more than the most passes in a frame.
const MARKS: u32 = 64;
const SIZE: u64 = MARKS as u64 * wgpu::QUERY_SIZE as u64;
/// Share of a new measurement in the displayed average.
const WEIGHT: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PassTime {
    pub name: &'static str,
    /// Averaged over some frames.
    pub milliseconds: f32,
}

pub struct Profiler {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    readback: Readback,
    /// Milliseconds per tick.
    period: f32,
    /// Passes of the frame that is being recorded, and of the one that is read back.
    recorded: Vec<&'static str>,
    copied: Vec<&'static str>,
    latest: Vec<PassTime>,
    times: Vec<PassTime>,
}

impl Profiler {
    pub const FEATURES: wgpu::Features =
        wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);

    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(Self::FEATURES) {
            return None;
        }
        Some(Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("pass times"),
                ty: wgpu::QueryType::Timestamp,
                count: MARKS,
            }),
            resolved: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("pass times"),
                size: SIZE,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            readback: Readback::new(device, "pass times", SIZE),
            period: queue.get_timestamp_period() * 1e-6,
            recorded: Vec::new(),
            copied: Vec::new(),
            latest: Vec::new(),
            times: Vec::new(),
        })
    }

    /// In the order of the frame.
    pub fn times(&self) -> &[PassTime] {
        &self.times
    }

    pub fn begin(&mut self) {
        self.recorded.clear();
        let Self { readback, copied, latest, times, period, .. } = self;
        readback.collect(|bytes| {
            let mut ticks = bytes.as_chunks::<8>().0.iter().map(|b| u64::from_le_bytes(*b));
            let mut last = ticks.next().unwrap_or_default();
            latest.clear();
            for (&name, now) in copied.iter().zip(ticks) {
                let milliseconds = now.saturating_sub(last) as f32 * *period;
                last = now;
                match latest.iter_mut().find(|t| t.name == name) {
                    Some(time) => time.milliseconds += milliseconds,
                    None => latest.push(PassTime { name, milliseconds }),
                }
            }
            smooth(times, latest);
        });
    }

    /// Call before each pass. Passes with the same name are added up.
    pub fn mark(&mut self, encoder: &mut wgpu::CommandEncoder, name: &'static str) {
        let index = self.recorded.len() as u32;
        if index < MARKS - 1 {
            encoder.write_timestamp(&self.queries, index);
            self.recorded.push(name);
        }
    }

    pub fn finish(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let last = self.recorded.len() as u32;
        encoder.write_timestamp(&self.queries, last);
        encoder.resolve_query_set(&self.queries, 0..last + 1, &self.resolved, 0);
        if self.readback.copy(encoder, &self.resolved) {
            std::mem::swap(&mut self.copied, &mut self.recorded);
        }
    }
}

/// Moves the averages towards the latest times, or starts over if the passes have changed.
fn smooth(times: &mut Vec<PassTime>, latest: &[PassTime]) {
    let same = times.len() == latest.len()
        && times.iter().zip(latest).all(|(old, new)| old.name == new.name);
    if !same {
        times.clear();
        times.extend_from_slice(latest);
        return;
    }
    for (old, new) in times.iter_mut().zip(latest) {
        old.milliseconds += (new.milliseconds - old.milliseconds) * WEIGHT;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_start_over_when_the_passes_change() {
        let time = |name, milliseconds| PassTime { name, milliseconds };
        let mut times = Vec::new();
        smooth(&mut times, &[time("a", 1.0), time("b", 2.0)]);
        smooth(&mut times, &[time("a", 2.0), time("b", 2.0)]);
        assert!((times[0].milliseconds - 1.1).abs() < 1e-6);
        smooth(&mut times, &[time("a", 5.0)]);
        assert_eq!(times, [time("a", 5.0)]);
    }
}
