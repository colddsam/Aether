# Posing, fast weights, complete distance fields, saved settings, all textures, compatibility

Request: `prompts/NEW_TASK.md`. Class: mixed (feature, performance, compatibility). Six slices.

Status: done, not committed.

## Research (accessed 2026-12-30)

- Lumen: [technical details](https://dev.epicgames.com/documentation/en-us/unreal-engine/lumen-technical-details-in-unreal-engine). Fields cannot hold very thin features; Epic asks for walls of 10 cm. So a better grid alone does not end leaks.
- Sphere tracing over an interpolated field: a distance changes by at most 1 per unit of way, so between the points of a grid the interpolated value is off by at most half the diagonal of a voxel (0.866 voxels). Derived here, tested in `aether_render`.
- Textures: [`createTexture`](https://developer.mozilla.org/en-US/docs/Web/API/GPUDevice/createTexture) needs sides that are multiples of the block, whatever the container allows.
- BC7 modes: [Microsoft's reference](https://learn.microsoft.com/en-us/windows/win32/direct3d11/bc7-format-mode-reference); ASTC: Khronos Data Format 1.3.
- Heat weights: [Baran and Popović 2007](https://people.csail.mit.edu/ibaran/papers/2007-SIGGRAPH-Pinocchio.pdf). One matrix for all bones, so they can be solved together.

## Design

| Slice | Design | Crates |
| --- | --- | --- |
| Overlay | `EditOverlay` and `EditorState::overlay` get their 0.3.0 form back. Weights are shown through new, separate calls. | render, ui, editor |
| Settings | `SceneDocument` gets an optional `rendering` (GI, TAA, tier), left out if all is default. Version 6 stays, since 0.3.0 ignores fields it does not know. A tier the device lacks is kept but not used. | core, (runtime by itself) |
| Commands | `COMMAND_VERSION` for agents; fixtures written by 0.3.0 have to load. | core, agent |
| Textures | Sides are resampled to the next multiple of 4, wrapping around, so tiling and texture coordinates stay right. More block modes: BC7 1 and 5, ASTC with two pairs of colours. All images of materials that get smaller are compressed; the export names those that lose visibly. | asset, build |
| Weights | All bones are solved at once, coarser where 16-bit weights cannot tell. A job can be worked on in steps: on a thread, or a few ms per frame in browsers. `bind_skin` takes finished weights. | dcc, core, ui, editor |
| Clips | `edit_clips` adds, removes, renames clips and sets, moves, removes keys; resolved into existing commands like `edit_rig` (ADR 0008). The rig format can hold them already. A *Pose* tab with a timeline; a pose is only shown, not saved, until it is keyed. | dcc, core, animation, ui, editor, agent |
| Distance fields | Only thick, closed meshes use fields; rays test the triangles of all others, so walls of any thickness stop light. (Changed after measuring: the first plan, triangles near every surface, took up to twice as long.) Smooth reflections as in ReSTIR. Bent meshes keep a tree of triangles that is refitted when they move, within a budget per frame; ReSTIR gets them, too. | render |

## Acceptance criteria

Those of the request, as tests: posing and recording (core, animation, ui), weight time and steps (dcc, ui), reflections, a thin wall and a bent blocker (render, on the GPU), settings in an exported package (build), sides that are not multiples of 4 (asset, build, render), 0.3.0 fixtures (core).

## Risks

- Tests of triangles near surfaces cost time: measured with `tests/speed.rs` before and after.
- Removing a clip changes numbers in animators and blend trees: renumbered in the same undo step; a clip that a blend tree plays is not removed.
- Weights that were worked out for an older mesh: the job remembers what it was made for and starts over.
- Rollback: every slice can be reverted alone; no file format changes its version.

## Results

- Gates: format, clippy, 440 tests (416 before), Rust 1.95, wasm for runtime and editor, Android and each app alone. All pass.
- Found on the way: the player did not compile without the editor's code (a field without its `cfg`). Workspace checks cannot see this; the check of each app alone did.
- Automatic weights, release, 24,578 vertices and 20 bones: 1.1 s before, 0.106 s now, longest step 9.5 ms.
- GI pass with distance fields: see [ADR 0009](../adr/0009-triangles-where-fields-fail.md).
- Textures (edges / leaves / normals / noise): BC7 47.1 / 38.5 / 33.7 / 18.5 dB, ASTC 42.1 / 37.9 / 33.4 / 18.5 dB. Khronos' `ktx validate` accepts 12 files. Intel and NVIDIA cards unpack BC7 exactly as Aether does; ASTC differs by at most 1 (Intel; NVIDIA has none).
- 0.3.0, built from its own sources, opens scenes with new clips and settings.
- Platforms: [PLATFORM_MATRIX.md](../PLATFORM_MATRIX.md).

## Left open

- Shapes (morph targets) cannot be keyed by hand.
- Distance fields are noisier and slightly darker than ReSTIR; the denoiser was not touched.
- Fields on weak devices: a scene that asks for them gets them, however slow.
- The *Pose* tab has not been tried by a person in a real window.
