# Aether Baseline

- Date: 2026-12-29
- Commit: `731823d`, branch `main`. The working tree differed only in `CLAUDE.md`, `.claude/`, `engineering/` and `prompts/`.
- Host: Windows 11, Core i7-14650HX (24 threads), 16 GB RAM, RTX 4060 Laptop and Intel UHD
- Toolchain: cargo 1.100.1 stable, `x86_64-pc-windows-msvc`. The declared MSRV is 1.95, checked separately below.

## Gates

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo check --locked --workspace` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo test --locked --workspace --no-fail-fast` | PASS: 325 passed, 0 failed, 8 ignored (161 s) |
| `cargo check --locked -p <app>` for editor, cli and runtime | PASS |
| `cargo check --locked -p aether_runtime --features telemetry` | PASS |
| `cargo check --locked --workspace --target wasm32-unknown-unknown` | PASS |
| `cargo clippy --locked --workspace --target wasm32-unknown-unknown -- -D warnings` | PASS |
| `cargo check --locked -p aether_game --target aarch64-linux-android` | PASS |
| `cargo +1.95.0 check --locked --workspace` (compile only, no tests) | PASS, no warnings |

There are no pre-existing failures. Shaders are validated by `aether_render/build.rs` and its tests; on Windows a test also compiles them for DirectX 12.

The 8 ignored tests are measurements or need a sound card. Three were run (two physics, one render). The three audio tests, one meshlet measurement and one script measurement were not.

## Runtime checks

| Check | Result |
| --- | --- |
| Editor (debug) with `--mcp-stdio`: 19 tools listed, scene captured, 120 ticks played without errors | PASS |
| `aether build --target windows-x64 --release --telemetry`, then a 10 s soak test at 1280 x 720 | PASS: Tier 2, 60.0 FPS, p99 17.0 ms, 312 MiB RAM |
| `aether test --profile linux-low-end-4gb --seconds 10` (QEMU, whpx, llvmpipe) | PASS: 11.2 FPS, p99 98.5 ms |
| `aether test --profile android-mid-arm64 --seconds 10` (x86_64 emulator, host GPU) | PASS: 141.8 FPS, 1% low 35.9, p99 22.8 ms |

All used `examples/coin_hunt.aether`. These are single runs, so variance is unknown.

## Performance

`cargo test --release --locked -p <crate> --test speed -- --ignored --nocapture`, one run, 1920 x 1080, frame time in ms:

| Scene | RTX 4060 T0 / T1 / T2 | Intel UHD T0 / T1 / T2 |
| --- | --- | --- |
| 400 shapes, 40 lamps | 2.7 / 3.4 / 11.8 | 59 / 59 / 183 |
| 16.4 M triangles | 12.7 / 6.1 / 14.5 | 103 / 124 / 224 |
| 1 M splats | 8.1 / 9.9 / 11.4 | 126 / 153 / 177 |

- ReSTIR GI is most of the Tier 2 cost in the first two scenes (8.5 and 9.8 ms on the RTX 4060).
- Physics, average per tick once settled: 1000 boxes about 6.7 ms, 1000 mixed shapes about 12.5 ms, cloth of 4225 points about 4.3 ms. A tick has 16.7 ms.

Script edits, measured in the **debug** editor with `pie_control` over 30 ticks, where every entity calls `entity.set_color` in each tick:

| Entities | Without edits | With edits |
| --- | --- | --- |
| 100 | about 1.0 ms/tick | 2.0 ms/tick |
| 200 | 1.1 ms/tick | 4.3 ms/tick |
| 400 | 1.3 ms/tick | 12.7 ms/tick |

## Findings

No P0 blockers were found.

### P1: risks

- **F1, script edits scale badly.** `CommandBus::changed` runs `Scene::refresh` over the whole scene after every command, so N scripted edits cost about N x scene size. `set_color`, `set_visible` and `spawn` are affected; moving entities uses `place`, which avoids it. Confirmed by the table above; not measured in release.
- **F2, timed-out agent requests can still run.** `AetherServer::request` stops waiting after 30 s, but the request stays in the queue and runs later. A client that retries can apply an edit twice. Found by reading; not reproduced.
- **F3, gaps in CI.** Not checked: the browser editor (only the runtime is compiled for wasm), advisories and licences. A Rust 1.95 job (`check-oldest-rust`) was added after the audit and has not run on GitHub yet. macOS tests run only in release builds.
- **F4, release supply chain.** Actions use movable tags, including the one that publishes with `contents: write`. `main` has no branch protection.

### P2: improvements

- **F5, input is keyboard only.** Scripts get no mouse, touch or gamepad input, so Android games cannot be controlled by touch.
- **F6, agent parity.** No MCP tool saves or opens a scene. (Importing models: solved 2026-12-30 with `asset_import`.) `build_export` and `vm_test_run` need the user to save first.
- **F7, no autosave or crash recovery.** Saving itself is atomic.
- **F8, untrusted files.** Importers check bounds and sizes, but there is no fuzzing, and no limit on file size before a file is read.
- **F9, compatibility tests.** Scene versions 1 and 2 have tests; none was found for version 3. No old files are kept as fixtures.
- **F10, documentation drift.** See below.

### P3: opportunities

- `Scene::cameras` and `Scene::audio_sources` allocate a list per call; the player calls `cameras` in every frame.
- `Restore` checks parents with a linear search, which is quadratic for large subtrees.
- Merged drags do not update the recorded size of their undo step.
- Ready-made players are matched by version number only.

## Documentation drift

| Document | Says | Code |
| --- | --- | --- |
| `ARCHITECTURE.md` | 10 crates, 2 apps | 14 crates, 3 apps: asset, game, platform, script and runtime are missing |
| `AGENT_FIRST_SPEC.md` | One `dcc_model` tool; a CLI for procedural worlds and batch optimization | Five `dcc_*` tools, 19 in total; the CLI builds, tests and sets up |
| `DEPLOY_AND_VM_SPEC.md` | Gradle, AAB, `wasm-opt`, BC7/ASTC textures | APK written by Aether; none of the others found (AAB and textures were added on 2026-12-30) |
| `ROADMAP.md`, `README.md` | All six phases implemented | AAB export and SDF GI not found (both were added on 2026-12-30) |
| `CLAUDE.md` | Rigging in the 3D studio | No rigging, skinning or animation; `.glb` import skips them (all were added after this audit) |
| `RENDER_SPEC.md` | No heap allocations per frame | The test only requires that allocations do not grow with the scene |

## Not covered

Not every source file was read line by line. The UI, sculpting, UV, GJK and shader code was only sampled. Not run here: browsers, macOS, iOS, ARM Linux, physical phones, sound output, the Venus profile.
