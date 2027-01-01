//! Reads the motion vectors of meshes that bones bend, and compares them with where the
//! surface really went.

#[path = "../../aether_animation/tests/common/mod.rs"]
mod model;

use aether_animation::Animations;
use aether_core::glam::{Vec2, Vec3};
use aether_core::*;

use crate::pipelines::*;
use crate::*;

const SIZE: [u32; 2] = [320, 256];

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    /// Last, so that it is given back after everything else is gone.
    _alone: std::sync::MutexGuard<'static, ()>,
}

fn gpu() -> Gpu {
    let _alone = one_device_at_a_time();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let options = wgpu::RequestAdapterOptions::default();
    let adapter = pollster::block_on(instance.request_adapter(&options)).unwrap();
    let (device, queue) =
        pollster::block_on(adapter.request_device(&device_descriptor(&adapter))).unwrap();
    let renderer = Renderer::new(&device, &queue).unwrap();
    Gpu { device, queue, renderer, _alone }
}

impl Gpu {
    fn render(&mut self, scene: &Scene, camera: CameraView, target: &mut ViewTarget) -> FrameStats {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let input = FrameInput::game(scene, camera);
        let stats = self.renderer.render(&self.device, &self.queue, &mut encoder, target, &input);
        self.queue.submit([encoder.finish()]);
        stats
    }

    /// The motion of every pixel, in pixels.
    fn motion(&self, target: &ViewTarget) -> Vec<Vec2> {
        let device = &self.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var motion: texture_2d<f32>;
                @vertex fn vertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                    return vec4<f32>(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
                }
                @fragment fn fragment(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
                    return textureLoad(motion, vec2<i32>(p.xy), 0);
                }"
                .into(),
            ),
        });
        let layout =
            bind_group_layout(device, "copy", wgpu::ShaderStages::FRAGMENT, &[entry::EXACT]);
        let format = wgpu::TextureFormat::Rg32Float;
        let pipeline = PipelineSpec::fullscreen(
            &shader,
            &pipeline_layout(device, "copy", &[Some(&layout)]),
            &[format],
        )
        .build(device);
        let view = target.attachments.motion.as_ref().unwrap();
        let source = [wgpu::BindingResource::TextureView(view)];
        let bindings = bind_group(device, "copy", &layout, &source);
        let extent = wgpu::Extent3d { width: SIZE[0], height: SIZE[1], depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        // Rows of 320 pixels need no padding.
        let row = SIZE[0] * 8;
        assert_eq!(row % 256, 0);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * SIZE[1]),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let output = texture.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &output,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            extent,
        );
        self.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
        let values: Vec<[f32; 2]> = bytemuck::pod_collect_to_vec(&bytes);
        let size = Vec2::new(SIZE[0] as f32, SIZE[1] as f32);
        values.into_iter().map(|v| Vec2::from(v) * size).collect()
    }
}

/// The arm of the animation tests, with enough triangles for several meshlets.
fn arm() -> (CommandBus, EntityId, EntityId) {
    let mut bus = CommandBus::default();
    let root = model::import(&mut bus, &model::arm());
    let id = model::named(&bus, "Body");
    let op = dcc::DccOp::Subdivide { levels: 4 };
    bus.dispatch(CommandSource::Editor, EngineCommand::Dcc(DccCommand { id, op })).unwrap();
    // Nothing else is to be seen.
    for name in ["Sword", "Rock"] {
        let id = model::named(&bus, name);
        let hide = EngineCommand::SetVisible { id, visible: false };
        bus.dispatch(CommandSource::Editor, hide).unwrap();
    }
    (bus, root, id)
}

/// Middles of the triangles that are shown.
fn middles(bus: &CommandBus, id: EntityId) -> Vec<Vec3> {
    let world = bus.scene().world_transform(id).unwrap();
    let mesh = bus.scene().triangles(id).unwrap();
    mesh.triangles().map(|t| world.transform_point3((t[0] + t[1] + t[2]) / 3.0)).collect()
}

#[test]
fn motion_vectors_follow_the_bones() {
    let (mut bus, root, id) = arm();
    let mut gpu = gpu();
    let camera = CameraView::looking_at(Vec3::new(0.3, 1.2, 4.0), Vec3::Y, 0.9, 0.1);
    let view_proj = camera.view_proj(SIZE[0] as f32 / SIZE[1] as f32);
    let size = Vec2::new(SIZE[0] as f32, SIZE[1] as f32);
    let pixel = |p: Vec3| {
        let p = view_proj.project_point3(p).truncate();
        (p * Vec2::new(0.5, -0.5) + 0.5) * size
    };
    for tier in RenderTier::ALL {
        let settings = ViewSettings { tier, taa: true, msaa: Msaa::Off, ..ViewSettings::default() };
        let mut target = gpu.renderer.create_target(&gpu.device, SIZE, settings);
        // A second view, which misses frames.
        let mut slow = gpu.renderer.create_target(&gpu.device, SIZE, settings);
        assert_eq!(target.settings().tier, tier);
        let mut animations = Animations::default();
        animations.preview(&mut bus, root, 0.3).unwrap();
        gpu.render(bus.scene(), camera, &mut target);
        let begin = std::time::Instant::now();
        while gpu.renderer.is_preparing() {
            gpu.render(bus.scene(), camera, &mut target);
            assert!(begin.elapsed().as_secs() < 30);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        gpu.render(bus.scene(), camera, &mut slow);
        let mut before = middles(&bus, id);
        // Every frame moves on, so both places for vertices are used in turn.
        for seconds in [0.36, 0.42, 0.5] {
            animations.preview(&mut bus, root, seconds).unwrap();
            gpu.render(bus.scene(), camera, &mut target);
            let motion = gpu.motion(&target);
            let now = middles(&bus, id);
            let (mut right, mut all, mut most) = (0, 0, 0.0f32);
            for (old, new) in before.iter().zip(&now) {
                let at = pixel(*new);
                let expected = at - pixel(*old);
                let found = motion[at.y as usize * SIZE[0] as usize + at.x as usize];
                most = most.max(expected.length());
                all += 1;
                right += u32::from(found.distance(expected) < 0.35);
            }
            // The rest is on the far side.
            assert!(right * 5 > all * 3, "{tier:?}: {right} of {all} at {seconds}");
            assert!(most > 4.0, "{most}");
            // The foot of the arm hangs on another bone and hardly moves.
            let still = pixel(Vec3::new(0.0, 0.03, 0.25));
            let found = motion[still.y as usize * SIZE[0] as usize + still.x as usize];
            assert!(found.length() < 0.15, "{tier:?}: {found}");
            before = now;
        }
        // A frame in which nothing moves.
        gpu.render(bus.scene(), camera, &mut target);
        assert!(gpu.motion(&target).iter().all(|m| m.length() < 0.02), "{tier:?}");
        // What this view showed last is forgotten, so nothing seems to move.
        gpu.render(bus.scene(), camera, &mut slow);
        assert!(gpu.motion(&slow).iter().all(|m| m.length() < 0.02), "{tier:?}");
        // Back at rest there are no traces.
        animations.end_preview(&mut bus).unwrap();
        gpu.render(bus.scene(), camera, &mut target);
        gpu.render(bus.scene(), camera, &mut target);
        assert!(gpu.motion(&target).iter().all(|m| m.length() < 0.02), "{tier:?}");
    }
}
