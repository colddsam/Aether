# 0007: Distance fields are one more way to gather indirect light

- Status: accepted (2026-12-30); reflections, thin walls and bent meshes are changed by [ADR 0009](0009-triangles-where-fields-fail.md)

## Context
Tier 1 only had light from what is on the screen. ReSTIR also knows what is outside of it, but costs the most of all passes.

## Decision
- `GiMode::Sdf` ("Distance fields", `"sdf"` in commands) can be chosen on Tier 1 and up. `Auto` stays as it was.
- Each mesh gets a field of 32 x 32 x 32 distances, computed once on the graphics card from the ray tree that ReSTIR uses. A few meshes are done per frame, and fields that nothing uses for a while are thrown away.
- Rays walk through the same tree of instances as those of ReSTIR, but step through fields instead of testing triangles. Hits are lit by the same code (`shaders/hit_light.wgsl`), and the same filter smooths the result.

## Alternatives
- **One field for the whole scene:** cheap rays, but it has to be rebuilt when something moves, and is coarse in large scenes.
- **Fields made on the processor at import or export:** slower, and larger files.

## Consequences
- Fields alone gave no reflections, leaked through walls thinner than a voxel, and left out bent meshes. ADR 0009 ends all three.

## Compatibility
No file changes; the mode is a rendering setting. `GiMode::ALL` has one entry more.

## Evidence
`crates/aether_render/src/sdf.rs`, `shaders/sdf_build.wgsl`, `shaders/sdf_gi.wgsl`, `light_from_distance_fields_agrees_with_brute_force` in `crates/aether_render/src/light_tests.rs`.
