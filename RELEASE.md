# Releases & Release Process

This document tracks official releases of **Aether Engine** and describes how releases are built
and published.

---

## v0.7.0 — Connectors for Unity and Unreal & See-Through Surfaces (2027-01-02)

- **Aether Connector for Unity** (6.3 and 6.7 LTS): `.aetherlink` files become prefabs, and a scene can
  be kept in step in both directions, also while Blender is linked. **Aether Connector for Unreal**
  (5.8 and 5.9): exchanges levels as `.glb` files, keeps what you changed in Unreal when a new version
  comes, and brings in Datasmith scenes through Unreal's importer. Uneven hinges, ropes, rods and springs
  come along, and soft bodies as recordings. Undo takes an import back with its assets, and levels that are
  only partly loaded lose nothing. **Neither has been run inside its engine yet.**
- **Aether packages** (`.aetherlink`) can be exported, and hold physics, joints, soft bodies, characters,
  sounds and scripts (format 6). The Blender add-on stays as it is.
- **See-through materials** and materials with holes, **colours of vertices**, and up to **four sets of
  UVs**, two of them for materials. Files used to lose all of these without a word.
- **See-through surfaces are sorted for each pixel**, so they can pass through each other. They get fog
  and reflected light where others do, and cast shadows by their opacity. `render_stats` and the
  profiler tell if there was not enough room to sort all of them. On devices that cannot do it, objects are
  sorted as a whole.
- **Smooth glass** reflects what is in the picture, on Tier 1 and 2.
- **Large soft bodies** are recorded for Unreal with fewer pictures per second, instead of becoming stiff.
  The editor exports models in the background, with progress and *Cancel*.
- **Up to eight bones** for each point, instead of four.
- **Versions:** only scenes that use one of these three are saved as version 12, which 0.6.0 refuses with
  a clear message. Commands have version 8. In the code, `Material`, `PointWeights` and mesh types have
  new fields.
- **Fixed:** Blender refused the FBX files of Aether, and skeletons in them had the wrong size and
  rest. Values that FBX files leave out because they are usual, such as full metal, are read.
- **Fixed:** small dark specks on round meshes in Tier 2. The Meshlets view coloured some meshlets grey,
  which stands for meshes without meshlets; a test failed by chance because of that.
- Imports of glTF and FBX leave out Unreal's shapes for collisions and for the distance, with a note.

---

## v0.6.0 — Blender Connector & Lamp Shadows (2027-01-01)

- **Aether Connector for Blender:** an add-on for Blender 4.2 and later sends scenes to the editor,
  brings changes back, and can keep both in step while you work. Modifiers, shader nodes, physics and
  scripts stay where they belong. Whatever changed on both sides waits for your decision. Install
  `aether-blender-connector-0.6.0.zip` from the downloads below. It was tested with Blender 5.3 only.
- **Linked files:** `.blend`, `.fbx`, `.glb`, OpenUSD and other 3D files can stay linked, and later
  changes are taken over without losing your own edits.
- **Spot and area lights**, orthographic cameras and a far limit for cameras, also across the link.
- **All lights cast shadows**, sharp or soft. Scenes with point lights look different than before,
  since walls now block their light; turn it off for each light with *Shadows* in the inspector.
  Without a graphics card, shadows of lamps are slow.
- **Moving lights and cameras:** set keys for their place and settings on a timeline in the viewport.
- **Constraints, drivers and parents** in Blender are followed. *Take over* mutes them there, so that
  the movement can be edited in Aether, and can be given back.
- **Agents** have `asset_links`, `asset_reimport` and `asset_link_resolve`, and the commands
  `animate_lamp` and `lead_movement`. `aether convert` reads `.aetherlink` files from the add-on.
- **Fixed:** `.glb` files with empty accessors or keyed light settings, which Blender writes, can be
  imported. Fast bodies wake sleeping ones that they hit. Web games end without an error.
- **Versions:** scenes that use any of this are saved as version 9 to 11, which 0.5.0 refuses with a
  clear message; all others keep their version. Commands have version 7.
- In the code, `Light` and `Camera` have new fields, which code that builds them has to name.
- **The release pipeline** was repaired: it gave slow Macs too little time to start the editor, so
  `v0.5.0` has no downloads. This release contains everything that is new in `v0.3.0` to `v0.5.0`.

---

## v0.5.0 — Exchange with Other 3D Programs (2026-12-31)

- **OpenUSD:** `.usd`, `.usda`, `.usdc` and `.usdz` are read and written, with references, payloads,
  layers, instances, skeletons, shapes and animations. Imported files keep their layers: variants
  can be switched later, and exports write your edits as a layer over them.
- **More formats:** FBX, OBJ, STL, PLY, glTF with separate files, LAS and LAZ point clouds, BVH
  motion capture, MaterialX with OpenPBR, STEP and IGES; and TIFF, EXR, HDR and KTX2 images. The
  README lists the limits of each.
