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

## What CI runs

- Each push and pull request to `main`: format, clippy and tests on Linux, tests on Windows, wasm check of the runtime. A Rust 1.95 check on Linux is added but has not run on GitHub yet.
- `v*` tags and manual runs: also all players and editors, macOS tests, and trying every download.

Renderer tiers: browsers and Android start at Tier 0, integrated GPUs too, discrete GPUs at Tier 2. Browsers cannot go higher.
