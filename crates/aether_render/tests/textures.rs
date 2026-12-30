//! Compares the unpacking of compressed textures with that of graphics devices, which is the
//! only judge that matters.

use aether_core::asset::{BlockFormat, Texture};

const SIZE: [u32; 2] = [128, 128];

/// Something for every way to store a block: slopes, edges, alpha and channels of their own.
fn pixels() -> Vec<u8> {
    let random = |i: u32| i.wrapping_mul(2_654_435_761).rotate_left(i % 31).to_be_bytes();
    let pixel = |i: u32| {
        let (x, y) = (i % SIZE[0], i / SIZE[0]);
        let [a, b, c, d] = random(i / 2);
        match (x / 32, y / 64) {
            (0, 0) => [(x * 8) as u8, (y * 4) as u8, 40, 255],
            (1, 0) => {
                let [r, g, b, _] = random((x * 3 + y * 5) / 24);
                [r, g, b, 255]
            }
            (2, 0) => [(x * 6) as u8, (y * 3) as u8, a, 255],
            (3, 0) => [a, b, c, 255],
            (0, _) => [(x * 8) as u8, 60, 200, (y * 2) as u8],
            (1, _) => [90, (x * 7) as u8, 30, if a > 90 { 255 } else { 0 }],
            (2, _) => [a, (y * 2) as u8, (x * 2) as u8, 128],
            _ => [a, b, c, d],
        }
    };
    (0..SIZE[0] * SIZE[1]).flat_map(pixel).collect()
}

/// The largest difference of any channel, or `None` if the device does not know the format.
fn difference(adapter: &wgpu::Adapter, texture: &Texture) -> Option<u8> {
    use wgpu::util::DeviceExt;
    use wgpu::*;
    let (feature, format) = match texture.format {
        BlockFormat::Bc7 => (Features::TEXTURE_COMPRESSION_BC, TextureFormat::Bc7RgbaUnorm),
        BlockFormat::Astc => (
            Features::TEXTURE_COMPRESSION_ASTC,
            TextureFormat::Astc { block: AstcBlock::B4x4, channel: AstcChannel::Unorm },
        ),
    };
    if !adapter.features().contains(feature) {
        return None;
    }
    let descriptor = DeviceDescriptor { required_features: feature, ..Default::default() };
    let (device, queue) = pollster::block_on(adapter.request_device(&descriptor)).ok()?;
    let [width, height] = SIZE;
    let image = device.create_texture_with_data(
        &queue,
        &TextureDescriptor {
            label: None,
            size: Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        Default::default(),
        &texture.levels()[0],
    );
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: None,
        source: ShaderSource::Wgsl(
            "@group(0) @binding(0) var image: texture_2d<f32>;
             @group(0) @binding(1) var<storage, read_write> out: array<u32>;
             @compute @workgroup_size(8, 8)
             fn main(@builtin(global_invocation_id) id: vec3<u32>) {
                 let color = textureLoad(image, id.xy, 0);
                 out[id.y * textureDimensions(image).x + id.x] = pack4x8unorm(color);
             }"
            .into(),
        ),
    });
    let pipeline = device.create_compute_pipeline(&ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: None,
        compilation_options: Default::default(),
        cache: None,
    });
    let buffer = |usage| {
        let size = u64::from(width * height * 4);
        device.create_buffer(&BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let made = buffer(BufferUsages::STORAGE | BufferUsages::COPY_SRC);
    let read = buffer(BufferUsages::MAP_READ | BufferUsages::COPY_DST);
    let view = image.create_view(&Default::default());
    let bindings = device.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&view) },
            BindGroupEntry { binding: 1, resource: made.as_entire_binding() },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut pass = encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(&pipeline);
    pass.set_bind_group(0, &bindings, &[]);
    pass.dispatch_workgroups(width / 8, height / 8, 1);
    drop(pass);
    encoder.copy_buffer_to_buffer(&made, 0, &read, 0, read.size());
    queue.submit([encoder.finish()]);
    read.slice(..).map_async(MapMode::Read, |result| result.unwrap());
    device.poll(PollType::wait_indefinitely()).unwrap();
    let theirs = read.slice(..).get_mapped_range().unwrap().to_vec();
    let ours = texture.decode(0).unwrap();
    theirs.iter().zip(&ours).map(|(a, b)| a.abs_diff(*b)).max()
}

#[test]
fn devices_unpack_blocks_like_aether() {
    let instance = wgpu::Instance::default();
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    for format in [BlockFormat::Bc7, BlockFormat::Astc] {
        let texture = Texture::compress(SIZE, pixels(), false, format).unwrap();
        for adapter in &adapters {
            let info = adapter.get_info();
            let off = difference(adapter, &texture);
            println!("{format:?} on {} ({:?}): {off:?}", info.name, info.backend);
            assert!(off.unwrap_or(0) <= 1, "{format:?} on {}: {off:?}", info.name);
        }
    }
}
