# Aether Engine

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2024%20(1.96%2B)-orange.svg)](Cargo.toml)
[![CI](https://github.com/colddsam/Aether/actions/workflows/aether-ci.yml/badge.svg)](https://github.com/colddsam/Aether/actions/workflows/aether-ci.yml)

**Aether Engine** is a modular, cross-platform Rust game engine and editor built on `wgpu`. All six
phases of the [roadmap](ROADMAP.md) are implemented: an ECS core with command-bus undo/redo, a
dockable desktop/WebGPU editor, a built-in 3D modeling and sculpting studio, a GPU-driven tiered
renderer with 3D Gaussian Splatting, physics/spatial audio/Rhai scripting, multi-platform game
export, an integrated virtual device test harness, and a native Model Context Protocol (MCP) server
for AI agents.

## Table of Contents

- [Quick Start](#quick-start)
- [Agent-First MCP Server](#agent-first-mcp-server)
- [3D Studio](#3d-studio)
- [Rendering](#rendering)
- [Physics, Audio & Scripting](#physics-audio--scripting)
- [Exporting Games](#exporting-games)
- [Device & VM Lab](#device--vm-lab)
- [Workspace Structure](#workspace-structure)
- [Development & Verification](#development--verification)
- [Documentation & Policies](#documentation--policies)

---

## Quick Start

### Download

Unpack a file from the [releases](https://github.com/colddsam/Aether/releases) and start
`aether_editor`. Nothing else has to be installed: games are exported for every platform right
away and offline, and the [Device & VM Lab](#device--vm-lab) downloads what it needs by itself.

| System | Download | Notes |
| --- | --- | --- |
| Windows 10 / 11 (x64) | `aether-windows-x86_64.zip` | If SmartScreen warns: *More info* > *Run anyway* |
| Linux (x64) | `aether-linux-x86_64.tar.gz` | glibc 2.35+, such as Ubuntu 22.04, and a Vulkan driver |
| macOS 11+ (Apple and Intel) | `aether-macos-universal.tar.gz` | Run `xattr -dr com.apple.quarantine aether` in the folder you unpacked it to |

The warnings appear because the programs are not signed with a paid certificate. `SHA256SUMS.txt`
has the checksums of the downloads.

### Build from Source

- **Rust 1.96+** (Edition 2024)
- **WebGPU browser target (optional):** `rustup target add wasm32-unknown-unknown` and `cargo install trunk`
- **Linux desktop dependencies:** `libasound2-dev`, `libudev-dev`, `pkg-config`, `libxkbcommon-dev`, `libwayland-dev`, `libx11-dev`, `libvulkan-dev`

### Run the Editor

```sh
# Native desktop editor
cargo run --release -p aether_editor

# Native desktop editor with local MCP HTTP server (http://127.0.0.1:7878/mcp)
cargo run --release -p aether_editor -- --mcp-http

# Browser editor via WebGPU
cd apps/aether_editor && trunk serve --release
```

> The web build does not include the MCP server because browsers cannot accept inbound connections.

---

## Agent-First MCP Server

To let an MCP client launch and control the editor directly over stdio, register:

```sh
aether_editor --mcp-stdio
```

Exposed MCP tools:

- **Scene & Viewport:** `scene_inspect`, `scene_mutate`, `viewport_capture`
- **3D Studio:** `dcc_create_primitive`, `dcc_edit_mesh`, `dcc_sculpt_stroke`, `dcc_material_graph`, `dcc_export_glb`
- **Other 3D programs:** `asset_import`, `asset_export`, `asset_variants`, `asset_links`, `asset_reimport`, `asset_link_resolve`
- **Renderer:** `render_set_config`, `render_get_stats`, `render_import_3dgs`
- **Simulation & Gameplay:** `physics_add_body`, `audio_attach_source`, `script_attach`, `pie_control`
- **Build & VM Testing:** `build_export`, `vm_list_profiles`, `vm_setup`, `vm_test_run`

MCP over HTTP is **disabled by default**. When enabled with `--mcp-http`, it binds exclusively to
`127.0.0.1` and rejects browser requests carrying an `Origin` header (`403 Forbidden`). See
[SECURITY.md](SECURITY.md) for operational details.

---

## 3D Studio

Every shortcut has a corresponding button in the left tool shelf. While a modal tool follows the
cursor, left-click to confirm, right-click or `Esc` to cancel, press `X`/`Y`/`Z` to constrain to an
axis, or type an exact numeric value.

| Shortcut | Action |
| --- | --- |
| `Tab` | Toggle Object Mode / Edit Mode |
| `G`, `R`, `S` | Grab (move), rotate, scale |
| `E`, `I`, `Ctrl+B`, `Ctrl+R` | Extrude, inset, bevel, loop cut (scroll wheel adjusts segments/cuts) |
| `1`, `2`, `3` | Vertex, edge, face selection |
| `A`, `Alt+A`, `Ctrl+I`, `Ctrl +/-` | Select all, none, invert, grow, shrink |
| Drag, `Shift`, `Ctrl` | Box select, add to selection, remove from selection |
| `Alt+Click`, `Alt+Z` | Select edge loop, toggle X-ray |
| `X`, `M`, `Shift+N`, `U` | Delete, merge by distance, recalculate normals, UV unwrap |
| `[` and `]`, `Ctrl`, `Shift` | Sculpting: brush size, invert, smooth |
| `Right-click` or `Shift+A` (Node Editor) | Add shader node |
| `E`, `X` (Rig) | Add a bone to the chosen one, remove the chosen one |

**Rig** builds skeletons. **New skeleton** gives the selected mesh two bones and ties it to them with
automatic weights. Drag joints in the viewport, or type names, parents and places in the shelf; the
mesh keeps its shape meanwhile. After you add or move bones, press **Automatic weights** once more,
or choose **Weights** and paint: blue is not moved by the chosen bone, red follows it completely.
`Ctrl` inverts the brush and `Shift` smooths. Imported rigs can be edited in the same way: clips keep
their movement, and whatever hangs on a bone follows it.

**Pose**, in the same mode, records clips: make a **New clip**, choose a moment on the timeline, turn
or move bones in the viewport, and press `K` to set keys. **Auto key** sets them after each change.
Keys can be dragged along the timeline and removed with `X`. A pose without keys is only shown, never
saved. Agents and scripts of commands use `edit_clips`.

Shapes (morph targets) of imported models are listed below the bones, each with a slider for its
weight. Moving a slider sets a key at the chosen moment, or only shows the weight until you press `K`
if **Auto key** is off. **Key** in front of a name keeps the weight as it is, and **Unkey** removes
the key. The timeline highlights the keys of the shape that you changed last. The slider goes from 0
to 1; other weights from -10 to 10 can be typed.

### Moving lights and cameras

Choose a light or camera and press **Add keys** in the inspector under **Movement**. A timeline appears
at the lower end of the viewport. Choose a moment there, and click the diamond beside a setting, such as
the strength of a light, to set a key for it. A full diamond has a key at this moment; click it again to
remove the key. **Place** does the same for position and rotation. Once something has keys, changing it
sets a key at the chosen moment, and so does moving the light in the viewport. Settings without keys
change for all of the time. Drag keys along the timeline to move them, and press **Done with keys** at
the end. Everything can be undone. Agents use `animate_lamp` and `edit_clips`.

`dcc_export_glb` writes to an `exports/` folder beside the saved scene and never overwrites
existing files. Procedural materials are baked/exported as flat values.

---

## Exchanging Files with Other 3D Programs

**File > Import 3D file** adds a file to the scene as one undoable step. **Export scene as** and
**Export selection as** write it again. The command line and agents do the same:

```sh
aether convert robot.fbx robot.usdz
aether convert --variant /Car:color=red car.usda car.glb
aether convert --entity Wheel car.aether wheel.step
aether convert photo.exr photo.png
aether convert --unreal --force car.aether car.glb
```

Existing files are only replaced with `--force`. Whatever a format cannot hold is named, never
dropped in silence.

| Format | Import | Export | Limits |
| --- | --- | --- | --- |
| OpenUSD `.usd` `.usda` `.usdc` `.usdz` | Yes | Yes | See below |
| glTF `.gltf` `.glb` | Yes | Yes | Area lights are written as spot lights of 180°; no keys for their size |
| FBX `.fbx` | Binary and text | Binary | One animation layer; the last step of a shape |
| OBJ `.obj` with `.mtl` | Yes | Yes | No bones or movement; lines and curves are left out |
| STL `.stl` | Yes | Yes | Shape only |
| PLY `.ply` | Meshes, points, splats | Yes | One set of UVs, and colours of vertices, but no materials |
| Point clouds `.las` `.laz` | Yes | Yes | Up to 50 million points, shown as splats |
| Motion capture `.bvh` | Yes | Yes | One clip per file; `.fbx` and `.glb` hold several |
| MaterialX `.mtlx` | OpenPBR, Standard Surface, glTF PBR, USD preview surface | OpenPBR | Unknown nodes get usual values, and are named |
| Aether package `.aetherlink` | Yes | Yes | For the connectors. Keeps polygons, skeletons, clips, lights, physics, joints, soft bodies, characters, sounds and scripts |
| CAD `.step` `.stp` `.iges` `.igs` | Solids and trimmed surfaces | Solids with flat faces | Curved surfaces become triangles; no drawings, sizes or construction history |
| Images `.png` `.jpg` `.tif` `.exr` `.hdr` `.ktx2` | Yes | `aether convert` | Scenes hold 8 bits per channel, up to 8192 pixels a side. KTX2: BC7, ASTC 4x4 and plain 8-bit |

**OpenUSD** files keep their layers in the scene. Variants can be switched later in the inspector,
with undo, and edits made meanwhile stay. Exporting the imported object as OpenUSD writes only your
edits, as a new layer over the old ones, which go into a folder beside it (`.usdz` holds all in one
file). References, payloads, sublayers, instances, point instancers, skeletons, shapes and
animations are read. Edits of skeletons, moving points and shear cannot be written as such a layer;
the export says so. Scenes with OpenUSD files need Aether 0.5 or later.

Files that a model refers to are only read from its own folder and folders below. In browsers, a
file has to stand alone when it is imported, and formats that need several files, such as `.gltf`
with images, cannot be exported: use `.glb` or `.usdz`.

**Lights and cameras** go through glTF, FBX and OpenUSD: sun, point, spot and area lights, and
perspective and orthographic cameras with their near and far ends. Clips can also change their colour,
strength, angle and other settings, but only `.glb` files carry such keys. In FBX files, other
programs see round area lights as rectangles.

**Meshes** keep up to four sets of UVs, colours of vertices, and eight bones for each point in glTF, FBX
and OpenUSD. Materials can use the first two sets. **See-through materials** and materials with holes go
across too. In Aether, see-through surfaces are sorted for each pixel, so they can pass through each other.
They get fog and bounced light like other surfaces, and cast shadows that are as dark as they are opaque,
but not coloured. On Tier 1 and 2, smooth glass mirrors what the image shows, and the sky elsewhere.
On Tier 0, as in browsers and on phones, nothing has fog or bounced light, so glass mirrors the sky.

**Exports run in the background.** The status bar shows how far they are. Soft bodies are simulated for
Unreal, which takes a moment for large ones and can be cancelled there.

### Working with Blender

The **Aether Connector** is an add-on for Blender 4.2 and later. It sends scenes to the editor, brings
changes back, and keeps both in step while you work. Modifiers and shader nodes stay in Blender, and
physics and scripts stay in Aether. Lights and cameras come with all their settings and their movement.
If both sides changed the same thing, you choose which version
stays. What constraints, drivers or parents move in Blender is followed, until you press **Take over** in
the inspector. That mutes them in Blender, deletes nothing, and can be given back. Turn the link on in **File > Blender link…**; [the guide](integrations/blender/README.md) tells
how to install and use the add-on, and what goes across.

### Working with Unity and Unreal

**These two connectors have not been run inside Unity or Unreal yet**, only tested without them. Try
them on a copy of your project, and tell us what happens.

- **Unity 6.3 and 6.7 LTS:** a package makes prefabs of `.aetherlink` files, and keeps a scene in step
  with the editor in both directions, as with Blender and also at the same time. Joints, characters,
  cloth and sounds become Unity's own; scripts go along as text, and run in Aether only.
  [Guide](integrations/unity/com.colddsam.aether/README.md)
- **Unreal 5.8 and 5.9:** a plugin exchanges levels as `.glb` files through a folder of your project,
  and brings in Datasmith scenes with Unreal's own importer. Export with **For the Unreal connector**, and
  a new version only changes what changed in Aether: your edits in Unreal stay, and if both sides
  changed the same thing, you choose. Undo takes an import back. Joints of all kinds come along, and soft
  bodies as recordings. [Guide](integrations/unreal/README.md)

Both engines can also read the FBX files that Aether exports, and Unreal OpenUSD and glTF as well.

### Linked files

**File > Import and keep linked…** remembers where a `.blend`, `.fbx`, `.glb` or other 3D file came from,
and takes over later changes without touching your own edits. Scenes with links need version 0.6.0
or later.

---

## Rendering

Use the **Renderer** panel beside the inspector to switch quality tiers and inspect frame timings.
The tier, anti-aliasing and the kind of global illumination are saved with the scene, and exported
games start with them. These settings are not part of undo.

Exported games treat the chosen tier as the most that you want: weak devices, such as phones and
integrated GPUs, use a lower tier and cheaper light. Turn *Reflected light > Less on weak devices*
off to have the same everywhere. The editor always shows what you chose.

Scenes with renderer settings of their own need this version or a later one. Aether 0.3.0 still opens
all others, and refuses these instead of losing their settings.

| Tier | Requirements | Capabilities |
| --- | --- | --- |
| **0** | WebGPU (default in browsers and on integrated GPUs) | Clustered lighting, cascaded shadow maps, TAA |
| **1** | Indirect drawing | GPU-culled meshlets, visibility buffer, screen-space GI, GI from distance fields |
| **2** | Indirect drawing (default on discrete GPUs) | Meshlet LOD, ReSTIR GI, volumetric fog |

- Lights cast shadows on every tier. Turn them off with **Shadows** in the inspector of a light, and make
  them soft with **Softness**, which is the radius of the lamp in metres; area lights are as soft as they
  are large. There is room for 32 shadow maps on Tier 0 and 96 on the others. A spot light needs one (five
  if it is wider than 120°), a point light six and an area light five. If more are needed, the lights that matter least for the picture shine
  through things, and the **Profiler** says how many.
- On integrated GPUs, you can manually select **Tier 1** for screen-space reflected light.
- *Global illumination > Distance fields* also gathers light from what is not on the screen, on Tier 1
  and 2, and shows it in reflections. *Automatic* chooses it on Tier 1 of graphics cards, screen-space
  light on Tier 1 of other devices, and ReSTIR on Tier 2. Animated meshes block and reflect this
  light in the shape that they have at the moment. It costs about a sixth of ReSTIR and is as bright.
- GPU timestamp queries require hardware support and are unavailable in browsers. Reported memory
  reflects allocations tracked by the renderer.
- **3D Gaussian Splatting:** Use **File > Import Gaussian splats** to load `.ply` and `.splat`
  captures (base color only, unlit, no shadow casting; embedded in the `.aether` scene at ~45 MB
  per million splats).

Benchmark all available GPUs on your machine:

```sh
cargo test --release -p aether_render --test speed -- --ignored --nocapture
```

---

## Physics, Audio & Scripting

Try the bundled example by opening `examples/coin_hunt.aether`, selecting *View > Look through the
camera*, and clicking **Play** (`WASD` to move, `Space` to jump, `E` to drop crates, `Esc` to
release input).

- **Play-in-Editor:** Play, Pause, Step, and Stop controls sit in the top bar. Stopping restores
  scene state while preserving script edits.
- **Physics:** Add rigid bodies, soft bodies (cloth/jelly), character controllers, or joints from
  the inspector. Moving concave meshes are automatically split via convex decomposition.
- **Animation:** Import a character (`.glb`, `.fbx`, OpenUSD) with a skin or moving parts, select it, and choose a clip
  under *Animator* in the inspector. **Preview clip** shows it without changing the scene; in Play
  and in exported games it runs by itself. Scripts switch clips with a cross-fade:
  `animation.play(entity, "Run")`, `play_once`, `stop`, `set_speed`, `playing`, `time`, and
  `bone(entity, "Hand")` for the place of a bone.
  - *Shapes* (morph targets) have sliders in the inspector. Scripts use `animation.set_shape(entity,
    "Smile", 0.5)` and `shape`.
  - **Add component > Blend tree** mixes clips by parameters and in layers. Scripts set them with
    `animation.set(entity, "speed", 2.0)` and read them with `get`.
  - **Add component > Pull a bone** makes a hand or foot reach for an entity (inverse kinematics).
    `animation.set_pull(entity, 0.0)` lets go.
  - A child of a character can hang on one of its bones, such as a sword on a hand.
  - *Root motion* lets the clip move the entity or its character controller.
  - **Copy clips to ... from** makes the clips of another skeleton fit this one. Bones are matched by
    name.
  - Skinned meshes stay skinned when you add or remove points in the 3D studio, and `.glb` export
    keeps bones, weights, shapes and clips. glTF has no place for blend trees, inverse kinematics
    and root motion settings; the export names what it leaves out.
- **Spatial Audio:** Supports `.wav`, `.ogg`, and built-in synthesized presets with distance
  attenuation, stereo panning, Doppler shift, and reverb.
- **Scripting:** Write [Rhai](https://rhai.rs) scripts or build visual logic graphs in the *Script*
  tab using `on_start()`, `on_fixed_update(dt)`, `on_collision_enter(hit)`, and
  `on_key_pressed(key)`. Top-level variables belong to each entity (`this.name`). Saved desktop
  scenes mirror scripts into a sibling `scripts/` directory with live hot-reload.
- **Debug Overlays:** Toggle helper lines in the *View* menu to visualize colliders (green: awake,
  grey: asleep, blue: static, yellow: sensor), contacts, raycasts, audio ranges, and bones.

---

## Exporting Games

Use **File > Export project** in the editor or run the CLI directly to build standalone games with
all editor code stripped:

```sh
aether targets
aether build --target windows-x64 --release examples/coin_hunt.aether
```

Released copies of Aether come with a ready-made player for each platform, so exports only add the
game to it and need no tools. When you work from source (`cargo run --release --bin aether -- …`),
the player is compiled first, which needs these tools:

| Target | Output | Tools when working from source |
| --- | --- | --- |
| `windows-x64` | `.zip` | Rust (`cargo-zigbuild` + `zig` when cross-compiling) |
| `linux-x64`, `linux-arm64` | `.tar.gz` (glibc 2.28+) | `cargo-zigbuild` and `zig` |
| `web-wasm` | Web folder + `.zip` | `wasm-pack` |
| `android-apk` | `.apk` (ARM + x86) | Android NDK and `cargo-ndk` |
| `android-aab` | `.aab` for Google Play (ARM + x86) | Android NDK and `cargo-ndk` |
| `macos-universal` | `.app` (unsigned, except on Macs) | A Mac, or the `aether-release.yml` workflow |
| `ios-project` | Xcode project | None. Building the project needs a Mac with Xcode |

- Exports are written to an `export/` directory beside the scene; prepared assets are cached in
  `.aether/`. Set `AETHER_SOURCE` if the engine source directory has moved.
- Android apps are signed with your own key, which the first export creates:
  `%LOCALAPPDATA%\Aether\android-signing-key.pem` on Windows, `~/.local/share/Aether` on Linux and
  `~/Library/Aether` on Macs. **Keep a private copy:** without it, you cannot publish updates of
  your apps. `AETHER_ANDROID_KEY` names another place.
- `AETHER_PLAYERS` names another folder with players, which `aether build-players` makes.
- `.aab` files cannot be installed directly: upload them to Google Play, or test the `.apk`. The key
  that signs them is your *upload key*. Set an app ID of your own before the first upload, since it
  can never be changed.
- Images are compressed for the platform: BC7 for desktops and the web, ASTC for Android and iOS.
  Images whose sides are not multiples of 4 are widened to the next one. The export names images that
  visibly lose detail. Only images that would get larger, of a few pixels, stay as they are. Devices
  without the format get the images unpacked.
- Web builds require HTTPS and a WebGPU-capable browser.

---

## Device & VM Lab

The **Device & VM Lab** tab (and `aether test` CLI) builds a scene, runs automated playtests across
target profiles, and records frame times, memory usage, errors, and screenshots.

```sh
aether profiles
aether test --profile web-desktop-webgpu examples/coin_hunt.aether
aether setup            # Optional: install everything ahead of time
aether setup --remove   # Delete it again
```

| Profile | Runtime | Notes |
| --- | --- | --- |
| `linux-low-end-4gb` | QEMU (CPU software rendering) | On Macs, QEMU has to be installed by hand |
| `linux-mid-venus-vulkan` | QEMU with host GPU passthrough | Linux hosts only |
| `android-mid-arm64` | Android Emulator | Uses x86_64 system image on PC hosts |
| `web-desktop-webgpu`, `web-mobile-throttled` | Chromium via Playwright | Throttled profile constrains main-thread CPU |

The first test on a device downloads its tools from their official places, checks them against
fixed checksums and keeps them in a folder of their own (`aether-tools/setup`, beside the folder of
the signing key). It asks at most two things:

- **Google's licence** for the Android tools has to be accepted once. If you have a complete Android
  SDK already, it is used and never changed.
- **Windows** asks for permission if its *Hypervisor Platform* is turned off, and may need a restart.
  If virtualization is turned off in the BIOS, only you can turn it on there.

Benchmark history is saved in `.aether/benchmarks.json`. Frame times >10% slower than the median of
the last five passing runs are flagged and re-verified.

---

## Workspace Structure

| Crate / App | Responsibility |
| --- | --- |
| `crates/aether_core` | ECS scene graph, hierarchy, `EngineCommand` bus, undo history, `.aether` serialization |
| `crates/aether_asset` | Meshes, images, compressed textures, material graphs, rigs, `.aetherpak` packaging |
| `crates/aether_dcc` | Half-Edge/BMesh modeling, sculpting, UVs, rigging, PBR node graphs, `.glb` import and export |
| `crates/aether_interchange` | Files of other 3D programs: OpenUSD, FBX, OBJ, CAD, point clouds, materials, images |
| `crates/aether_render` | Tiered `wgpu` renderer (`shaders/` holds WGSL shaders) |
| `crates/aether_physics` | Rigid/soft bodies, characters, joints, convex decomposition |
| `crates/aether_animation` | Clips, blend trees, inverse kinematics, root motion, shapes, skinning |
| `crates/aether_audio` | Audio mixer, synthesizer, 3D spatial sound |
| `crates/aether_script` | Rhai scripting engine and visual logic graphs |
| `crates/aether_game` | Shared gameplay runtime for Play-in-Editor and exported games |
| `crates/aether_build` | Asset preparation and multi-platform game exporter |
| `crates/aether_setup` | Downloads and installs the tools that virtual devices need |
| `crates/aether_vm` | Virtual device runners, automated tests, regression history |
| `crates/aether_ui` | Editor panels, viewport, and gizmos |
| `crates/aether_agent` | Agent tools and MCP server |
| `crates/aether_platform` | Platform-abstracted clock, background tasks, and filesystem I/O |
| `apps/aether_editor` | Interactive desktop & WebGPU editor |
| `apps/aether_runtime` | Lightweight standalone game player |
| `apps/aether_cli` | `aether` command-line tool |

All scene mutations flow through `EngineCommand` on the `CommandBus`; direct mutation methods on
`Scene` are private to `aether_core`.

---

## Development & Verification

```sh
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --target wasm32-unknown-unknown -- -D warnings
```

> Renderer tests require a GPU or software `wgpu` adapter.

---

## Documentation & Policies

- [ARCHITECTURE.md](ARCHITECTURE.md) — Crate graph and data flow
- [ROADMAP.md](ROADMAP.md) — Phase breakdown and milestones
- [RELEASE.md](RELEASE.md) — Release notes and release process
- [SECURITY.md](SECURITY.md) — Vulnerability reporting and security architecture
- [TERMS_AND_CONDITIONS.md](TERMS_AND_CONDITIONS.md) — Terms and conditions of use
- [LICENSE](LICENSE) — MIT License
