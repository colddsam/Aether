# SIMULATION_SPEC.md — Physics, Spatial Audio, & Scripting Invariants

## 1. Deterministic Fixed-Timestep XPBD (`aether_physics`)
- **Fixed Tick:** Run physics in a fixed-timestep accumulator (`dt = 1.0 / 60.0`, `substeps = 4` to `8`, clamped max frame delta `0.1s` to prevent spiral of death). Interpolate render transforms between `prev_pose` and `curr_pose` for smooth 120+ FPS visuals.
- **Zero Per-Tick Allocations:** Pre-allocate broadphase spatial hash tables, contact manifolds, and XPBD constraint buffers. Reuse them every step.
- **Sleeping:** Bodies that lie still for 0.5 s sleep, together with all that they touch. A body that reaches them wakes them before the substep of the impact, so fast ones hit sleeping ones like awake ones.
- **Unified Solver:** Use Extended Position Based Dynamics (XPBD) for Rigid Bodies, Joints (Fixed, Revolute, Ball, Distance, Spring), Cloth/Soft-Body particles, and Kinematic Character Controllers.
- **Convex Decomposition:** Automatically decompose arbitrary `aether_dcc::BMesh` geometry into a compound of low-vertex convex hulls (V-HACD / CoACD-style recursive splitting + Quickhull) cached by mesh hash.

## 2. Lock-Free Real-Time Spatial Audio (`aether_audio`)
- **Audio Thread Rule:** NEVER allocate memory, acquire a blocking `Mutex`, or perform file I/O on the real-time audio callback thread.
- Communicate between the main/ECS thread and the audio DSP thread exclusively via a lock-free SPSC ring buffer (`rtrb` or `ringbuf`) carrying `AudioCommand` messages.
- Support cross-platform output: `cpal` on Native Desktop and Web Audio API (`AudioWorklet` / `ScriptProcessor` fallback) on `wasm32-unknown-unknown`.
- Implement 3D spatialization (inverse-distance attenuation, stereo ITD/ILD panning + optional HRTF convolution, Doppler shift) and a procedural DSP synth node for zero-asset foley/UI sounds.

## 3. Cross-Platform Hot-Reloadable Scripting (`aether_script`)
- **Dual-Mode Architecture:**
  1. **Rhai (Embedded Scripting):** Fast, safe, Rust-native scripting language that compiles identically on Native Desktop AND `wasm32-unknown-unknown`. Hot-reloads on file save in < 5ms without restarting the engine.
  2. **Visual Node Scripting (Blueprint-style):** Reuse the `aether_ui` DAG node graph editor to author event-driven gameplay graphs (`OnStart`, `OnUpdate`, `OnCollision`, `OnInput`) that compile directly to Rhai ASTs.
- **Command-Bus Sandbox:** Scripts read ECS state via a safe `WorldView` handle and mutate state by queuing `EngineCommand`s (or fast-path physics impulses) so Undo/Redo, Play-in-Editor state snapshots, and Agent inspection remain 100% consistent.

## 4. Skeletal Animation (`aether_animation`)
- **Data:** A rig holds the bones, skins, shapes and clips of one imported `.glb` file. Components, all set with commands: `Animator` (on the model) plays a clip, `Skinned` (on each mesh) names the skin, `Morphs` sets shapes, `BlendTree` mixes clips, `Ik` pulls a bone to its entity, `Attachment` hangs an entity on a bone.
- **Tick order:** Physics sync -> scripts -> animation -> root motion -> attachments -> physics step. Bodies on bones and characters with root motion therefore move in the same tick. Clips advance with the fixed tick and are interpolated for display, so runs repeat exactly.
- **Playback:** Step, linear and cubic spline keys as glTF 2.0 defines them. Up to four clips fade into each other.
- **Blend trees:** Clips on a line or a plane, mixed by named parameters and kept in step, and layers that cover or add parts of the body.
- **Inverse kinematics:** Two bones are solved exactly, longer chains with FABRIK. A pole entity can set the direction of the elbow or knee.
- **Root motion:** The way of one bone over the ground moves the entity, or its character with collisions. The pose stays in place.
- **Skinning:** Linear blend with four weights per point, after shapes, on the processor, in every renderer tier (ADR 0004).
- **Edited meshes:** New points get a mixture of the weights and shapes of the points they are made from.
- **Rendering:** Bent meshes keep their meshlets and lose detail far away as a whole. Each vertex has its own motion vector (ADR 0005).
- **Zero allocations:** Playing, fading, blend trees, inverse kinematics, attachments and root motion allocate nothing after the first frames.
