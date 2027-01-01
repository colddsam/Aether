# Bridges to Unreal Engine and Unity

- Status: done on 2027-01-01, uncommitted. **Nothing was run inside Unity or Unreal.** Results: section 11
- Class: feature, with defects in the FBX code that stand in its way
- Specification: `prompts/NEW_TASK.md`
- Researched on 2027-01-01 at `34c5643`. Sections 1 to 10 are the plan; section 11 tells what came out differently.

## 1. Diagnosis

Aether already reads and writes FBX, glTF and OpenUSD, and already has a two-way link with conflicts and undo for Blender. So most of this task is not new formats. It is:

1. making the files we write hold up in programs other than our own,
2. letting the link serve more programs than Blender,
3. two connectors that run inside the engines, because only the engines can write their own assets well.

## 2. Repository findings

| Finding | Where | Consequence |
| --- | --- | --- |
| Every import is one `EngineCommand::Batch` | `aether_interchange::import`, `link::receive` | Undo, macros and agents need nothing new |
| The link compares three ways by ID, and is not tied to Blender in its data | `aether_interchange::link`, `aether_core::links` | Unity can use it as it is |
| `link::send` with an empty state already turns a whole scene into a package | `link/files.rs` does this | Writing `.aetherlink` files from Aether is a small step. Today they are only read |
| `Package::read` accepts exactly one format number, and fields are `deny_unknown_fields` | `link/package.rs` | Anything new in packages breaks the Blender add-on unless versions are negotiated |
| The server remembers one listener only | `News::listener` in `aether_agent/src/blender.rs` | Blender and Unity at the same time would reset each other's news. Needs one entry per file |
| Messages say "From Blender", routes start with `/blender/v1` | same file | Needs neutral names, with the old routes kept |
| Packages carry no physics | `link::package::Object` | Unity rigid bodies and colliders need a new field |
| Any 3D file can be linked and reimported, matched by names | `link/files.rs`, `sources.rs` | Ready for Unreal. Renamed parts count as new ones |
| Plain materials of entities have no name | `EntityDesc::material` | "Red" became "Crate". The link keeps names, since it makes material graphs |
| Materials have no opacity; meshes have one UV set and no vertex colours | `GlbMaterial`, `model::Mesh` | Transparent materials, lightmap UVs and vertex colours cannot come across. They have to be named in warnings |
| Four bones per point | `PointWeights` | Enough for most content, but Unreal assets may have more |
| No trace of Unreal, Unity or Datasmith in the code | search | Nothing to migrate |

Documentation drift: `DEPENDENCY_MAP.md` says command version 6 in one row; `PROJECT_STATE.md` says 7.

### FBX against another program (measured)

Our FBX had only been tested against itself; this was an open follow-up of the interchange task. Blender 5.3.1 made a scene with a parented pair of boxes and a skinned, animated arm. It went through `aether convert` and back into Blender.

| Case | Result |
| --- | --- |
| Blender FBX -> Aether -> `.glb` -> Blender | Shapes, parents, skin and movement right |
| Blender FBX -> Aether -> **FBX** -> Blender | **Refused.** `whole()` in `fbx/write.rs` leaves the second type name empty; Blender wants `Integer` for `int`. The axis settings have such a value in every file we write, so every FBX export is affected |
| The same, with that check bypassed in Blender for the test only | Static meshes right. **The skinned arm is 100 times too small and bends the wrong way.** Cause, found in step 1: clusters had no `TransformAssociateModel` and the file no bind pose, so Blender guessed the rest |
| Metallic 1.0 in the FBX | **Arrives as 0.0.** Files leave out values that equal the templates in `Definitions`, and our reader ignores templates. Affects any property, not only this one |

Unity reads FBX natively and Unreal has its own reader, so these come first. Whether either engine is as strict as Blender is not known.

## 3. Research

Read on 2027-01-01. "Search" means a search summary, not the page itself.

### Unreal Engine

