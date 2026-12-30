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

## 5. Rigging (`aether_dcc::rigging`)
- Bones are edited with `RigEdit` lists. Parents always come before children; every edit reports the new number of each old bone, so that `aether_core` can update everything that uses it in one undoable step.
- Editing bones never changes the shape of a mesh at rest (binds are corrected) nor the movement of clips relative to the resting pose (keys are corrected).
- Automatic weights use heat diffusion over the surface (Baran and Popović 2007). Weights of a vertex always add up to one, over at most four bones. `WeightJob` solves all bones together in short steps, so that no frame waits: on a thread, or a few milliseconds per frame in browsers. The studio starts over if the mesh or the rig changes meanwhile.
- Weights are painted by re-running the whole stroke within one gesture; `DccOp::SetWeights` is the exact inverse of itself.
- Clips are edited with `ClipEdit` lists (`edit_clips`): add, copy, remove and rename clips; set, move and remove keys of bones (`bones`) and of shapes (`shapes`, weights from -10 to 10). Moving and removing without either list means all keys at that moment. Whatever plays a clip follows it to its new number. A pose in the studio is a preview until it is keyed. See ADR 0010.
