# Aether Engine

A Rust game engine and editor. All phases of [the roadmap](ROADMAP.md) are in place: the core,
the editor, a 3D studio for modeling, sculpting, UVs and node materials, a GPU-driven renderer,
physics, sound and scripts, exports of finished games, tests on virtual devices, and an MCP server
for agents.

## Run

```sh
cargo run --release -p aether_editor                  # desktop
cargo run --release -p aether_editor -- --mcp-http    # with MCP at http://127.0.0.1:7878/mcp
cd apps/aether_editor && trunk serve --release        # browser with WebGPU
```

The web version needs `rustup target add wasm32-unknown-unknown` and `cargo install trunk`.
It has no MCP server, because a web page cannot accept connections.

To let an MCP client start the editor itself, register the command
`aether_editor --mcp-stdio`. The tools are `scene_inspect`, `scene_mutate`,
`viewport_capture` and, for the 3D studio, `dcc_create_primitive`, `dcc_edit_mesh`,
`dcc_sculpt_stroke`, `dcc_material_graph` and `dcc_export_glb`, and for the renderer
`render_set_config`, `render_get_stats`, `render_import_3dgs`,
`physics_add_body`, `audio_attach_source`, `script_attach` and `pie_control`, and for finished games
`build_export`, `vm_list_profiles` and `vm_test_run`. MCP over HTTP is off unless you turn it on; it
listens on this computer only and refuses requests from web pages, but any local program can use it.

## 3D Studio

Every shortcut also has a button in the shelf at the left. While a tool follows the mouse, click to
confirm, right-click or Esc to cancel, X/Y/Z to stay on an axis, or type an exact value.

| Keys | Action |
| --- | --- |
| Tab | Object mode / Edit mode |
| G, R, S | Grab, rotate, scale |
| E, I, Ctrl+B, Ctrl+R | Extrude, inset, bevel, loop cut (the wheel sets segments or cuts) |
| 1, 2, 3 | Select vertices, edges, faces |
| A, Alt+A, Ctrl+I, Ctrl +/- | Select all, none, inverted, more, less |
| Drag, Shift, Ctrl | Select by rectangle, add, remove |
| Alt+click, Alt+Z | Select an edge loop, X-ray |
| X, M, Shift+N, U | Delete, merge by distance, recalculate normals, unwrap |
| [ and ], Ctrl, Shift | Sculpting: brush size, invert, smooth |
| Right-click or Shift+A in the node editor | Add a node |

`dcc_export_glb` writes to an `exports` folder beside the saved scene and never overwrites a file.
Procedural materials are exported as plain values.

## Rendering

The **Renderer** panel beside the inspector chooses the settings and shows what they cost. These
settings last until the editor closes; fog belongs to the scene and is saved with it.

| Tier | Needs | Adds |
| --- | --- | --- |
| 0 | WebGPU; always used in browsers, and chosen by itself on integrated GPUs | Clustered lights, cascaded shadows, temporal anti-aliasing |
| 1 | Indirect drawing | Meshlets culled on the GPU, a visibility buffer, screen-space reflected light |
| 2 | The same; chosen by itself only on discrete GPUs | Levels of detail, ReSTIR reflected light, volumetric fog |

On integrated GPUs, pick Tier 1 in the panel to get reflected light. On an Intel UHD it ran as fast
as Tier 0 or up to a quarter slower.

GPU times need a device with timestamps and are not available in browsers. The memory shown is what
the renderer has allocated itself, because `wgpu` cannot tell how much the card has.

**File > Import Gaussian splats** loads captures in `.ply` and `.splat` files. They show their base
colours only, are not lit, cast no shadows, and are stored inside the scene file, which takes about
45 MB per million splats.

To measure frames on every GPU of the computer:

```sh
cargo test --release -p aether_render --test speed -- --ignored --nocapture
```

## Physics, sound and scripts

Open `examples/coin_hunt.aether`, choose *View > Look through the camera* in the viewport and press
Play. Walk with WASD, jump with Space, and drop crates with E.

- **Play, Pause, Step and Stop** are at the top. Stop restores the scene, except for changes to
  scripts. While the scene plays, keys go to the game; Esc takes them back.
- **Physics:** *Add component* in the inspector adds a rigid body, a soft body (cloth or jelly), a
  character or a joint. The collider follows the mesh; moving bodies with hollows are split into
  convex pieces.
- **Sound:** `.wav` and `.ogg` files or built-in synthesized presets, with distance, panning, Doppler
  effect and reverb.
