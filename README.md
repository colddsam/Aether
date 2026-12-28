# Aether Engine

A Rust game engine and editor. Phase 1 of [the roadmap](ROADMAP.md) is in place: the core, a
forward+ PBR viewport, the editor and an MCP server for agents.

## Run

```sh
cargo run --release -p aether_editor                  # desktop
cargo run --release -p aether_editor -- --mcp-http    # with MCP at http://127.0.0.1:7878/mcp
cd apps/aether_editor && trunk serve --release        # browser with WebGPU
```

The web version needs `rustup target add wasm32-unknown-unknown` and `cargo install trunk`.
It has no MCP server, because a web page cannot accept connections.

To let an MCP client start the editor itself, register the command
`aether_editor --mcp-stdio`. The tools are `scene_inspect`, `scene_mutate` and
`viewport_capture`. MCP over HTTP is off unless you turn it on; it listens on this computer only
and refuses requests from web pages, but any local program can use it.

## Structure

- `crates/aether_core`: scene (ECS and hierarchy), commands, undo history, scene files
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
