# Skeletal animation

Request: `prompts/NEW_TASK.md`. Import animated characters, preview them in the editor, play them in exported games.

Status: done, not committed.

## Baseline

At `d194723`: `cargo test --locked --workspace --no-fail-fast` passes without failures. Aether has no skinning, rigging or clips; `.glb` import skips them.

## Research (accessed 2026-12-29)

- [glTF 2.0 specification](https://raw.githubusercontent.com/KhronosGroup/glTF/main/specification/2.0/Specification.adoc), sections 3.5.3, 3.6.2.2, 3.7.2 to 3.7.4 and 3.11:
  - A skinned mesh ignores the transform of its own node. A vertex moves by the sum of weight x global joint matrix x inverse bind matrix.
  - Keys are clamped at both ends. Rotations use slerp along the short way; cubic splines store in-tangent, value and out-tangent, scaled by the length of the segment, and rotations are normalized after them.
  - Properties without a channel keep the value of the node. Weights and rotations may be normalized integers.
- `gltf` 1.4.1 source: its readers panic on wrong component types, strides that are too small and empty accessors, so new data is read with checked code of our own.
- [`ozz-animation-rs`](https://crates.io/api/v1/crates/ozz-animation-rs) 0.11: no glTF import at runtime, needs files from C++ tools, its README asks for nightly Rust. [`bevy_animation`](https://docs.rs/bevy_animation/latest/bevy_animation/) 0.20 is tied to Bevy's ECS. Neither fits, so there is no new dependency.

## Design

- **Rig asset** (`aether_asset::rig`): bones, skins (weights per mesh point) and clips of one imported file, in a checked binary form that scenes (base64) and games (raw) share.
- **Components** (`aether_core`): `Animator` on the root of the model, `Skinned` on each mesh that bones move. They refer to the rig by number, not to entities, so copies need no remapping. Bones are not entities.
- **Commands**: `add_rig`, `remove_rig`, `set_animator`, `set_skin`, all undoable. Scenes become version 5; versions 1 to 5 can be read.
- **Runtime** (new crate `aether_animation`, not behind `editing`): samples clips, cross-fades up to four, and bends meshes on the processor through the same path as soft bodies. The renderer does not change, and every tier, shadows, picking and the web work.
- **Rigid parts** under moving nodes become skins with one bone, so robots and held items move too.
- **Preview**: `CommandBus::preview` changes only the shown triangles, never the document, the undo history or `is_dirty`. See [ADR 0004](../adr/0004-skinning-on-the-processor.md).

## Impact

| Crate | Change |
| --- | --- |
| `aether_asset` | `rig` |
| `aether_dcc` | `glb` reads skins and clips |
| `aether_core` | components, commands, document, import, preview |
| `aether_animation` | new; depends on core |
| `aether_script` | `animation.*`; `Scripts::tick` takes the animations |
| `aether_game`, `aether_build` | tick order, package, cooking |
| `aether_ui`, `aether_editor`, `aether_agent` | inspector, preview, helper lines, `scene_inspect` |

## Risks

- Processor time and uploads grow with the points of all moving characters: measure.
- Damaged files: check every count, index and number; cap the total size.
- Animated meshes have no meshlets and only rigid motion vectors, like soft bodies.
- Older builds cannot open version 5 scenes. This is the existing policy.

Rollback: revert the change. Scenes without rigs differ from version 4 only in the version number.

## Acceptance

1. A `.glb` with a skin and clips imports as one undo step; undo and redo restore it exactly.
2. Clips play with step, linear and cubic keys, loop, and cross-fade; results match hand-computed positions.
3. Preview in the editor leaves the document and undo history alone.
4. A cooked game moves the same as the scene in the editor.
5. Scenes of versions 1 to 4 open; damaged rigs are refused without a panic.
6. Showing animations allocates nothing once running.
7. Format, clippy, tests, wasm and MSRV checks pass.

Not included: inverse kinematics, retargeting, blend trees, morph targets, root motion, `.glb` export of rigs, an MCP tool that imports `.glb` (F6).

## Results

- **1 to 6:** met. Tests: `aether_animation` (`playing`, `allocations`), `aether_asset::rig`, `aether_build/tests/animation.rs`, `aether_ui/tests/animation.rs`, `aether_render/tests/animation.rs`.
- **7:** met, all local on Windows:

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo check --locked --workspace` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --locked --workspace --no-fail-fast` | PASS: 347 passed, 0 failed, 9 ignored |
| `cargo clippy --locked --workspace --target wasm32-unknown-unknown -- -D warnings` | PASS |
| `cargo check --locked -p aether_game --target aarch64-linux-android` | PASS |
| `cargo +1.95.0 check --locked --workspace` | PASS |
| `aether build` for `windows-x64`, `web-wasm`, `android-apk` | PASS |
| `aether test --profile android-mid-arm64 --profile linux-low-end-4gb --seconds 10` | PASS |

- The desktop editor was driven over MCP: `scene_inspect`, `pie_control`, `set_animator`, `viewport_capture`.
- Khronos samples [Fox, CesiumMan and BrainStem](https://github.com/KhronosGroup/glTF-Sample-Assets) import and move correctly by eye. They are not in the repository.
- Platforms: [PLATFORM_MATRIX.md](../PLATFORM_MATRIX.md).

### Speed

Laptop with an RTX 4060, release build, one thread. `cargo test --release -p aether_animation --test speed -- --ignored --nocapture`: a pose of 64 bones takes 2.7 us (median of 300; slowest 5% 3.3 us), 10,000 points take 43 us (51 us). A whole `show` without drawing took 46 us for CesiumMan (2,338 points) and 463 us for BrainStem (59 meshes), as means of 200 frames. Uploads were not measured apart.

### Found on the way

- `animation.bone` first gave the bone as last drawn, which depends on the frame rate. It now gives the place after the last tick.

## Follow-ups

- The preview buttons were tested in the interface harness and through `Animations::preview`, not by hand in the window.
- Adding or removing points of a skinned mesh stops it from following its bones. The activity log says so.
- Scripts have no visual nodes for animation yet.
- Skinning on the graphics card, if scenes with many characters need it.
