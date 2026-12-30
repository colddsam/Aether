# Finish skeletal animation

- **Kind:** feature, over several crates
- **Status:** done on 2026-12-30, not committed
- **Asked for in:** `prompts/NEW_TASK.md`
- **Builds on:** [2026-12-29-skeletal-animation.md](2026-12-29-skeletal-animation.md), which was not committed when this began

## Before

Checked on `main` at `d194723` with the earlier, uncommitted animation work:
`cargo test --locked --workspace --no-fail-fast`: 347 passed, 0 failed, 9 ignored.

## Acceptance criteria

1. Morph targets, inverse kinematics, retargeting, blend trees, root motion, things that hang on bones.
2. `.glb` export holds bones, weights, shapes and clips.
3. A skinned mesh keeps following its bones after its points were added or removed.
4. Tier 1 and 2 draw bent meshes with meshlets, Tier 2 with fewer triangles far away.
5. TAA gets motion vectors for each point of a bent mesh, in every tier.
6. Every edit is an `EngineCommand` with undo. Files of versions 1 to 5 still open.
7. Tests for all of it; the preview buttons tried by hand in the running editor; documents brought up to date.

## Research (read 2026-12-29)

| Question | Source | What follows |
| --- | --- | --- |
| Shapes, weights, skins and their animation in files | [glTF 2.0 specification](https://github.com/KhronosGroup/glTF/blob/main/specification/2.0/Specification.adoc), 3.7.2.2, 3.7.3, 3.7.4, 3.11 | Shapes are sparse differences; node weights override mesh weights; names are in `extras.targetNames`; weights as `unorm16` have to add up to 65535 exactly, which ours do; bind matrices have no `target` or stride; a skinned node's own place is ignored |
| Chains of more than two bones | [FABRIK](https://www.andreasaristidou.com/FABRIK), Aristidou and Lasenby 2011 | Works with positions only and converges in a few rounds. Two bones are solved exactly by the law of cosines |
| Clips for another skeleton | [Godot `retarget_modifier_3d.cpp`](https://github.com/godotengine/godot/blob/master/scene/3d/retarget_modifier_3d.cpp) and [its guide](https://docs.godotengine.org/en/stable/tutorials/assets_pipeline/retargeting_3d_skeletons.html) | The turn away from the resting pose is taken over in the space of the model; only the hips move, scaled by their height |
| Fewer triangles for meshes that bend | [meshoptimizer README](https://github.com/zeux/meshoptimizer#attribute-aware-simplification) | Points may be merged without new weights, but weights can take part in the error |
| Motion of bent meshes | [Bevy `bevy_pbr::prepass`](https://docs.rs/bevy/latest/bevy/core_pipeline/prepass/index.html) | Bevy keeps the bones of the last frame and bends twice. We bend on the processor, so we keep the last points instead |

Libraries: `ozz-animation-rs` (blending, two-bone IK, own file format) and the `meshopt` bindings (C++, a
problem for the web build) were weighed against going on with our own code. Both would replace things
that work and are tested, so no dependency is added.

## Design

- **Shapes** are part of a rig: a list of named controls, and for each skin the points that a control
  moves. Clips can move controls. Rig files get version 2 and still read 1.
- **Weights of edited meshes.** The first edit that changes the points of a skinned mesh copies the
  weights and shapes from the rig into the mesh. From then on each new point gets a mixture of those
  it is made from. Undo is the old mesh, as before.
- **Blend trees** are a component beside the animator: clips on a line or a plane, and layers for
  part of the body. Parameters have names, so scripts and the inspector can set them.
- **Inverse kinematics** is a component of the thing that is reached for. **Attachments** are a
  component of the thing that hangs on a bone; its place is worked out with the hierarchy.
- **Root motion** is a setting of the animator. The clip's way over the ground moves the entity or
  its character, and the pose stays in place.
- **Retargeting** writes new clips into the other rig, as one command.
- **Meshlets** come from the shape at rest. Their bounds are worked out again whenever the mesh is
  bent, and the level of detail is chosen for the whole mesh, so no cracks can open. The error of each
  simplification counts how far weights and shapes would pull the result apart. See
  [ADR 0005](../adr/0005-detail-and-motion-of-bent-meshes.md).
- **Motion vectors:** the vertices of the last frame stay on the graphics card.

## Risks

| Risk | What is done about it |
| --- | --- |
| Damaged files crash the engine | All new data is checked when read; tests flip every byte |
| Old projects no longer open | Fields are optional; fixtures of versions 1 to 5 stay in the tests |
| Work in every frame grows | No allocations once warm (tested); speed test |
| Wrong culling hides parts of bent meshes | Images of Tier 1 and 2 are compared with Tier 0 |

To go back: everything is additive. Scenes saved as version 6 do not open in older editors.

## Questions left open

None that need a decision: no new dependency, no change to existing commands.

## Results (2026-12-30, Windows 11, RTX 4060 Laptop)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo clippy --locked --workspace --target wasm32-unknown-unknown -- -D warnings` | PASS |
| `cargo test --locked --workspace --no-fail-fast` | PASS: 385 passed, 0 failed, 9 ignored |
| `cargo check --locked -p <app>` for editor, cli and runtime | PASS |
| `cargo check --locked -p aether_game --target aarch64-linux-android` | PASS |
| `cargo +1.95.0 check --locked --workspace` | PASS |
| `aether build --release` for `windows-x64` and `web-wasm` | PASS |
| `aether test --seconds 10` for `linux-low-end-4gb` and `android-mid-arm64` | PASS |

- One old test was removed, `exports_say_what_they_leave_out`: exports no longer leave bones and clips out. `exports_hold_what_hangs_on_bones_and_say_what_they_lack` replaces it. Tests that expected edited meshes to stop following their bones now expect the opposite.
- Speed, as in the earlier record: a pose of 64 bones takes 3.1 us (before: 2.7), 10,000 points 47.6 us (43). Single runs. The cost of meshlet bounds and uploads was not measured apart.
- Platforms: [PLATFORM_MATRIX.md](../PLATFORM_MATRIX.md).

### By hand in the editor window

The debug editor was opened with an animated model, and clicks were sent to its window. *Preview clip* plays and loops, *Pause clip* holds the pose, *Preview clip* goes on from there, and *End preview* restores the resting pose exactly. The scene file did not change.

The first try found two faults, both fixed and tested:

- The preview paused itself after 0.02 s. Its slider rounded the time, which counted as a change by the user. The older test only used times without rounding.
- With GI, slightly bent meshes were black in places: rays still met the shape at rest.

## Limits

- Bent meshes neither block GI nor reflect it onto others.
- Bent meshes change their detail as a whole, not in parts.
- `.glb` files cannot hold blend trees, inverse kinematics and root motion settings; the export warns. Shapes are exported with positions only. Each export and import adds the model itself as a bone.
- Blend layers for part of the body do not change shapes.
- Root motion of an entity without a body moves in ticks of 1/60 s.
- Scripts have no visual nodes for animation. Rigs cannot be made or edited in the 3D studio.
