# 0008: Editing rigs is worked out into commands that existed before

- Status: accepted (2026-12-30)
- Builds on [ADR 0001](0001-command-bus.md) and [ADR 0004](0004-skinning-on-the-processor.md)

## Context
Bones are numbered, and parents come first. Skins, clips, animators, attachments, inverse kinematics and blend trees all hold these numbers. Adding, removing or moving a bone in the studio must not break any of them, and undoing must be exact.

## Decision
- `create_rig`, `edit_rig` and `bind_skin` are commands of their own, but run as a batch of `set_rig`, `set_skin`, `set_animator` and so on. The inverse is the inverse of that batch.
- Meshes keep their shape while bones are edited: binds are corrected. Clips keep their movement relative to the resting pose: keys are corrected.
- What used a removed bone goes to its parent, or else to its first child. Its keys are dropped, and nothing is pulled by it any more.
- Weights belong to the mesh from the first edit on, as they did already after its topology was edited. `edit_weights` works out the new weights and sets them with a mesh operator whose inverse is exact.
- Automatic weights follow Baran and Popović 2007: heat flows from each bone into the surface near it.
- All of this is behind the feature `editing`, in `aether_dcc::rigging` and `aether_core::rigging`.

## Alternatives
- **Identifiers instead of numbers for bones:** would change the format of rigs, scenes and packages.
- **Weights by distance alone:** simpler, but a bone reaches through gaps, such as from one leg to the other.

## Consequences
- After a bone is removed, a skin can name its parent twice. Tools add both up.
- `edit_clips` follows the same pattern, see [ADR 0010](0010-recording-clips.md).

## Compatibility
No format changed. The commands are new; older versions refuse them.

## Evidence
`crates/aether_dcc/tests/rigging.rs`, `crates/aether_animation/tests/rigging.rs`, `skeletons_are_built_and_painted_with_the_mouse` in `crates/aether_ui/tests/studio.rs`.
