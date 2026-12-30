# 0014: Distance-field light reads less, and its brightness is right

- Status: accepted (2026-12-30). Adds to [0007](0007-distance-field-light.md) and [0009](0009-triangles-where-fields-fail.md).

## Context
Light from distance fields took 1.8 to 2.0 ms at 1920 x 1080 on an RTX 4060 Laptop. It was noisier than wanted and up to 3% darker than brute force. The target was 1.4 ms.

## Decision
- Fields are read in packed pairs, with at most 24 steps per ray instead of 64.
- Sunlight at hits comes from the shadow maps if these are fine enough for the length of the ray, and is traced otherwise. ReSTIR still traces it.
- Weak lamps get fewer shadow rays, with more weight each, so the average stays the same.
- Samples of a pixel follow Roberts' R4 sequence over the frames. The filter reads surfaces from one texture and compares brightness the same way in both directions.
- The filter rounds to 16-bit numbers itself. Devices may cut them off, which cost over 1% of the light because each frame builds on the last.
- ReSTIR counts all samples that it combined, also if the chosen one turns out to be hidden. It was up to 4% too bright before.
- The sides of an edge, such as the rim of a cone, are no thin wall. More meshes use their fields.

## Measured
RTX 4060 Laptop, driver Vulkan, release profile, 1920 x 1080, light pass in ms:

| | Before | After | After, three runs in a warm computer |
| --- | --- | --- | --- |
| 400 shapes | 2.02 | 1.25 | 1.37 to 1.40 |
| 200 detailed balls | 1.80 | 1.15 | 1.18 to 1.21 |
| Intel UHD, the same scenes | 38.2 / 54.5 | 26.8 / 47.9 | |

Against brute force, in the test scene:

| | Before | After |
| --- | --- | --- |
| Distance fields: brightness over time / shown | 0.985 / 0.969 | 0.999 / 0.994 |
| Distance fields: noise shown | 0.0228 | 0.0144 |
| Distance fields: error over time | 0.0397 | 0.0281 |
| ReSTIR: brightness over time / shown | 1.038 / 1.019 | 1.022 / 1.008 |
| ReSTIR: noise shown | 0.0328 | 0.0348 |
| Screen space: brightness | 0.836 | 0.845 |

## Alternatives
- **Longer steps with a way back (Keinert 2014):** slower here when safe; the quicker form can jump over thin walls.
- **Blue-noise textures (STBN):** a file of their own, for what a formula nearly does.
- **Making it as bright as ReSTIR was:** ReSTIR was the one that was wrong. Both now agree with brute force.

## Consequences
- The speed test needs an RTX 4060 and is run by hand. It corrects for the clock of the graphics card with passes that have nothing to do with light.
- ReSTIR is about 6% noisier than before. That is the price of its right brightness.
- Sunlight at hits is as sharp as the shadow maps.

## Sources (read 2026-12-30)
[Lumen performance guide](https://dev.epicgames.com/documentation/en-us/unreal-engine/lumen-performance-guide-for-unreal-engine), [Lumen technical details](https://dev.epicgames.com/documentation/en-us/unreal-engine/lumen-technical-details-in-unreal-engine), [Keinert et al. 2014](https://diglib.eg.org/handle/10.2312/stag.20141233.001-008), [STBN](https://arxiv.org/abs/2112.09629), [Vulkan float controls](https://docs.vulkan.org/refpages/latest/refpages/source/VkPhysicalDeviceFloatControlsProperties.html).

## Evidence
`light_from_distance_fields_agrees_with_brute_force` in `crates/aether_render/src/light_tests.rs`, `light_from_distance_fields_is_fast` in `crates/aether_render/tests/speed.rs`.
