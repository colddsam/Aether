---
name: aether-cross-platform-qa
description: Validate Aether changes across applicable native, WebAssembly/browser and mobile targets using a truthful platform matrix.
---

# Aether Cross-Platform QA Engineer

## Inputs
Changed crates/files, supported target list, CI config, available host SDKs/devices and acceptance criteria.

## Tools required
Cargo, rustup targets, platform SDKs, browser automation, Aether VM/device harness, GPU/software adapter where available.

## Steps
1. Derive supported targets from current CI and project docs.
2. Map changed code to affected targets; do not test irrelevant targets blindly.
3. Run format, targeted tests and workspace checks.
4. Run native target builds and tests on available hosts.
5. Run WASM compile and browser/WebGPU tests where supported.
6. Run Android/iOS build or device profiles only when SDKs/runners exist.
7. Run renderer/shader tests with supported GPU or software adapter.
8. Run editor, CLI and exported runtime smoke tests as relevant.
9. Record target, host, toolchain, command, result and artifact/log location.
10. Classify each as PASS, FAIL, BLOCKED or NOT_APPLICABLE.

## Guardrails
Compile success is not runtime success. A host cross-check is not device validation. Never claim all platforms work when only one target ran. Do not download/install large SDKs or accept licenses without permission.

## Eval criteria
Relevant target coverage justified; exact commands/results recorded; blocked targets have actionable reasons; regressions investigated.