- **`aether convert`** turns files into other formats without the editor. Agents have
  `asset_import`, `asset_export` and `asset_variants`.
- **Versions:** scenes that hold OpenUSD files are saved as version 8, which 0.4.0 refuses with a
  clear message; all others keep their version. Commands have version 4. Everything that 0.4.0
  could save or send still works.
- **Building Aether** needs Rust 1.96 (before: 1.95).
- In the code, `UiAction::ExportModel` names a format now.
- **The release pipeline** was repaired: two of its tests failed by chance on GitHub, so `v0.3.0` and
  `v0.4.0` have no downloads. This release contains everything that is new in them.

---

## v0.4.0 — Rigging, Distance Field GI & App Bundles (2026-12-30)

- **Rigging:** the 3D studio has a *Rig* mode to build skeletons, tie meshes to them with automatic
  weights, and paint weights. Agents and scripts of commands use `create_rig`, `edit_rig`,
  `bind_skin` and `edit_weights`.
- **Posing and clips:** *Rig > Pose* records clips on a timeline, with undo, for bones and for the
  weights of shapes (morph targets). The command is `edit_clips`.
- **Automatic weights** no longer stop the editor, and are about ten times faster.
- **Android App Bundles:** the export target `android-aab` writes a signed `.aab` for Google Play,
  with programs aligned to 16 KB pages.
- **Compressed textures:** exports turn images of any size into BC7 or ASTC with all mip levels, and
  name those that visibly lose detail.
- **Distance fields:** a new kind of global illumination for Tier 1 and 2, with reflections. Thin
  walls stop its light. *Automatic* now means this on Tier 1 of graphics cards.
- **Reflected light** of all kinds no longer loses about 1% to rounding, and ReSTIR is no longer a
  few percent too bright.
- **Animated meshes** block and reflect indirect light, with distance fields and with ReSTIR.
- **Renderer settings are saved with the scene:** tier, anti-aliasing and global illumination.
  Exported games start with them, but do less on devices that are too weak, unless the scene turns
  that off (`adapt_to_device`).
- **Versions:** everything that 0.3.0 could save or send still works. Scenes with renderer settings
  are saved as version 7, which 0.3.0 refuses with a clear message; all others stay version 6 and
  open in 0.3.0. Commands have version 3. Agents can send `command_version` with `scene_mutate`, and
  an editor that is too old refuses the commands before anything changes.
- `EditOverlay` and `EditorState::overlay` have the same form as in 0.3.0. Weights are shown with
  `Renderer::show_weights`.

---

## v0.3.0 — Skeletal Animation (2026-12-30)

- **Skeletal animation (`aether_animation`):** `.glb` files are imported with their skins and
  animations. Clips can be previewed in the editor, play in exported games, fade into each other,
  and are controlled by scripts (`animation.*`) and agents (`set_animator`).
- **More animation:** shapes (morph targets), blend trees with layers, inverse kinematics, root
  motion, clips copied to other skeletons, and entities that hang on bones.
- **`.glb` export** keeps bones, weights, shapes and clips.
- Skinned meshes stay skinned when points are added or removed.
- Bent meshes are drawn with meshlets and less detail far away, and temporal anti-aliasing knows
  the motion of each vertex.
- In Play, animation now runs before the physics step instead of after it.
- Scenes are saved as version 6. Versions 1 to 5 still open; Aether 0.2.0 cannot open version 6.
- Moving parts of a `.glb` file are now bones instead of entities. Files without skins and
  animations are imported as before.

---

## v0.2.0 — Nothing to Install (2026-12-29)

- **Nothing to set up:** downloads of the editor contain ready-made players, so games are exported
  for every platform right away, offline and without Rust, Java, Gradle or the Android SDK.
- **Android apps** are put together and signed by Aether itself, with your own key.
- **The Device & VM Lab** installs what it needs by itself (`aether_setup`, `aether setup`,
  `vm_setup`).
- **The release pipeline** was repaired: its tests failed on GitHub, so `v0.1.0` has no downloads.

---

## v0.1.0 — Initial Public Release (2026-12-29)

First full release completing all six phases of the [Aether Engine Roadmap](ROADMAP.md).

### Highlights

- **Core Foundation & Editor Shell (`aether_core`, `aether_ui`, `aether_editor`)**
  - Archetype ECS scene graph (`hecs`), serializable `CommandBus`, full undo/redo history, and
    `.aether` scene persistence.
  - Dockable `egui` / `wgpu` editor supporting native desktop and WebGPU (WASM via Trunk).
