# 0013: Games do what the device can, and Auto knows distance fields

- Status: accepted (2026-12-30). Replaces "A game does what the scene says, even on a weak device" in [0011](0011-renderer-settings-in-scenes.md) and "`Auto` never chooses it" in [0007](0007-distance-field-light.md).

## Context
A scene saved with Tier 1 and distance fields ran at 2.9 FPS on a software renderer. Distance fields had become fast and bright enough to be more than a choice by hand.

## Decision
- In a game, the tier of the scene is the most that is used. The device's own automatic tier is the limit: Tier 0 on Android, integrated and software GPUs, Tier 1 on unknown ones, Tier 2 on graphics cards. Unless that is Tier 2, distance fields and ReSTIR become `Auto`.
- `adapt_to_device`, saved with the scene and true by default, turns this off for those who want the same everywhere.
- The editor always shows what was chosen, so that an author can work on settings for better computers.
- `Auto` means: off on Tier 0; on Tier 1 distance fields on graphics cards and screen space on others; ReSTIR on Tier 2. ReSTIR chosen on Tier 1, where it does not exist, means the same as `Auto`.
- All of this is decided in `aether_core` (`CommandBus::render_tier`, `CommandBus::gi_mode`, `GiMode::resolve_on`), without a graphics device.

## Alternatives
- **Lowering quality while the frame rate is low:** more exact, but the picture changes while one plays and differs from run to run. It can be added on top later.
- **Always using the scene's settings but warning:** players cannot do anything about a warning.

## Consequences
- A strong integrated GPU does less than it could. Its game can turn `adapt_to_device` off.
- Scenes on Tier 1 look different on graphics cards than before: distance fields instead of screen space, for about 0.6 ms more at 1920 x 1080 on an RTX 4060 Laptop.

## Evidence
`games_adapt_to_weak_devices` in `crates/aether_core/tests/commands.rs`, `games_use_the_rendering_settings_of_their_scene` in `crates/aether_build/tests/cook.rs`, and runs of exported games in [PLATFORM_MATRIX.md](../PLATFORM_MATRIX.md).
