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
│   ├── aether_physics/         # XPBD + Convex Primitive Decomposition, Rigid/Soft bodies, Spatial Hash
│   ├── aether_animation/       # Clips, blend trees, inverse kinematics, root motion, shapes and skinning
│   ├── aether_ui/              # Top-tier dockable Editor UI (egui/winit custom theme, Node Graphs, Gizmos)
│   ├── aether_agent/           # Native MCP Server (stdio/HTTP), Scene Introspection, Auto-Playtest Agent
│   ├── aether_audio/           # Spatial 3D audio, procedural DSP
│   ├── aether_build/           # One-click Cross-Platform Exporter (Win, Linux, macOS, WASM, Android, iOS)
│   ├── aether_setup/           # Installs the tools of virtual devices (checked downloads, own folder)
│   └── aether_vm/              # Virtual Machine & Device Runner (QEMU, Android AVD, Headless Browser)
├── apps/
│   ├── aether_editor/          # Full Desktop/Web IDE binary
│   └── aether_cli/             # Headless CLI for CI/CD, Automated builds, and AI Agents
└── shaders/                    # Modular WGSL shaders (meshlet_cull, vis_buffer, restir_gi, pbr, 3dgs)