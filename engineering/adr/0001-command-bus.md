# 0001: Every scene edit is a serializable command

- Status: accepted (recorded from existing code, 2026-12-29)

## Context
People, scripts and agents all edit the same scene and need the same undo.

## Decision
Edits are `EngineCommand` values run by `CommandBus::dispatch`. Mutating methods of `Scene` are `pub(crate)`. Each applied command returns an exact replay and an inverse. Two exceptions, `simulate` and `place`, work only in play mode, whose end restores the scene. Render settings are commands too, but are neither saved nor undone.

## Consequences
- A new edit needs a command variant, an inverse, a label and, for drags, a merge rule.
- `LoadScene`, `Undo` and `Redo` cannot be part of a batch. `LoadScene` clears the history.
- Command JSON is used by agents, so renaming a variant or field is a breaking change.

## Evidence
`crates/aether_core/src/command.rs`, `command_bus.rs`, `scene.rs`; tests in `crates/aether_core/tests/commands.rs`. The original alternatives are not recorded.
