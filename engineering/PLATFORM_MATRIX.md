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

## What CI runs

- Each push and pull request to `main`: format, clippy and tests on Linux, tests on Windows, wasm check of the runtime. A Rust 1.95 check on Linux is added but has not run on GitHub yet.
- `v*` tags and manual runs: also all players and editors, macOS tests, and trying every download.

Renderer tiers: browsers and Android start at Tier 0, integrated GPUs too, discrete GPUs at Tier 2. Browsers cannot go higher.
