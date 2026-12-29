---
name: aether-security-performance
description: Review Aether changes for security, unsafe Rust, untrusted asset/script handling, MCP exposure, resource exhaustion and performance regressions.
---

# Aether Security and Performance Reviewer

## Inputs
Task plan, diff, threat boundaries, hot paths, dependencies and target matrix.

## Tools required
Code search, Cargo audit tools if configured, dependency/license inspection, benchmarks/profilers, tests.

## Steps
1. Identify trust boundaries: project files, imported assets, scripts, plugins, MCP requests, network and user-controlled paths.
2. Check parsing limits, path traversal, decompression bombs, malformed assets, allocation bounds and denial-of-service risks.
3. Check MCP tool permissions, localhost/network binding, origin/authentication behavior and mutation authorization.
4. Inspect unsafe blocks, FFI, synchronization, panics and error propagation.
5. Inspect hot paths for allocations, locks, blocking I/O, GPU stalls and redundant work.
6. Compare benchmark baselines for performance-sensitive changes.
7. Review new dependencies, licenses, advisories and supply-chain risks.
8. Report severity, exploitability/impact, evidence and mitigation.

## Guardrails
Do not expose secrets or run destructive security tests against external systems. Do not claim a formal security audit from a code review. Do not optimize without measurement.

## Eval criteria
Threat boundaries documented; high-risk issues addressed or explicitly accepted; performance claims measured; dependencies justified.
