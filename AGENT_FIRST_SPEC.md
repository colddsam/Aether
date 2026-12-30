# AGENT_FIRST_SPEC.md — Manual, Automated, & Agent-First Modes

## Three Coexisting Modes
1. **Manual Mode:** Sleek, dark-mode dockable IDE (Viewport, Outliner, Inspector, Asset Browser, Shader/Material Node Graph, Timeline, Profiler).
2. **Automated Mode:** Headless `aether_cli` supporting procedural world generation, batch asset optimization (meshlet generation, LODs, texture compression), and CI/CD multi-platform builds.
3. **Agent-First Mode (Native MCP Server):**
   The engine embeds a Model Context Protocol (MCP) server in `aether_agent` exposing tools to Claude Code or any local LLM:
   - `scene_inspect`: Returns structured JSON of the ECS hierarchy, active cameras, bounds, and the bones, shapes and clips of imported rigs.
   - `scene_mutate`: Dispatches `EngineCommand`s (spawn entity, attach PBR material, set transform, wire gameplay logic).
   - `dcc_model`: Runs procedural/BMesh modeling operations (create primitive, extrude faces, bevel, apply subdivision, unwrap UVs).
   - `viewport_capture`: Renders the current viewport to a base64 PNG so multimodal agents can visually critique lighting, layout, and UI.
   - `vm_setup`: Installs what virtual devices need ahead of time. Google's Android licence can only be accepted by the user.
   - `vm_test_run`: Builds the game for a target profile (e.g., `android-low-end`, `linux-4gb-ram`, `web-mobile`), boots it in `aether_vm`, runs a 10-second automated soak test, and returns FPS, 1% lows, VRAM usage, and crash logs.