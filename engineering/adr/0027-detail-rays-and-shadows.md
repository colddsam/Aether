# 0027: Light is looked up one pixel outside of simplified meshes

- Status: accepted (2027-01-02)

## Context
Round meshes such as the capsule had small dark specks on Tier 2. There, meshes are drawn with fewer triangles in the distance, and may be off by about a pixel. Rays and shadow maps know the same meshes in more detail. Since round shapes shrink with each triangle that is left out, the drawn surface lies below the one that rays and shadow maps know. Rays of ReSTIR started inside the mesh, and the sun and narrow spotlights found the surface in its own shadow. The room that was there grows with the distance as well, but was smaller than a pixel.

## Decision
- `detail_room` in `common.wgsl` is the size of a pixel at a point, times the error that the renderer allows (`TOLERANCE`, one pixel). Both use the same number.
- Rays of ReSTIR, and the places where the sun and lamps are looked up, move that much farther out along the normal.
- It is 0 on Tier 0 and 1, which draw full detail. Their images stay the same byte for byte.

## Alternatives
- **Finer meshes (a quarter of a pixel):** more triangles everywhere, and it only moves the distance at which specks begin.
- **Only the rays:** leaves the specks that come from the shadow of the sun.
- **Two pixels:** no better than one.

## Consequences
- Edges of shadows move by up to a pixel on Tier 2. Shadows still begin where things touch.
- `Renderer::simplify_up_to` sets the allowed error, and the distance follows.
- The stated error of simplified meshes is a mean. The real one was up to four times larger on the built-in shapes. If a mesh ever shows specks again, store the largest error instead.

## Evidence
`crates/aether_render/tests/rounded.rs` compares with full detail: sun, lamps, all kinds of reflected light, flat views, contact shadows. Its four tests for specks fail without the change.
