# 0005: Bent meshes keep their meshlets and their last points

- Status: accepted (2026-12-29)
- Adds to [ADR 0004](0004-skinning-on-the-processor.md) and replaces two of its consequences: animated meshes now have meshlets, and temporal effects know the motion of each vertex. Things can also hang on bones now.

## Context
ADR 0004 bends meshes on the processor and uploads their triangles. The renderer treated each result as a new mesh, so it had no meshlets, no reduced detail and no motion of single points.

## Decision
- Meshlets are built once, from the mesh at rest. The error of a simplification step also counts how far weights and shapes would pull the result apart, so seams that bend keep their triangles.
- When a mesh bends, its points and the bounds of its meshlets are updated in place. Its level of detail is chosen for the whole mesh, not for each group: errors and bounds of neighbours no longer nest when they move, and mixed levels could open cracks.
- The points of the previous frame stay on the graphics card: as a second vertex buffer (forward renderer) and a second range (visibility buffer). Shaders take the difference.
- Rays for GI leave out a mesh while it is bent. The shape at rest would shade the bent one with itself (seen in the editor, now a test). Shadows of bent meshes use all triangles of the bent mesh.

## Alternatives
- **Skinning on the graphics card with the bones of two frames** (as Bevy documents it): needs new passes in every tier. Still possible later.
- **New meshlets for each pose:** far too slow.
- **Detail for each group:** needs bounds that hold in all poses, which are too loose to be of use.

## Compatibility
Meshlets in packages are built with weights and shapes. The cook cache got a new version and rebuilds itself. Scenes and commands are not affected.

## Consequences
- A bent mesh needs graphics memory for two copies of its points for each entity.
- Bent meshes receive indirect light, but neither block it nor reflect it onto others.

## Evidence
`crates/aether_render/src/meshlet/`, `crates/aether_render/src/motion_tests.rs`, `detail_stays_where_bones_and_shapes_pull_apart`, `crates/aether_render/tests/animation.rs`.
