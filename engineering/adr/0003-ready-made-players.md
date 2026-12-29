# 0003: Releases contain ready-made players

- Status: accepted in v0.2.0 (recorded from existing code, 2026-12-29)

## Context
v0.1.0 needed Rust, and for Android also Gradle and the SDK, on the user's computer.

## Decision
CI compiles a player for every platform. An export adds the cooked game to it. Aether writes and signs the APK itself. Source checkouts compile the player first.

## Consequences
- Exports work offline and without tools.
- Players and editor share the package format. A players folder is accepted only if its version number matches, so two different builds with the same version are not told apart.
- Android v2 signing is maintained in this repository.

## Evidence
`crates/aether_build/src/player.rs`, `apk/`; `RELEASE.md`; commit `6ebeb81`; the `check-download` job.
