# 0011: Scenes hold their renderer settings

- Status: accepted (2026-12-30). Versions and unknown names: replaced by [0012](0012-versions-that-tell-what-a-file-needs.md). Weak devices: replaced by [0013](0013-games-do-what-the-device-can.md).

## Context
The tier, anti-aliasing and kind of global illumination were lost when the editor closed, and exported games always chose by themselves.

## Decision
- `SceneDocument` has an optional field `rendering`, which is left out while everything is at its default. The player needs no code of its own: loading the scene applies it.
- The version of scenes stays 6. Aether 0.3.0 ignores fields that it does not know, so it still opens these scenes.
- A setting that the device cannot do is kept in the file but not used. A name that this version does not know counts as the default.
- These settings stay outside of undo, as before. Debug views and the memory budget are not saved.

## Alternatives
- **Version 7:** 0.3.0 would refuse scenes for a setting that it can do without.
- **Settings of the project or the export:** there is no project file, and agents could not set them with commands.

## Consequences
- A game does what the scene says, even on a weak device that would have chosen less. Tier 1 with distance fields on a software renderer is slow.

## Evidence
`games_use_the_rendering_settings_of_their_scene` in `crates/aether_build/tests/cook.rs`, `crates/aether_core/tests/commands.rs`, `crates/aether_agent/tests/compatibility.rs`.
