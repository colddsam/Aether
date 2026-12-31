# 0015: Files of other programs become commands, and OpenUSD files stay in scenes

- Status: accepted (2026-12-30). The owner chose the library, the editable layers and the dependencies.

## Context
Aether read and wrote `.glb` only. OpenUSD files consist of layers with variants and references. Flattening them on import would lose what makes them useful.

## Decision
- One crate, `aether_interchange`, holds every format besides `.glb`. A file becomes a neutral model and then one `EngineCommand::Batch`, so undo, macros and agents need nothing new.
- Scenes keep the bytes of imported OpenUSD files (`AddLayers`), and entities know their prim (`SetUsdPrim`). `aether_core` never looks into them.
- Switching a variant composes the file again and carries over edits. Export compares the scene with a fresh import and writes the difference as a layer over the old ones.
- OpenUSD needs scene version 8 and command version 4 (ADR 0012). Games are cooked without layers.
- `openusd` 0.9 reads and writes OpenUSD. It declares Rust 1.96, so this is the oldest supported version now.

## Alternatives
- **Pixar's C++ library:** complete, but a large native build, and not for browsers.
- **Flattening on import:** simpler, but variants and layers would be gone.
- **`step-io`:** approved, but its 0.4.0 overflows the stack of rustc on Windows. Own STEP code took its place.
- **`ufbx`:** C code that cannot write. **`fbxcel`:** no release since 2022. **`opencascade`:** C++ under LGPL. **`brepkit-io`:** AGPL. No IGES crate was found.

## Consequences
- Scenes grow by the size of the OpenUSD files that they come from.
- `openusd` is younger than 1.0 and may change; only the `usd` module uses it.
- FBX, STEP and IGES are our own code, so gaps in them are ours to close.

## Evidence
`crates/aether_interchange/tests`, `layers_belong_to_the_entities_that_come_from_them` in `crates/aether_core/tests/commands.rs`, `crates/aether_agent/tests/compatibility.rs`. Outside the tests, OpenUSD 26.11 and OpenCASCADE 8.0 checked files in both directions; see the [task](../tasks/2026-12-30-asset-interchange.md).
