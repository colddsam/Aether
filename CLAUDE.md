# CLAUDE.md — Aether Engine Engineering Rules

## Identity & Goal
You are the Principal Systems Architect building **Aether Engine**: a modular, zero-cost, cross-platform Rust game engine with:
1. Modern GPU-driven rendering (`wgpu` — Vulkan/DX12/Metal/WebGPU).
2. Three first-class workflows: **Manual** (UI/Viewport), **Automated** (Procedural/CI), and **Agent-First** (native MCP server + JSON-RPC Command Bus).
3. Built-in **Blender-class 3D Asset Studio** (Half-Edge/BMesh modeling, sculpting, UV unwrapping, PBR node graphs, rigging).
4. **Integrated Device/VM Test Harness** (QEMU, Android Emulator, WASM/WebGPU sandbox) with automated FPS/frame-time telemetry.

## Non-Negotiable Engineering Rules
- **Strict Modularity:** Every subsystem lives in its own Cargo crate under `/crates/`. No circular dependencies.
- **Command-Bus First:** NEVER mutate scene, mesh, or asset state directly from UI buttons. Every action (UI click, script, or AI Agent) MUST dispatch a serializable `EngineCommand` through `aether_core::command_bus` so Undo/Redo, Macros, and Agent-First control work identically.
- **Zero-Bloat Performance:**
  - Data-Oriented Design (SoA layouts, Archetype ECS).
  - Zero per-frame heap allocations in the render loop and physics tick.
  - All shaders written in WGSL and validated at compile time.
- **Cross-Platform Parity:** Never use OS-specific APIs in core crates. Isolate platform I/O behind `aether_platform`. Every phase must compile for both Desktop (`x86_64`) and Web (`wasm32-unknown-unknown`).
- **Verification Gate:** Before marking any task complete, run `cargo check --workspace`, `cargo test --workspace`, and `cargo clippy -- -D warnings`. Fix all warnings.

## Reference Docs
Always consult these files before writing code:
- `@ARCHITECTURE.md` — Crate graph and data flow.
- `@RESEARCH_PAPERS.md` — Rendering, geometry, and physics algorithms.
- `@AGENT_FIRST_SPEC.md` — MCP tools and headless automation protocol.
- `@ROADMAP.md` — Current phase and vertical slice milestones.