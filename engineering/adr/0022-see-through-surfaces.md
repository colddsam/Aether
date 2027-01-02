# 0022: See-through surfaces are drawn after everything else, sorted by object

- Status: replaced by ADR 0025 on 2027-01-02, except for the three kinds and how holes are cut. Accepted 2027-01-01. The owner asked to document what sorting by object means, and not to go further.

## Context
All surfaces were opaque. The renderer writes which triangle each pixel shows first and shades later, which only works for one surface per pixel.

## Decision
- **Three kinds,** as in glTF: opaque, with holes (`mask`), and see-through (`blend`).
- **Holes** are cut while depth and triangles are written, so such surfaces have full light and shadows.
- **See-through surfaces** get a pass of their own afterwards, from the farthest object to the nearest.
- Opaque surfaces keep their path. Scenes without the others do no extra work.

## Alternatives
- **Order-independent transparency:** right for surfaces that pass through each other, but it needs more memory and another path for weak devices.
- **Sorting triangles:** still wrong where they cross, and work for the processor in each frame.

## Consequences
- Objects that pass through each other, and the far sides of one see-through object, can appear in the wrong order.
- See-through surfaces get no fog and no bounced light, and cast no shadow. Gaussian splats are always drawn over them. Rays for bounced light take surfaces with holes as whole.

## Evidence
`crates/aether_render/tests/transparency.rs`. Timings of six scenes on two graphics cards did not get slower.