- **Agent-First MCP Server (`aether_agent`)**
  - Native Model Context Protocol server over stdio (`--mcp-stdio`) and opt-in localhost HTTP
    (`--mcp-http` on `127.0.0.1:7878/mcp` with `Origin` rejection).
  - Full toolset covering scene inspection/mutation, viewport capture, 3D modeling/sculpting,
    material graphs, glTF/GLB export, renderer configuration, 3D Gaussian Splatting import,
    physics, audio, scripting, Play-in-Editor control, game export, and VM testing.
- **Built-in 3D Studio (`aether_dcc`)**
  - Half-Edge/BMesh modeling tools (extrude, inset, bevel, loop cut, merge, normal recalculation),
    sculpting brushes, UV unwrapping, node-based PBR shader graph to WGSL compilation, and `.glb`
    export.
- **Next-Gen GPU-Driven Renderer (`aether_render`)**
  - Tiered rendering pipeline (Tier 0 WebGPU/integrated, Tier 1 meshlet culling + visibility buffer
    + SSGI, Tier 2 LOD + ReSTIR GI + volumetric fog), cascaded shadows, TAA, and `.ply`/`.splat`
    3D Gaussian Splatting importer.
- **Physics, Spatial Audio & Scripting (`aether_physics`, `aether_audio`, `aether_script`, `aether_game`)**
  - Rigid bodies, soft bodies (cloth/jelly), character controllers, joints, and convex
    decomposition.
  - `.wav`/`.ogg` playback and synthesized sound presets with 3D attenuation, panning, Doppler, and
    reverb.
  - Hot-reloadable [Rhai](https://rhai.rs) scripts and visual node scripting, demonstrated in
    `examples/coin_hunt.aether`.
- **Cross-Platform Exporter (`aether_build`, `aether_runtime`, `aether_cli`)**
  - One-click and CLI exports (`aether build`) targeting Windows x64, Linux x64/arm64, WebGPU/WASM,
    Android APK, macOS Universal, and iOS Xcode projects.
- **Integrated Device & VM Test Harness (`aether_vm`)**
  - Automated game testing and frame-time regression tracking across QEMU Linux profiles, Android
    Emulator, and Playwright WebGPU profiles.

### Known Limitations

- macOS Universal and iOS export pipelines (`aether-release.yml`) require a macOS runner and have
  not yet been verified on physical Apple hardware.
- Exported Android `.apk` packages use debug signing only; mobile touch controls are not yet
  implemented.
- High-speed small physics bodies may tunnel through thin colliders; script debugging does not yet
  support breakpoints.

---

## Release Process

### Versioning

Aether Engine follows [Semantic Versioning](https://semver.org/) (`vMAJOR.MINOR.PATCH`).

### Automated Release Pipeline

Pushing a version tag matching `v*` triggers `.github/workflows/aether-ci.yml`:

1. **CI Gate (`check-and-test`):** Runs `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `wasm32-unknown-unknown` verification.
   The tests also run on Windows (`test-windows`).
2. **Programs (`build`):** Builds `aether_editor`, `aether` and the players, which exported games consist of, on Windows, Linux and a Mac: the players once for people and once with performance reports for the Device & VM Lab.
3. **Linux Disk (`build-linux-disk`):** Prepares the disk that virtual PCs start from (`linux-test.qcow2`). The editor downloads it from the release, so do not remove it from there. It contains unmodified Debian packages, whose source code is at <https://snapshot.debian.org>.
4. **Downloads (`package`):** Packs the programs together with all players and the examples:
   - `aether-windows-x86_64.zip`
   - `aether-linux-x86_64.tar.gz` (glibc 2.35 or later, such as Ubuntu 22.04)
   - `aether-macos-universal.tar.gz`
5. **Check (`check-download`, `check-games`):** Unpacks each download on computers without any tools (Windows, two versions of Ubuntu, Macs with Apple and Intel processors), exports the example for every platform, opens it in the editor, and lets the exported games play by themselves, also in a browser and on ARM. `.github/check_download.py` does the same on your computer.
6. **Publish Release (`publish-release`):** Publishes the GitHub Release for the tag with the downloads, their checksums and the notes above. Nothing is published if an earlier step failed.

To try all of it without a release, start the workflow by hand: `gh workflow run aether-ci.yml`.

GitHub gives up on jobs that it has no free computer for (mostly Macs). `retry-without-runner.yml`
starts these again by itself, so a release may take longer but needs no attention.

The versions of the tools that the Device & VM Lab downloads are listed in
`crates/aether_setup/src/parts.rs`.

### Cutting a New Release

```sh
# 1. Update workspace version in Cargo.toml and document changes in RELEASE.md
#    The same version goes into blender_manifest.toml, and into package.json for Unity and
#    AetherConnector.uplugin for Unreal. Tests fail if they differ.
# 2. Verify locally
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 3. Commit, tag, and push
git commit -am "chore: release vX.Y.Z"
git tag -a vX.Y.Z -m "Aether Engine vX.Y.Z"
git push origin main --tags
```
