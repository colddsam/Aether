# Lights and cameras between Blender and Aether

- Status: done, not committed
- Class: bug
- Builds on: [Blender connector](2026-12-31-blender-connector.md)

## Request and cause
Lights and cameras arrived as empties, in exchanges with Blender and from `.glb` files. The causes, all confirmed by failing tests first:

| Where | Cause |
| --- | --- |
| `aether_connector/reader.py`, `writer.py` | Never read or wrote the settings; new lights became empties |
| Same, places | Every object was turned to have Y up. Lights and cameras look along their own -Z in both programs, so they would have looked 90 degrees wrong |
| `link/package.rs`, `state.rs` | No place for the settings, and no checksum, so edits were not noticed |
| `link/receive.rs` | Any light made an entity count as part of the game, so lights deleted in Blender would have stayed |
| `aether_dcc/src/glb.rs` | Skipped them. Worse: Blender marks `KHR_lights_punctual` as required, so a `.glb` with any light was **refused as a whole** |

## Decisions
- Fields `light` and `camera` of objects hold the components of scenes and are merged like the others.
- Package format 2 (ADR 0016). No release had format 1.
- Strength: sun 1:1, point and spot W / 4π, area W / π, with exposure, temperature and lights without normalizing. The shader divides by π like Blender does. glTF: 683 lumens per watt, as in Blender's exporter.
- Without a range, a light ends where it is weaker than 0.01 (1 to 1000 m).
- The add-on writes only what differs. Spots and areas stay what they are.
- Moving lights and cameras in `.glb` files hang on their bone (`Attachment`).
- `gltf` got its feature `KHR_lights_punctual`; no new dependency.

## Limits
- Aether has no spot or area lights, no far end and no orthographic cameras. Those settings stay in Blender, and spots, areas and flat cameras are named in a note.
- An object of Blender is one thing. A light that Aether puts on a mesh or an empty stays in Aether, and one that is removed in Aether stays in Blender; both are named.
- Movement of lights and cameras is not part of the link, like that of other objects.
- FBX and OpenUSD still use a range of 10 m if a file has none. FBX still leaves out lights on moving objects, with a warning.
- glTF files whose lights ignore the units of the standard look dark.

## Results (Windows, Blender 5.3.1, 2027-01-01)
| Check | Result |
| --- | --- |
| New tests before the fix: 2 in `aether_core/tests/commands.rs`, 2 in `aether_agent/tests/blender_program.rs` | FAIL, as expected. The 4 in `aether_interchange/tests/link.rs` need the new fields to compile |
| `cargo test --locked --workspace` in three parts (`--lib --bins`, `--doc`, `--test '*'`), with `AETHER_BLENDER` and `BLENDER_USER_RESOURCES` | PASS: 548 passed, 0 failed, 15 ignored, none skipped |
| `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo check --locked` of the workspace, editor, command line and runtime | PASS |
| `wasm32-unknown-unknown`: check of the runtime, clippy of the editor | PASS (compiled, not run) |
| Add-on: `extension validate`, `build`, `install-file` into an empty profile | PASS |
| Throwaway probe in Blender: 16 kinds of light settings, 18 of cameras against `view_frame`, places | PASS |

Not done: other versions of Blender, Linux, macOS, running in a browser, comparing rendered pictures side by side, looking at both windows by hand.

## Review
- Untrusted files: numbers that are not finite or out of bounds are cut or refused; lights that make no sense are left out. Lights are looked up in a list, not with `Node::light`, which searches it each time and can panic.
- No code in the render loop or physics tick changed.
- API: `GlbFile` got `warnings`; `GlbNode` got `light`, `camera` and `bone`. Scene and command formats are the same.