| Fact | Source |
| --- | --- |
| 5.9 is the current release | [5.9 announcement](https://www.unrealengine.com/news/unreal-engine-5-9-is-now-available) (search), titles of Epic's documentation |
| Interchange imports whole levels from glTF and MaterialX only. FBX through Interchange is experimental and behind console flags | [Interchange](https://dev.epicgames.com/documentation/en-us/unreal-engine/importing-assets-using-interchange-in-unreal-engine) |
| Python can call `import_asset`, `import_scene` and `create_source_data` | [InterchangeManager](https://dev.epicgames.com/documentation/en-us/unreal-engine/python-api/class/InterchangeManager) |
| Users report crashes of Interchange in commandlets, and dialogs during scripted glTF imports | [Forum](https://forums.unrealengine.com/t/interchange-with-python-in-an-unreal-commandlet/724404), [UE-93319](https://issues.unrealengine.com/issue/UE-93319) (search) |
| Unreal exports static and skeletal meshes, animation sequences, levels, materials, lights and cameras as glTF, also from Python | [glTF export](https://dev.epicgames.com/documentation/en-us/unreal-engine/exporting-unreal-engine-content-to-gltf), [GLTFExporter](https://dev.epicgames.com/documentation/en-us/unreal-engine/python-api/class/GLTFExporter) (search) |
| Datasmith carries static meshes, materials, textures, lights, cameras, hierarchy and moving transforms. Skeletal meshes are not mentioned | [Overview](https://dev.epicgames.com/documentation/en-us/unreal-engine/datasmith-plugins-overview) |
| A `.udatasmith` file is XML with a folder of assets. Epic documents a C++ SDK to write it, not the whole format, and promises no compatibility between versions | [SDK guidelines](https://dev.epicgames.com/documentation/unreal-engine/datasmith-export-sdk-guidelines), [supported software](https://dev.epicgames.com/documentation/en-us/unreal-engine/datasmith-supported-software-and-file-types) |
| The meshes in it are binary `.udsmesh` files. I found no specification. One public program reads and writes them without Epic's SDK; it is under the GPL | [bl_datasmith](https://github.com/botero-dev/bl_datasmith) |
| Epic's license does not allow its technology to be put under GPL or LGPL terms. The current text refused to load (403); this comes from an older version | [EULA v15](https://cdn2.unrealengine.com/Unreal+Engine%2Ffaq%2FUnrealEngineEULA_for_Publishing_v15-b9955ec2954f0e09fade11b2d9acecfc65cb6ab1.pdf) (search) |

### Unity

| Fact | Source |
| --- | --- |
| 6.3 LTS is supported until December 2027; 6.0 LTS ended in October 2026; 6.7 LTS came in December 2026; Unity 7 is in beta | [Support](https://unity.com/releases/unity-6/support), [6.7 LTS](https://unity.com/blog/unity-6.7-lts-is-now-available) (search) |
| Native model formats are FBX, DAE, DXF and OBJ. **glTF is not one of them** | [3D formats](https://docs.unity.com/en-us/engine/6000.3/manual/assets-and-media/asset-types/models/creating-dccassets/3d-formats) |
| A `ScriptedImporter` may handle its own file ending. A GameObject as main asset becomes a prefab by itself; meshes, materials and others go in as sub-assets | [Scripted importers](https://docs.unity.com/en-us/engine/6000.3/manual/assets-and-media/import-assets/scripted-importers) |
| `PrefabUtility.SaveAsPrefabAsset` writes a normal prefab that can be edited | [Reference](https://docs.unity.com/en-us/engine/6000.3/script-reference/unityeditor/prefabutility/saveasprefabasset) |
| Packages need `package.json`, and install from a folder, a `.tgz`, or git with `?path=` | [Layout](https://docs.unity.com/en-us/engine/6000.3/manual/packages-list/cus-pkg-lp/cus-pkg-development/cus-pkg-structure/cus-layout), [git](https://docs.unity.com/en-us/engine/6000.3/manual/packages-list/upm-git-dependencies/upm-git) |
| glTFast (Apache-2.0) needs Unity 6000.0 and brings Burst, Collections and Mathematics | [package.json](https://github.com/Unity-Technologies/com.unity.cloud.gltfast) |

Not verified, from general knowledge: both engines are left-handed, Unity with Y up in metres and Unreal with Z up in centimetres; the channels of Unity's metallic and mask maps; that Unreal wants normal maps with green turned around. Each gets a check in the engine before the code relies on it.

### Options

| Question | Options | Choice |
| --- | --- | --- |
| How do prefabs get into Unity? | (a) Aether writes Unity's YAML files. (b) Our Unity package makes them through Unity's own functions | **(b).** The numbers by which prefabs refer to parts of models are internal to Unity and change |
| What goes to Unity? | (a) glTF with glTFast. (b) `.aetherlink` with our importer. (c) FBX | **(b)**, and (c) for those without our package. glTF has no IDs or polygons, and glTFast adds dependencies |
| What goes to Unreal? | (a) own binary plugin in C++. (b) glTF and Unreal's own importer, steered by a Python plugin. (c) FBX | **(b)**, and (c) as a fallback. C++ has to be built for each Unreal version and platform |
| Datasmith | see decision 1 | Through Unreal itself first |
| Keep what we have? | FBX and `.glb` only, no connectors | No: no sync, no prefabs, and FBX is broken |

No new Rust dependency is needed, and none in Unity or Unreal beyond their own modules and plugins.

## 4. Proposed architecture

```
Unity editor <-> package (C#) <-- .aetherlink file, or 127.0.0.1 + key --> aether_agent (link server)
                                                                               |
Unreal editor <-> plugin (Python) <-- folder: .glb + list of actors --> aether_agent::sources
                                                                               v
                                         aether_interchange (link, unreal, fbx, gltf, usd)
                                                                               |  one Batch
                                                                               v
                                                              CommandBus -> Scene
```

### 4.1 FBX that others accept (`aether_interchange::fbx`)
Right type names, `Definitions` templates on reading, a bind pose, and the skinning defect. Blender is the independent judge here.

### 4.2 A link for several programs
- Routes `/link/v1/...`; `/blender/v1/...` stays, so the released add-on keeps working.
- One listener per file. Messages name the program.
- Package format 5 adds `body` (Aether's `Body` with its collider). The server reads 4 and 5 and answers in the format that was asked with. The Blender add-on is not touched.
- `aether convert`, the editor and `asset_export` write `.aetherlink`.
- **No new scene or command version is expected:** the link stores what was agreed by the name of the field, so `body` fits. `compatibility.rs` has to confirm this. If it does not, I stop and ask.

### 4.3 Unity package (`integrations/unity/com.colddsam.aether`)
- `Core`: no Unity types. JSON, package, axes, image channels, comparing. Can be compiled and tested without Unity.
- `Editor`: the importer, the window, the live link.
- **Import:** an `.aetherlink` file in `Assets` becomes a prefab with meshes, materials, skeleton, skin, blend shapes and clips. *Create editable prefab* saves normal assets.
- **Export and sync:** chosen objects go to Aether; changes go both ways over the link, by hand or live. Conflicts wait for a decision, as with Blender. Scripts and unknown components stay in Unity untouched.
- **Components:** transform, parent, visibility, mesh, light, camera, rigid body, and box, sphere, capsule and mesh colliders. Everything else is named in the report.
- **Materials:** URP Lit, HDRP Lit and Built-in Standard, in both directions. Own shaders keep their place and are reported. MaterialX and node graphs arrive as the values and images that Aether already flattens them to.
- **Rigs:** generic rigs. Humanoid avatars are left to Unity's own mapping. Animator controllers and blend trees do not go across.

### 4.4 Unreal plugin (`integrations/unreal/AetherConnector`)
- A plugin with Python only, which turns on Unreal's own Interchange, glTF exporter and Python plugins.
- **To Unreal:** Aether exports a folder with one `.glb`, its textures, and a list of objects with IDs and settings that glTF has no word for. The plugin imports it through Interchange and then corrects lights, cameras and names.
- **From Unreal:** the plugin exports the level or the selection as `.glb` with a list of actors and their IDs. Aether reads both with `aether_interchange::unreal`, as a link, so a second import updates instead of copying. LOD copies and `UCX_` collision shapes are recognized and not shown as meshes.
- **Sync:** both sides watch the folder. Changes are offered, or taken over automatically if chosen. This is a reimport, not a merge of fields inside Unreal: edits of imported assets in Unreal are replaced, and the guide will say so.

### 4.5 Datasmith
First through Unreal: the plugin imports a `.udatasmith` scene with Unreal's own importer and sends it on to Aether as above. Aether itself neither reads nor writes `.udatasmith` (decision 1).

Limits in any case: static meshes only, no skeletons or skinned movement, and no promise across Unreal versions.

### 4.6 Impact

| Area | Change |
| --- | --- |
| `aether_interchange` | `fbx/*`, `link/*`, `disk.rs`, new `unreal.rs` |
| `aether_agent` | `blender.rs` (listeners, routes), `sources.rs`, `files.rs`, `links.rs`, `server.rs` (texts) |
| `aether_ui`, `aether_editor`, `aether_cli` | Menus, the link window for all programs, `.aetherlink` export |
| `aether_core`, `aether_dcc`, `aether_asset` | Nothing expected |
| Renderer, ECS, games, VM, deployment | Nothing. `games_contain_no_editor` keeps checking it |
| Dependency direction | Unchanged |

## 5. Steps

Each ends with passing gates and can be reviewed and reverted alone.

1. **FBX.** The three defects, each with a test that fails first, and a round trip through Blender.
2. **Link for several programs.** Listeners, routes, format 5, writing `.aetherlink`.
3. **Unity import.** `Core`, importer, materials, rigs, prefabs.
4. **Unity export and live link.**
5. **Unreal.** Export folder, reader, plugin, watching.
6. **Datasmith,** as decided.
7. **Release and documents.** Both connectors in the release job; `README.md`, `ARCHITECTURE.md`, `DCC_SPEC.md`, `AGENT_FIRST_SPEC.md`, `ROADMAP.md`, `SECURITY.md`, a guide for each engine, an ADR, engineering state.

## 6. Acceptance criteria and tests

| Criterion | Test without the engine | Needs the engine |
| --- | --- | --- |
| Unreal: FBX, glTF, OpenUSD both ways | Round trips; FBX also judged by Blender | Import into Unreal, compare sizes and poses |
| Unreal: skeletal meshes and movement | Poses compared at several moments | Same, in Unreal |
| Unreal: PBR materials | Values, channels and names | A look at the result |
| Unreal: levels with hierarchy | Export folder read back; fixtures written by hand | A real level |
| Unreal: Datasmith | The steps of the plugin, with a stand-in for Unreal | A real Datasmith scene |
| Unity: package and importer | `Core` compiled and tested; structure of the package checked | Installs and compiles in 6.3 and 6.7 |
| Unity: materials, rigs, hierarchy | Conversions in `Core`, and the same packages read by the Rust tests | Assets compared after import |
| Unity: prefabs | None | Prefab opens, is edited and keeps its references |
| Unity: sync | A stand-in client speaks the real protocol: no echo, conflicts wait, one undo step, next to Blender | Live link in the editor |
| Nothing breaks | All present tests, the 14 Blender tests, schema fixtures, scenes 1 to 11 | |
| Safety | Damaged, huge and hostile files; paths that leave the folder; missing or wrong key | |

## 7. Platforms

| Target | Expected |
| --- | --- |
| Editor and CLI on Windows | Full; can be verified here, except inside the engines |
| Editor and CLI on Linux, macOS | Same code; only CI can verify it |
| Browser editor | Files by hand (`.aetherlink`, `.glb`, `.fbx`). No live link, no watched folder |
| Exported games | Not affected |
| **Inside Unreal and Unity** | **BLOCKED today:** neither is installed here |

## 8. Risks

| Risk | Answer |
| --- | --- |
| The connectors are written without ever running in the engines | Decision 2. Without an engine, that part is reported as BLOCKED, not as done |
| License trouble with Datasmith | Decision 1. No code is copied from Epic or from GPL programs |
| Axes and units wrong in one place | One conversion per connector, tested with a shape that is different on every side |
| Live link loses work | The same three-way comparison as for Blender |
| Interchange changes or crashes in scripts | One module for all calls; the plugin runs in the open editor, not in commandlets |
| More local access | Same server, key and limits as now, still off by default. Plugins never run code that comes in files |
| Size of the task | Steps 1 to 4 are useful without 5 and 6 |

**Rollback:** revert a step. Scenes do not change their format, so no migration is needed.

## 9. Decisions by the project owner (2027-01-01)

1. **Datasmith:** through Unreal's own importer, and OpenUSD, glTF and FBX. Aether neither reads nor writes `.udsmesh`, and Epic's C++ SDK is not used.
2. **Engines:** both connectors are built and tested without the engines. Whatever needs them is marked as pending, to be checked by hand.
3. **Versions:** Unity 6.3 LTS and 6.7 LTS, Unreal 5.8 and 5.9.
4. **License:** MIT for both connectors.
5. **Package format 5** with physics, while format 4 keeps working, so that the Blender add-on stays as it is.

## 10. Baseline (Windows, cargo 1.100.1)

| Check | Result |
| --- | --- |
| All test programs of `aether_core`, `aether_dcc`, `aether_interchange`, `aether_agent` | PASS: 217 passed, 0 failed, 1 ignored. 14 of them only count as passed, since they skip without Blender |
| Those 14 with Blender 5.3.1 | PASS. 13 in the first run; `closed_files_are_read_by_blender_in_the_background` failed because my Blender profile lacked the add-on, and passed once it was installed there |
| Plain C# with the compiler of Visual Studio | PASS: a trivial program compiled and ran, so `Core` can probably be tested here. There is no .NET SDK |
| The rest of the workspace, clippy, WebAssembly | Not run, since nothing was changed |

## 11. Results

### Different from the plan
- **Unity mirrors Z**, not X: Aether looks along -Z and Unity along +Z, so lights and cameras need no turn.
- **Aether to Unreal is a plain `.glb`** in `Saved/Aether/from-aether`, without a list. Names, lights and cameras are in it already. The plugin finds what it imported by comparing the actors before and after.
- **Actors from Unreal** are listed in `<level>.actors.json` beside the `.glb`, with ID, name, label and physics.
- No new scene or command version was needed.

### Checked against Epic's reference (read on 2027-01-01, Unreal Python 5.8 only)
- The signatures of `InterchangeManager.create_source_data` and `import_scene`, `ImportAssetParameters`, `GLTFExporter.export_to_gltf`, `DatasmithSceneElement`, `EditorActorSubsystem.destroy_actor`, `ToolMenuEntry.set_string_command` and `ScopedEditorTransaction` fit our calls. `init_unreal.py` in `Content/Python` of a plugin runs by itself.
- Found by that: Unreal throws a Datasmith scene away after the import, so the plugin no longer does.
- Not confirmed: 5.9, `register_slate_post_tick_callback`, `ToolMenu.add_sub_menu` and `add_menu_entry`, the fields of the Datasmith result and of the export messages, the plugin names `PythonScriptPlugin` and `Interchange`, and how Unreal turns the axes of glTF.

### Gates (Windows x64)

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check`, `cargo check --locked --workspace` | PASS |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo check --locked -p aether_runtime --target wasm32-unknown-unknown`, clippy of editor and runtime for it | PASS |
| `cargo test --locked --workspace --no-fail-fast` with `AETHER_CSC` | PASS: 613 passed, 0 failed, 15 ignored. Tests that need Blender skip there and count as passed |
| `--test blender_program` and `--test fbx_in_blender` with Blender 5.3.1 | PASS: 14 and 1 |
| `--test unity_core` with a C# compiler | PASS: 6 |
| `python -m unittest discover integrations/unreal/tests` | PASS: 6 |
| The changed CI file | Not run on GitHub. It was read by a YAML parser, and the Unity archive was packed by hand |
| Anything inside Unity or Unreal | BLOCKED: not installed. Lists of what to check are in both guides |
