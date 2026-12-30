# Rigging, Android App Bundles, distance field light, compressed textures

Request: `prompts/NEW_TASK.md`. Class: feature (four independent slices).

Status: done, not committed. All acceptance criteria are met; what could not be run is listed under *Results*.

## Baseline

At `fb1ce33`: `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings` and `cargo test --locked --workspace --no-fail-fast` pass. No failures existed before.

## Research (accessed 2026-12-30)

- App bundles: bundletool's [`config.proto`](https://github.com/google/bundletool/blob/master/src/main/proto/config.proto), [`files.proto`](https://github.com/google/bundletool/blob/master/src/main/proto/files.proto), [`targeting.proto`](https://github.com/google/bundletool/blob/master/src/main/proto/targeting.proto), and aapt2's [`Resources.proto`](https://github.com/aosp-mirror/platform_frameworks_base/blob/main/tools/aapt2/Resources.proto). The page size of programs is `optimizations.uncompress_native_libraries.alignment`; 16 KB is `2`. Google Play asks for [16 KB pages](https://developer.android.com/guide/practices/page-sizes).
- Texture formats: wgpu has `TEXTURE_COMPRESSION_BC` and `TEXTURE_COMPRESSION_ASTC`, on devices and in browsers.
- Encoders: `texture-compressor` 0.2.5 needs Rust 1.98 (Aether supports 1.95); `ctt-astcenc` 0.7.1 and the `intel_tex` family bring C, C++ or ISPC code. None is needed: one good mode of each format covers what materials use.
- Light from distance fields: [Lumen's technical details](https://dev.epicgames.com/documentation/en-us/unreal-engine/lumen-technical-details-in-unreal-engine) and [Wright et al., SIGGRAPH 2022](https://advances.realtimerendering.com/s2022/SIGGRAPH2022-Advances-Lumen-Wright%20et%20al.pdf): one field per mesh, sphere tracing, known weakness for thin walls.

## Design

No new dependency, no changed file format, no removed or renamed API.

| Slice | Design | Crates |
| --- | --- | --- |
| App bundle | `android-aab` is a target of its own that uses the player of `android-apk`. Manifest, module description and configuration are written as protocol buffers by hand, from the same manifest tree as the APK. Signed like a JAR with the same key. | build, cli, agent, ui, vm (none) |
| Textures | At export, images become BC7 (desktop, web) or ASTC 4x4 (phones) with all mip levels in a KTX2 file, through the cook cache. Images that do not suit it stay as they are. A device without the format gets the pixels unpacked. | asset, build, game, render |
| Distance fields | `GiMode::Sdf`, Tier 1 and up. A compute pass turns the ray tree of each mesh into a field once; rays walk through the same instance tree as ReSTIR and are smoothed by the same filter. `Auto` stays as it is. | core, render, ui, agent |
| Rigging | `create_rig`, `edit_rig` and `bind_skin` are resolved into existing commands, so that undo is exact. Weights are painted with a mesh operator with an exact inverse. | asset, dcc, core, ui, render (overlay), agent |

## Acceptance criteria

1. bundletool accepts the bundle and makes APKs from it with programs at 16 KB; `jarsigner` accepts the signature.
2. Khronos' `ktx validate` accepts the textures; pixels survive within a stated error, through our decoder and through the GPU.
3. Distance field light is compared with the slow reference on the processor, like the other modes; their tests stay unchanged and pass.
4. Every rigging command can be undone and redone exactly, survives JSON and scene files, and cannot break clips, skins, attachments or pulls that use a bone.
5. Old scenes load; exported games contain no editor code; every gate of `BASELINE.md` passes.

## Risks

- Removing or reordering bones changes numbers that clips, skins, animators, attachments, pulls and blend trees hold: all are renumbered in one undoable step.
- One mode of BC7 or ASTC blurs blocks with several unrelated colours: images below a quality limit stay uncompressed.
- Distance fields leak light at thin walls and miss bent meshes, like Lumen's.
- Rollback: each slice only adds a target, a mode, an input kind or commands, and can be reverted alone.

## Results

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --locked` for all crates, in three groups | PASS: 416 passed, 0 failed, 13 ignored |
| `cargo check --locked -p` `aether_editor`, `aether_cli`, `aether_runtime` | PASS |
| `cargo check` and `cargo clippy -- -D warnings`, `--target wasm32-unknown-unknown`, runtime and editor | PASS |
| `cargo check --locked -p aether_game --target aarch64-linux-android` | PASS |
| `cargo +1.95.0 check --locked --workspace` | PASS |
| `aether build --target android-aab --release` of `coin_hunt.aether`, then bundletool `validate`, `build-apks`, `jarsigner -verify`, `zipalign -c -P 16 4`, `apksigner verify` | PASS |
| `aether test` on `linux-low-end-4gb` and `android-mid-arm64` | PASS |
| Khronos `ktx validate` on 8 textures | PASS |

One full test run failed first: `compressed_images_look_like_the_original` read the memory of a renderer that other tests share. The test now draws and reads within one lock; its limits are the same.

Speed at 1920 x 1080, one run, graphics time of the global illumination pass in ms:

| Scene | RTX 4060: screen space / distance fields / ReSTIR | Intel UHD |
| --- | --- | --- |
| 400 shapes | 0.68 / 1.44 / 8.47 | 14.7 / 35.2 / 135.6 |
| 16.4 M triangles | 0.68 / 1.35 / 10.07 | 14.0 / 53.5 / 130.8 |

Frame times of the existing tiers are within a few percent of `BASELINE.md`. Automatic weights: 24,578 vertices and 20 bones take 1.3 s.

## Limitations

- **Rigging:** no way to pose or to record clips in the studio. Automatic weights block the editor while they are worked out. The weight brush reaches through parts thinner than its radius.
- **App bundle:** no upload to Google Play was tried. One module, and no Play Asset Delivery: Google Play limits the size of what a bundle installs.
- **Textures:** one mode of each format; images with sides that are not multiples of 4 stay as they are.
- **Distance fields:** no reflections, thin walls leak, bent meshes are left out. Exported games choose their light by themselves, so this mode can only be seen in the editor.
- **CI:** the new checks in `aether-ci.yml` and `check_download.py` have not run.
