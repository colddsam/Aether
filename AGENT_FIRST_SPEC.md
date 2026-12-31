# AGENT_FIRST_SPEC.md — Manual, Automated, & Agent-First Modes

## Three Coexisting Modes
1. **Manual Mode:** Sleek, dark-mode dockable IDE (Viewport, Outliner, Inspector, Asset Browser, Shader/Material Node Graph, Timeline, Profiler).
2. **Automated Mode:** Headless `aether_cli` supporting conversion between 3D formats (`aether convert`), procedural world generation, batch asset optimization (meshlet generation, LODs, texture compression), and CI/CD multi-platform builds.
3. **Agent-First Mode (Native MCP Server):**
   The engine embeds a Model Context Protocol (MCP) server in `aether_agent` exposing tools to Claude Code or any local LLM:
   - `scene_inspect`: Returns structured JSON of the ECS hierarchy, active cameras, bounds, the bones, shapes and clips of rigs, and `command_version` and `scene_version`, which tell what this editor understands.
   - `scene_mutate`: Dispatches `EngineCommand`s (spawn entity, attach PBR material, set transform, wire gameplay logic). With the optional `command_version`, an editor that is older than the commands refuses them before anything changes. Errors about unknown commands name the version of the editor. See ADR 0012.
   - `render_set_config`: Changes the tier, the kind of global illumination, anti-aliasing and `adapt_to_device`, which lets games do less on weak devices. The reply tells what is in use.
   - `dcc_model`: Runs procedural/BMesh modeling operations (create primitive, extrude faces, bevel, apply subdivision, unwrap UVs).
   - `asset_import`: Adds a file of another 3D program (OpenUSD, glTF, FBX, OBJ, STL, PLY, LAS/LAZ, BVH, MaterialX, STEP, IGES) from this computer as one undo step, and returns the new entity and what could not be read.
   - `asset_export`: Writes the scene or one entity into the `exports` folder beside the saved scene. Never overwrites, and names what the format cannot hold.
   - `asset_variants`: Lists the variants of an imported OpenUSD file, or chooses one as one undo step.
   - `viewport_capture`: Renders the current viewport to a base64 PNG so multimodal agents can visually critique lighting, layout, and UI.
   - `vm_setup`: Installs what virtual devices need ahead of time. Google's Android licence can only be accepted by the user.
   - `vm_test_run`: Builds the game for a target profile (e.g., `android-low-end`, `linux-4gb-ram`, `web-mobile`), boots it in `aether_vm`, runs a 10-second automated soak test, and returns FPS, 1% lows, VRAM usage, and crash logs.