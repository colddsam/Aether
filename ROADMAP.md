# ROADMAP.md — Vertical Slice Execution Plan

- **Phase 1: Core Foundation & Editor Shell**
  - Cargo workspace setup, `aether_core` (ECS + Command Bus + Undo/Redo), `wgpu` PBR viewport (Desktop + WASM), dockable `aether_ui` with gizmos, and `aether_agent` MCP server (`scene_inspect`, `scene_mutate`, `viewport_capture`).
- **Phase 2: Built-in Blender-like 3D Studio (`aether_dcc`)**
  - Half-Edge/BMesh kernel, Edit Mode (Vertex/Edge/Face selection, Extrude, Bevel, Loop Cut, Subdivision), Sculpt Mode, UV Unwrap, Rig Mode (skeletons, automatic and painted weights, recorded clips), and Node-based PBR Shader Graph -> WGSL compiler.
  - Exchange with other 3D programs (`aether_interchange`): OpenUSD with layers and variants, glTF, FBX, OBJ, STL, PLY, LAS/LAZ, BVH, MaterialX, STEP, IGES.
  - Blender connector (`integrations/blender`): send, import, live link, conflicts, and reimport of linked files. Open: tests with Blender 4.5 LTS and 5.2 LTS, movement of meshes and empties as clips, packages by file from Aether to Blender, a listing on extensions.blender.org.
  - Unity package (`integrations/unity`) and Unreal plugin (`integrations/unreal`): written and tested without the engines. Open: everything inside the engines, as the lists in their guides say. Scripts for that are ready (`check.py` in both folders). Later, if wanted: humanoid clips, several colliders, soft bodies in Unreal that react (Chaos Cloth).
- **Phase 3: Next-Gen Renderer (`aether_render`)**
  - Render Graph, GPU-driven Meshlet Culling, Visibility Buffer, Cascaded Shadows, shadows of all lamps, Tiered GI (SSGI, SDF, ReSTIR), and 3D Gaussian Splatting importer.
- **Phase 4: Physics, Audio, & Gameplay Scripting**
  - XPBD physics + Convex Decomposition, spatial audio, and hot-reloadable scripting (WASM/Rhai/Visual Node Scripting).
- **Phase 5: Cross-Platform Exporter (`aether_build`)**
  - One-click export pipelines for Windows, Linux, macOS, WebGPU/WASM, Android (APK/AAB), and iOS.
- **Phase 6: Integrated VM & Device Test Harness (`aether_vm`)**
  - QEMU profile runner (CPU/RAM/GPU throttling), Android Emulator bridge, Playwright WebGPU runner, and automated performance regression dashboard.