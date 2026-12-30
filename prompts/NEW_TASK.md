# New Aether Engineering Task

## Task
Complete Aether's skeletal animation, export, mesh-editing, and rendering integration by resolving the remaining gaps in the skeletal animation system.

## User-visible outcome
Users should be able to import and export animated 3D characters (including bones, clips, and morph targets) in `.glb`, edit skinned meshes without losing bone binding, attach entities to bones, use IK, retargeting, blend trees, and root motion, render animated meshes with meshlet detail reduction and accurate per-pixel TAA motion vectors, and preview animations reliably in the editor window and exported games.

## Constraints
- Preserve the existing ECS architecture.
- Reuse the current asset pipeline wherever possible.
- Maintain EngineCommand and CommandBus principles.
- Support applicable native and WebAssembly targets.
- Avoid unnecessary external dependencies.
- Preserve backward compatibility with existing projects.

## Acceptance criteria
- Implement morph targets (blend shapes), inverse kinematics (IK), animation retargeting, blend trees, root motion, and bone attachments (attaching entities to bones).
- Export skeletons, bones, skinning data, and animation clips in `.glb` export instead of omitting them with a warning.
- Preserve and update vertex skinning data when adding or removing points on a skinned mesh instead of detaching it from its bones.
- Support meshlet detail reduction for animated/skinned meshes.
- Supply per-vertex/per-pixel skeletal motion vectors to temporal anti-aliasing (TAA) rather than whole-object motion only.
- Preserve serialization, CommandBus/EngineCommand, and undo/redo behavior across all new features.
- Add automated tests covering the new animation features, `.glb` export round-trip, skinned mesh topology edits, meshlets, and TAA motion vectors.
- Verify the editor animation preview buttons manually in the running editor window in addition to the interface test harness.
- Update documentation to reflect the implemented capabilities.

## Explicit non-goals
- Do not rewrite the renderer.
- Do not replace the ECS.
- Do not refactor unrelated DCC functionality.

## Execution authorization
Research, repository inspection, planning, implementation and safe testing are authorized.

Ask before introducing major dependencies, breaking public APIs or making destructive changes.
