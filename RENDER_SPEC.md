# RENDER_SPEC.md — `aether_render` Architecture & GPU Invariants

## 1. Hardware Tier Auto-Detection (`RenderTier`)
At `wgpu::Device` initialization, inspect `adapter.features()` and `adapter.limits()` and select one of three tiers automatically (overridable via CLI/UI for testing):
- **Tier 0 (WebGPU / Mobile / Low-End):** Forward+ Clustered PBR, standard vertex/index draws, Cascaded Shadow Maps (2 cascades), SH/probe GI. Zero reliance on `MULTI_DRAW_INDIRECT` or `TEXTURE_BINDING_ARRAY`.
- **Tier 1 (Mid-Range Desktop):** GPU-driven Meshlet Culling (compute -> `multi_draw_indirect`), 32-bit/64-bit Visibility Buffer (`Rg32Uint`: `instance_id | meshlet_id | tri_id`), Hi-Z 2-pass occlusion culling, Screen-Space GI (SSGI) + SDF soft shadows.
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