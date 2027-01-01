# 0018: All lamps share one atlas of shadow maps

- Status: accepted (2027-01-01). The owner approved shadows by default, also in existing scenes, with a switch for each light.

"Lamp" means a point, spot or area light.

## Context
Only the sun cast shadows, so lamps shone through walls. Up to 256 lamps are lit through clusters. The solution has to run in browsers, where one shader can read 16 textures, and must not allocate per frame.

## Decision
- **One depth atlas** for each view, made only when a lamp needs it. Spot lights use one tile, area lights and spots wider than 120 degrees five, and point lights six.
- **A fixed budget**: 2048² and 32 tiles on Tier 0, 4096² and 96 on Tiers 1 and 2. Sizes follow from how large a lamp is in the picture, with some slack so that they do not flicker. Lamps without room cast no shadow and are counted, never dropped in silence.
- **Tiles are kept.** A tile is drawn only if its lamp or something within its reach changed.
- **Softness** comes from the radius of the lamp or the size of the area: a search for blockers, then samples around the light ray. Each sample chooses its own tile, which avoids seams between faces.
- **`casts_shadow` and `radius`** are fields of `Light`. They are written only if they are not as usual. Scenes that use them, or hold ADR 0019, have version 11.

## Alternatives
- **Cube maps and arrays:** simpler to read, but all of one size, and more bindings.
- **Traced shadows:** exact, but not in browsers, and too slow on integrated GPUs.
- **Virtual shadow maps:** better for very many lamps, and far more work.

## Consequences
- Scenes with lamps look different: walls now block light. Code that builds `Light` without `..` has to name the new fields.
- The atlas takes 16 MiB on Tier 0 and 64 MiB on the others, for each view that needs it.
- Gaussian splats cast none, as with the sun. Wide lamps are approximate where several blockers overlap.

## Evidence
`crates/aether_render/tests/lamps.rs`, `crates/aether_render/tests/speed.rs`. Results: [task](../tasks/2027-01-01-lamp-shadows-keys-driven-movement.md).
