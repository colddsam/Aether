//! Draws captures made of Gaussian splats: projects them, sorts them by distance on the GPU
//! and blends them over the scene. Mirrors `/shaders/gaussian_splat.wgsl` and
//! `/shaders/splat_sort.wgsl`.

use std::collections::HashMap;
use std::ops::Range;

use aether_core::glam::Mat4;
use aether_core::{Scene, Splat, SplatCloud};
use bytemuck::{Pod, Zeroable};
use wgpu::{BufferUsages, ShaderStages};

use crate::meshlet::Arena;
use crate::pipelines::*;
use crate::renderer::Shared;
use crate::target::{HDR_FORMAT, MOTION_FORMAT, PreviousTransforms};

/// Distance between uniforms that dynamic offsets choose from.
const STRIDE: u64 = 256;
/// Pairs per workgroup of the sort.
const BLOCK: u32 = 256;
const DIGITS: u32 = 16;
/// 4 bits each.
const ROUNDS: u32 = 4;
/// Bytes of a `Projected` and of a pair.
const PROJECTED: u64 = 32;
const PAIR: u64 = 8;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Pod, Zeroable)]
struct Shown {
    model: [[f32; 4]; 3],
    previous_model: [[f32; 4]; 3],
    /// First splat, number of splats, first place.
    range: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct Step {
    pairs: u32,
    blocks: u32,
    shift: u32,
    first: u32,
    count: u32,
    next: u32,
    _pad: [u32; 2],
}

/// The levels of sums over the digit counts: where each starts and how many it has.
fn levels(blocks: u32) -> impl Iterator<Item = (u32, u32)> {
    let mut next = Some((0, blocks * DIGITS));
    std::iter::from_fn(move || {
        let (first, count) = next?;
        next = (count > BLOCK).then(|| (first + count, count.div_ceil(BLOCK)));
        Some((first, count))
    })
}

struct Loaded {
    /// Keeps the memory, so its address identifies the capture.
    cloud: SplatCloud,
    range: Range<u64>,
    used: bool,
}

/// What the current order was made for.
#[derive(Default, PartialEq)]
struct Situation {
    matrices: [Mat4; 2],
    size: [u32; 2],
    shown: Vec<Shown>,
}

/// Everything whose size depends on the number of splats.
struct Lists {
    capacity: u32,
    bytes: u64,
    prepare: wgpu::BindGroup,
    /// From the first list of pairs to the second, and back.
    sort: [wgpu::BindGroup; 2],
    draw: wgpu::BindGroup,
}

pub struct SplatPasses {
    prepare_layout: wgpu::BindGroupLayout,
    sort_layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    prepare: wgpu::ComputePipeline,
    count_digits: wgpu::ComputePipeline,
    add_up: wgpu::ComputePipeline,
    sum_before: wgpu::ComputePipeline,
    move_pairs: wgpu::ComputePipeline,
    /// With motion vectors, and with four samples.
    draw: [wgpu::RenderPipeline; 2],
    splats: Arena,
    loaded: HashMap<usize, Loaded>,
    shown_buffer: wgpu::Buffer,
    step_buffer: wgpu::Buffer,
    draw_buffer: wgpu::Buffer,
    lists: Option<Lists>,
    now: Situation,
    sorted: Situation,
    total: u32,
    /// Splats that the device has no room for.
    pub left_out: u32,
    most: u32,
    stale: bool,
}

fn buffer(device: &wgpu::Device, label: &str, size: u64, usage: BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    })
}

const UNIFORMS: BufferUsages = BufferUsages::UNIFORM.union(BufferUsages::COPY_DST);

