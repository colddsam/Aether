# RENDER_SPEC.md — `aether_render` Architecture & GPU Invariants

## 1. Hardware Tier Auto-Detection (`RenderTier`)
At `wgpu::Device` initialization, inspect `adapter.features()` and `adapter.limits()` and select one of three tiers automatically (overridable via CLI/UI for testing):
- **Tier 0 (WebGPU / Mobile / Low-End):** Forward+ Clustered PBR, standard vertex/index draws, Cascaded Shadow Maps (2 cascades), SH/probe GI. Zero reliance on `MULTI_DRAW_INDIRECT` or `TEXTURE_BINDING_ARRAY`.
- **Tier 1 (Mid-Range Desktop):** GPU-driven Meshlet Culling (compute -> `multi_draw_indirect`), 32-bit/64-bit Visibility Buffer (`Rg32Uint`: `instance_id | meshlet_id | tri_id`), Hi-Z 2-pass occlusion culling, Screen-Space GI (SSGI), or distance-field GI on graphics cards (see section 5). SDF soft shadows are not implemented.
- **Tier 2 (Modern Desktop GPU):** Virtualized Meshlet LOD DAGs, ReSTIR GI (temporal + spatial reservoir resampling), Froxel Volumetric Fog, and Hybrid 3D Gaussian Splatting (3DGS).

## 2. Render Graph & Zero-Allocation Frame Loop
- Implement a declarative `RenderGraph` (`PassId`, `ResourceId`, read/write dependency edges, topological sort, transient texture aliasing).
- Pre-allocate all per-frame uniform/storage ring buffers and indirect draw argument buffers at startup or resize. **Zero `Vec` heap allocations per frame** inside `render_frame()`.
- Validate all WGSL shaders at build/test time using `naga` in unit tests so shader syntax/type errors fail `cargo test` immediately without needing a GPU.

## 3. GPU Data Layout & Alignment
- All WGSL storage/uniform structs MUST use `#[repr(C)]` with `bytemuck::Pod + Zeroable` and explicit 16-byte alignment (`vec4<f32>` padding). Never use `vec3<f32>` directly inside WGSL storage arrays without explicit padding.
- **Meshlet Bounds:** Max 64 vertices and 124 triangles per meshlet (fits cleanly in WGSL workgroup shared memory). Store bounding sphere `(center.xyz, radius)` and normal cone `(axis.xyz, cutoff)` for 1-instruction backface + frustum culling.

## 4. Visibility Buffer & Deferred Material Resolve
- Geometry pass writes only `u32` packed visibility IDs (or `u64` via `Rg32Uint` where 64-bit atomics are unavailable).
- Full-screen resolve pass reconstructs barycentric coordinates and screen-space derivatives (`dpdx`/`dpdy`) analytically from the 3 triangle vertices in storage buffers, then evaluates the `aether_dcc` compiled PBR shader.

## 5. Distance-Field GI (`GiMode::Sdf`, Tier 1 and 2)
- One field of up to 32³ points per mesh, computed once on the GPU (`shaders/sdf_build.wgsl`) from the ray tree that ReSTIR GI uses; at most 8 meshes per frame, unused fields are dropped after 600 frames.
- `shaders/sdf_gi.wgsl` traces one ray per pixel through the shared instance tree by sphere tracing. Hits are lit by `shaders/hit_light.wgsl`, as for ReSTIR GI, and smoothed by the same filter. Whether the sun shines on a hit is read from the shadow maps where these are fine enough for the length of the ray, and traced otherwise.
- The random numbers of a pixel follow a low-discrepancy sequence over the frames (`spread` in `shaders/random.wgsl`), so that averages over time settle sooner.
- `shaders/gi_denoise.wgsl` rounds to 16-bit numbers itself. Devices may round towards zero, which took more than 1% of the light of every kind of GI.
- Only closed meshes whose walls are at least two voxels thick have a field (`RayMesh::is_thick`, tested with rays from every triangle). Sides that are not nearly parallel, such as those of a cone at its rim, form an edge and no wall. For all others the ray tests the triangles of the mesh, so thin walls stop light.
- Each pixel gets one ray, chosen at random between the reflection (GGX) and diffuse light; both results are written, as for ReSTIR GI.
- Bent meshes are blockers for SDF and ReSTIR GI: their ray trees are refitted on the processor when they move, for at most 60,000 triangles per frame, those that waited longest first.
- See ADR 0007, 0009 and 0014. Target: at most 1.4 ms for the GI pass at 1920 x 1080 on an RTX 4060, checked by `light_from_distance_fields_is_fast` in `crates/aether_render/tests/speed.rs` (run by hand).
- What `Auto` means (`GiMode::resolve_on`):

| Tier in use | Graphics card (automatic tier 2) | Other devices |
| --- | --- | --- |
| 0 | Off | Off |
| 1 | Distance fields | Screen space |
| 2 | ReSTIR | ReSTIR |

## 5a. Settings of a Scene
- `SceneDocument::rendering` holds the tier, TAA and the kind of GI. The renderer uses what the device can do and keeps the rest in the file.
- Games never use a higher tier than the device's automatic one, and no distance fields or ReSTIR unless that is Tier 2, whatever the scene says. `adapt_to_device: false` turns this off. The editor always shows what was chosen. See ADR 0013.

## 5b. Lights and Projection
- Strength is watts per steradian straight ahead for all lights but the sun. Spot lights fade at the edge as in Blender. Area lights shine along -Z only: matte light is the exact form factor of the rectangle or ellipse, reflections use the nearest point of it, which is approximate for long reflections on rough metal. Measured against Cycles by `lamps_are_as_bright_as_in_blender`.
- A view is perspective or orthographic, with or without a far end; an orthographic one without a far end stops at 1000 m. Shaders never assume that rays meet in the eye or that distance is `near / depth`: they use the helpers in `shaders/common.wgsl`.
- All lights cast shadows unless `Light::casts_shadow` is off. Point, spot and area lights share one atlas of square tiles (`crates/aether_render/src/lamp_shadows.rs`, `shaders/lamp_shadows.wgsl`): one for a spot light of up to 120 degrees, six for a point light, five for an area light or a wider spot. Tier 0 has 2048² pixels and 32 tiles, the others 4096² and 96. Tiles are 128 to 1024 pixels wide (512 at most where a light needs several), by how large the light is in the picture, and are drawn only when something in them changed. Without room, the least important lights cast none and are counted in `FrameStats::lights_without_shadow`.
- `Light::radius`, or the size of an area light, makes shadows soft: a search for what blocks the light, then 16 samples in a disc around the ray, each in the tile that it falls into, so that no seams show. With radius 0, 3x3 samples smooth the edge. Fog and light from rays read the same maps. Without a graphics card, soft shadows more than double the work of a frame, so turn them off there. See ADR 0018.
- What clips do to lights and cameras is a derived value: the renderer reads `Scene::for_each_light` and `Scene::shown_camera`, never the components. See ADR 0017.

## 6. Compressed Textures
- `TEXTURE_COMPRESSION_BC` and `TEXTURE_COMPRESSION_ASTC` are requested where the adapter has them. Packages hold KTX2 with BC7 or ASTC 4x4 and all mip levels; blocks are uploaded as they are, or unpacked to RGBA8 on devices without the format. See ADR 0006.