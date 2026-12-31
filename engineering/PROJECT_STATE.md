# Aether Project State

> Maintained by the engineering agent. Only verified facts belong here.

## Last verified
- Date: 2026-12-31
- Commit: `e6dfa21` (0.4.0); version 0.5.0 with exchange with other 3D programs is on top
- Branch: `main`

## Product architecture
- Rust 2024 workspace, version 0.5.0: 16 crates, 3 apps, about 77,000 lines of Rust and 3,600 of WGSL.
- Every edit is an `EngineCommand` on the `CommandBus`. See [ADR 0001](adr/0001-command-bus.md).
- Crates, data flow and versioned formats: [DEPENDENCY_MAP.md](DEPENDENCY_MAP.md).

## Supported targets
- Games: Windows x64, Linux x64 and arm64, macOS universal, web, Android (`.apk` and `.aab`), iOS (as an Xcode project).
- Editor: Windows, Linux, macOS, browser.
- What was really run: [PLATFORM_MATRIX.md](PLATFORM_MATRIX.md).

## Current baseline
- All gates pass: 503 tests passed, 0 failed, 15 ignored.
- Commands, measurements and findings F1 to F10: [BASELINE.md](BASELINE.md).

## Active task
- None. Last: [exchange with other 3D programs](tasks/2026-12-30-asset-interchange.md), released as 0.5.0. Before it: [faster distance fields, weak devices, versions, shape keys](tasks/2026-12-30-gi-versions-shape-keys.md), before it [the remaining blockers](tasks/2026-12-30-remaining-blockers.md) and [rigging, App Bundles, distance fields, compressed textures](tasks/2026-12-30-rigging-aab-sdf-textures.md).

## Known blockers
- No P0 blockers.
- No physical phones, Macs or iOS signing available locally.

## Recent verified decisions
- [ADR 0001: Every scene edit is a serializable command](adr/0001-command-bus.md)
- [ADR 0002: Exported games leave out editor code](adr/0002-editor-code-behind-features.md)
- [ADR 0003: Releases contain ready-made players](adr/0003-ready-made-players.md)
- [ADR 0004: Skinned meshes are bent on the processor](adr/0004-skinning-on-the-processor.md)
- [ADR 0005: Bent meshes keep their meshlets and their last points](adr/0005-detail-and-motion-of-bent-meshes.md)
- [ADR 0006: Games carry textures that graphics cards read, made by Aether itself](adr/0006-own-texture-encoders.md)
- [ADR 0007: Distance fields are one more way to gather indirect light](adr/0007-distance-field-light.md)
- [ADR 0008: Editing rigs is worked out into commands that existed before](adr/0008-editing-rigs.md)
- [ADR 0009: Rays use triangles where distance fields fail](adr/0009-triangles-where-fields-fail.md)
- [ADR 0010: Clips are recorded with commands, and poses are only shown](adr/0010-recording-clips.md)
- [ADR 0011: Scenes hold their renderer settings](adr/0011-renderer-settings-in-scenes.md), partly replaced by the next two
- [ADR 0012: Files and commands say which version they need](adr/0012-versions-that-tell-what-a-file-needs.md)
- [ADR 0013: Games do what the device can, and Auto knows distance fields](adr/0013-games-do-what-the-device-can.md)
- [ADR 0014: Distance-field light reads less, and its brightness is right](adr/0014-cheaper-and-calmer-distance-field-light.md)
- [ADR 0015: Files of other programs become commands, and OpenUSD files stay in scenes](adr/0015-usd-files-stay-in-scenes.md)

## Product decisions
Made by the project owner on 2026-12-29:
- Rigging, AAB export, SDF GI and texture compression were still planned then; all four are implemented since 2026-12-30.
- Agents may save and open files. They can import and export 3D files; no MCP tool saves or opens scenes yet (F6).
- Rust 1.96 is the MSRV since 2026-12-30, because `openusd` 0.9 declares it. CI checks it in the `check-oldest-rust` job; change it together with `rust-version` in `Cargo.toml`.

## Open questions
- None.

## Update policy
Record concise facts, paths, exact command outcomes and links to ADRs. Label assumptions explicitly. Remove stale state only after checking whether it remains relevant.
