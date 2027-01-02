# ARCHITECTURE.md — Modular Workspace Design

## Cargo Workspace Layout
```text
aether-engine/
├── Cargo.toml                  # Workspace root
├── CLAUDE.md
├── crates/
│   ├── aether_core/            # Archetype ECS, Math (glam), Command Bus, Undo/Redo, Scene Graph
│   ├── aether_render/          # wgpu Render Graph, Visibility Buffer, Meshlets, GI, 3DGS, PBR
│   ├── aether_dcc/             # Built-in Blender-like 3D Studio (Half-Edge BMesh, Sculpt, UV, Rigging)
│   ├── aether_interchange/     # Files of other 3D programs (USD, glTF, FBX, OBJ, STL, PLY, LAS, BVH, MaterialX, STEP, IGES); never part of games
│   ├── aether_physics/         # XPBD + Convex Primitive Decomposition, Rigid/Soft bodies, Spatial Hash
│   ├── aether_animation/       # Clips, blend trees, inverse kinematics, root motion, shapes and skinning
│   ├── aether_ui/              # Top-tier dockable Editor UI (egui/winit custom theme, Node Graphs, Gizmos)
│   ├── aether_agent/           # Native MCP Server (stdio/HTTP), Scene Introspection, Auto-Playtest Agent
│   ├── aether_audio/           # Spatial 3D audio, procedural DSP
│   ├── aether_build/           # One-click Cross-Platform Exporter (Win, Linux, macOS, WASM, Android, iOS)
│   ├── aether_setup/           # Installs the tools of virtual devices (checked downloads, own folder)
│   └── aether_vm/              # Virtual Machine & Device Runner (QEMU, Android AVD, Headless Browser)
├── integrations/
│   ├── blender/                # Add-on for Blender (Python, GPL-3.0-or-later, not part of the engine)
│   ├── unity/                  # Package for Unity (C#, MIT). `Core` knows nothing of Unity
│   └── unreal/                 # Plugin for Unreal (Python, MIT). Only `engine.py`, `parts.py` and `joints.py` ask Unreal for something
├── apps/
│   ├── aether_editor/          # Full Desktop/Web IDE binary
│   └── aether_cli/             # Headless CLI for CI/CD, Automated builds, and AI Agents
└── shaders/                    # Modular WGSL shaders (meshlet_cull, vis_buffer, restir_gi, pbr, 3dgs)
```

## Exchange with other 3D programs
- `aether_interchange` turns the bytes of a file into a neutral `Model` (nodes, meshes, rigs, clips, materials, images), and that into one `EngineCommand::Batch`. Export goes the other way. The editor, `aether convert` and the MCP tools call the same two functions, `import` and `export`.
- Files that a file refers to come through a function that the caller gives, so the crate works in browsers. Only its `disk` module touches files, and it is native only.
- `aether_core::layers` stores OpenUSD files and the prim that each entity came from, without knowing the OpenUSD library. See ADR 0015.
- Readers treat files as untrusted: sizes, depth, counts and the total work are limited, and references cannot leave the folder of the file.

## Links with Blender and other programs
```text
Blender <-> add-on (Python) --+
Unity <---> package (C#) -----+-> 127.0.0.1, key <-> aether_agent::blender  (native only)
Unreal <--> plugin (Python) <-> .glb + notes or list of actors in a folder --+
Linked files -> aether_agent::sources (watches, reads) ----+
                                                           v
                     aether_interchange::link (package, compare, merge; portable)
                                                           v
                          one EngineCommand::Batch -> CommandBus -> Scene
```
- `aether_core::links` stores a `Link` for each file: IDs, and checksums of what both sides agreed on. `receive` compares three ways and makes one undoable batch; `send` lists what differs. See ADR 0016.
- The server answers on the main thread, between frames, and refuses exchanges while the scene plays or something is dragged.
- The editor's buttons, the add-on and the MCP tools (`asset_links`, `asset_reimport`, `asset_link_resolve`) use the same `BlenderLink`.
- Exported games contain no links.
- Programs are told apart by the ID of their file, so several can be linked at once. Newer ones use the routes `/link/v1`; `/blender/v1` stays for the add-on. Each gets packages in the format it asked with (4 to 6). See ADR 0020, and ADR 0024 for what makes a game of a scene.
- `aether_interchange::unreal` leaves out shapes for collisions and for the distance, and reads the list of actors beside a `.glb`, which gives them lasting IDs, names and physics.
- `aether_interchange::export_for_unreal` writes `<name>.aether.json` beside a `.glb`. The plugin imports the file as twins of the actors that are there, compares three versions of each field in `merge.py`, and copies only what Aether changed. See ADR 0023, and ADR 0026 for undo. Soft bodies are recorded by a function of the caller (`aether_physics::record_soft_bodies`), as sounds are, so this crate knows no physics. The exporter says how much room there is, and the recorder chooses the pictures per second.
- The editor exports on another thread from a copy of the scene (`apps/aether_editor/src/exports.rs`), also for agents, whose answer comes when the file is there. Browsers have no threads and export at once.
- A light or camera that moves in Blender hangs on the bone of a holder entity, which plays its clip. The `Link` knows the holder and leaves it out of packages, so Blender sees one object. See ADR 0017.
- `LinkedItem::driven` names what else moves an object in Blender, and which program decides. While Blender does, movement that was changed here is a conflict and is not sent. `EngineCommand::LeadMovement` changes the leader. See ADR 0019.
