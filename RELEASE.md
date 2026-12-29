# Releases & Release Process

This document tracks official releases of **Aether Engine** and describes how releases are built
and published.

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
2. **Desktop Builds (`build-desktop`):** Builds `aether_editor`, `aether_runtime`, and `aether_cli` for:
   - `linux-x86_64` (`aether-linux-x86_64.tar.gz`)
   - `windows-x86_64` (`aether-windows-x86_64.zip`)
   - `macos-universal` (`aether-macos-universal.tar.gz`)
3. **WebGPU Build (`build-wasm`):** Builds the WASM runtime bundle (`aether-webgpu.tar.gz`).
4. **Android Build (`build-android`):** Builds `arm64-v8a` `.so` libraries with 16 KB page-size alignment (`aether-android-arm64.tar.gz`).
5. **Publish Release (`publish-release`):** Publishes or updates the GitHub Release for the tag and attaches all built artifacts.

### Cutting a New Release

```sh
# 1. Update workspace version in Cargo.toml and document changes in RELEASE.md
# 2. Verify locally
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 3. Commit, tag, and push
git commit -am "chore: release vX.Y.Z"
git tag -a vX.Y.Z -m "Aether Engine vX.Y.Z"
git push origin main --tags
```
