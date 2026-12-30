# 0004: Skinned meshes are bent on the processor

- Status: accepted (2026-12-29); [ADR 0005](0005-detail-and-motion-of-bent-meshes.md) replaces the last two consequences

## Context
Imported characters need meshes that follow bones, in the editor and in games, on every renderer tier and in browsers. The renderer must not be rewritten. Soft bodies already have a path from bent points to the screen: `Scene::deform` gives a mesh new triangles and a new stamp, and the renderer uploads what changed.

## Decision
- `aether_animation` samples clips, blends poses and bends points (linear blend skinning with four weights), then uses the path of soft bodies. It depends on `aether_core` only.
- Bones are data of a rig, not entities. A clip therefore moves no entities and creates no commands.
- In play mode the result goes through `CommandBus::simulate`. While editing it goes through `CommandBus::preview`, which changes only the shown triangles: not the document, the history, `edits` or `is_dirty`.

## Alternatives
- **Skinning on the graphics card:** faster with many characters, but needs new passes in three tiers, shadows, picking and GI. It can be added later behind the same components and rigs.
- **`ozz-animation-rs`, `bevy_animation`:** see the [task record](../tasks/2026-12-29-skeletal-animation.md#research-accessed-2026-12-29).
- **Bones as entities:** easy to inspect, but it fills the outliner, and every bone would be refreshed as part of the scene each frame.

## Consequences
- Works in all tiers and on the web without new shaders.
- Costs grow with the points of moving meshes, plus one upload of their triangles per frame.
- Animated meshes get no meshlets, and temporal effects know only the motion of the whole entity, as with soft bodies.
- Things cannot be parented to a bone yet. Scripts can read the place of a bone.

## Evidence
`crates/aether_animation/`, `Preview` in `crates/aether_core/src/command_bus.rs`, `crates/aether_render/tests/animation.rs`.
