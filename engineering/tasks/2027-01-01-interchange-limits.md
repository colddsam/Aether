# Lifting the limits of interchange: merge in Unreal, richer meshes, gameplay in packages

- Status: **implemented** (2027-01-02), after the owner approved all six decisions of section 10. Never run inside Unity or Unreal. What was done differently: section 13.
- Class: feature, with one defect (silent loss on import)
- Specification: `prompts/NEW_TASK.md`
- Inspected on 2027-01-01 at `34c5643` plus the uncommitted work of [the connectors](2027-01-01-unreal-unity-bridges.md). Phases 1 to 4 only.

## 1. Diagnosis

The limits have four separate causes:

1. **Mesh data.** One UV per face corner, no colour, and four bones per point are fixed in the types, from the modeling kernel to the vertex buffer.
2. **Materials and renderer.** Neither knows opacity. Every surface pass is opaque.
3. **Packages** hold `Body` but no joints, soft bodies, characters, sounds or scripts.
4. **Unreal.** The plugin deletes the last import and brings a new one. There is no memory of what both sides agreed on.

None of it has been seen inside an engine, and neither engine is installed here.

## 2. Repository findings

| Finding | Where |
| --- | --- |
| **Defect:** a `.glb` with a second UV set, vertex colours and 25 % opacity loses all three on import **without a warning**. Measured with `aether convert`; what comes out is opaque white with `TEXCOORD_0` only | `aether_dcc::glb`, `read_material`, `read_primitive` |
| `Loop::uv` is one `Vec2`. Operators carry it through `make_face_with_uvs`, `uv_near_corner` and the splits in `mesh.rs`. A wider corner value can take the same way | `aether_dcc::mesh`, `ops/*` |
| `PointWeights` is `[u16; 4]` twice. Skinning runs on the processor (ADR 0004), so more bones need no shader change, only time | `aether_asset::rig`, `aether_animation::pose` |
| `.glb` and OpenUSD readers already read all weight sets, and then keep the strongest four | `glb_rig.rs`, `usd/read.rs`, `fbx/read.rs` |
| A vertex on the GPU has 8 numbers: position, normal, UV | `gpu_types::Vertex`, `meshlet_geometry.wgsl` |
| **Shading meshlets uses 8 storage buffers, the default maximum of WebGPU.** New vertex data has to go into a buffer that exists | `meshlet_geometry.wgsl` (6), `lighting.wgsl` (2) |
| The plain mesh path uses 12 of 16 vertex attributes and 3 of 8 buffers | `gpu_types.rs` |
| `Instance::links` has free bits above the material number and the closed flag | `gpu_types.rs` |
| The visibility buffer stores only a triangle number, so cut-out materials cannot be decided there without reading the material | `visibility.wgsl` |
| Splats are blended after light and fog and before anti-aliasing, and at the end of the scene pass with MSAA. Transparent surfaces fit there | `target.rs` |
| BC7 and ASTC encoders keep alpha, with tests. Compressed game textures need no work | `aether_asset::texture` |
| Receiving merges field by field three ways, and a field can be unknown to older programs (`WITH_BODIES`). New components can use the same way | `aether_interchange::link` |
| Synthesized sounds can be rendered without a sound card, so they can be exported as waves | `aether_audio::synth::render` |
| Scripts are Rhai with limits on work and memory, without `eval` and `import` | `aether_script::api` |
| `EngineCommand` schemas of versions 1 to 7 are fixtures; additions need version 8 | `aether_agent/tests/compatibility.rs` |

## 3. Research (2027-01-01)

