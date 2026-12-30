# Fast and bright distance fields, light that suits the device, versions, keys for shapes

Request: `prompts/NEW_TASK.md`. Class: mixed (performance, feature, compatibility). Four slices.

Status: done and verified locally on 2026-12-30. Not committed.

## Baseline (2026-12-30, RTX 4060 Laptop, 1920 x 1080, before any change)

GI pass with distance fields: 2.02 ms (400 shapes), 1.80 ms (200 detailed balls). ReSTIR: 8.53 / 10.76. SSGI: 0.70 / 0.71. Intel UHD with distance fields: 38.2 / 54.5.

## Research (accessed 2026-12-30)

- Lumen: [performance guide](https://dev.epicgames.com/documentation/en-us/unreal-engine/lumen-performance-guide-for-unreal-engine). Quality levels follow the device, and the lowest one turns Lumen off. So an engine may do less than a scene asks for.
- Shorter ways through fields: [Keinert et al. 2014, Enhanced Sphere Tracing](https://diglib.eg.org/handle/10.2312/stag.20141233.001-008), steps that are longer than the distance and are taken back if they went too far. Its abstract gives no numbers, so whatever is used here is measured.
- Noise: [Wolfe et al. 2021, Spatiotemporal Blue Noise Masks](https://arxiv.org/abs/2112.09629). Samples that are spread well over time make averages over frames converge faster than independent ones.
- Rounding: [Vulkan float controls](https://docs.vulkan.org/refpages/latest/refpages/source/VkPhysicalDeviceFloatControlsProperties.html): how 32-bit numbers become 16-bit ones is up to the device unless a shader asks for a mode. An average over frames that is always rounded down would get darker. Hypothesis, to be measured.
- glTF keeps the weights of shapes as an [animation channel of its own](https://github.khronos.org/glTF-Tutorials/gltfTutorial/gltfTutorial_017_SimpleMorphTarget.html), as Aether's rig format already does.

No new dependency is needed.

## Design

| Slice | Design | Crates |
| --- | --- | --- |
| Distance fields | Measure where the time goes first. Then: fewer reads per step, no wasted steps, samples spread over time, and a filter that does not darken. ADR 0009 stays: thin and bent meshes use triangles. | render, shaders |
| Device | `Auto` picks distance fields on Tier 1 of a strong device, SSGI on Tier 1 of others, ReSTIR on Tier 2. Games treat the tier of a scene as the most it wants, not the least: a weak device uses its own tier. A saved setting, `adapt_to_device`, turns this off. The editor always does what was chosen. | core, runtime, ui, agent |
| Versions | Scenes: version 7, written only if a scene needs it, or else 6, so 0.3.0 opens all it can show and says clearly why it refuses others. Unknown choices in a file are an error instead of dropped silently: they mean a newer version (decided while building). Commands: version 3; agents may send the version that they were written for, and errors tell the version. A test fails if commands change without a new version. | core, agent, editor, cli |
| Shapes | `set_keys`, `remove_keys` and `move_keys` of `edit_clips` take shapes, too. The *Pose* tab shows a weight and a key button for each shape. The rig format holds such keys already. | dcc, core, animation, ui, editor |

Rejected: version 7 for every scene (0.3.0 would refuse files that it understands); measuring the frame rate and lowering quality while the game runs (pictures would differ from run to run, and tests, too); a command of its own for shapes (two commands for one kind of key).

## Acceptance criteria

1. GI pass with distance fields at most 1.4 ms in both scenes; brightness within that of ReSTIR against the reference; less noise than before, in numbers.
2. `Auto` and weak devices: decided in `aether_core`, tested there and with an exported package.
3. Scene and command versions: tests with fixtures and with files that are too new.
4. Keys for shapes: command, undo, save and load, preview, interface.

## Risks

- The filter is shared with ReSTIR and SSGI: their tests against the reference have to pass unchanged.
- Games on weak devices look different from before if their scene forces a tier. That is what was asked for; `adapt_to_device: false` brings it back.
- 0.3.0 no longer opens scenes with renderer settings. It ignored those settings before.
- Rollback: each slice can be reverted alone.

## Results

| Criterion | Result |
| --- | --- |
| 1. Distance fields | PASS: 1.25 and 1.15 ms (2.02 and 1.80 before), 1.40 ms at most in a warm computer. Noise 0.0144 (0.0228). Brightness 0.994 as shown; ReSTIR 1.008 |
| 2. Weak devices and `Auto` | PASS: tests in core and with an exported package; the failing Linux game went from 2.9 to 11.3 FPS |
| 3. Versions | PASS: scenes 6 or 7, commands 3, `command_version`, fixtures of versions 2 and 3 |
| 4. Keys for shapes | PASS: command, undo, save and load, preview, playing, sliders |

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --locked --workspace`, in four groups at once | PASS: 448 passed, 0 failed, 15 ignored |
| `cargo check --locked --workspace`, and of each app alone | PASS |
| `cargo clippy --locked -p aether_runtime -p aether_editor --target wasm32-unknown-unknown -- -D warnings` | PASS |
| `cargo check --locked -p aether_game --target aarch64-linux-android` | PASS |
| `cargo +1.95.0 check --locked --workspace` | PASS |
| `cargo test --release --locked -p aether_render --test speed -- --ignored --nocapture` | PASS |

Games on devices: [PLATFORM_MATRIX.md](../PLATFORM_MATRIX.md). Decisions: ADR 0012 to 0014.

## Left open

- The speed limit needs an RTX 4060, so CI does not check it.
- Weak devices are told apart by their kind, not by their speed.
- Keys of shapes have no curves of their own, like those of bones.
