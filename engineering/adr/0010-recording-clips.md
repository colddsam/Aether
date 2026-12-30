# 0010: Clips are recorded with commands, and poses are only shown

- Status: accepted (2026-12-30)
- Builds on [ADR 0008](0008-editing-rigs.md)

## Context
Clips could only come from `.glb` files. Recording needs a pose that changes with every movement of the mouse, but only keys belong into the scene and its history.

## Decision
- `edit_clips` holds a list of `ClipEdit`: add, copy, remove and rename clips; set, move and remove keys. It is worked out into `set_rig` and what else has to follow, so its inverse is exact.
- A pose in the studio goes through the preview of the bus, like a gesture before it ends. Setting a key turns it into a command.
- The time of a key is given in seconds, and its values are relative to the parent bone, as in the rig format.

## Alternatives
- **Poses as components of the scene:** would be saved and exported without use.
- **Sending whole clips with each change:** larger commands, and no small step for agents.

## Consequences
- Since command version 3 (also 2026-12-30), shapes (morph targets) have keys that are set by hand, too: `shapes` beside `bones` in the same edits. A command of their own would have been a second one for the same kind of key.
- A pose that is not keyed is lost when the user leaves it.

## Compatibility
The rig format could hold these clips before. Aether 0.3.0 opens such scenes (tested with its own code), but refuses the command.

## Evidence
`crates/aether_dcc/src/rigging/clips.rs`, `crates/aether_animation/tests/rigging.rs`, `crates/aether_ui/tests/studio.rs`, the MCP session in `crates/aether_agent/tests/mcp_session.rs`.
