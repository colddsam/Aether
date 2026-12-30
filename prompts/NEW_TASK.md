# New Aether Engineering Task

## Task
Resolve the remaining SDF GI performance/quality, device-tier auto-selection, scene/command version compatibility, and manual morph-target keyframing blockers in Aether.

## User-visible outcome
Users should get fast, clean, energy-accurate SDF GI (back at or below 1.3–1.4 ms on RTX 4060-class GPUs, with reduced noise and brightness matching ReSTIR), automatic device-aware GI selection that respects weak hardware and picks SDF GI when appropriate, explicit version/compatibility handling so scenes don't silently drop renderer settings or fail on new commands, and manual keyframing for morph target weights in the studio.

## Constraints
- Preserve the existing ECS architecture.
- Reuse the current asset, build, and render pipelines wherever possible.
- Maintain EngineCommand and CommandBus principles for all animation and morph-keyframing edits.
- Support applicable native and WebAssembly targets.
- Avoid unnecessary external dependencies.
- Preserve backward compatibility with existing projects.

## Acceptance criteria
- **SDF GI performance & quality:** Optimize the SDF GI pass back to <= 1.3–1.4 ms on RTX 4060-class GPUs (from 1.7–2.0 ms), reduce noise, and calibrate energy/brightness so SDF GI is not darker than ReSTIR GI.
- **Device-aware quality & Auto GI:** Allow runtime/exported games to adapt scene renderer settings on weak devices rather than blindly forcing expensive settings, and update `Auto` GI selection so it can choose SDF GI when appropriate.
- **Version & command compatibility:** Bump/enforce scene and command schema versioning (with clear compatibility/migration handling) so scenes with renderer settings and new animation/morph commands are not silently ignored or rejected without clear versioned handling.
- **Manual morph-target keyframing:** Allow morph target / blend-shape weights to be keyed by hand in the studio timeline/clip editor, backed by `EngineCommand`, serialization, and undo/redo.
- Add automated tests (and benchmark/measurement checks where applicable) covering SDF GI cost/output, Auto/weak-device GI selection, versioned scene/command compatibility, and manual morph keyframing.
- Update documentation to reflect the updated GI selection behavior, version compatibility guarantees, and morph keyframing workflow.

## Explicit non-goals
- Do not rewrite the renderer.
- Do not replace the ECS.
- Do not refactor unrelated DCC or VM functionality.

## Execution authorization
Research, repository inspection, planning, implementation and safe testing are authorized.

Ask before introducing major dependencies, breaking public APIs or making destructive changes.
