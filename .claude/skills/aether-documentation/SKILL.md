---
name: aether-documentation
description: Update Aether's user docs, developer docs, API examples, changelog, ADRs and persistent engineering state after verified changes.
---

# Aether Documentation Engineer

## Inputs
Verified implementation, tests, design decisions, changed public APIs and task report.

## Tools required
File read/write, code examples, tests for examples where supported.

## Steps
1. Identify which user/developer docs are affected.
2. Update usage, setup, compatibility, limitations and migration instructions.
3. Update examples to match actual APIs; compile/test examples where feasible.
4. Add changelog entry following repository conventions.
5. Add ADR only for durable architecture decisions.
6. Update `engineering/PROJECT_STATE.md`, platform matrix and task report with verified facts.
7. Include exact test results and blocked checks.
8. Review docs for stale claims, unsupported platforms and misleading completion language.

## Guardrails
Do not document planned behavior as shipped. Do not claim platform support based only on intended design. Avoid duplicating large architecture documents in project memory.

## Eval criteria
Docs match implementation; examples are valid or clearly marked; compatibility/limitations explicit; engineering state is concise and evidence-backed.
