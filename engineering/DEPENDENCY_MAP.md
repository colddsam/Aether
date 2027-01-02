# Aether Dependency Map

Verified 2026-12-29 at commit `731823d` plus the uncommitted skeletal animation changes, from the Cargo manifests and `cargo tree --locked`.

## Workspace graph

16 library crates and 3 apps. The graph is acyclic (Cargo enforces this). "Depends on" lists direct, normal dependencies on the native host.

| Crate | Owns | Depends on |
| --- | --- | --- |
| `aether_asset` | Triangle meshes, rigs, images, compressed textures (BC7, ASTC, KTX2), material graphs and their WGSL compiler, `.aetherpak` | none |
| `aether_platform` | Clock, background tasks, files and dialogs, watched folders, processes, memory maps, audio output | none |
| `aether_dcc` | BMesh kernel, modeling operators, sculpting, UVs, rigging, `.glb` | asset |
| `aether_core` | Scene (`hecs`), components, `EngineCommand`, `CommandBus`, undo, `.aether` documents, splats | asset, dcc (only with `editing`) |
| `aether_interchange` | OpenUSD, FBX, OBJ, STL, PLY, LAS/LAZ, BVH, MaterialX, STEP, IGES, glTF with separate files, images; never in games | asset, core (with `editing`), dcc |
| `aether_render` | Renderer tiers, render graph, meshlets, GI, splat drawing | core |
| `aether_physics` | XPBD bodies, joints, cloth, characters, convex decomposition | core |
| `aether_animation` | Clips, blend trees, inverse kinematics, root motion, shapes, skinning | core |
| `aether_audio` | Mixer, synthesizer, spatial sound | core, platform |
| `aether_script` | Rhai engine, visual scripts, keyboard state | animation, audio, core, physics, platform |
| `aether_game` | Tick order, play state, package reading, telemetry, autoplay | animation, audio, core, physics, script |
| `aether_setup` | Verified downloads of test tools | platform |
| `aether_build` | Cooking, exporters, APK writing and signing (native only) | core, game, physics, platform, render, script |
| `aether_vm` | QEMU, Android and browser runners, history (native only) | build, core, game, platform, setup |
| `aether_ui` | egui panels, viewport tools, gizmos | animation, core, game, interchange, physics, render, script |
| `aether_agent` | MCP tools and server (server is native only) | audio, build, core, interchange, physics (records soft bodies), platform, script, vm |
| `aether_editor` | Desktop and browser editor | agent, animation, audio, build, core, game, interchange, physics, platform, render, setup, ui, vm |
| `aether_cli` | `aether` command | audio, build, core, interchange, physics, setup, vm |
| `aether_runtime` | Player inside exported games (library name `aether_player`) | core, game, platform, render |

## Feature flags

- `editing` (`core`, `physics`, `render`, `platform`): modeling, dialogs and folder watching. Games leave it out. `games_contain_no_editor` in `crates/aether_build/tests/cook.rs` checks this for Windows, web and Android.
- `schema` (`asset`, `dcc`, `core`): JSON Schema for MCP tools.
- `telemetry` (`runtime`): once-per-second reports for tests.
- Cargo unifies features across the workspace, so CI also checks each app alone.

## Main data flow

- Edit: UI, console, MCP or script -> `EngineCommand` -> `CommandBus::dispatch` -> `Scene` -> undo history and log.
- MCP: server thread -> `AgentQueue` -> `App::poll_agents` on the main thread -> the same bus.
- Play tick (`Game::tick`): physics sync -> animation sync -> scripts -> animation -> root motion -> attachments -> physics step -> touches. `CommandBus::simulate` then writes the result.
- Exchange: file -> neutral `Model` -> one `EngineCommand::Batch`, and `Scene` -> `Model` -> files (`aether_interchange`).
- Export: `SceneDocument` -> `cook` -> `.aetherpak` -> ready-made or compiled player -> archive.

Only `simulate` and `place` change the scene without a command. Both work in play mode only, and ending play restores the scene. `preview` changes only the triangles that are shown, outside play mode.

## Compatibility surfaces