- **Scripts** are written in [Rhai](https://rhai.rs) or built from nodes in the *Script* tab. They
  define any of `on_start()`, `on_fixed_update(dt)`, `on_collision_enter(hit)` and
  `on_key_pressed(key)`. Variables outside of functions belong to each entity: use them as
  `this.name`. On desktop, the scripts of a saved scene are also files in the `scripts` folder beside
  it. Edit them in any editor, and the running game switches over and keeps its variables.
- **Helper lines** in the *View* menu show colliders (green is awake, grey is asleep, blue is fixed,
  yellow is a sensor), contacts, script raycasts and the reach of sounds.

Limits: very fast small bodies can pass through thin ones, runs are only repeatable on the same kind
of computer, and there are no breakpoints for scripts.

## Export games

*File > Export project* packs the open scene as a game, without any editor code. The same works
without the editor:

```sh
cargo run --release --bin aether -- targets       # platforms, and the commands for missing tools
cargo run --release --bin aether -- build --target windows-x64 --release my_game.aether
```

| Target | Result | Needs |
| --- | --- | --- |
| `windows-x64` | `.zip` | Rust; on other systems also `cargo-zigbuild` and `zig` |
| `linux-x64`, `linux-arm64` | `.tar.gz` for glibc 2.28 or later | `cargo-zigbuild` and `zig` |
| `web-wasm` | A folder for a web server and a `.zip` | `wasm-pack` |
| `android-apk` | `.apk` for ARM and x86, signed for testing only | Android SDK and NDK, Java, Gradle, `cargo-ndk` |
| `macos-universal` | `.app` | A Mac |
| `ios-project` | Xcode project | A Mac and an Apple certificate to install the app |

- The result goes to an `export` folder beside the scene. Prepared assets are kept in `.aether`.
- Exporting compiles the player from this source folder. Set `AETHER_SOURCE` if it was moved.
- Without a Mac, run the workflow `aether-release.yml` on GitHub. **It and the macOS and iOS exports
  have never been run.**
- Web games need HTTPS and a browser with WebGPU. Phones have no touch controls yet.

## Test games on virtual devices

The **Device & VM Lab** tab builds the game, lets it play by itself on the chosen devices, and shows
frame rates, memory, errors and a screenshot. `aether test` does the same:

```sh
cargo run --release --bin aether -- profiles
cargo run --release --bin aether -- test --profile web-desktop-webgpu my_game.aether
```

| Profile | Runs in | Good to know |
| --- | --- | --- |
| `linux-low-end-4gb` | QEMU, drawn by the processor | Run `aether prepare-linux` once. Without virtualization it is many times slower. If a result says so on Windows, turn on *Windows Hypervisor Platform* |
| `linux-mid-venus-vulkan` | QEMU with the real graphics card | Only on Linux hosts |
| `android-mid-arm64` | Android's emulator | PCs run an x86_64 system, because ARM would be too slow |
| `web-desktop-webgpu`, `web-mobile-throttled` | Chromium through Playwright | The second slows down the main thread only, not the graphics |

- Results are remembered in `.aether/benchmarks.json` beside the scene. A game counts as slower if
  its frames take over 10% longer than the median of the last five runs that passed. It is then
  tested once more, in case the computer was busy.
- On `linux-low-end-4gb` and `android-mid-arm64` the speed of the same game varied by a third between
  runs, so "slower" only means something there if it stays that way.
- Browsers stop at the refresh rate of the screen, so a game only shows up as slower there once it
  drops below that.
- Graphics memory is what the renderer has allocated. Memory of web games does not include the
  browser.

## Structure

- `crates/aether_core`: scene (ECS and hierarchy), commands, undo history, scene files
- `crates/aether_asset`: triangle meshes, pictures, material graphs and the `.aetherpak` format
- `crates/aether_dcc`: meshes, modeling, sculpting, UVs, material graphs and `.glb` files
- `crates/aether_render`: `wgpu` renderer; its shaders are in `shaders/`
- `crates/aether_physics`: rigid and soft bodies, characters and joints
- `crates/aether_audio`: sound mixer, synthesizer and spatial sound
- `crates/aether_script`: Rhai scripts and logic graphs
- `crates/aether_game`: play mode, shared by the editor and exported games
- `crates/aether_build`: prepares assets and builds games for each platform
- `crates/aether_vm`: virtual devices, tests and their history
- `crates/aether_ui`: editor panels and gizmos
- `crates/aether_agent`: agent tools and MCP server
- `crates/aether_platform`: clock, background tasks and file access
- `apps/aether_editor`: the editor
- `apps/aether_runtime`: the player that exported games consist of
- `apps/aether_cli`: the `aether` command

Scenes can only be changed by dispatching an `EngineCommand` to the `CommandBus`; the mutating
methods of `Scene` are private to `aether_core`.

## Check

```sh
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --target wasm32-unknown-unknown -- -D warnings
```

The renderer tests need a GPU or software adapter.
