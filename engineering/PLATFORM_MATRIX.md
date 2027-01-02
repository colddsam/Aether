# Aether Platform Matrix

Verified 2026-12-29. "Local" is this Windows computer at `731823d`. "CI" is the `v0.2.0` release run [52510557176](https://github.com/colddsam/Aether/actions/runs/52510557176) at `9f43070`; the only later commit concerns CI retries.

Status: PASS, FAIL, BLOCKED or NOT_APPLICABLE. A compile check is not a runtime check.

## Games

| Target | Compile | Runtime | Not verified |
| --- | --- | --- | --- |
| Windows x64 | PASS local, CI | PASS local (RTX 4060), CI | AMD GPUs |
| Linux x64 | PASS local (cross), CI | PASS local (QEMU), CI | Real GPU |
| Linux arm64 | PASS CI | PASS CI | Real GPU |
| macOS universal | PASS CI | PASS CI on Apple silicon and Intel | Signed or notarized app |
| Web (WebGPU) | PASS local (check), CI | PASS CI (Chromium). BLOCKED local: needs a 377 MB download | Firefox, Safari, phones |
| Android | PASS local, CI | PASS local (x86_64 emulator) | ARM code and physical phones: BLOCKED, no device |
| iOS | PASS CI (Xcode project, unsigned) | BLOCKED: no device or certificate, and CI does not start the simulator | Everything at runtime |

## Editor

| Target | Compile | Runtime |
| --- | --- | --- |
| Windows x64 | PASS local, CI | PASS local, CI |
| Linux x64 | PASS CI | PASS CI (virtual screen, software GPU) |
| macOS universal | PASS CI | PASS CI |
| Browser | PASS local (check); not in CI | Not run |

## Test profiles

| Profile | Local status |
| --- | --- |
| `linux-low-end-4gb` | PASS |
| `linux-mid-venus-vulkan` | BLOCKED: needs a Linux host |
| `android-mid-arm64` | PASS, but on an x86_64 image |
| `web-desktop-webgpu`, `web-mobile-throttled` | BLOCKED: tools not installed |

## Skeletal animation (2026-12-29, uncommitted, local only)

An exported scene with an animated model, checked by screenshot unless noted:

| Target | Result |
| --- | --- |
| Windows x64 | PASS: 5 s without errors (telemetry); drawing is checked in the editor and in render tests of tiers 0 to 2 |
| Linux x64 | PASS (QEMU, software GPU) |
| Android | PASS (x86_64 emulator) |
| Web (WebGPU) | PASS (installed Chrome, headless) |
| Browser editor | Compile check only |
| Linux arm64, macOS, iOS | BLOCKED: no device here, and CI has not run |

## Shapes, blend trees, meshlets and motion of bent meshes (2026-12-30, uncommitted, local only)

An exported scene with a skinned arm that holds a sword, checked by screenshot. It plays one clip; the other new features are covered by tests on Windows only.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: 60 FPS, p99 16.9 ms, no errors (Tier 2) |
| Linux x64 | PASS: QEMU, software GPU, 14.8 FPS |
| Android | PASS: x86_64 emulator, 121 FPS |
| Web (WebGPU) | PASS: installed Chrome, headless, 60 FPS (Tier 0) |
| Editor on Windows x64 | PASS: preview buttons tried in the window |
| Browser editor | Compile check only |
| Linux arm64, macOS, iOS, physical phones | BLOCKED: no device here, and CI has not run |

## Rigging, App Bundles, distance fields and compressed textures (2026-12-30, uncommitted, local only)

An exported scene with an image material and a mesh that got its skeleton, weights and clip from the new commands. Checked by screenshot unless noted. Distance fields need Tier 1, and exported games choose `Auto`, so they were drawn in tests and measurements on Windows only.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: 60 FPS, p99 16.9 ms, no errors (telemetry, no picture); BC7 |
| Linux x64 | PASS: QEMU, software GPU, 11.6 FPS; BC7 package |
| Android `.apk` | PASS: x86_64 emulator, 423 FPS; ASTC package |
| Android `.aab` | PASS: bundletool 1.18.3 `validate` and `build-apks`, `jarsigner -verify`, `zipalign -P 16`, 16 KB program segments for ARM and x86. Not installed, not uploaded to Google Play |
| Web (WebGPU) | PASS: installed Chrome, headless, 60 FPS (Tier 0); BC7 |
| Editor on Windows x64 | PASS: *Rig* mode driven by tests without a window; not looked at in a real window |
| Browser editor | Compile check only |
| Linux arm64, macOS, iOS, physical phones | BLOCKED: no device here, and CI has not run |

## Clips, saved renderer settings, distance fields on Tier 1, textures of any size (2026-12-30, uncommitted, local only)

An exported scene whose meshes use an image of 61 x 45 pixels, saved with Tier 1 and distance fields.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: RTX 4060, 1920 x 1080, 59 FPS, GPU 2.6 ms (1.3 ms with GI off), no errors (telemetry, no picture) |
| Linux x64 | FAIL with distance fields: QEMU with a software GPU, 2.9 FPS and 544 MiB, other tests ran at the same time; the picture is right. PASS with default settings: 7.3 FPS (limit 7). PASS with the unchanged example: 13.2 FPS |
| Android `.apk` | PASS: x86_64 emulator with the RTX 4060, 87.9 FPS; picture is right |
| Web (WebGPU) | PASS: installed Chrome, headless, 60 FPS on Tier 0, no picture. The project's own web profiles: BLOCKED, need a 377 MB download |
| Editor on Windows x64 | PASS: *Pose* driven by tests without a window; not looked at in a real window |
| Browser editor | Compile check only, so automatic weights in small steps were not run in a browser |
| Linux arm64, macOS, iOS, physical phones | BLOCKED: no device here, and CI has not run |

## Settings on weak devices, scene version 7, shape keys, faster distance fields (2026-12-30, uncommitted, local only)

`examples/coin_hunt.aether`, saved with Tier 1 and distance fields: the settings that failed on Linux before.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: RTX 4060, 1600 x 900, Tier 1 in use, 60 FPS, GPU 1.6 ms, no errors (telemetry, no picture) |
| Linux x64 | PASS: QEMU, software GPU, 11.3 FPS (2.9 before), 286 MiB, since the game does less there; picture is right |
| Android `.apk` | PASS: x86_64 emulator with the RTX 4060, 200 FPS; picture is right |
| Web (WebGPU) | PASS: installed Chrome, headless, Tier 0, light off, 60 FPS, no errors, no picture. The project's own web profiles: BLOCKED, need a 377 MB download |
| Editor on Windows x64 | PASS: sliders of shapes driven by tests without a window; not looked at in a real window |
| Browser editor, Android library for ARM, Rust 1.95 | Compile check only |
| Real integrated GPU in an exported game | Not run: the choice is tested without a device, and the speed of each tier is measured on an Intel UHD |
| Linux arm64, macOS, iOS, physical phones | BLOCKED: no device here, and CI has not run |

Telemetry now names the tier in use. Before, it named the one that the device would choose, so the tiers in the sections above are those.

## Exchange with other 3D programs (2026-12-30, uncommitted, local only)

`aether_interchange` is part of the editor, the command line and the agent tools, never of games.

| Target | Result |
| --- | --- |
| Windows x64: tests, `aether convert`, editor driven over MCP | PASS: imported USD and STEP, switched a variant, undid it, exported; picture looked at |
| Windows x64: menus and file dialogs of the editor | Not clicked in a window |
| Browser editor | Build and clippy only |
| Linux x64 and arm64, macOS arm64, Android arm64 | Compile check of `aether_interchange` only |
| iOS | NOT_APPLICABLE: there is no editor, and games do not contain the crate |
| Rust 1.95, one version below the new minimum | Compile check of the workspace |

## Fast bodies wake what they hit (2026-12-31, uncommitted, local only)

The hits themselves are covered by tests on Windows only. `examples/coin_hunt.aether`, which uses physics, was played on the virtual devices.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: all tests of the workspace |
| Linux x64 | PASS: QEMU, software GPU, 13.4 FPS |
| Android `.apk` | PASS: x86_64 emulator with the RTX 4060, 243.5 FPS |
| Web, browser editor, Linux arm64, macOS arm64, Android arm64 | Compile check only |
| iOS, physical phones | BLOCKED: no device here |

## Blender connector (2027-01-01, uncommitted, local only)

The link is part of the editor and the agent tools, never of games.

| Target | Result |
| --- | --- |
| Windows x64 with Blender 5.3.1, without a window | PASS: round trip, conflicts, live link, textures, bones and clips, lights and cameras, closed `.blend` files, `.glb` files from Blender |
| Windows x64 with Blender 5.3.1, both windows open | PASS: changes went both ways over the live link; the panel was looked at. The buttons of both programs were not clicked by hand; those of Aether are driven by tests |
| Add-on file | PASS: validated, installed into an empty profile, enabled |
| Blender 4.2, 4.5 LTS, 5.2 LTS | BLOCKED: not installed here, and no further builds are downloaded |
| Browser editor | Clippy only. Packages by file, no live link |
| Linux, macOS | BLOCKED: CI has not run, and has no Blender. The tests without Blender will run there |
| Exported games | NOT_APPLICABLE: a test makes sure that they contain no links |

## Spot and area lights, flat cameras, keyed settings (2027-01-01, uncommitted, local only)

An exported scene with a spot light, an area light, a moving light whose strength has keys, and an orthographic camera.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: RTX 4060, 1280 x 720, 60 FPS, no errors (telemetry, no picture); tiers 0 to 2 in render tests |
| Linux x64 | PASS: QEMU, software GPU, 13.1 FPS; picture is right |
| Android `.apk` | PASS: x86_64 emulator with the RTX 4060, 438.6 FPS; picture is right |
| Web (WebGPU) | PASS: installed Chrome, headless, Tier 0, 58.5 FPS; picture is right. The project's own web profiles: BLOCKED, need a 377 MB download |
| Windows x64 with Blender 5.3.1, without a window | PASS: every kind of light and camera both ways, lights on other objects, movement by keys, constraints, drivers, parents and bones, live link while scrubbing |
| Editor on Windows x64 | Tests without a window; new fields of the inspector not looked at in a real window |
| Browser editor | Clippy only |
| Blender 4.2, 4.5 LTS, 5.2 LTS | BLOCKED: not installed here |
| Linux arm64, macOS, iOS, physical phones | BLOCKED: no device here, and CI has not run |

## Lamp shadows, keys for settings, driven movement (2027-01-01, uncommitted, local only)

`coin_hunt` with a point, a spot and an area light added.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: all tests; lamp shadows on tiers 0 to 2, on an RTX 4060 and, for speed, on Intel UHD |
| Web (WebGPU) | PASS: Chromium 1260 and installed Chrome, 60 FPS, no errors, also at the end. The project's own web profiles: BLOCKED, need a 377 MB download |
| Android `.apk` | PASS: x86_64 emulator with the RTX 4060, 154.4 FPS while tests ran beside it; picture is right |
| Linux x64 | FAIL by speed: QEMU, software GPU, 4.1 FPS, at least 7 are needed; 9.5 without lamp shadows. Picture is right. `coin_hunt` itself, without lamps: PASS, 15.8 FPS |
| Linux x64, macOS arm64, Android arm64 | `cargo check` of the changed portable crates only. On Linux without `aether_ui`, which needs ALSA |
| Windows x64 with Blender 5.3, without a window | PASS: 14 tests, with taking over, giving back and undo |
| Editor on Windows x64 | Tests without a window; not looked at in a real one |
| Blender 4.2, 4.5 LTS, 5.2 LTS | BLOCKED: not installed here |
| macOS, iOS, physical phones | BLOCKED: no device here, and CI has not run |

## Connectors for Unity and Unreal (2027-01-01, uncommitted, local only)

| Target | Result |
| --- | --- |
| Windows x64, without the engines | PASS: 613 tests; `Core` for Unity against the real server; the plugin for Unreal against a stand-in |
| Blender 5.3.1 with the unchanged add-on | PASS: 14 tests, and our FBX files as Blender sees them |
| Unity 6.3, 6.7 | BLOCKED: not installed. The editor part was only type-checked against names written by hand |
| Unreal 5.8, 5.9 | BLOCKED: not installed |
| Browser editor, web player | Clippy and `cargo check` only |
| Linux, macOS | BLOCKED: CI has not run |
| Exported games | NOT_APPLICABLE: they contain no links and no importers |

## Limits of the exchange (2027-01-02, uncommitted, local only)

The game is `coin_hunt` with two panes of glass, a surface with cut-off corners and one with coloured vertices.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: 657 tests, clippy, format; RTX 4060 |
| Android `.apk` | PASS: x86_64 emulator with the RTX 4060, 265.8 FPS; picture is right |
| Linux x64 | PASS: QEMU, software GPU, 11.0 FPS; picture is right |
| Web (WebGPU) | PASS: installed Chrome, headless, Tier 0, 60 FPS, no errors; picture is right. The project's own web profiles: BLOCKED, need a 377 MB download |
| Browser editor | Clippy only |
| Blender 5.3 with the unchanged add-on | PASS: 14 tests, and our FBX files as Blender sees them |
| Unity 6.3, 6.7 | BLOCKED: not installed. `integrations/unity/check.py` is ready; its tests were compiled against names written by hand |
| Unreal 5.8, 5.9 | BLOCKED: not installed. `integrations/unreal/check.py` is ready; the plugin ran against a stand-in |
| Rust 1.96 | BLOCKED: not installed here, and CI has not run |
| Editor on Windows x64 | Tests without a window; new menus and fields not looked at in a real one |
| macOS, iOS, ARM, physical phones | BLOCKED: no device here, and CI has not run |

## Glass, Unreal parity and real windows (2027-01-02, uncommitted, local only)

The game is `coin_hunt` with two panes of glass that pass through each other, a surface with cut-off corners and one with coloured vertices.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: 675 tests, clippy, format; RTX 4060. Speed also measured on an Intel UHD |
| Android `.apk` | PASS: x86_64 emulator with the RTX 4060, 204.4 FPS; picture is right |
| Linux x64 | PASS: QEMU, software GPU, 11.3 FPS; picture is right |
| Web (WebGPU) | PASS: installed Chrome, headless, Tier 0, 60 FPS, no errors; picture is right. The project's own web profiles: BLOCKED, need a 377 MB download |
| Editor on Windows x64, in a real window | PASS: surface, opacity, cutoff and mesh colours in the inspector and in nodes, UV sets, renderer tab, fog, undo, the exports for Unreal and as a package through the file dialogs, a linked package. Found and fixed: the link window hid the menus |
| Browser editor | PASS: first run, debug build in installed Chrome without a window, 60 FPS: surface, opacity, crossing objects, undo, export menu. Files were not saved or opened |
| Blender 5.3 with the unchanged add-on | PASS: 14 tests, and our FBX files as Blender sees them |
| Unity 6.3, 6.7 and Unreal 5.8, 5.9 | BLOCKED: not installed. Both `check.py` are ready and have never run |
| Rust 1.96 | BLOCKED: not installed here, and CI has not run |
| macOS, iOS, ARM, physical phones | BLOCKED: no device here, and CI has not run |

## Specks, large soft bodies, smooth glass (2027-01-02, uncommitted, local only)

The game is the one with glass from before. These devices run on Tier 0, which has neither specks nor the new reflections, so this shows that nothing broke.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: 690 tests, clippy, format; RTX 4060. Speed also measured on an Intel UHD |
| Editor on Windows x64 | PASS through MCP: exports of large soft bodies while other requests were answered. The Cancel button only in tests without a window |
| Android `.apk` | PASS: x86_64 emulator with the RTX 4060, 252.8 FPS; picture is right |
| Linux x64 | PASS: QEMU, software GPU, 11.9 FPS; picture is right |
| Web (WebGPU) | PASS: installed Chrome, headless, Tier 0, 60 FPS, no errors; picture is right. The project's own web profiles: BLOCKED, need a 377 MB download |
| Browser editor | Clippy only |
| Blender | Not run again; nothing there changed |
| Unity 6.3 and Unreal 5.8 | BLOCKED: not installed |
| Rust 1.96 | BLOCKED: not installed here, and CI has not run |
| macOS, iOS, ARM, physical phones | BLOCKED: no device here, and CI has not run |

## Colours of meshlets (2027-01-02, local only)

Only the Meshlets and Triangles views changed.

| Target | Result |
| --- | --- |
| Windows x64 | PASS: 691 tests. The test of bent meshes also 30 times on an RTX 4060, 20 times on an Intel UHD (both Vulkan) and 5 times on Microsoft's processor renderer (DirectX 12) |
| Web (WebGPU) | Compile check only. NOT_APPLICABLE at runtime: Tier 0 does not have these views |
| Linux with Mesa's processor driver, macOS | BLOCKED: not here, and CI has not run |
| Android, iOS | Not run |

## What CI runs

- Each push and pull request to `main`: format, clippy and tests on Linux, tests on Windows, wasm check of the runtime. A check with the oldest supported Rust (1.96) on Linux is added but has not run on GitHub yet.
- `v*` tags and manual runs: also all players and editors, macOS tests, and trying every download.

Renderer tiers: browsers and Android start at Tier 0, integrated GPUs too, discrete GPUs at Tier 2. Browsers cannot go higher, and exported games do not go higher than this either unless the scene turns `adapt_to_device` off.