| Surface | Where | Version |
| --- | --- | --- |
| `.aether` scene (JSON) | `aether_core::document` | 12, reads 1 to 12; files say the oldest version that has all they need: 6, 7 with `rendering`, 8 with OpenUSD layers, 9 with links, 10 with spot or area lights, `far`, `ortho_height` or keyed settings, 11 with lights that cast no shadow or have a radius, or links with driven movement, 12 with more than one set of UVs, colours of vertices, more than four bones per point, or materials that are not opaque (ADR 0012, 0015 to 0022) |
| Packages and routes of the link | `aether_interchange::link`, `aether_agent::blender` | format 6, reads 4 to 6 and answers in the format it was asked with; protocol 1 (ADR 0020, 0024) |
| List of actors beside `.glb` files of Unreal | `aether_interchange::unreal` | 2, reads 1 and 2; 2 adds joints, and whether the whole level was loaded (ADR 0026) |
| Notes beside `.glb` files for Unreal, `<name>.aether.json` | `aether_interchange::for_unreal`, `files.py` of the plugin | 1 (ADR 0023) |
| What was agreed, in `Content/Aether/.state` of Unreal projects | `files.py`, `bring.py` of the plugin | 1 |
| Rig in scenes and games | `aether_asset::rig` | 4, reads 1 to 4; written as 3 or older without more than four bones per point |
| `.aetherpak` archive | `aether_asset::pak` | 1, no older versions; images may be KTX2 since 2026-12-30 |
| `EngineCommand` JSON | `aether_core::command` | 8 (`EngineCommand::VERSION`, told by `scene_inspect`), `deny_unknown_fields`; the schemas of versions 1 to 8 are fixtures in `aether_agent/tests/data`, and a change without a new version fails a test (ADR 0012) |
| MCP tools (25) | `aether_agent::server` | unversioned |
| Script API | `aether_script::api` | unversioned |
| Telemetry JSON lines | `aether_game::telemetry` | unversioned |
| `.aether/benchmarks.json` | `aether_vm::history` | 1 |

## Key external dependencies

`Cargo.lock` has 613 packages, 596 of them from crates.io.

| Area | Crates |
| --- | --- |
| Graphics | `wgpu` and `naga` 30.0.2 |
| UI and windows | `egui`/`eframe` 0.38.1, `egui_dock` 0.23, `winit` 0.30.13, `rfd` 0.15.4 |
| Scene | `hecs` 0.11.4, `glam` 0.34.4 |
| Audio | `cpal` 0.18.2, `rtrb`, `hound`, `lewton` 0.10.2 |
| Scripts | `rhai` 1.28.0 with its `internals` feature, which has no stability promise |
| Agent | `rmcp` 3.17.0, `axum` 0.8.9, `tokio` 1.55.1 |
| Signing | `rsa` 0.10.0 |
| Exchange (editor and tools only) | `openusd` 0.9 (MIT), `las` 0.11 with `laz` (MIT, Apache-2.0), `roxmltree` 0.21 (MIT or Apache-2.0), `image` with TIFF, EXR and HDR |

`wgpu`, `naga`, `egui-wgpu`, `eframe` and `egui_dock` have to be upgraded together.

### Advisories (OSV, queried 2026-12-29)

No known vulnerabilities. Six packages are marked unmaintained:

| Package | Comes from | In exported games |
| --- | --- | --- |
| `chrono` 0.4.46 | `rmcp` | no |
| `paste` 1.0.15 | `egui_dock` | no |
| `ttf-parser` 0.25.1 | `sctk-adwaita` (Wayland window frames) | yes, on Linux |
| `zvariant`, `zvariant_derive`, `zbus_names` | `zbus`, `ashpd` (Linux dialogs) | no |

### Licences

Declared licences are mostly MIT, Apache-2.0, BSD, ISC, Zlib and Unicode. One package is MPL-2.0+, and bundled fonts use OFL-1.1 and the Ubuntu font licence. No automated licence check exists.

## High-risk seams

1. `CommandBus::changed` refreshes the whole scene after every command. See F1 in `BASELINE.md`.
2. `Scripts::tick` swaps the bus, physics, animations and audio into a shared host and back.
3. Scripts and `.aether` files are mirrored in a `scripts/` folder; if they differ, the folder wins.
4. Android signing, binary manifests, App Bundles and ZIP alignment are hand-written in `aether_build::apk`; the texture encoders in `aether_asset::texture`.
