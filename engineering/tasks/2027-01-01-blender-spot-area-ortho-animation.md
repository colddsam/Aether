# Blender connector, part 2: spot and area lights, camera projection, attached and moving lights

- Status: **done** (2027-01-01), not committed. Results are in section 10
- Class: feature, with two bug fixes (D1 and D2)
- Specification: `prompts/NEW_TASK.md`
- Researched on 2027-01-01 at `44f0800` plus the uncommitted connector, physics fix and [light and camera fix](2027-01-01-lights-and-cameras.md)

## 1. Diagnosis

Most of the specification is built and tested already. This plan covers only what is missing.

| Criterion | State | Evidence |
| --- | --- | --- |
| Installable add-on, one-click Send and Import | Done | `integrations/blender`; `a_scene_makes_the_round_trip_without_loss` |
| Live sync, round trips, conflicts, reimport | Done | `the_live_link_follows_without_echo`, `edits_go_both_ways_and_conflicts_wait`, `aether_agent/tests/sources.rs` |
| Hierarchy, transforms, collections | Done | `collections_and_parents_follow_both_ways` |
| Materials, textures, rigs, clips | Done | `textures_and_new_bones_are_the_same_on_both_sides`, `bones_weights_shapes_and_clips_follow_both_ways` |
| **Spot and area lights** | **Missing** | `LightKind` has only `Directional` and `Point` |
| **Far clip, orthographic cameras** | **Missing** | `Camera` has only `fov_y_degrees` and `near`; the projection is always infinite perspective |
| **Lights on meshes and empties** | **Missing in Blender** | `writer.py`, `_lamp`: "its light stays in Aether" |
| **Moving lights and cameras over the link** | **Missing** | `reader.py`, `_object`: "its movement stays in Blender" |
| Blender 4.5 LTS and 5.2 LTS | Untested | Only 5.3.1 is installed |

Two defects exist today:

- **D1, false edits.** Moving Blender's timeline changes what the add-on reads from a keyed light: x = 0, 2, 4 and strength 0.8, 40, 80 at frames 1, 11, 21. With the live link on, scrubbing therefore edits the Aether scene.
- **D2, refused files.** A `.glb` from Blender with keyed light settings (`export_pointer_animation`) does not open at all: ``missing field `node` ``. The same file without them opens.

## 2. Research

### Measured in Blender 5.3.1 (throwaway scripts, outside the repository)

A white plane 2 m below a light of 100 W, 60 degree spot, 1 x 0.5 m area. Values at 0, 0.5, 1 and 1.5 m from the middle.

| Light | Cycles | EEVEE | Formula planned for Aether |
| --- | --- | --- | --- |
| Spot, blend 0.15 | 0.632 0.579 0.447 0 | 0.629 0.576 0.445 0 | 0.632 0.579 0.451 0 |
| Spot, blend 1 | 0.632 0.505 0.067 0 | 0.629 0.502 0.066 0 | 0.632 0.505 0.066 0 |
| Area, rectangle | 2.401 2.168 1.632 1.084 | 2.392 2.159 1.623 1.074 | 2.409 2.167 1.616 1.061 |
| Area, ellipse | 2.430 2.188 1.634 1.079 | 2.422 2.178 1.626 1.069 | 2.438 2.186 1.617 1.055 |

The spot formula was averaged over the same pixels as the measurement; the area formula was worked out at exact places, which explains most of its 1 to 2 percent at the outer places.

- Spot: `smoothstep((cos a - cos outer) / ((1 - cos outer) * blend))`, with the strength of a point light, W / 4π. The cone does not make the middle brighter.
- Area: one-sided, radiance W / (π · surface).
- `ortho_scale` is the longer side of the picture (or the side that `sensor_fit` names). Height = scale, or scale x height / width. Equal to `view_frame` in four cases.
- A lamp as child of a mesh with the add-on's axis correction looks exactly along the entity's -Z.
- One action can move an object and its light settings, in two slots.

### Specifications (read 2027-01-01)

