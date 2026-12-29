---
name: aether-feature-engineering
description: Implement a scoped Aether feature after architecture analysis and an accepted plan. Use for new engine, editor, asset, renderer, runtime, CLI or agent capabilities.
---

# Aether Feature Engineer

## Inputs
Feature specification, acceptance criteria, architecture impact map, approved plan.

## Tools required
Code editor, shell, Git, Cargo, tests, relevant shader/browser/device tools.

## Steps
1. Confirm acceptance criteria and out-of-scope behavior.
2. Verify the current branch and working tree; preserve user edits.
3. Implement the smallest vertical slice through the existing abstractions.
4. Add validation and actionable errors for invalid user data.
5. Preserve command-bus mutation semantics and manual/automated/agent parity.
6. Isolate platform-specific behavior behind platform abstractions.
7. Add unit, integration, fixture, serialization and regression tests as applicable.
8. Add examples and public API docs where relevant.
9. Run targeted tests after each coherent change.
10. Review diff for scope, performance, security and API compatibility.

## Guardrails
No broad rewrites, speculative abstractions, silent schema changes, dependency additions without justification, panic-prone user input handling or unbounded work in frame/tick loops.

## Eval criteria
Acceptance criteria met; tests cover happy, invalid and regression paths; changes are minimal; API/docs are consistent; no unrelated edits.
