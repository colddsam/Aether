# Aether Project State

> Maintained by the engineering agent. Only verified facts belong here.

## Last verified
- Date: 2027-01-02
- Commit: `06e0104` with the fix of the last task
- Branch: `unity-unreal-connectors`

## Product architecture
- Rust 2024 workspace, version 0.6.0: 16 crates, 3 apps, about 120,000 lines of Rust and 4,700 of WGSL.
- Every edit is an `EngineCommand` on the `CommandBus`. See [ADR 0001](adr/0001-command-bus.md).
- Crates, data flow and versioned formats: [DEPENDENCY_MAP.md](DEPENDENCY_MAP.md).

## Supported targets
- Games: Windows x64, Linux x64 and arm64, macOS universal, web, Android (`.apk` and `.aab`), iOS (as an Xcode project).
- Editor: Windows, Linux, macOS, browser.
- What was really run: [PLATFORM_MATRIX.md](PLATFORM_MATRIX.md).

## Current baseline
- All gates pass: 691 tests passed, 0 failed, 16 ignored, and 46 tests of the connectors in Python. The tests that need Blender ran on their own with 5.3: 15 passed.
- Commands, measurements and findings F1 to F10: [BASELINE.md](BASELINE.md).

## Active task
- None. Last: [the test of bent meshes that sometimes failed](tasks/2027-01-02-bent-mesh-tier-test.md). Before it: [dark specks, large soft bodies, smooth glass](tasks/2027-01-02-specks-soft-export-engine-checks.md), committed in `06e0104`; the checks inside Unreal and Unity are open. Before it: [glass, more of Aether in Unreal, checks in real windows](tasks/2027-01-02-glass-unreal-parity-checks.md), committed in `726cc29`, never run inside the engines. Before it: [limits of the exchange](tasks/2027-01-01-interchange-limits.md), committed in `6046073`. Before it: [connectors for Unity and Unreal](tasks/2027-01-01-unreal-unity-bridges.md), committed in `11b3e3a`. Before it: [lamp shadows, keys for settings, driven movement](tasks/2027-01-01-lamp-shadows-keys-driven-movement.md), part of 0.6.0. Before it, committed in `37ebf48`: [spot and area lights, flat cameras, and moving lights between Blender and Aether](tasks/2027-01-01-blender-spot-area-ortho-animation.md). Before it: [lights and cameras between Blender and Aether](tasks/2027-01-01-lights-and-cameras.md). Before it: [Blender connector](tasks/2026-12-31-blender-connector.md). Before it: [fast bodies wake what they hit](tasks/2026-12-31-fast-hits-wake-sleepers.md). Before it: [exchange with other 3D programs](tasks/2026-12-30-asset-interchange.md), released as 0.5.0, [faster distance fields, weak devices, versions, shape keys](tasks/2026-12-30-gi-versions-shape-keys.md), before it [the remaining blockers](tasks/2026-12-30-remaining-blockers.md) and [rigging, App Bundles, distance fields, compressed textures](tasks/2026-12-30-rigging-aab-sdf-textures.md).

## Releases
- `v0.3.0` and `v0.4.0` have tags without downloads, and 0.5.0 has no tag: the pipeline failed. In 0.5.0, the editor on the Intel Mac needed more than the 30 seconds that its MCP server waits. `.github/check_download.py` asks again since 0.6.0.
- Before a tag, try the pipeline with `gh workflow run aether-ci.yml`.

## Known blockers
- No P0 blockers.
- Unreal 5.8 and Unity 6.3 are not installed. The owner has to do that, with their accounts. Then run both `check.py`.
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
- [ADR 0016: Links remember what both sides agreed on, and an add-on exchanges only differences](adr/0016-links-with-blender.md)
- [ADR 0017: Clips change settings through bones, and shaders do not assume an eye](adr/0017-keyed-settings-and-flat-views.md)
- [ADR 0018: All lamps share one atlas of shadow maps](adr/0018-shadows-of-lamps.md)
- [ADR 0019: One program moves what constraints and drivers move](adr/0019-who-moves-what-blender-drives.md)
- [ADR 0020: Engines build their own assets, and one link serves several programs](adr/0020-connectors-for-unity-and-unreal.md), partly replaced by 0023
- [ADR 0021: Corners of faces carry everything that belongs to them, and points up to eight bones](adr/0021-corners-and-eight-bones.md)
- [ADR 0022: See-through surfaces are drawn after everything else, sorted by object](adr/0022-see-through-surfaces.md), replaced by 0025
- [ADR 0023: Unreal imports twins, and only differences are copied](adr/0023-merging-in-unreal.md), partly replaced by 0026
- [ADR 0024: Packages hold what makes a game of a scene, also where others cannot run it](adr/0024-games-in-packages.md)
- [ADR 0025: See-through surfaces are sorted for each pixel, and lit like the others](adr/0025-see-through-surfaces-sorted-by-pixel.md)
- [ADR 0026: New versions of assets lie beside the old ones in Unreal](adr/0026-versions-of-assets-and-undo-in-unreal.md)
- [ADR 0027: Light is looked up one pixel outside of simplified meshes](adr/0027-detail-rays-and-shadows.md)
- Numbers of meshlets differ between runs, because threads finish in any order. Tests may not depend on them. Their colours in the debug views are never grey, which stands for meshes without meshlets; this is why `bent_meshes_look_the_same_in_every_tier` failed now and then until 2027-01-02.
- Product decisions of 2027-01-02: large soft bodies get fewer pictures per second, their meshes are never simplified. Smooth glass may cost up to 1.5 ms for 200 panes, and there is none on Tier 0.

## Product decisions
Made by the project owner on 2026-12-29:
- Rigging, AAB export, SDF GI and texture compression were still planned then; all four are implemented since 2026-12-30.
- The Blender add-on is GPL-3.0-or-later in its own folder, and its link is off by default (2026-12-31). Official support is for Blender 4.5 LTS, 5.2 LTS and 5.3; only 5.3.1 has been tested.
- Scene version 10, rig data 3, commands 6 and package format 3 are approved (2027-01-01). Area lights are 180-degree spots in `.glb`.
- All lights cast shadows unless turned off, also in old scenes. Scene version 11, commands 7 and package format 4. Taking over mutes constraints and drivers in Blender, and the interface says so (2027-01-01).
- Connectors for Unity 6.3 and 6.7 and Unreal 5.8 and 5.9 are MIT. Datasmith goes through Unreal's own importer. Package format 5, with 4 still read (2027-01-01).
- Scene version 12, commands 8, rig data 4 and package format 6, the first and third only when needed. Four sets of UVs, eight bones per point, see-through objects sorted as a whole. Scripts travel as text. In a conflict, Unreal's version stays. The lists of checks inside the engines stay open until somebody runs them (2027-01-01).
- Unreal gets soft bodies as recordings, and new versions of assets beside the old ones with a command to clean up. Glass casts shadows without colour. Unity and Unreal are not installed for now, so the checks inside them stay open (2027-01-02).
- Agents may save and open files. They can import and export 3D files; no MCP tool saves or opens scenes yet (F6).
- Rust 1.96 is the MSRV since 2026-12-30, because `openusd` 0.9 declares it. CI checks it in the `check-oldest-rust` job; change it together with `rust-version` in `Cargo.toml`.

## Open questions
- None.

## Update policy
Record concise facts, paths, exact command outcomes and links to ADRs. Label assumptions explicitly. Remove stale state only after checking whether it remains relevant.
