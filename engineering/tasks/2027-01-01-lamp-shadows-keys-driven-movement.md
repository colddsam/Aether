# Lamp shadows, keys for settings, driven movement, and the browser error at the end

- Status: **done** on 2027-01-01, on top of `37ebf48`, not committed. The owner approved all four decisions of section 12. Results: section 13
- Class: feature, with defects D1 to D3
- Specification: `prompts/NEW_TASK.md`, phases 1 to 4 of `prompts/MASTER_PROMPT.md`
- Researched on 2027-01-01 at `44f0800` plus the uncommitted work of the earlier tasks
- "Lamp" means a point, spot or area light: every light but the sun

## 1. Diagnosis

| Request | State today | Evidence |
| --- | --- | --- |
| Shadows of lamps | Missing | `shaders/lighting.wgsl`, `light_surface`, and `volumetric_froxel.wgsl` have no visibility for lamps. `RENDER_SPEC.md:46`: "Only the sun casts direct shadows" |
| Shadow settings on lights | Missing | `Light` has only `kind`, `color` and `intensity` |
| Playing keyed settings | Done | `Property::LightColor` to `CameraFar`, `Scene::show_settings` |
| Keys for settings in the editor | Missing | `BoneKey` has translation, rotation and scale only. The pose timeline needs a skinned mesh (`studio/pose.rs`, `Subject::of`) |
| Movement from constraints, drivers, parents | Arrives, but edits are lost | `motion.py`, `write`: a warning, and nothing else |
| Error in Chrome at the end of a test | Reproduced, cause found | Section 2.1 |

Defects found on the way:

- **D1, unhandled promise.** Closing a web game that was never allowed to play sound raises `InvalidStateError: AudioContext is closed.`
- **D2, hidden writes.** `writer.py`, `_place`, warns about constraints but then still writes the place. The constraint hides the result, so the value below it changes without anybody seeing it. Places with drivers are not checked at all, because `has_keyed_place` only looks at curves.
- **D3, silent difference.** After Blender refuses a clip, Aether shows one movement and Blender another. The only trace is one line among the warnings.

## 2. Findings in the repository

### 2.1 The browser error

Measured with the exported web game and small test pages, with every `AudioContext` call logged:

| Case | Error |
| --- | --- |
| Game, installed Chrome 159, default autoplay rule | Yes, in 2 of 2 runs |
| The same, with the promise of `resume()` handled and nothing else changed | No |
| Game, sound allowed | No |
| Page: `resume()` ignored, then `close()`, default rule | Yes |
| Page: `resume()` handled, then `close()`, default rule | No |
| Page: never resumed, then `close()` | No |
| Sound allowed, with and without an output device, closing after 0, 20 and 1000 ms | No, 0 of 60 |
| The project's own `browser.mjs`, unchanged, Chromium 1260, 3 runs | No |

**Cause.** The context is closed only once. cpal calls `resume()` in `play()` and drops the promise. Without a click on the page Chrome leaves that promise open. When the player exits, cpal's `Drop` closes the context, and Chrome rejects the open promise, which nobody handles.

**Why CI never saw it.** `browser.mjs` starts Chromium with `--autoplay-policy=no-user-gesture-required`, where the error cannot occur. It also stops at the telemetry summary and does not wait for the player to exit. The recorded error came from a run in the installed Chrome by hand.

cpal's main branch (0.19.0, commit `371bcadeaae1`) has the same code, so an update does not help.

### 2.2 Renderer

- `ShadowPass` only multiplies by a matrix, so its pipelines also work for perspective views.
- `Cascades::fit` and `touches` assume parallel light. Lamps need their own culling.
- `Lamp` is 64 bytes. Area lights use all of it, so a shadow index needs another `vec4`.
- Tier 0 has WebGPU's default limits. Lamps and clusters already take 2 of 8 storage buffers, so shadow views go into a uniform buffer.
- Light from reflections (`hit_light.wgsl`) already traces rays to lamps. It has to respect lights that cast no shadow.

### 2.3 Animation and link

- Settings are channels on bones, so Blender already takes them as keys.
- A lamp from Blender that moves hangs on a holder entity with a one-bone rig (`receive.rs`, `hold`). Lamps made in Aether have no such thing and nothing that makes it.
- The package does not say what moves an object, and it refuses unknown fields, so this needs a new format number.
- In Blender 5.3, a constraint hid an offset completely. With the constraint muted, the driver and the offset were visible again. Muting can be undone, so it is a safe way to take over.

### 2.4 Baseline

| Check | Result |
| --- | --- |
| `cargo test --workspace --no-fail-fast`: `--lib --bins`, `--test '*'` and `--doc` at the same time, with Blender 5.3 | 569 passed, 1 failed, 15 ignored |
| The failed test, after installing the add-on into the empty settings folder that I had given Blender | `blender_program`: 12 passed, 0 failed |

