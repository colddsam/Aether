# 0025: See-through surfaces are sorted for each pixel, and lit like the others

- Status: accepted (2027-01-02). Replaces ADR 0022, except for the three kinds of surfaces and how holes are cut.

## Context
See-through objects were sorted as a whole. Two that pass through each other, and the far sides of one, could appear in the wrong order. They had no fog and no reflected light, and cast no shadow.

## Decision
- **Order:** every see-through fragment is shaded once and stored in a list for its pixel (12 bytes: colour, depth, opacity and the next one). A pass over the screen sorts the nearest 32 and blends them. Farther ones are blended before them as they come.
- **Room** for four layers per pixel on average, at most 96 MiB, made when the first see-through object appears. If it is full, the rest is blended directly in the order of objects. Nothing disappears, and the profiler and `render_stats` say how many pixels it was.
- **Four samples per pixel** (without TAA) are shaded and stored one by one, so 8 layers are sorted there. The cheaper mask of covered samples cannot be used: naga 30 declares it wrongly for Vulkan, and it reads 0.
- **Fog** is taken from the finished fog volume at the depth of each fragment, which is exact.
- **Reflected light** comes from a grid of 32 x 18 x 24 cells in front of the camera, filled by a few rays for each cell with the same scene for rays that opaque surfaces use, and smoothed over time. It is only filled if see-through surfaces exist.
- **Shadows:** a see-through object leaves out texels of the shadow map by its opacity, in a pattern of 3 x 3 that is as large as our filter. That gives ten even steps of darkness without new textures. The pattern is shifted for each object, so two panes darken more than one.
- **Devices that cannot write storage in fragment shaders** go on sorting objects. `FrameStats::sorts_pixels` tells.

- **Smooth glass** (added later on 2027-01-02) follows a ray across a copy of the image that was made before the glass was drawn. At the edges of the image it fades to the sky, and things whose far side is needed give the light of the grid. Surfaces that reflect much take up to 20 steps, others 8. Far sides of closed meshes show the sky, unless the camera is inside.

## Alternatives
- **Weighted blending, or moments of transmittance:** cheaper in memory, but only roughly right where surfaces cross.
- **Peeling layers:** right, but draws everything once for each layer.
- **Coloured shadows:** need a second set of shadow maps. The owner chose shadows without colour.

## Consequences
- Scenes without see-through objects cost the same as before. With 200 panes at 1920 x 1080 an RTX 4060 needs about 2 ms more than with sorted objects.
- Fog and reflected light exist for see-through surfaces where they exist for others: not on Tier 0.
- Light does not bend in glass.
- Smooth glass cannot reflect what the image does not show, such as other glass or what is behind the camera. 200 smooth panes at 1920 x 1080 cost 1.25 to 1.5 ms more on an RTX 4060. The owner allowed up to 1.5 ms.
- The copy of the image takes 16 MiB at 1920 x 1080 wherever reflected light is on (Tier 1 and 2), also in scenes without glass. It is only filled if there is glass.
- Materials with node graphs now use all 16 textures that a shader is sure to have.
- Shadows of soft lamps through glass are grainy until TAA smooths them.
- Gaussian splats are still drawn over see-through surfaces.

## Evidence
`crates/aether_render/tests/transparency.rs`, `tests/speed.rs` (`transparent_surfaces`). Played in Chrome, an Android emulator, Linux in QEMU and on Windows.
