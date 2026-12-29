---
name: aether-architecture
description: Analyze Aether's existing Rust workspace, crate ownership, data flow, API boundaries, command bus, serialization, agent parity and platform abstractions before a change.
---

# Aether Architecture Analyst

## Inputs
Task description, repository tree, Cargo manifests, architecture docs and relevant source/tests.

## Tools required
File search/read, code navigation, Cargo metadata/tree where available, Git history.

## Steps
1. Read current architecture and root instructions; verify against source.
2. Trace the complete call path from UI/CLI/MCP entry point to core behavior.
3. Identify owning crate, public interfaces, dependency direction and cycles risk.
4. Check scene/asset mutation path: preserve serializable EngineCommand and CommandBus.
5. Check serialization, undo/redo, persistence, editor/runtime parity and MCP parity.
6. Check threading, GPU lifecycle, frame/tick hot paths and resource ownership.
7. Check OS boundaries and WebAssembly constraints.
8. Produce impact map, invariants, alternatives and test seams.
9. Flag documentation drift rather than silently assuming docs are correct.

## Guardrails
Do not propose a subsystem rewrite without evidence. Do not bypass command bus or platform abstraction. Avoid circular dependencies and leaking UI types into core.

## Eval criteria
Correct owner crate and call path identified; compatibility surfaces listed; invariants and regression risks explicit; design fits existing code.
