# Aether Engine

A Rust game engine and editor. Phases 1 and 2 of [the roadmap](ROADMAP.md) are in place: the core,
a forward+ PBR viewport, the editor, a 3D studio for modeling, sculpting, UVs and node materials, and
an MCP server for agents.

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
`dcc_sculpt_stroke`, `dcc_material_graph` and `dcc_export_glb`. MCP over HTTP is off unless you turn it on; it listens on this computer only
and refuses requests from web pages, but any local program can use it.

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

## Structure

- `crates/aether_core`: scene (ECS and hierarchy), commands, undo history, scene files
- `crates/aether_dcc`: meshes, modeling, sculpting, UVs, material graphs and `.glb` files
- `crates/aether_render`: `wgpu` renderer; its shaders are in `shaders/`
- `crates/aether_ui`: editor panels and gizmos
- `crates/aether_agent`: agent tools and MCP server
- `crates/aether_platform`: clock, background tasks and file access
- `apps/aether_editor`: the program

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
