# AGENT_FIRST_SPEC.md — Manual, Automated, & Agent-First Modes

## Three Coexisting Modes
1. **Manual Mode:** Sleek, dark-mode dockable IDE (Viewport, Outliner, Inspector, Asset Browser, Shader/Material Node Graph, Timeline, Profiler).
2. **Automated Mode:** Headless `aether_cli` supporting conversion between 3D formats (`aether convert`), procedural world generation, batch asset optimization (meshlet generation, LODs, texture compression), and CI/CD multi-platform builds.
3. **Agent-First Mode (Native MCP Server):**
   The engine embeds a Model Context Protocol (MCP) server in `aether_agent` exposing tools to Claude Code or any local LLM:
   - `scene_inspect`: Returns structured JSON of the ECS hierarchy, active cameras, bounds, the bones, shapes and clips of rigs, and `command_version` and `scene_version`, which tell what this editor understands.
   - `scene_mutate`: Dispatches `EngineCommand`s (spawn entity, attach PBR material, set transform, wire gameplay logic). With the optional `command_version`, an editor that is older than the commands refuses them before anything changes. Errors about unknown commands name the version of the editor. See ADR 0012.
     Since command version 6, `set_light` and `spawn` also take `{"type": "spot", "range", "angle_degrees", "blend"}` and `{"type": "area", "range", "width", "height", "round"}`, and cameras take `far` and `ortho_height`. Versions 1 to 5 are still understood.
     Since command version 7, lights take `casts_shadow` and `radius`, `animate_lamp` lets a light or camera move, `edit_clips` takes `settings` for its keys, and `lead_movement` decides whether Blender or Aether moves what constraints, drivers or parents move there.
   - `render_set_config`: Changes the tier, the kind of global illumination, anti-aliasing and `adapt_to_device`, which lets games do less on weak devices. The reply tells what is in use.
   - `render_get_stats`: Frame times, passes, memory and what was drawn. `sorts_pixels` tells whether see-through surfaces are sorted for each pixel on this device, and `pixels_left_unsorted` for how many there was no room.
   - `dcc_create_primitive`, `dcc_edit_mesh`, `dcc_sculpt_stroke`, `dcc_material_graph`, `dcc_export_glb`: Model, sculpt, edit materials and write `.glb` files.
   - `asset_import`: Adds a file of another 3D program (OpenUSD, glTF, FBX, OBJ, STL, PLY, LAS/LAZ, BVH, MaterialX, STEP, IGES, and `.aetherlink` packages) from this computer as one undo step, and returns the new entity and what could not be read.
   - `asset_export`: Writes the scene or one entity into the `exports` folder beside the saved scene. Never overwrites, and names what the format cannot hold. `.aetherlink` is for Unity, and `.glb` with `for_unreal` for Unreal. Answers when the files are there, which can take a minute for large soft bodies; other tools go on working meanwhile.
   - `asset_variants`: Lists the variants of an imported OpenUSD file, or chooses one as one undo step.
   - `asset_links`: Lists the files of Blender, Unity, Unreal and other programs that the scene is linked with, whether they changed, and conflicts that wait for a decision.
   - `asset_reimport`: Links a new file, or reads a linked one again and takes over what changed, as one undo step. `.blend` files need the program of Blender, which only the user can choose.
   - `asset_link_resolve`: Decides whether the scene or the other program is right where both changed the same thing.
   - `viewport_capture`: Renders the current viewport to a base64 PNG so multimodal agents can visually critique lighting, layout, and UI.
   - `vm_setup`: Installs what virtual devices need ahead of time. Google's Android licence can only be accepted by the user.
   - `vm_test_run`: Builds the game for a target profile (e.g., `android-low-end`, `linux-4gb-ram`, `web-mobile`), boots it in `aether_vm`, runs a 10-second automated soak test, and returns FPS, 1% lows, VRAM usage, and crash logs.