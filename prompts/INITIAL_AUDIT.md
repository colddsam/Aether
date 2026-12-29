# Aether Initial Engineering Baseline Audit

Do not implement product features during this audit.

1. Inspect git status, branch, recent commits, repository tree and all project instructions.
2. Read architecture, agent-first, renderer, DCC, simulation, deployment/VM, security, release, roadmap and research documents that exist.
3. Inspect Cargo workspace members, dependency graph, feature flags, target-specific dependencies, build scripts and CI workflows.
4. Map actual supported platforms and distinguish compile, integration, runtime and device verification.
5. Discover existing test commands, fixtures, benchmarks, shader validation and VM profiles.
6. Run safe baseline checks where the environment supports them. Record exact commands and outputs; do not fix unrelated failures.
7. Identify architecture/documentation drift, missing tests, risky dependencies, security boundaries and performance-sensitive loops.
8. Create or update:
   - `engineering/PROJECT_STATE.md`
   - `engineering/BASELINE.md`
   - `engineering/PLATFORM_MATRIX.md`
   - `engineering/DEPENDENCY_MAP.md`
9. Create ADRs only for decisions already established by evidence; do not invent decisions.
10. Return prioritized findings: P0 blockers, P1 risks, P2 improvements, P3 opportunities.

Do not claim the audit is exhaustive if some files, targets, devices, GPUs, or checks were unavailable.