| Fact | Source |
| --- | --- |
| Spots have `innerConeAngle` and `outerConeAngle`, the outer at most π/2, in candela. The falloff between them is a recommendation, so Blender's curve is allowed | [KHR_lights_punctual](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_lights_punctual), ratified |
| `xmag` and `ymag` are **half** the width and height; `zfar` is required for orthographic and optional for perspective cameras | [glTF 2.0, cameras](https://github.com/KhronosGroup/glTF/blob/main/specification/2.0/Specification.adoc) |
| Keyed colour, intensity, range and cone angles of lights, and all camera values, have defined pointers | [KHR_animation_pointer](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_animation_pointer), ratified; [object model](https://github.com/KhronosGroup/glTF/blob/main/specification/2.0/ObjectModel.adoc) |
| glTF has **no area lights**: none among the Khronos and vendor extensions, and a [proposal](https://github.com/KhronosGroup/glTF/pull/1948) is open. Blender's own exporter leaves them out | Folder listing; `io_scene_gltf2/blender/exp/lights.py` |

### Options

| Area light shading | For | Against | Choice |
| --- | --- | --- | --- |
| **Exact form factor for matte light, nearest point for reflections** | No tables or bindings; works on Tier 0 and in browsers | Long reflections on rough metal are approximate | **Yes** |
| [Linearly transformed cosines](https://github.com/selfshadow/ltc_code) | Best reflections | Two lookup textures in every lighting pass; license requires a notice and a citation | Later, if needed |
| Several point lights | No shader work | Uses up the 31 lights per cluster; visible dots | No |

| Keyed settings | For | Against | Choice |
| --- | --- | --- | --- |
| **New channel properties on bones**, applied to the light or camera that hangs there | Uses clips, blending, rigs and links that exist | Rig data gets version 3 | **Yes** |
| Misuse shape weights under special names | No format change | Shows up as shapes in the editor; collides with real names | No |
| A second animation system for entities | General | Much more than was asked | No |

No new Rust, Python or native dependency is needed.

## 3. Proposed architecture

### 3.1 Components (`aether_core`)
```
LightKind::Spot { range, angle_degrees, blend }          // whole cone, 1..=180; blend 0..=1
LightKind::Area { range, width, height, round }          // metres; shines along -Z only
Camera { fov_y_degrees, near, far: Option, ortho_height: Option }
```
- Intensity is watts per steradian straight ahead for every kind but the sun, so nothing that exists changes.
- `far: None` stays infinite. With `ortho_height`, the angle is kept but not used. An orthographic camera without `far` ends at 1000 m.
- New optional fields are left out of files when empty. Edits go through the existing `SetLight` and `SetCamera`, so undo, macros and MCP work as before.

### 3.2 Renderer
- **Lights:** `PointLightGpu` grows from 32 to 64 bytes (direction, axes, size, cone); still 256 lights and no new binding. `lighting.wgsl` and `hit_light.wgsl` (reflected light) get the two kinds. Cluster culling keeps its sphere, enlarged by the size of an area light.
- **Projection:** one `vec4` in the frame data says how depth and distance belong together. One helper replaces `near / depth`, and one gives the direction to the viewer.
- Orthographic views touch each place that assumes that rays meet in the eye: `gbuffer`, `cluster_cull`, `meshlet_cull`, `vis_resolve_common`, `mesh_common`, `graph_nodes`, `gaussian_splat`, `sky`, `grid`, `overlay`, `fog_apply`, `volumetric_froxel`, `taa`, `ssgi`, `gi_denoise`, `restir_gi`; and in Rust `camera.rs`, `shadows.rs`, `renderer.rs`, `meshlet/gpu.rs`, `gizmo.rs`.
- This extends the renderer and replaces no pass.

### 3.3 Lights on meshes and empties
- Blender gets a child object, "Lamp of <name>", marked with the ID of its owner. The reader counts it as the owner's `light` or `camera` field and never as an object of its own.
- Deleting it removes the light in Aether, and the other way round. Copies with their owner belong to the copy.
- If an artist moves it away from its owner, it becomes an object of its own, and the light moves to a child entity. Nothing is lost.

### 3.4 Moving lights and cameras
- A moving lamp gets the structure that `.glb` import makes already: a holder entity with the animator, and the lamp on its bone. The link remembers the holder, which is hidden from Blender.
- Channels: place, rotation, scale, plus colour, strength, range, angle, blend, size, view angle, height, near and far.
- The movement is sampled relative to the parent's shared place. So constraints, drivers and moving parents arrive as well.
- From Aether, clips go back as actions, with a backup as for bones. Lamps that constraints, drivers or parents move are only reported.
- **Fix for D1:** the settings and place of a keyed lamp are read at the first frame of its action, so scrubbing changes nothing.

### 3.5 Other formats
| Format | Spot | Area | Far, orthographic | Keyed settings |
| --- | --- | --- | --- | --- |
| `.glb` | Yes | Written as a 180 degree spot, with a note | Yes | Read (fixes D2) and written |
| OpenUSD | `ShapingAPI` | `RectLight`, `DiskLight` | Yes | No, with a note |
| FBX | Yes | Yes, rectangle | Yes | No, with a note |

### 3.6 Versions
| Format | Now | New | When |
| --- | --- | --- | --- |
| Scene | 9 | 10 | Only with a new light kind, `far`, `ortho_height` or keyed settings |
| Commands | 5 | 6 | Always; 5 and older are still understood, with a schema fixture |
| Rig data | 2 | 3 | Only with keyed settings |
| Blender package | 2 | 3 | Always; the add-on has to be reinstalled |

- Checksums of lights and cameras without new values stay the same, so existing links open without conflicts.
- Scenes that use nothing new keep their version and look.
- Rust code outside the workspace that matches every `LightKind`, or builds `Camera` without `..Default`, has to be adapted.

## 4. Steps
Each ends with passing tests and can be reviewed alone. `cargo fmt`, clippy, all tests and both wasm checks run after each.

1. **Components and versions.** `components.rs`, `scene.rs`, `document.rs`, `command.rs`; fixture `commands-v6.json`; inspector.
2. **Spot and area shading.** `extract.rs`, `gpu_types.rs`, `common.wgsl`, `cluster_cull.wgsl`, `lighting.wgsl`, `hit_light.wgsl`. Numbers compared with the table in section 2.
3. **Far clip, then orthographic views.** Far clip is small; orthographic is the largest step.
4. **Formats.** `.glb`, OpenUSD, FBX.
5. **Link: kinds, projection, attached lamps.** Package 3, `link/`, `lamps.py`, `reader.py`, `writer.py`.
6. **Link: movement and keyed settings, D1, D2.** `aether_asset/src/rig.rs`, `aether_animation`, `link/`, `rigs.py`, `session.py`, `glb_rig.rs`, `glb_motion.rs`.
7. **Documents.** `README.md`, `ARCHITECTURE.md`, `DCC_SPEC.md`, `RENDER_SPEC.md`, `AGENT_FIRST_SPEC.md`, `ROADMAP.md`, the add-on guide, an ADR for the projection and keyed settings, engineering state.

## 5. Acceptance criteria and tests

| Criterion | Test |
| --- | --- |
| Spot and area look as in Blender | Rendered plane within 5 percent of Cycles, all tiers; nothing behind an area light |
| Existing pictures stay | Scenes with sun and point lights and perspective cameras are equal before and after, pixel by pixel |
| Far clip and orthographic | Things beyond `far` are gone; size does not depend on distance; picking ray and projection agree; shadows, meshlets, reflected light, fog and splats each checked |
| Round trip | Each light kind, area shape and camera type: Blender -> Aether -> Blender equal within 1e-4; one-sided edits; conflicts |
| Lights on meshes and empties | Add, edit, move away, copy and delete, on both sides |
| Moving lamps | Place and settings compared at several times; slots, constraints and a moving parent; write-back; backup |
| D1 | Scrubbing sends nothing |
| D2 | Files with pointers open; unknown pointers are left out with a note |
| Compatibility | Scenes 1 to 9, commands up to 5, rig data 1 and 2 and existing links open unchanged |
| Hostile input | Values out of bounds, not finite, zero size, `far` below `near`: refused or cut, no panic |
| Speed | `aether_render/tests/speed.rs` before and after on this computer; no new allocation per frame (`allocations.rs`) |

Baseline: 548 passed, 0 failed, 15 ignored on 2027-01-01, on the code that this builds on.

## 6. Platforms

| Target | Expected |
| --- | --- |
| Windows with Blender 5.3.1 | Everything can be verified here |
| WebAssembly | Lights, cameras and clips work in browsers; there is no live link. Compile and clippy here; a real browser run if one is available |
| Linux, macOS | Only CI can verify it |
| Blender 4.5 LTS, 5.2 LTS | BLOCKED: not installed, and earlier you decided against downloading more |
| Exported games | Get new lights, cameras and keyed settings, and no link data |
| Android, iOS | Compile checks at most |

## 7. Risks

| Risk | Answer |
| --- | --- |
| Orthographic views break a pass in a way that no one sees | One helper for depth, one test per pass, a separate step that can be reverted alone |
| Lighting gets slower for scenes that exist | Kind is checked once per light; measured before and after |
| Linked cameras start to end at Blender's 1000 m | Right for a synchronized camera; `far` can be cleared in Aether |
| Baked clips get large | The limit of 100,000 frames stays; channels that do not move shrink to one key |
| The child lamp surprises artists | Clear name, explained in the guide, and moving it is allowed |

**Rollback:** every step is additive. Scenes that use nothing new are not affected; those that do need this version or later.

## 8. Not included
- **Shadows of spot, area and point lights.** Today only the sun casts direct shadows, so these lights shine through walls. Shadow maps for them are a task of their own.
- Soft edges through the size of point and spot lights, light textures and nodes, panoramic cameras, depth of field.
- Movement of objects other than lights, cameras, bones and shapes.

## 9. Decisions
All three were approved by the owner on 2027-01-01 as recommended.

1. **Formats** as in 3.6, including the changed public types `LightKind` and `Camera`. Recommended: yes.
2. **Shadows** stay out, as in section 8. Recommended: yes, as the next task.
3. **Area lights in `.glb`** become 180 degree spots with a note, since glTF has no word for them. Recommended: yes; the other choice is to leave them out.

## 10. Results (2027-01-01, Windows 11, RTX 4060 Laptop, Blender 5.3.1)

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo check --workspace`, and `cargo check --locked -p` for editor, command line and runtime | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo clippy --target wasm32-unknown-unknown` for `aether_runtime` and `aether_editor` | PASS |
| `cargo test --workspace` in three parts (`--lib --bins`, `--test '*'`, `--doc`), with `AETHER_BLENDER` and `BLENDER_USER_RESOURCES` | PASS: 570 passed, 0 failed, 15 ignored (548 before) |
| Tests inside Blender (`blender_program`) | PASS: 12 |
| `blender --command extension validate` and `build` | PASS |
| `aether test --profile linux-low-end-4gb --profile android-mid-arm64 --seconds 10` with a scene that has a spot, an area and a keyed moving light and an orthographic camera | PASS: 13.1 and 438.6 FPS, pictures looked at. A first run failed because the handmade scene had wrong sibling numbers |
| The same game on Windows (`--soak-test 8`) | PASS: 60 FPS, no errors |
| The same game in the installed Chrome, headless, WebGPU | PASS: 58.5 FPS, picture looked at. At the end of the soak test the browser reports an unhandled promise while closing; its cause was not examined |

Frame times at 1920 x 1080 (`speed.rs`, one run before and one after), in ms:

| Scene | Tier 0 | Tier 1 | Tier 2 | Tier 1, distance fields |
| --- | --- | --- | --- | --- |
| Materials | 2.78 to 2.99 | 3.32 to 3.40 | 11.57 to 11.76 | 4.09 to 4.15 |
| 16 million triangles | 12.96 to 12.95 | 6.15 to 6.18 | 13.78 to 14.30 | 6.84 to 7.01 |
| 1 million splats | 8.03 to 8.24 | 9.77 to 10.19 | 11.36 to 11.81 | 9.53 to 10.04 |

So frames take up to 8 percent longer. How much of that is noise was not measured.

Pictures of the render tests, before and after: 232 of 261 are equal, 26 differ by 1 to 4 of 255 levels, and 3 debug pictures differ between any two runs. This was compared before the last change of `grid.wgsl`. So the criterion "equal pixel by pixel" is not met in full.

Found on the way:
- Blender writes the keyed strength of point and spot lights into `.glb` 4π times too high (`io_scene_gltf2`: `lights.py` divides, `keyframes.py` does not). The importer corrects such files.
- The link did not count changed clips, so the add-on said "nothing new". It does now.
- Notes about `.glb` also appeared for FBX and OpenUSD exports. They no longer do.
- Two older tests took version 10 for "too new". They now use the version after the newest.

Limits:
- Spot, area and point lights cast no shadows. This is the next task.
- The editor plays and shows keyed settings, but cannot set such keys.
- Movement from constraints, drivers, strips or parents arrives as plain keys and cannot be changed from Aether.
- A file from a later Blender that no longer has the mistake above could be corrected wrongly, if its keys span more than 12.6 times.
- After an exchange that changes the first key of a clip here, the add-on has to send once more. The live link does so by itself.
- Blender 4.2, 4.5 LTS and 5.2 LTS were not tested.
