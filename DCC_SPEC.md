# DCC_SPEC.md — `aether_dcc` Architecture & Invariants

## 1. Topology Kernel (Arena-Based BMesh)
- NEVER use raw pointers or `Rc<RefCell<...>>` for mesh topology.
- Store `Vertex`, `Edge`, `Loop` (half-edge / radial-edge), and `Face` in `slotmap::SlotMap` generational arenas with strongly typed keys (`VertId`, `EdgeId`, `LoopId`, `FaceId`).
- Maintain topological invariants via atomic Euler operators (`make_vert`, `make_edge`, `kill_edge`, `split_edge`, `make_face`, `kill_face`).
- Include a `validate_topology(&self) -> Result<(), TopologyError>` invariant checker run in every unit test.
- Convert n-gons to renderable triangles via a dirty-flagged tessellator (ear-clipping for concave n-gons, fan for convex) feeding `aether_render` vertex/index buffers without per-frame heap allocations.

## 2. Non-Destructive History & Command Bus
- **Edit Mode:** Every modeling op (`Extrude`, `Bevel`, `LoopCut`, `Inset`, `Subdivide`, `TransformSelection`) is an `EngineCommand::Dcc(...)` variant dispatched through `aether_core::CommandBus`.
- **Sculpt Mode:** Do NOT push a command on every mouse-move event. Accumulate vertex position deltas during a stroke (`StrokeBegin` -> `StrokeSample` -> `StrokeEnd`) and commit a single compressed `DccSculptStroke` delta command on pointer release for O(changed_verts) Undo/Redo.

## 3. Sculpting & Spatial Acceleration
- Maintain a dynamic BVH over face/vertex chunks for ray-mesh brush picking and radius queries.
- Support X/Y/Z mirror symmetry, smoothstep/cubic brush falloff, and live partial GPU buffer updates (only upload dirty vertex ranges).

## 4. PBR Shader Node Graph -> WGSL Compiler
- Represent the material graph as a typed DAG (`NodeId`, `SocketId`, `ValueType::{Float, Vec2, Vec3, Vec4}`).
- Enforce cycle detection on edge insertion.
- Compile via topological sort into a deterministic WGSL fragment entry point injected into `aether_render`'s PBR material pipeline template, hot-reloading the `wgpu::RenderPipeline` on graph change with graceful fallback to a magenta error shader if validation fails.