# New Aether Engineering Task

## Task
Implement shadow casting for spot, area, and point lights, add editor keyframe authoring for keyed settings, handle constraint/driver/parent-driven movement edits from Aether, and fix the Chrome browser test shutdown error.

## User-visible outcome
Spot, area, and point lights cast accurate shadows in Aether instead of shining through walls; artists can both play and set keyed settings directly in the Aether editor; Aether handles or edits movement affected by constraints, drivers, or parents cleanly with Blender sync; and the Chrome browser test suite exits cleanly without reporting a browser-closing error.

## Constraints
- Preserve the existing ECS architecture.
- Reuse and extend the current renderer, animation/keyframe system, `aether_core`, `aether_interchange`, and `aether_ui` wherever possible.
- Maintain `EngineCommand` and `CommandBus` principles (including undo/redo) for keyframe authoring, light shadow settings, and transform/constraint/parent edits.
- Support applicable native and WebAssembly targets (verifying shadow rendering, editor keyframing, and browser test shutdown on WASM/Chrome as well as native).
- Avoid unnecessary external dependencies; ask before introducing major new crates or native C/C++ dependencies.
- Preserve backward compatibility with existing scenes, commands, and Blender link packages.

## Acceptance criteria
- **Critical — Light Shadows (Spot, Area, and Point Lights):**
  - Implement shadow casting for **spot lights**, **area lights**, and **point lights** so they no longer shine through walls/geometry.
  - Expose appropriate shadow controls/properties on lights, preserve them in scene serialization and `CommandBus`/`EngineCommand`, and synchronize shadow settings cleanly with Blender where applicable.
- **High — Editor Keyframe Authoring for Keyed Settings:**
  - Allow users to **set/create, edit, and delete keyframes** for keyed settings in the editor (not only play back existing keyed settings).
  - Ensure keyframe edits go through `EngineCommand`/`CommandBus` with undo/redo support and synchronize cleanly with the Blender live link / round-trip workflow.
- **High — Movement from Constraints, Drivers, or Parents:**
  - Address the limitation where movement from constraints, drivers, or parents cannot be changed from Aether—supporting safe editing/override or clear, non-destructive handling and feedback across Aether and Blender sync.
- **High — Chrome Browser Test Shutdown Fix:**
  - Reproduce and identify the root cause of the error reported by Chrome when closing at the end of the browser test.
  - Fix the shutdown/cleanup issue so the Chrome browser test passes and exits cleanly with zero browser-closing errors.
- **Quality & Verification:**
  - Add automated tests covering light shadows (spot, area, point), editor keyframe authoring/playback/undo, constraint/driver/parent movement handling, and the Chrome browser test shutdown.
  - Update documentation (`README.md`, `ARCHITECTURE.md`, `DCC_SPEC.md`, `ROADMAP.md`, and engineering task/state docs) to accurately reflect shadow support, keyframe authoring, constraint/parent movement behavior, and any remaining limitations.

## Explicit non-goals
- Do not rewrite the entire renderer from scratch.
- Do not replace the ECS.
- Do not refactor unrelated VM or deployment functionality.

## Execution authorization
Research, repository inspection, planning, implementation and safe testing are authorized.

Ask before introducing major dependencies, breaking public APIs or making destructive changes.
