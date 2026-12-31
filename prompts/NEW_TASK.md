# New Aether Engineering Task

## Task
Implement universal 3D asset interoperability in Aether—covering model, OpenUSD, animation/mocap, material, texture, point cloud, and CAD import, editing, conversion, and export across major 3D platforms.

## User-visible outcome
Users should be able to import, edit, convert, and export 3D assets, scenes, animations, materials, textures, point clouds, and CAD models across industry-standard formats—with first-class OpenUSD (`USD`, `USDA`, `USDC`, `USDZ`) scene composition, hierarchy, variants, layers, instancing, skeleton/animation preservation, and MaterialX translation—directly within Aether's editor, CLI, and asset pipeline.

## Constraints
- Preserve the existing ECS architecture.
- Reuse and extend the current asset pipeline (`aether_asset`, `aether_dcc`, `aether_core`) wherever possible.
- Maintain EngineCommand and CommandBus principles for scene/asset import and editing operations.
- Support applicable native and WebAssembly targets (clearly gating or documenting any native-only format backends).
- Avoid unnecessary external dependencies; ask before introducing major new crates or native C/C++ dependencies.
- Preserve backward compatibility with existing projects and `.aether` / `.glb` workflows.

## Acceptance criteria
- **Critical — OpenUSD (`USD`, `USDA`, `USDC`, `USDZ`):**
  - Implement USD scene importer and USD scene exporter.
  - Support USD hierarchy, asset references, and instancing.
  - Support USD variants, layers, and overrides.
  - Preserve skeletons and animations across USD import/export.
  - Implement MaterialX shader translation for USD/MaterialX materials.
- **Critical — Universal model importer & exporter:**
  - Import `GLTF`, `GLB`, `FBX`, `OBJ`, `STL`, and `PLY`.
  - Export `GLTF`, `GLB`, `FBX`, `OBJ`, and `USD`.
- **High — Animation, motion capture, materials & textures:**
  - Support animation and motion capture interchange (`FBX`, `BVH`, `glTF` animations, mocap data).
  - Support material interchange (`MaterialX`, `OpenPBR`).
  - Support texture interchange (`PNG`, `JPEG`, `TIFF`, `EXR`, `HDR`, `KTX2`).
- **Medium — Point clouds & CAD:**
  - Support point cloud import/interchange (`PLY`, `LAS`, `LAZ`).
  - Support CAD interchange (`STEP`, `IGES`).
- Preserve serialization, CommandBus/EngineCommand, and undo/redo behavior where applicable.
- Add automated round-trip and format-conformance tests for each supported format and OpenUSD composition feature.
- Update documentation (`README.md`, `ARCHITECTURE.md`, `DCC_SPEC.md`, `AGENT_FIRST_SPEC.md`, `ROADMAP.md`) to accurately reflect supported formats and any platform limitations.

## Explicit non-goals
- Do not rewrite the renderer.
- Do not replace the ECS.
- Do not refactor unrelated VM or deployment functionality.

## Execution authorization
Research, repository inspection, planning, implementation and safe testing are authorized.

Ask before introducing major dependencies, breaking public APIs or making destructive changes.
