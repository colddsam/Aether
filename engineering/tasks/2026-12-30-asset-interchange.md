# Universal 3D asset interchange

- Status: done, released as 0.5.0
- Class: feature
- Specification: `prompts/NEW_TASK.md`

## Decisions by the project owner (2026-12-30)
1. OpenUSD through the pure-Rust `openusd` 0.9 crate. The oldest supported Rust rises from 1.95 to 1.96.
2. Imported USD stays editable: scenes keep the source layers, variants can be switched with an undoable command, and export writes edits as an override layer. Scenes with USD need scene version 8 and commands version 4; others keep their version (ADR 0012).
3. Allowed dependencies: `las` with `laz`, `step-io`, the TIFF, EXR and HDR features of `image`, and `roxmltree`. `step-io` was dropped later: rustc overflows its stack on Windows.

## Design
- New crate `aether_interchange` (formats, and their conversion to and from scenes) above `aether_core`. Exported games never contain it.
- Import: file bytes -> neutral model -> one `EngineCommand::Batch`, as `import_glb` does already. So undo, macros and agents work alike.
- Export: scene -> neutral model -> file bytes and a list of what the format cannot hold.
- `aether_core` only stores USD layers and which prim an entity came from. It does not know the USD library.
- The editor, `aether convert` in the CLI and MCP tools call the same functions.

## Defaults chosen without asking
- FBX, OBJ, STL, PLY, BVH, MaterialX and IGES are our own code. `ufbx` is C code and cannot write; `fbxcel` had no release since 2022.
- Point clouds become the splats that the renderer draws already.
- HDR and EXR pictures become 8-bit PNG, since scenes hold no others. The import says so.

## Steps
1. Neutral model and mesh formats: OBJ, STL, PLY, glTF with separate files.
2. Textures: TIFF, EXR, HDR, KTX2.
3. Animation: BVH, FBX.
4. OpenUSD: reading, writing, layers, variants, instances, skeletons.
5. MaterialX and OpenPBR.
6. Point clouds: PLY, LAS, LAZ. CAD: STEP, IGES.
7. Editor, CLI and MCP.
8. Tests per format, platform checks, documents.

## Risks
- `openusd` may break its interface before 1.0: only the `usd` module uses it.
- Files are untrusted: sizes are limited, and references may not leave the folder of the file.
- Curved CAD surfaces are turned into triangles by our own code, which has to name what it cannot handle.

## Rollback
Remove the crate and its three callers. Scenes without USD do not change.

## Interruption
At 18:04 on 2026-12-30 a `git reset` outside of Claude Code removed all changes to files that Git knew. New files stayed. The edits were made again from the log of the session, with their checks.

## Acceptance criteria
| Criterion | Status | Evidence |
| --- | --- | --- |
| OpenUSD import and export, hierarchy, references, instances, variants, layers, overrides, skeletons, animations | Met | `tests/usd.rs` (22 tests), files of OpenUSD 26.11 |
| MaterialX translation, OpenPBR | Met for uniform values, images and common nodes; others are named | `tests/usd.rs`, `tests/other_files.rs` |
| Import glTF, GLB, FBX, OBJ, STL, PLY; export glTF, GLB, FBX, OBJ, USD | Met. FBX was only tested against our own files, not those of Autodesk or Blender | `tests/meshes.rs` |
| Motion capture | Met: BVH, FBX, glTF | `tests/meshes.rs`, `tests/other_files.rs` |
| Textures | Met; scenes hold 8 bits per channel | `tests/other_files.rs`, test of `aether convert` |
| Point clouds PLY, LAS, LAZ | Met | `tests/other_files.rs` |
| CAD STEP, IGES | Met for solids and trimmed surfaces; written with flat faces | `tests/cad.rs`, 39 files of OpenCASCADE 8.0 |
| Undo, commands, versions | Met | `layers_belong_to_the_entities_that_come_from_them`, `compatibility.rs` |

## Results (Windows 11, cargo 1.100.1)
| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS |
| `cargo check --workspace --locked`, and editor, cli, runtime alone | PASS |
| `cargo test --workspace --locked --no-run`, then every test program, those of the renderer one at a time | PASS: 503 passed, 0 failed, 15 ignored |
| `cargo clippy --locked -p aether_editor -p aether_runtime --target wasm32-unknown-unknown -- -D warnings` | PASS |
| `cargo check --locked -p aether_interchange` for Linux x64 and arm64, macOS arm64, Android arm64, wasm32 | PASS |
| `cargo +1.95.0 check --locked --workspace --ignore-rust-version` | PASS. Rust 1.96 itself is not installed here |
| Volume and area of 39 STEP and IGES files against OpenCASCADE | PASS: at most 1.7% off, no gaps |
| OpenUSD 26.11 opens Aether's files | PASS: no composition errors, equal bounds. It has no MaterialX there, so it could not check OpenPBR |
| Editor over MCP: import, variant, undo, export, picture | PASS |
| Windows game exported from a scene with OpenUSD | PASS: 60 FPS for 7 s, no errors |

Four render tests failed once with "Out of Memory" while other GPU tests ran beside them, and pass alone.

## Security
- Hostile files that refer to the same parts again and again, or have huge faces, are refused (`files_that_grow_without_end_are_refused`, `layers_that_grow_without_end_are_refused`, `faces_with_too_many_corners_are_refused`).
- No `unsafe` in the new crate. OSV knew no advisories for the new dependencies on 2026-12-30. Not fuzzed.

## Performance
A STEP plate with 400 holes takes 0.6 s and with 1600 holes 8.6 s (debug build, single runs). The time grows with the square of the points of a face.

## Follow-ups
- Try FBX files of Autodesk, Blender and Mixamo.
- Click through the menus of the editor in a window and in a browser.
- Fuzz the readers.
- A faster way to fill faces with many holes.

## Sources (2026-12-30)
[openusd](https://github.com/mxpv/openusd), [AOUSD Core Specification 1.0](https://forum.aousd.org/t/core-spec-1-0-is-here/2796), [MaterialX PBR](https://github.com/AcademySoftwareFoundation/MaterialX/blob/main/documents/Specification/MaterialX.PBRSpec.md), [las-rs](https://github.com/gadomski/las-rs), [step-io](https://github.com/elgar328/step-io), [ufbx](https://github.com/ufbx/ufbx-rust), [fbxcel](https://github.com/lo48576/fbxcel).