| Fact | Source |
| --- | --- |
| glTF: clients SHOULD support `TEXCOORD_0`, `TEXCOORD_1`, `COLOR_0` and one set of joints. Vertex colour is an extra multiplier for the base colour. Eight influences use `JOINTS_1` and `WEIGHTS_1` | [Specification](https://github.com/khronosgroup/gltf/blob/af88c0b9fedcdbf3357edf47b1155fa0d3a7c1e0/specification/2.0/Specification.adoc), lines 1700, 2031, 2701 |
| glTF: `MASK` is opaque where alpha is at least the cutoff; masked surfaces write depth and need no sorting. `BLEND` uses the "over" operator | Same, lines 2928 to 2950 |
| `UsdPreviewSurface`: `opacity`, `opacityThreshold` (above 0 means cut-out), `opacityMode` with `transparent` or `presence` | [Specification](https://openusd.org/release/spec_usdpreviewsurface.html) |
| WebGPU defaults: 8 storage buffers per stage, 16 vertex attributes, 8 vertex buffers, 32 bytes of colour per sample | [WebGPU](https://www.w3.org/TR/webgpu/) (read as a summary; the 8 buffers fit our code) |
| Weighted blended transparency needs no sorting, but is wrong for rather opaque surfaces | [Friederichs et al. 2021](https://graphicsinterface.org/wp-content/uploads/gi2021-22.pdf) (search), [McGuire and Bavoil 2013](https://www.jcgt.org/published/0002/02/09/paper.pdf) (search) |
| Unity: `Mesh.SetBoneWeights` takes up to 255 per vertex. Only `SkinWeights.Unlimited` applies more than four | [SetBoneWeights](https://docs.unity3d.com/ScriptReference/Mesh.SetBoneWeights.html) (search), [SkinWeights](https://docs.unity.com/en-us/engine/6000.3/script-reference/unityengine/skinweights) |
| Unity: `HingeJoint` has limits. `ConfigurableJoint` has locked, limited and free axes and a spring on its linear limit, and can build all other joints. `CharacterController` has radius, height, slope and step | [HingeJoint](https://docs.unity.com/en-us/engine/6000.3/script-reference/unityengine/hingejoint), [ConfigurableJoint](https://docs.unity.com/en-us/engine/6000.3/script-reference/unityengine/configurablejoint), [CharacterController](https://docs.unity.com/en-us/engine/6000.3/script-reference/unityengine/charactercontroller) |
| Unity: `Cloth` requires a `SkinnedMeshRenderer`. Its page says nothing of closed volumes or pressure | [Cloth](https://docs.unity.com/en-us/engine/6000.3/script-reference/unityengine/cloth) |
| Unity tests run with `-batchmode -runTests`; `-quit` must not be used with it | [Command line](https://docs.unity3d.com/Manual/EditorCommandLineArguments.html) (search) |
| Unreal runs Python without windows through `-run=pythonscript`, or with the editor through `-ExecutePythonScript` | [Scripting guide](https://dev.epicgames.com/documentation/unreal-engine/scripting-the-unreal-editor-using-python) (search) |
| Unreal's Interchange has a strategy for reimports that preserves editor changes. How it treats glTF scenes is unknown | [UE-253996](https://issues.unrealengine.com/issue/UE-253996) (search) |
| Unreal takes about 40 GB to download, and older 5.x versions about 115 GB installed. No official number was found | [Forum, 5.8.1](https://forums.unrealengine.com/t/storage-required-to-install-unreal-engine-5-8-1/2740177), [forum, 5.0](https://forums.unrealengine.com/t/unreal-engine-5-02-size-115-gb/593895) (search) |

Epic's pages were only read through search results this time. Reading them directly was allowed for one earlier request only. Facts about Unreal below that have no source here are marked as assumptions.

## 4. Proposed architecture

### 4.1 Mesh data
- `aether_dcc::Corner { uvs, color }` replaces the single UV where operators carry corners. The kernel stores what goes beyond the first UV in a side table that is absent for ordinary meshes, so those cost nothing more.
- **Up to four UV sets** are kept and exchanged. Materials can use the first two; the others pass through untouched. Files with more say what was left out.
- **One colour per corner**, linear RGB and alpha, white if absent. Cutting, extruding, bevelling and subdividing interpolate it as they do UVs.
- `MeshDocument` gets optional `more_uvs` and `colors`. Old documents read as before.
- Render vertices also split where these differ.
- The UV editor chooses which set it shows. Painting colours is not part of this task.

### 4.2 More bones per point
- `PointWeights` holds **eight**, strongest first. Files and commands write four while no point needs more, so old files keep their bytes. `TiesDocument` gets `per_vertex`, 4 if absent.
- Skinning stops at the first weight of zero, so that points with four cost the same as now. This is measured.
- Automatic weights and painting stay at four unless asked for more. Import keeps eight; beyond that the strongest eight are used, they add up to one, and a note says how many points were affected.

### 4.3 Transparency
- `Material` gets `opacity` and `surface`: `opaque`, `mask` with a cutoff, or `blend`. The `PrincipledBsdf` node gets an `opacity` input; the graph has the same setting. New nodes: vertex colour, and a choice of UV set for texture coordinates.
- **Cut-out** surfaces are drawn by the plain mesh path, which can leave out pixels, write depth and keep motion for anti-aliasing. They also cut their shadows. They have no meshlets, which costs detail levels on huge cut-out meshes.
- **Blended** surfaces get one new pass where splats are blended now. They are lit, sorted back to front by object with reused lists (no allocation per frame), and write no depth.
- Known limits, to be documented: objects that pass through each other sort wrongly; blended surfaces cast no shadow, do not appear in reflected light, and have no refraction. Against splats they sort as a whole.
- The extra UV and colour live in the same buffer behind the vertices of a mesh, only for meshes that have them. That adds no storage buffer, so browsers keep working.

### 4.4 Files

| Format | UV sets | Colours | Opacity | Eight weights |
| --- | --- | --- | --- | --- |
| `.glb`, `.gltf` | Both ways | Both ways | Both ways | Both ways |
| OpenUSD | Both ways | `displayColor`, `displayOpacity` | Both ways | Both ways |
| FBX | Both ways | Both ways | Factor and texture; mode by convention | Both ways |
| PLY | First only | Both ways | No | Not applicable |
| OBJ | First only | No | `d`, `map_d` | Not applicable |
| MaterialX | UV index | `geomcolor` | `geometry_opacity` | Not applicable |

Whatever a format cannot hold is named in a note. That also repairs the silent loss of section 2, and comes first.

### 4.5 Packages, format 6
- New in objects: `joint`, `soft_body`, `character`, `audio_source`, `audio_listener`, `script`. New lists: `sounds` and `scripts`. References between objects are IDs of the package, not entity numbers.
- Formats 4 and 5 are still read, and answered in kind. What an old program cannot say is never understood as deleted. If Blender changes the shape of a mesh with colours or more UVs, they are kept where corners still match; otherwise it becomes a conflict.
- All of it arrives as one `EngineCommand::Batch`, with the three-way comparison of today.

| Aether | Unity | Unreal |
| --- | --- | --- |
| Fixed, hinge, ball, rod, rope, spring | `FixedJoint`, `HingeJoint`, `ConfigurableJoint` | Physics constraint actors (assumption: settable from Python) |
| Character | `CharacterController`; push mass kept as a note | Capsule size and movement values on a new Character actor (assumption) |
| Soft body, open mesh | `Cloth` with pinned points | Reported, values kept |
| Soft body, closed mesh | Reported, values kept | Reported, values kept |
| Sound files | `AudioClip`, `AudioSource`, `AudioListener` | Sound wave and audio component |
| Synthesized sounds | Rendered to a wave; recipe kept | Same |
| Scripts | Text with the object. **Does not run there** | Same |

Rhai cannot run in Unity or Unreal, and translating it into C# or Blueprints would be a compiler of its own. The text comes back unchanged, so nothing is lost. The export names each such object.

### 4.6 Merge in Unreal
- Aether writes `<name>.glb` and beside it `<name>.aether.json`: for each node its lasting ID, parent, place, visibility, materials, light and camera, checksums of meshes and images, and the gameplay parts that glTF lacks. Nodes get unique names, by which the plugin finds them.
- The plugin imports into a folder of its own for incoming things, and compares three versions of each field: **what both agreed on**, what comes, and what is in the level now.
  - Changed in Aether only: taken over. Changed in Unreal only: stays. Changed in both: **conflict, Unreal's stays** until somebody chooses.
- **Actors are kept, not replaced**, so components, Blueprints, references and folders on them survive. Deleted in Aether: removed if untouched in Unreal, otherwise a conflict. Deleted in Unreal: stays deleted.
- **Assets** are only replaced if Aether changed them. If the file of an asset changed since the last import, it counts as edited in Unreal. That can ask once too often, but never overwrites silently.
- What was agreed is stored in the project's `Content/Aether/.state` folder, to go along with version control, and written only after success.
- Menu: *Import from Aether*, *Show conflicts*, *Keep Unreal's*, *Take Aether's* (selection or all), *Replace everything* with a question first.
- The comparison is plain Python without Unreal (`merge.py`), tested alone. Only `engine.py` reads and writes actors.
- Actors of the last version of the plugin carry only its tag. The first new import matches them by name and treats differences as conflicts.

Datasmith stays as it is: static things through Unreal's importer, replaced as a whole by its own reimport. The guide will point moving characters to glTF and FBX.

### 4.7 Checks inside the engines
- **Unity:** edit-mode tests in the package (`Tests/Editor`), started with one script, for each point of the list, with a results file.
- **Unreal:** a Python script that imports, changes, imports again and sends, in a fresh project, and writes a log and a JSON result. A script for the command line starts it.
- Both run on a new test project outside the repository. Pictures are compared by eye.
- Without the engines these scripts can only be checked against the stand-ins, and the lists in the guides stay open. I will not tick anything that did not run.

## 5. Impact

| Area | Change |
| --- | --- |
| `aether_asset` | Eight weights (rig data 4), triangles with more UVs and colours, material nodes and settings, baked meshes |
| `aether_dcc` | Corner values, operators, `MeshDocument`, `.glb` |
| `aether_core` | `Material` fields, validation, scene version 12, commands 8 |
| `aether_render` | One new pass, cut-outs in scene and shadow passes, extra vertex data |
| `aether_animation` | Skinning loop |
| `aether_interchange` | All formats of 4.4, packages 6, `unreal.rs` |
| `aether_agent` | Link routes, `render` of synthesized sounds, tool texts |
| `aether_ui` | Opacity and mode, UV set, notes |
| `aether_build` | Cook version, so that caches are made anew |
| `integrations/unity`, `integrations/unreal` | As above. `integrations/blender` is not touched |
| ECS, physics solver, VM, deployment | None |

- **Dependencies:** no new external ones. `aether_agent` already uses `aether_audio`. `aether_interchange` does not, and gets a function from its caller that renders a synthesized sound; for `aether convert`, `aether_cli` then depends on `aether_audio`. No cycles.
- **Versions:** scene 12 and commands 8, both only if something new is used; rig data 4; package 6; list of Unreal 2. Older builds refuse newer files with a clear message, as now.
- **Rust API:** `PointWeights` arrays become longer, and `Material`, `GlbMaterial` and `TriangleMesh` get fields. The crates are not published, but code that builds them has to change.
- **Security:** scripts and sounds now arrive from outside. Sizes are limited and sounds checked by the present decoder. A script that arrives through a link is **shown and not started until the user plays the scene**, as with scenes from others; the note names it. Nothing from a package is run in Unity or Unreal. IDs and names never become paths.
- **Performance to be measured:** 400 shapes, 16.4 M triangles and skinning, before and after, with `--test speed`. Opaque scenes may not become slower than the spread between runs. Transparent surfaces get a case of their own. `allocations.rs` also covers the new pass.

## 6. Steps

Each ends with all gates passing and can be reviewed and reverted alone.

0. **Save the present work.** 43 changed files of the last task are uncommitted. This needs your word.
1. **Say what is lost.** Notes for UV sets, colours, opacity and weights in all readers.
2. **Trial in the engines**, if they are there: does the present connector work, and which calls of 4.6 exist? This comes early because it can change 4.6.
3. **Mesh data:** UV sets and colours in kernel, documents, `.glb`, other formats.
4. **Eight weights.**
5. **Transparency:** material, graph, cut-out, blending, formats, interface.
6. **Packages 6** and gameplay parts in Aether, then Unity.
7. **Merge in Unreal**, with gameplay parts.
8. **Checks in the engines,** documents, ADRs (mesh corners and weights; transparency; merge in Unreal; packages 6), state.

Steps 3 to 5 touch the renderer and file versions and are the larger half. They are useful without 6 and 7, and 7 needs none of them.

## 7. Acceptance criteria and tests

| Criterion | Automatic | Inside the engine |
| --- | --- | --- |
| Edits in Unreal survive a reimport | `merge.py`: every field changed on no, one or both sides; deletions; renames; a failure halfway; stand-in level | Same story with a real level and a Blueprint on an actor |
| UV sets and colours | Each operator keeps and mixes them; round trips of each format; old documents byte for byte | Values read back in both engines |
| Transparency | Pictures: cut-out with its shadow, glass over opaque, order of two panes, all tiers, no allocation growth; WGSL validated; browsers | A look at both |
| Eight weights | Poses against a reference; four-weight files unchanged; speed | Poses compared |
| Gameplay parts | Round trip through the package and the Unity `Core`; formats 4 and 5 lose nothing; hostile packages | Joints, sound and character are there |
| Undo and agents | One undo step for each import; schema fixtures 1 to 7 still fit, 8 added | |
| Nothing breaks | All present tests, 15 with Blender, scenes 1 to 11 | |

## 8. Platforms

| Target | Expected |
| --- | --- |
| Windows x64 | Everything, except the engines if they are not installed |
| Web | Meshes, transparency and files; has to be run in a browser because of the storage limit. Links to engines are native only |
| Android emulator, Linux in QEMU | Transparency and cut-outs, once at the end |
| Linux, macOS editors | CI only |
| iOS, phones | BLOCKED: no device |
| Unity 6.3, 6.7; Unreal 5.8, 5.9 | **BLOCKED until installed.** Only Epic's launcher is here. Free: 9 GB on D:, 69 GB on C:, 435 GB on E: |

## 9. Risks

| Risk | Answer |
| --- | --- |
| Unreal's Python cannot do what 4.6 assumes, such as keeping asset settings on replacement | Step 2 before building it. Fallback: actors are merged, changed assets come as new versions beside the old ones |
| Interchange changes node names | The plugin checks the number of matches and stops before changing anything |
| Renderer becomes slower or looks different | Opaque paths stay as they are; pictures and timings compared for each step |
| Operators forget colours | One corner type instead of more parallel lists, so that the compiler finds each place |
| Old files change | Byte comparisons of saved scenes, and fixtures |
| Size of the task | Order of steps; each is useful alone |

**Rollback:** revert a step. Scenes that use something new stay at version 12 and cannot be opened by older builds; all others are not affected.

## 10. Decisions needed

1. **Commit first?** Recommended: commit the last task on a branch before step 1, without `prompts/NEW_TASK.md`.
2. **Engines.** Recommended: you install Unity 6.3 and Unreal 5.8 on E: (accounts and licences are yours), and I run the checks. Otherwise the criterion about verified lists can only be met with scripts that you run.
3. **Versions.** Scene 12, commands 8, rig data 4, packages 6, and the longer `PointWeights` in the Rust API.
4. **Limits.** Four UV sets with two usable in materials, eight bones per point, sorting by object. Recommended for all.
5. **Scripts** travel as text and do not run in Unity or Unreal. Recommended.
6. **Conflicts in Unreal** keep Unreal's version until somebody chooses. Recommended.

## 11. Baseline

Run on 2027-01-01 on this working tree, before this task: 613 tests passed, 0 failed, 15 ignored; clippy, formatting and WebAssembly checks pass; 15 tests with Blender 5.3.1, 6 of the Unity `Core` and 6 of the Unreal plugin pass. Only documents, a Python file and its test changed after the full run, and the affected tests were run again. Speed was not measured; that is the first thing in step 3.

## 13. What was done differently

- **Notes, not a longer list.** The list of actors that Unreal sends stays at format 1. What Aether sends has a file of its own, format 1, and only if somebody chooses the export for the connector.
- **Twins.** The notes hold no places, lights or cameras: the actors that Unreal just imported show them (ADR 0023).
- **Joints in Unreal:** fixed ones, hinges and balls only. A rope needs two anchors, which a constraint actor does not take from Python as far as we know.
- **Scripts in Unreal** are kept in the record of the import, not on the actor.
- **Files of one family:** agents never replace files, so `Town 2.glb` counts as the next version of `Town.glb`. Every other name stands for itself.
- **Found on the way and fixed:** a file that gets another name in the save dialog now takes its notes along.
- **Still without the engines.** `check.py` in both folders runs the checks once an engine is installed. Nothing in the lists of the guides is ticked.
