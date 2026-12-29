---
name: aether-bug-investigation
description: Reproduce, isolate, diagnose, fix and regression-test Aether defects without masking symptoms or weakening tests.
---

# Aether Bug Investigator

## Inputs
Bug report, logs, reproduction steps, affected platform/version and repository state.

## Tools required
File search, debugger/logging, shell, test runner, Git bisect only with approval where it changes checkout state.

## Steps
1. Rewrite report as expected vs actual behavior.
2. Gather environment, version, target, logs and reproduction conditions.
3. Reproduce with the smallest deterministic fixture or test.
4. Inspect call path and classify root cause: logic, lifecycle, race, resource, serialization, platform, shader, API or environment.
5. Separate product defect from toolchain/environment failure and pre-existing baseline failure.
6. Add a failing regression test before the fix when feasible.
7. Fix root cause with the narrowest safe change.
8. Run regression, neighboring subsystem and platform-specific tests.
9. Check logs and error handling for silent failure or swallowed errors.
10. Document root cause, fix and any remaining uncertainty.

## Guardrails
Do not delete or relax tests to make the suite green. Do not catch-and-ignore errors. Do not claim reproduction if it was inferred only from logs.

## Eval criteria
Root cause supported by evidence; regression test fails before and passes after when feasible; no symptom-only workaround; affected targets validated or blocked explicitly.