impl SplatPasses {
    pub fn new(device: &wgpu::Device, shared: &Shared) -> Self {
        use entry::*;
        let compute = ShaderStages::COMPUTE;
        let layout = |label, stages, types: &[_]| bind_group_layout(device, label, stages, types);
        let prepare_layout = layout(
            "prepare splats",
            compute,
            &[UNIFORM_AT_OFFSET, READ, READ_WRITE, READ_WRITE, READ_WRITE],
        );
        let sort_layout =
            layout("sort splats", compute, &[UNIFORM_AT_OFFSET, READ, READ_WRITE, READ_WRITE]);
        let draw_layout = layout("splats", ShaderStages::VERTEX, &[READ, READ]);
        let frame = Some(&shared.frame_layout);
        let shader = shader!(device, "gaussian_splat");
        let sort_shader = shader!(device, "splat_sort");
        let sort_pipelines = pipeline_layout(device, "sort splats", &[Some(&sort_layout)]);
        let sort = |entry| compute_pipeline(device, &sort_shader, &sort_pipelines, entry);
        let draw_pipelines = pipeline_layout(device, "splats", &[frame, Some(&draw_layout)]);
        let draw = |fragment, formats: &[_], samples| {
            PipelineSpec {
                label: "splats",
                fragment: Some(fragment),
                depth: DepthRule::test(wgpu::CompareFunction::GreaterEqual),
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                samples,
                ..PipelineSpec::fullscreen(&shader, &draw_pipelines, formats)
            }
            .build(device)
        };
        let limits = device.limits();
        let room = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) / PROJECTED;
        let groups = u64::from(limits.max_compute_workgroups_per_dimension) * u64::from(BLOCK);
        Self {
            prepare: compute_pipeline(
                device,
                &shader,
                &pipeline_layout(device, "prepare splats", &[frame, Some(&prepare_layout)]),
                "prepare",
            ),
            count_digits: sort("count_digits"),
            add_up: sort("add_up"),
            sum_before: sort("sum_before"),
            move_pairs: sort("move_pairs"),
            draw: [
                draw("moving", &[HDR_FORMAT, MOTION_FORMAT], 1),
                draw("fragment", &[HDR_FORMAT], SceneTargets::Msaa.samples()),
            ],
            splats: Arena::new(device, "splats", size_of::<Splat>(), 1 << 10),
            loaded: HashMap::new(),
            shown_buffer: buffer(device, "shown captures", STRIDE * 8, UNIFORMS),
            step_buffer: buffer(device, "sort steps", STRIDE * 8, UNIFORMS),
            draw_buffer: buffer(
                device,
                "splat draw",
                16,
                BufferUsages::STORAGE | BufferUsages::INDIRECT | BufferUsages::COPY_DST,
            ),
            lists: None,
            now: Situation::default(),
            sorted: Situation::default(),
            total: 0,
            left_out: 0,
            most: u32::try_from(room.min(groups)).unwrap_or(u32::MAX),
            stale: false,
            prepare_layout,
            sort_layout,
            draw_layout,
        }
    }

    /// Splats in all visible captures.
    pub fn total(&self) -> u32 {
        self.total
    }

    pub fn bytes(&self) -> u64 {
        self.splats.buffer.size() + self.lists.as_ref().map_or(0, |l| l.bytes)
    }

    /// Uploads new captures and finds out whether the order is still right. The matrices are
    /// those of this and the previous frame, without the sub-pixel offset.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        previous: &mut PreviousTransforms,
        matrices: [Mat4; 2],
        size: [u32; 2],
    ) {
        previous.begin();
        (self.now.matrices, self.now.size) = (matrices, size);
        self.now.shown.clear();
        (self.total, self.left_out) = (0, 0);
        self.loaded.values_mut().for_each(|l| l.used = false);
        let arena_size = self.splats.buffer.size();
        scene.for_each_splats(|id, cloud, world| {
            let count = cloud.splats().len() as u32;
            let fits = count <= self.most - self.total;
            let address = cloud.address();
            if fits
                && !self.loaded.contains_key(&address)
                && let Some(range) = self.splats.store(device, queue, cloud.splats())
            {
                let loaded = Loaded { cloud: cloud.clone(), range, used: true };
                self.loaded.insert(address, loaded);
            }
            let Some(loaded) = self.loaded.get_mut(&address).filter(|_| fits) else {
                self.left_out = self.left_out.saturating_add(count);
                return;
            };
            loaded.used = true;
            let model = crate::extract::rows(&world);
            self.now.shown.push(Shown {
                model,
                previous_model: previous.replace(id, (model, 0)).0,
                range: [loaded.range.start as u32, count, self.total, 0],
            });
            self.total += count;
        });
        let splats = &mut self.splats;
        self.loaded.retain(|_, loaded| {
            debug_assert_eq!(
                loaded.range.end - loaded.range.start,
                loaded.cloud.splats().len() as u64
            );
            if !loaded.used {
                splats.release(loaded.range.clone());
            }
            loaded.used
        });
        if self.total == 0 {
            // Large lists are not kept for later.
            self.lists = None;
            self.stale = false;
            return;
        }

        let shown_size = self.now.shown.len() as u64 * STRIDE;
        let mut moved = arena_size != self.splats.buffer.size();
        if self.shown_buffer.size() < shown_size {
            let size = shown_size.next_power_of_two();
            self.shown_buffer = buffer(device, "shown captures", size, UNIFORMS);
            moved = true;
        }
        if moved || self.lists.as_ref().is_none_or(|l| l.capacity < self.total) {
            self.lists = Some(self.lists(device));
            // The old order is gone.
            self.sorted.shown.clear();
        }
        self.stale = self.now != self.sorted;
        if !self.stale {
            return;
        }
        for (i, shown) in (0..).zip(&self.now.shown) {
            queue.write_buffer(&self.shown_buffer, i * STRIDE, bytemuck::bytes_of(shown));
        }
        let blocks = self.total.div_ceil(BLOCK);
        let step = Step { pairs: self.total, blocks, ..Step::default() };
        let mut slot = 0;
        let mut write = |step: Step| {
            queue.write_buffer(&self.step_buffer, slot, bytemuck::bytes_of(&step));
            slot += STRIDE;
        };
        (0..ROUNDS).for_each(|round| write(Step { shift: round * 4, ..step }));
        for (first, count) in levels(blocks) {
            let next = if count > BLOCK { first + count } else { 0 };
            write(Step { first, count, next, ..step });
        }
        queue.write_buffer(&self.draw_buffer, 0, bytemuck::cast_slice(&[6u32, 0, 0, 0]));
        std::mem::swap(&mut self.now, &mut self.sorted);
    }

    fn lists(&self, device: &wgpu::Device) -> Lists {
        // Some room for captures that are added later, but not twice the memory.
        let capacity = self.total.next_multiple_of(1 << 16).min(self.most.max(self.total));
        let storage =
            |label, size: u64| buffer(device, label, size.max(256), BufferUsages::STORAGE);
        let projected = storage("projected splats", u64::from(capacity) * PROJECTED);
        let pairs = ["splat order", "splat order"].map(|l| storage(l, u64::from(capacity) * PAIR));
        let sums: u32 = levels(capacity.div_ceil(BLOCK)).map(|(_, count)| count).sum();
        let counts = storage("digit counts", u64::from(sums) * 4);
        let at_offset = |buffer, size| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size: wgpu::BufferSize::new(size as u64),
            })
        };
        let sort = |from: &wgpu::Buffer, to: &wgpu::Buffer| {
            bind_group(
                device,
                "sort splats",
                &self.sort_layout,
                &[
                    at_offset(&self.step_buffer, size_of::<Step>()),
                    from.as_entire_binding(),
                    to.as_entire_binding(),
                    counts.as_entire_binding(),
                ],
            )
        };
        let [first, second] = &pairs;
        Lists {
            capacity,
            bytes: projected.size() + first.size() + second.size() + counts.size(),
            prepare: bind_group(
                device,
                "prepare splats",
                &self.prepare_layout,
                &[
                    at_offset(&self.shown_buffer, size_of::<Shown>()),
                    self.splats.buffer.as_entire_binding(),
                    projected.as_entire_binding(),
                    first.as_entire_binding(),
                    self.draw_buffer.as_entire_binding(),
                ],
            ),
            sort: [sort(first, second), sort(second, first)],
            draw: bind_group(
                device,
                "splats",
                &self.draw_layout,
                &[projected.as_entire_binding(), first.as_entire_binding()],
            ),
        }
    }

    /// Projects and sorts, unless nothing has changed since the last time.
    pub fn sort(&self, encoder: &mut wgpu::CommandEncoder, frame: &wgpu::BindGroup) {
        let Some(lists) = self.lists.as_ref().filter(|_| self.stale) else { return };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("sort splats"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.prepare);
        pass.set_bind_group(0, frame, &[]);
        for (i, shown) in (0..).zip(&self.sorted.shown) {
            pass.set_bind_group(1, &lists.prepare, &[i * STRIDE as u32]);
            pass.dispatch_workgroups(shown.range[1].div_ceil(BLOCK), 1, 1);
        }
        let blocks = self.total.div_ceil(BLOCK);
        let depth = levels(blocks).count() as u32;
        for round in 0..ROUNDS {
            let bindings = &lists.sort[round as usize % 2];
            let mut run = |pipeline, slot: u32, groups| {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, bindings, &[slot * STRIDE as u32]);
                pass.dispatch_workgroups(groups, 1, 1);
            };
            run(&self.count_digits, round, blocks);
            for (level, (_, count)) in (0..depth - 1).zip(levels(blocks)) {
                run(&self.add_up, ROUNDS + level, count.div_ceil(BLOCK));
            }
            for level in (0..depth).rev() {
                let count = levels(blocks).nth(level as usize).map_or(0, |(_, count)| count);
                run(&self.sum_before, ROUNDS + level, count.div_ceil(BLOCK));
            }
            run(&self.move_pairs, round, blocks);
        }
    }

    /// Draws over the scene. Returns the number of draw calls.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &wgpu::BindGroup,
        targets: SceneTargets,
    ) -> u32 {
        let Some(lists) = &self.lists else { return 0 };
        pass.set_pipeline(&self.draw[usize::from(targets == SceneTargets::Msaa)]);
        pass.set_bind_group(0, frame, &[]);
        pass.set_bind_group(1, &lists.draw, &[]);
        pass.draw_indirect(&self.draw_buffer, 0);
        1
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn sums_have_as_many_levels_as_needed() {
        assert_eq!(levels(1).collect::<Vec<_>>(), [(0, 16)]);
        assert_eq!(levels(16).collect::<Vec<_>>(), [(0, 256)]);
        assert_eq!(levels(17).collect::<Vec<_>>(), [(0, 272), (272, 2)]);
        let all: Vec<_> = levels(65_535).collect();
        assert_eq!(all, [(0, 1_048_560), (1_048_560, 4096), (1_052_656, 16)]);
    }
}
