# 0002: Exported games leave out editor code

- Status: accepted (recorded from existing code, 2026-12-29)

## Context
Games should not carry the modeling kit, egui, the MCP server or exporters.

## Decision
Editor-only code in shared crates is behind the `editing` feature, which `aether_runtime` leaves off. Meshes are baked while cooking.

## Consequences
- Shared crates have to compile with and without `editing`.
- Feature unification can hide a missing feature, so each app is also checked alone.

## Evidence
Workspace manifests; `games_contain_no_editor` in `crates/aether_build/tests/cook.rs`; "Check each program on its own" in `aether-ci.yml`. The original alternatives are not recorded.