So 570 tests pass and there is no known failure. Clippy, formatting and the WASM check were not run in this stage.

## 3. Research

Accessed on 2027-01-01.

| Source | Supports |
| --- | --- |
| [Godot, 3D lights and shadows](https://docs.godotengine.org/en/stable/tutorials/3d/lights_and_shadows.html) | Omni, spot and area lights share an atlas. Slots go by size and distance, and lights without a slot cast no shadow. Normal bias is preferred over depth bias. Area lights are shadowed like points, with PCSS |
| [Unity URP 14, shadows](https://docs.unity3d.com/Packages/com.unity.render-pipelines.universal@14.0/manual/Shadows-in-URP.html) | One atlas for spot and point lights; a point needs six maps (from a search summary) |
| [OpenUSD, ShadowAPI](https://openusd.org/release/user_guides/schemas/usdLux/ShadowAPI.html) | `inputs:shadow:enable` is a bool, true by default |
| [KHR_lights_punctual](https://github.com/KhronosGroup/glTF/blob/main/extensions/2.0/Khronos/KHR_lights_punctual/README.md) | glTF says nothing about shadows |
| [WebGPU draft, 28 Dec 2026](https://gpuweb.github.io/gpuweb/) | Defaults: 16 sampled textures and 8 storage buffers per stage, 8192 texels, 64 KiB uniform binding (from a page summary) |
| wgpu 30.0.2, `wgpu-types/src/texture/format.rs` | `Depth32Float` needs no feature. The sun already samples it on Tier 0 |
| [Web Audio draft, 21 Dec 2026](https://webaudio.github.io/web-audio-api/) | No rule was found for open `resume()` promises on close. The measurements above are the evidence |
| Blender 5.3, asked directly | Every light has `use_shadow` (on by default) and `shadow_soft_size` |

Not verified: Blender's own page on shadows refused access; the name and default of FBX's shadow property; the values in Blender 4.5 and 5.2.

### Options

| Question | Options | Choice |
| --- | --- | --- |
| Where shadows are kept | Cube map array; one layer per face; **one atlas** | Atlas: tiles of several sizes, one binding, the same on every tier |
| How lamps are shadowed | Ray tracing (Tier 2 only); distance fields (too coarse for contact); **shadow maps** | Shadow maps, which work in browsers |
| Lamps beyond the budget | No light; **light without shadow**; more memory | Smaller tiles first, then light without shadow, with a count in the statistics |
| Browser error | Global handler for rejections (hides others); own copy of cpal; **start the stream only when sound is allowed** | The last one: no open promise is left behind |
| Driven movement | Always refuse; always overwrite; **follow, or take over by choice** | Blender leads until the user takes over |

## 4. Architecture

### 4.1 Shadows

- **Settings.** `Light` gets `casts_shadow: bool` (default true, also for the sun) and `radius: f32` (default 0), the size of a point or spot light in metres for soft edges. Both are written only when they differ from the default.
- **Views.** A spot up to 120 degrees needs 1 view and a wider one 6. A point needs 6. An area light needs 5 from its middle, because it sends nothing backwards.
- **Atlas.** One `Depth32Float` texture per view target, in the render graph: 2048² (16 MiB) and 32 views on Tier 0, 4096² (64 MiB) and 96 views on Tiers 1 and 2. Tiles are 128 to 1024 texels wide.
- **Choice.** Lamps are ordered by their reach on the screen, then by entity ID. A lamp keeps its tile unless another is clearly more important, so shadows do not flicker.
- **Work per frame.** Casters are culled by range and by view. A tile is drawn again only if its lamp or a caster in it changed. All lists are reused, so a steady frame allocates nothing.
- **Shaders.** New `shaders/lamp_shadows.wgsl`, used by `lighting.wgsl` and the fog. 3 x 3 comparisons for hard edges; a blocker search and a wider filter for area lights and a `radius` above 0, with fewer samples on Tier 0. Faces are drawn slightly wider than 90 degrees, so that filters do not read a neighbouring tile.
- **Same casters as the sun.** Gaussian splats still cast none.

### 4.2 Keys for settings

- `SetKeys`, `RemoveKeys` and `MoveKeys` of `ClipEdit` get an optional list `settings`, which names bone and property, and for `SetKeys` the value. Without it they mean exactly what they do today.
- Values are checked like those of `SetLight` and `SetCamera`.
- New command `AnimateLamp`: gives a light or camera a holder, a one-bone rig and a clip in one undo step. It shares its code with `hold` of the link, and it enters the holder in the link if the lamp is linked.
- **Editor.** A key button beside every setting that can have keys, and beside the place. It shows whether there is a key at this time. The timeline of the pose mode becomes a shared part that also opens for a selected lamp or camera: set, drag, delete, auto key. A drag is one undo step.
- Lamps on a bone of an armature can have keys in Aether, but Blender cannot hold these in the armature's action. The editor says so.

### 4.3 Driven movement

- **Know.** Objects in the package get `driven`: what moves them (constraints, drivers, parent, NLA strips) and the names. The link keeps it in `LinkedItem`.
- **Show.** The inspector and timeline say, for example, "Moved in Blender by Track To (Cart)".
- **Follow (default).** Keys and place are locked in the editor. If an agent or script changes them anyway, nothing is written to Blender, and a conflict appears with "Keep Aether's" and "Use Blender's" (fixes D3).
- **Take over (by choice).** The add-on mutes the constraints, drivers and strips involved, and writes Aether's clip as a new action. For a moving parent it converts the keys, so that the path in the world is right. It notes on the object what it muted and which action was there. Nothing is deleted, and it is one undo step in Blender.
- **Give back.** A button in both programs restores exactly that.
- The same choice applies to the place of other objects with constraints or drivers. Until then `_place` refuses them (fixes D2). Clips of other objects still stay in Blender.
- Linked library data is never changed.

### 4.4 Browser

- On the web, `AudioOutput` asks for sound itself and handles the promise. It calls cpal's `play()` only once the browser allows sound.
- `browser.mjs` waits until the player has exited and then a moment longer, so that errors while closing count. A setting chooses the autoplay rule, and CI plays with both.
- To confirm first: that the context can be reached through cpal's public types, and that the first click still starts the sound. If not, I come back before choosing something else.

## 5. Compatibility

| Format | Now | New | When |
| --- | --- | --- | --- |
| Scene | 10 | 11 | Only for files with a non-default shadow setting or driven movement. Others keep their number and bytes |
| Commands | 6 | 7 | New optional lists and `AnimateLamp`. Older commands stay valid. New fixture `commands-v7.json` |
| Blender package | 3 | 4 | Both sides must match, as before, so the add-on has to be updated together with Aether |

- **Public Rust types:** `Light`, `LinkedItem`, the package's `Object` and three `ClipEdit` variants get fields. Code that builds them field by field has to add them.
- **Look of existing scenes:** lamps cast shadows from now on. A light inside a closed lampshade gets dark, as in Blender. `casts_shadow: false` brings back the old look.
- **Files:** USD `inputs:shadow:enable`; glTF `extras`, as for area lights; FBX as `CastShadows`, checked against the sample files of ufbx.
- **Dependencies:** no new crates.

## 6. Affected crates

| Crate or folder | Change |
| --- | --- |
| `aether_core` | `Light`, `LinkedItem`, `AnimateLamp`, versions, validation |
| `aether_dcc` | `ClipEdit`, glTF extras |
| `aether_render`, `shaders` | Atlas, choice of tiles, culling, sampling, statistics |
| `aether_interchange` | Package 4, checksums, conflicts, USD, FBX |
| `aether_ui`, `aether_editor` | Light section, key buttons, shared timeline, driven movement |
| `aether_agent` | Guidance, fixture, tests |
| `aether_platform`, `aether_vm`, CI | Audio on the web, browser test |
| `integrations/blender` | Shadow settings, `driven`, take over and give back |

## 7. Steps

Each step ends with its tests, clippy and the WASM check.

1. Browser error: failing test first, then the fix.
2. Shadow settings: component, versions, files, inspector, Blender.
3. Shadows: spot, then point, then area; then fog, soft edges, reuse of tiles, and measurements.
4. Keys: commands, then `AnimateLamp`, then the editor.
5. Driven movement: D2, then showing it, then taking over and giving back.
6. Documentation: `README.md`, `ARCHITECTURE.md`, `DCC_SPEC.md`, `RENDER_SPEC.md`, `ROADMAP.md`, the add-on's README, ADR 0018 (lamp shadows), ADR 0019 (driven movement) and the engineering state.

## 8. Acceptance and tests

| Criterion | Test |
| --- | --- |
| A wall blocks spot, point and area lights, on all tiers | `aether_render/tests/lamps.rs`: light behind a wall is 0, beside it unchanged |
| No seams between the faces of a point light, and no false shadows on lit surfaces | The same file, a light in the middle of a room |
| Area lights have soft edges that widen with distance | Width of the edge at two distances |
| `casts_shadow: false` looks as before | Picture equal to one without shadows, reflections included |
| Brightness stays as in Blender | `lamps_are_as_bright_as_in_blender`, unchanged |
| More lamps than tiles: stable and counted | 100 lamps, camera moving slightly |
| No allocations in a steady frame | The existing allocation tests, with shadows |
| Old scenes, commands and links load and save unchanged | Compatibility tests with the old fixtures |
| Keys: set, change, move, delete, play, undo, redo | `aether_core` and `aether_animation` tests, and the UI logic |
| Keys from Aether arrive in Blender and come back | `blender_program.rs` |
| Constraint, driver, moving parent and NLA: follow, conflict, take over, give back | `blender_program.rs`, comparing world places at several frames and the restored state |
| Scrubbing in Blender makes no edits | `the_live_link_stays_calm_while_time_passes`, unchanged |
| The web game ends without errors under both autoplay rules | New test in `aether_vm` and the CI step. It must fail without the fix |

Speed: `speed.rs` before and after on this computer, with profile, scene and spread. Goal: no measurable change without lamps. The cost with 40 lamps is reported, not promised.

## 9. Platforms

| Target | Plan |
| --- | --- |
| Windows, native | All tests, and the editor by hand |
| Web | WASM check; the game in the installed Chrome and in Chromium 1260, with a picture of the shadows |
| Linux | Compile check here; tests run in CI |
| Android | Tier 0 like the web; emulator if it starts here, otherwise BLOCKED |
| macOS, iOS | BLOCKED here; CI builds and tests macOS |
| Blender 4.5 and 5.2 LTS | BLOCKED, because no more Blender versions are downloaded |

## 10. Risks

| Risk | Answer |
| --- | --- |
| Many lamps with moving casters are slow | Budget by tier, smaller tiles, reuse. Measured before it counts as done |
| False shadows or gaps at contact | Offset along the normal by texel size, as for the sun, and tests at flat angles |
| 64 MiB more graphics memory for each view | Created only when a lamp casts shadows. Two open views need two |
| Taking over damages a Blender file | Mutes and never deletes, keeps the old action, restores exactly, refuses library data, tested |
| Keys converted for a moving parent are only exact on whole frames | One key per frame, as the add-on does today |
| The atlas passes change frame timing on weak phones | Tier 0 budget is small; `casts_shadow` turns it off |

**Rollback.** Each step stands alone. Shadows can be turned off per light. Files that use none of the new settings stay readable by 0.5.0 if they were before.

Much uncommitted work lies in this folder, and a reset lost some of it on 2026-12-30. A commit before step 1 would protect it.

## 11. Not included

- Ray traced lamp shadows, coloured shadows, shadows of Gaussian splats
- Keys for `casts_shadow` and `radius`, and a curve editor
- Movement of meshes and empties from Blender as clips
- A report to cpal, unless wanted

## 12. Decisions for the owner

1. **Shadows in existing scenes.** Recommended: on for every lamp, like Blender and OpenUSD. Alternative: off in files from before version 11.
2. **Versions and public types** as in section 5. Recommended: yes.
3. **Driven movement.** Recommended: Blender leads, and "Take over" mutes and can be given back. Alternative: show it only, with no way to take over.
4. **A commit of the current work** before step 1. Recommended: yes.

## 13. Results

**Browser error.** cpal drops the promise of `AudioContext.resume()`, which is rejected when the context closes. `aether_platform::audio` now handles it, and the test runner also counts errors while a game ends. One error per browser before, none after.

**Tests.** `cargo fmt --all -- --check`, `cargo check --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and clippy for `wasm32-unknown-unknown` with the player and the editor: PASS. `cargo test --workspace --no-fail-fast` with Blender 5.3 and Chromium: 594 passed, 0 failed, 15 ignored (measurements, or a sound card is needed). Before this task: 570.

One existing test changed its data: the package in `aether_cli` says format 4, because packages of other formats are refused by design.

**Speed.** Release, 1920 x 1080, 400 shapes and 40 lamps, radius 0, one run, GPU time in ms, without and with lamp shadows:

| | Tier 0 | Tier 1 | Tier 2 | Tier 1, distance fields |
| --- | --- | --- | --- | --- |
| RTX 4060 Laptop | 2.51 / 3.03 | 2.77 / 3.08 | 10.94 / 11.37 | 3.36 / 3.74 |
| Intel UHD | 84.3 / 109.1 | 68.6 / 80.4 | 201.7 / 221.3 | 80.3 / 92.6 |

Graphics memory: 16 MiB more on Tier 0, 64 MiB on the others.

**Without a graphics card** the shadows are expensive. In QEMU with llvmpipe, a scene with three lamps, some of them soft, needs 342 ms of graphics work per frame with lamp shadows and 131 ms without: 4.1 and 9.5 FPS. It misses the limit of the profile (7 FPS) with them, and the one for slow frames in both cases. One run each.

**Not done or not checked**
- The editor was not looked at in a real window; its parts are tested without one.
- The speed of soft shadows was not measured apart from the above.
- Blender 4.2, 4.5 LTS and 5.2 LTS, macOS, iOS and real phones: see the platform matrix.
- Nothing was reported to cpal.
