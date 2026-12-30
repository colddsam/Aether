# 0009: Rays use triangles where distance fields fail

- Status: accepted (2026-12-30)
- Changes [ADR 0007](0007-distance-field-light.md)

## Context
A field of 32 points cannot hold walls thinner than about two of its steps, and takes too long to make anew for a mesh that bends in every frame. Light leaked through thin walls, and animated meshes did not block it.

## Decision
- A mesh has a field only if it is closed and all its walls are at least two voxels thick. This is tested once, with rays from four places of each triangle. For all others, rays test the triangles in the tree that ReSTIR uses.
- Trees of bent meshes are refitted on the processor, for at most 60,000 triangles per frame. ReSTIR uses them, too.
- One ray per pixel, for the reflection or for diffuse light. The denoiser of ReSTIR smooths both.

## Alternatives
Measured on an RTX 4060 at 1920 x 1080, GI pass, scenes with 400 shapes / 200 detailed balls:

| Way | ms |
| --- | --- |
| Fields only, with leaks, no reflections (before) | 1.42 / 1.33 |
| **Chosen: fields for thick meshes, triangles for others** | 2.00 / 1.68 |
| Triangles for all | 2.01 / 2.27 |
| Fields to skip empty space, triangles near every surface | 2.59 / 3.25 |
| ReSTIR, for comparison | 8.5 / 10.5 |

The Intel UHD gives the same order for the chosen way: 39.4 / 33.8 ms, before 35.0 / 53.4 ms.

## Consequences
- Fields help little where meshes are simple. They pay off for detailed, thick meshes.
- A wall that is thin only in a small part of a large triangle can be missed by the test, since it looks from four places.
- Thick meshes are hit up to a quarter of a voxel off their surface.
- If many animated meshes move at once, some block light in a shape that is a few frames old.
- The light is noisier than that of ReSTIR, and the denoiser makes noisy light a little darker (brightness 0.98 of brute force).

## Compatibility
No file changes.

## Evidence
`no_light_comes_through_walls` and `surfaces_reflect_what_the_camera_does_not_see` in `crates/aether_render/tests/lighting.rs`; `rays_see_meshes_in_their_bent_shape` and `bent_meshes_are_not_in_the_shade_of_their_resting_shape` in `tests/animation.rs`; `thin_walls_are_noticed` in `src/rays.rs`.
