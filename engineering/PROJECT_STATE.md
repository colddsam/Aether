# Aether Project State

> Maintained by the engineering agent. Only verified facts belong here.

## Last verified
- Date: 2026-12-30
- Commit: `731823d`; skeletal animation on top of `d194723`, not committed
- Branch: `main`, level with `origin/main`

## Product architecture
- Rust 2024 workspace, version 0.2.0: 15 crates, 3 apps, about 72,000 lines of Rust and 3,300 of WGSL.
- Every edit is an `EngineCommand` on the `CommandBus`. See [ADR 0001](adr/0001-command-bus.md).
- Crates, data flow and versioned formats: [DEPENDENCY_MAP.md](DEPENDENCY_MAP.md).

## Supported targets
- Games: Windows x64, Linux x64 and arm64, macOS universal, web, Android, iOS (as an Xcode project).
- Editor: Windows, Linux, macOS, browser.
- What was really run: [PLATFORM_MATRIX.md](PLATFORM_MATRIX.md).

## Current baseline
- All gates pass: 385 tests passed, 0 failed, 9 ignored.
- Commands, measurements and findings F1 to F10: [BASELINE.md](BASELINE.md).

## Active task
- None. Last: [skeletal animation](tasks/2026-12-29-skeletal-animation.md) and [its completion](tasks/2026-12-29-animation-completion.md), waiting for review and commit.

## Known blockers
- No P0 blockers.
- No physical phones, Macs or iOS signing available locally.

## Recent verified decisions
- [ADR 0001: Every scene edit is a serializable command](adr/0001-command-bus.md)
- [ADR 0002: Exported games leave out editor code](adr/0002-editor-code-behind-features.md)
- [ADR 0003: Releases contain ready-made players](adr/0003-ready-made-players.md)
- [ADR 0004: Skinned meshes are bent on the processor](adr/0004-skinning-on-the-processor.md)
- [ADR 0005: Bent meshes keep their meshlets and their last points](adr/0005-detail-and-motion-of-bent-meshes.md)

## Product decisions
Made by the project owner on 2026-12-29:
- Rigging, AAB export, SDF GI and texture compression are still planned. Imported rigs now play; making or editing rigs in the 3D studio is still missing.
- Agents may save and open files. No MCP tool does this yet (F6).
- Rust 1.95 is a real MSRV. CI checks it in the `check-oldest-rust` job; change it together with `rust-version` in `Cargo.toml`.

## Open questions
- None.

## Update policy
Record concise facts, paths, exact command outcomes and links to ADRs. Label assumptions explicitly. Remove stale state only after checking whether it remains relevant.
