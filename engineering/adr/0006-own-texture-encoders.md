# 0006: Games carry textures that graphics cards read, made by Aether itself

- Status: accepted (2026-12-30)

## Context
Exported games held PNG and JPEG files. Each was unpacked at load, took four bytes per pixel of graphics memory and got its mip levels while the game started.

## Decision
- An export turns images into BC7 (desktop, web) or ASTC 4x4 (Android, iOS), with all mip levels, in a [KTX2](https://registry.khronos.org/KTX/specs/2.0/ktxspec.v2.html) file. The levels are packed with zlib. The cook cache keeps the result.
- `aether_asset::texture` writes and reads BC7 modes 1, 5 and 6, and ASTC with one or two partitions or two weight planes. Each block gets what fits best. (Until the revision of 2026-12-30: one mode each.)
- Sides that are not multiples of 4 are widened to the next one, because WebGPU demands it. The filter wraps around and works in linear light, so texture coordinates and tiling stay right.
- Every image is compressed unless it would grow. The export names images below 32 dB. (Before the revision, these and odd sizes stayed uncompressed.)
- The renderer asks for both formats where the device has them. Otherwise it unpacks the blocks and uploads plain pixels, so every game runs everywhere.
- Scenes and the editor keep the original images. Only packages hold KTX2, and `ImageFile::new` still refuses it.

## Alternatives
- **`texture-compressor` 0.2.5:** needs Rust 1.98; Aether supports 1.95.
- **`ctt-astcenc`, `intel_tex`:** bring C++ or ISPC code, which every platform of the editor would have to build.
- **Basis Universal:** one file for all platforms, but needs a C++ transcoder in each game and loses more quality. Aether exports for one platform at a time, so it knows the format.

## Consequences
- Four times less graphics memory for images on devices with the format.
- Blocks with many unrelated colours, such as noise, stay visibly inexact (18.5 dB for pure noise), which the format causes. The export says so. Whoever needs such an image exactly has no switch for it yet.
- Browsers on phones often lack BC7. They unpack at load, which takes time but shows the same.

## Compatibility
The package format is the same. Players of older versions cannot read the new images, but every export brings its own player.

## Evidence
`crates/aether_asset/src/texture/`, `images_are_compressed_for_the_platform` in `crates/aether_build/tests/cook.rs`, `compressed_images_look_like_the_original` in `crates/aether_render/tests/materials.rs`, and `crates/aether_render/tests/textures.rs`, where graphics cards unpack the same blocks; files accepted by Khronos' `ktx validate`.
