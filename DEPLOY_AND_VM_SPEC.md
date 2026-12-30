# DEPLOY_AND_VM_SPEC.md — `aether_build` & `aether_vm` Invariants

## 1. Standalone Runtime & Asset Cooking (`aether_build`)
- **Thin Runtime Binary (`apps/aether_runtime`):** Exported games MUST NOT bundle `aether_ui` (editor), `aether_dcc`, or `aether_agent`. Compile a stripped release binary containing only `aether_core`, `aether_render`, `aether_physics`, `aether_audio`, `aether_script`, and the project's packed asset bundle.
- **Asset Cooker (`aether_build::cook`):**
  - Bake `BMesh`/`.glb` assets into binary meshlet + convex-hull caches.
  - Compress textures into GPU-ready formats and pre-validate WGSL shaders: BC7 for desktop and web, ASTC 4x4 for Android and iOS, as KTX2 with all mip levels. Sides that are not multiples of 4 are widened to the next one; the export names images that fall below 32 dB; only images that would grow stay as they are. Devices without the format unpack at load.
  - Pack cooked assets + `.rhai` scripts + scene manifest into a single memory-mappable `.aetherpak` archive (with SHA-256 content hashing for incremental recooking).
- **Cross-Compilation Strategy (100% Free, Zero Docker Required):**
  - **Linux / Windows / macOS Universal:** Orchestrate `cargo-zigbuild` (supports glibc version pinning e.g. `x86_64-unknown-linux-gnu.2.28` and `universal2-apple-darwin` fat binaries without Docker).
  - **Web (WebGPU/WASM):** Orchestrate `wasm-pack --target web` + `wasm-opt -Oz` + minimal HTML/JS bootstrapper with COOP/COEP headers for SharedArrayBuffer.
  - **Android (APK/AAB):** Orchestrate `cargo-ndk` (`arm64-v8a`, `x86_64`) with `-C link-arg=-Wl,-z,max-page-size=16384` (Google Play 16 KB page-size compliance). Aether writes and signs the packages itself, without Gradle or Java: `android-apk` for installing and tests, `android-aab` for Google Play. The bundle (`aether_build::apk::bundle`) holds the manifest as a protocol buffer, `BundleConfig.pb` with uncompressed native libraries at 16 KB, and a JAR signature.
  - **iOS:** Generate an Xcode/SwiftPM project + `aarch64-apple-ios` static library (`.a`) via `cargo build` on macOS hosts (or emit a ready-to-run GitHub Actions macOS workflow when exporting from Windows/Linux).

## 2. Integrated VM & Device Test Harness (`aether_vm`)
- **Zero-Hang Headless Execution:** Every VM/emulator runner MUST enforce a hard wall-clock timeout, capture `stdout`/`stderr` live, and clean up child processes on `Drop` or timeout.
- **Standardized Telemetry Protocol:** Exported builds compiled with `--features telemetry` expose a lightweight TCP/WebSocket or file-sink telemetry stream emitting JSON lines every second:
  `{ "tick": u64, "fps": f32, "frame_ms_p99": f32, "ram_mb": f32, "vram_mb": f32, "draw_calls": u32, "panics": Vec<String> }`.
- **Three Built-In Device Backends:**
  1. **QEMU Runner (`aether_vm::qemu`):** Boots lightweight Linux/Windows VM images with configurable CPU cores, RAM caps (e.g., `2G`, `4G`), and GPU modes (`virtio-gpu-gl-pci` + Venus Vulkan passthrough for hardware-accelerated testing, or software `llvmpipe` for worst-case low-end stress testing).
  2. **Android AVD Runner (`aether_vm::android`):** Boots a headless Android Emulator (`emulator -no-window -gpu swiftshader_indirect` or `host`), installs the `.apk` via `adb install -r`, launches the activity, and streams `logcat` + telemetry.
  3. **WebGPU Browser Runner (`aether_vm::web`):** Serves the WASM bundle on a local port and launches headless Chromium/Playwright with `--enable-unsafe-webgpu` to run automated input soak tests and capture viewport screenshots.