# Blender connector with round-trip and live synchronization

- Status: approved on 2026-12-31, in progress
- Class: feature
- Specification: `prompts/NEW_TASK.md`
- Researched on 2026-12-31 at `44f0800`, on top of the uncommitted physics fix, which this task does not touch.

## 1. Diagnosis

Artists should press one button in Blender to send to Aether and one to fetch back, or leave a live link on. Neither side may lose what only it knows: Blender's modifiers, constraints and shader nodes, or Aether's physics, scripts and audio.

A file importer cannot do this, for three reasons found in the code:
1. **No identity.** `add_file` in `aether_core/src/interchange.rs` always makes new entities. A second import is a second copy.
2. **No memory of the last exchange.** Without it nobody can tell which side changed something.
3. **glTF loses polygons.** Quads become triangles.

## 2. Repository findings

| Finding | Where | Consequence |
| --- | --- | --- |
| Imports become one `EngineCommand::Batch` | `aether_interchange::import` | Sync can do the same, so undo and macros work |
| Scenes already keep sources (`AddLayers`) and entities know their origin (`SetUsdPrim`) | `aether_core/src/layers.rs`, ADR 0015 | Pattern to follow for links |
| `MeshDocument` holds polygons, UVs, seams, sharp edges, weights and shapes | `aether_dcc/src/data.rs` | Can carry meshes both ways without loss of topology |
| An entity has one material; glTF meshes with several become child entities | `aether_dcc/src/glb.rs`, `import` | Parts need the identity of their object plus a slot |
| Scenes have no collections | `EntityDesc` | Needs a mapping, see 4.4 |
| `SetRig` is refused if any user of the rig does not fit | `Scene::set_rig` | Updates must detach skins, change the rig, then attach again, in one batch |
| Ending play restores the scene | `CommandBus` | Incoming changes have to wait while playing |
| The `.glb` reader skips cameras and lights | `aether_dcc/src/glb.rs` | They traveled as empties with identity until 2027-01-01, see section 14 |
| The MCP server listens on loopback only, refuses `Origin`, and has no key | `aether_agent/src/server.rs` | Its server code can be reused, but a link that writes files needs a key |
| MCP carries files as base64 in JSON and answers within 30 s | same | Not suited to large meshes |
| `TextFolder` watches one folder of text files | `aether_platform/src/folder.rs` | Watching source files needs a small addition |

Documentation drift: `AGENT_FIRST_SPEC.md` lists a tool `dcc_model` that does not exist. It is split into `dcc_create_primitive`, `dcc_edit_mesh` and others.

## 3. Research

### Measured with Blender 5.3.1 (Windows, background mode, throwaway scripts outside the repository)

| Question | Result |
| --- | --- |
| Does glTF keep quads? | No. A cube of 6 quads is written as 36 indices; a body of 2 quads came back as 4 triangles |
| Do custom properties survive? | Yes, as `extras` on nodes with `export_extras` |
| Can the exporter write collections? | Only with `export_hierarchy_full_collections`, which **drops object parenting** (the child became a sibling with a world position). Not usable here |
| Do bones survive export and import? | Names, parents, rest axes, 2 actions, weights and shape keys: yes. Tails of bones: no (0.300 became 0.287). So existing armatures must never be rebuilt from glTF |
| Do change events name what changed? | `depsgraph_update_post` lists the IDs, but its flags are too broad: a new roughness also marks the object's geometry. Events can only say "look again"; hashes must decide |
| Does Duplicate copy an ID property? | Yes, so doubles have to be found and renumbered |
| Is an extension with `network` and `files` permissions valid? | Yes, `extension validate` and `build` pass |
| Do both sides open a `.glb` with an unknown extra chunk? | Yes. Aether gives the same result as without it, and Blender's importer opens it |
| Does Aether open Blender's files with shape keys? | **Not always, a defect that exists today.** If no normals move, Blender writes an accessor without `bufferView`, which glTF defines as all zeros. The `gltf` crate refuses the whole file (`accessors[6].bufferView: Missing data`). With `export_try_sparse_sk=False` the same model opens, and its bones, shapes and both actions survive Blender -> Aether -> Blender |
| Is `online_access` on? | Off with factory settings |

Python is 3.13 with NumPy 2.3.4 included, so the add-on needs no packages.

### Published facts

- **Versions:** 4.2 LTS reached its end of life in July 2026. 4.5 LTS is supported until July 2027 and 5.2 LTS until July 2028; 5.3 is current. [LTS 4.2](https://blender.org/download/lts/4-2/), [endoflife.date](https://endoflife.date/blender)
- **Packaging:** extensions with `blender_manifest.toml` exist since 4.2. Permissions need a reason of at most 64 characters. [Manual](https://docs.blender.org/manual/en/latest/advanced/extensions/getting_started.html)
- **License:** extensions.blender.org requires GPL-3.0-or-later, and Blender says that published scripts using its API have to be under a GPL-compatible license. [Extension licenses](https://docs.blender.org/manual/en/latest/advanced/extensions/licenses.html), [Blender license](https://www.blender.org/about/license/)
- **Threads:** Blender's API is not safe to use from threads. The documented way is a queue that a timer empties on the main thread. [Timers](https://docs.blender.org/api/current/bpy.app.timers.html), [Gotchas](https://docs.blender.org/api/4.3/info_gotcha.html)
- **Animation:** 5.0 removed `action.fcurves`; curves are in channelbags of slots. The add-on needs both ways to support 4.2 and 5.x. [5.0 Python API](https://developer.blender.org/docs/release_notes/5.0/python_api/)

The last four come from search summaries of these pages, not from reading them in full. They will be checked again when the code that relies on them is written.

### Options

| Transport of content | For | Against | Choice |
| --- | --- | --- | --- |
| Plain `.glb` | Exists on both sides | Triangles, no identity, no collections | No |
| OpenUSD | Polygons; Aether reads and writes it | Several actions per armature do not fit its single timeline; the most new code in Blender | No |
| Own format for everything | Full control | Rewrites material, skin and clip export that both sides have | No |
| **`.glb` plus one extra chunk** | Materials, images, bones and clips from existing code; polygons, IDs and collections in the chunk; other programs can still open the file | Two descriptions of a mesh, so the chunk has to win | **Yes** |

| Connection | For | Against | Choice |
| --- | --- | --- | --- |
| Watched folder only | Simple, no port | No answers, status or conflicts | Only for closed programs (4.6) |
| MCP tools | Exists | base64, 30 s, no key, sessions to manage in Python | No |
| **Own routes on a loopback server** | Binary, quick, answers; `axum` is a dependency already | One more local entrance, so it needs a key | **Yes** |

No new Rust or Python dependency is needed.

## 4. Proposed architecture

```
Blender <-> add-on (Python) <-> 127.0.0.1, key <-> aether_agent::blender (routes)
                                                       |  AgentQueue, main thread
                                                       v
                        aether_interchange::link (package, compare, merge; portable)
                                                       |  one EngineCommand::Batch
                                                       v
                                       CommandBus -> Scene -> renderer, runtime
```

### 4.1 Identity and memory (`aether_core::links`)
- New scene asset `Link`: name, source path (relative to the scene if possible), hash of the source, and for each shared object its ID, the matching entity, rig, graph or image, and the hashes of its fields at the last exchange.
- New optional entity component `linked`: the link, the ID of the object, and the slot for parts with their own material.
- New commands `AddLink`, `SetLink`, `RemoveLink`, `SetLinked`. Hashes change in the same batch as the content, so undo takes both back.
- Duplicating an entity in Aether drops `linked` from the copy. Doubles in Blender get a new ID.
- Exported games contain neither, like OpenUSD layers.
- **Formats:** scene version 9 and command version 5, only for scenes with links (ADR 0012). Others stay at 6, 7 or 8. Nothing is removed.

### 4.2 Package (`aether_interchange::link::package`)
- A `.glb` with a chunk of our own: protocol version, IDs, parents, collections, and polygons with UVs, seams, sharp edges, weights and shapes.
- Limits on size, counts and nesting as in the other readers. An unknown protocol version is refused with a clear message.

### 4.3 Comparing and merging (`aether_interchange::link::merge`)
Each field is compared three ways: last exchange, Blender, Aether. Fields are name, parent, transform, visibility, mesh, material, collections, bones and each clip.

| Changed in | Result |
| --- | --- |
| Neither | Nothing is sent |
| One side | The other side follows |
| Both, equal | Only the memory is updated |
| Both, different | Conflict: nothing is overwritten. The user chooses Blender or Aether, per object or for all |

- Aether's own components (physics, scripts, audio, blend trees) are never touched.
- An object deleted in Blender is deleted in Aether as an undoable step, unless its entity has gameplay components or children of its own. Then only the tie is cut, with a message.
- Blender keeps modifiers, constraints, drivers and shader nodes. The add-on writes only fields that changed in Aether.
- A mesh with modifiers is sent as it looks. If its shape is then edited in Aether, the result comes back as a second object beside the original, because modifiers cannot be undone.

### 4.4 Collections
- Parenting always wins. A top-level object goes below a group entity for its collection; nested collections are nested groups.
- Further collections of an object are remembered in the link and restored in Blender, but not shown as hierarchy.
- Moving a linked entity to another group in Aether moves the object to that collection.

### 4.5 Materials, bones and clips
- Materials follow Principled BSDF through the existing glTF translation. Procedural nodes and features that Aether lacks (such as coat or transmission) are named in a warning and stay in Blender.
- Existing armatures are never rebuilt. Clips from Aether are matched by bone name and written as actions; the replaced action is kept as a backup. Changed resting bones are reported and offered as a new armature.
- Aether keeps four bones per point.

### 4.6 Connection and live link
- The editor starts it on request (**File > Blender link**) or with `--blender-link`; it is **off by default**. It uses a port of its own, 7879 or the next free one.
- A random key and the port are written with `write_private` to the user's folder, where the add-on finds them. Every request needs the key; `Origin` and foreign `Host` headers are refused.
- Routes below `/blender/v1`: `hello`, `push`, `pull`, `changes` (waits for news) and `resolve`.
- The add-on talks on a worker thread that never touches `bpy`; a timer applies results. The thread is joined when the add-on is switched off.
- Live: after 0.3 s of quiet, only objects with a new hash are sent, one exchange at a time. Edit Mode changes go out on leaving the mode. Equal hashes stop echoes.
- Incoming changes wait while the scene plays or a drag is running.
- The add-on works with `online_access` off, since nothing leaves the computer. This needs a check against Blender's guidelines before any listing on extensions.blender.org.

### 4.7 Changed sources
- For linked files, the editor compares size and time, then the hash, on opening, on focus and by watching. It then offers **Reimport**, or does so itself if chosen for that link.
- `.blend`: through the add-on if connected. Otherwise one click runs Blender in the background with `--disable-autoexec`, only after the user has chosen the program.
- Other formats such as `.glb` and `.fbx`: a **Keep linked** choice on import. They have no IDs, so parts are matched by their path of names; what cannot be matched is listed first.

### 4.8 Agents and command line
- MCP tools: `asset_links` (state, conflicts), `asset_reimport`, `asset_link_resolve`. The editor's buttons call the same functions.
- `aether convert` reads and writes packages as `.glb`.

### 4.9 Rejected
- **A new crate:** the portable part belongs to exchange, the server part to the crate that has the server.
- **Newest wins:** clocks and order would silently delete work.
- **Streaming every vertex during a drag:** much more code for little; results after 0.3 s are enough.

## 5. Implementation plan

Each step ends with passing gates and can be reviewed alone.

1. **Links in scenes.** `aether_core`: `links.rs`, `command.rs`, `components.rs`, `scene.rs`, `document.rs`; `aether_build/src/cook.rs`; schema fixture `commands-v5.json`.
2. **Package and merge.** First let the `.glb` reader in `aether_dcc` accept accessors without `bufferView`, with a regression test, since plain imports from Blender fail on them too. Then `aether_interchange/src/link/`: package, compare, merge, collections, rig order. Tests without Blender.
3. **Add-on and connection.** `integrations/blender/aether_connector/`, `aether_agent/src/blender.rs`, `apps/aether_editor/src/blender.rs`, UI in `aether_ui` (menu, link section in the inspector). One-click Send and Import.
4. **Live link and conflicts.** Change detection on both sides, waiting while playing, choosing sides.
5. **Changed sources.** `aether_platform` file watching, reimport, Blender in the background.
6. **Agents, release, documents.** MCP tools; add-on zip in the release job; `README.md`, `ARCHITECTURE.md`, `DCC_SPEC.md`, `AGENT_FIRST_SPEC.md`, `ROADMAP.md`, `SECURITY.md`, an add-on guide, ADR 0016, engineering state.

## 6. Acceptance criteria and tests

| Criterion | Test |
| --- | --- |
| Installable add-on | `extension validate`, `build` and `install-file` in a clean profile, then enable |
| Send, and send again | Blender in the background sends to a real server; the second time creates nothing new |
| Import from Aether | Same, in the other direction; modifiers and shader nodes are still there |
| No loss in a round trip | Quads, UVs, seams, sharp edges, materials per face, weights, shapes and parents are equal after Blender -> Aether -> Blender |
| Transforms | Equal within 1e-5, including negative and uneven scale |
| Collections | Nested, moved, renamed, and objects in several collections |
| Bones and clips | Two actions; poses compared at several moments, not only names |
| Textures | Same pixels and channels |
| Live link | Changes on both sides arrive once, without echo; a conflict overwrites nothing |
| Gameplay stays | Physics and scripts survive a sync, and a deletion in Blender |
| Undo | One step per exchange; undo and redo restore scene and memory |
| Changed sources | Edited, unchanged but touched, missing and moved files |
| Compatibility | Scenes of versions 1 to 8 open; scenes without links keep their version; old command schemas still fit |
| Safety | No key, wrong key, `Origin`, foreign `Host`, oversized and damaged packages are refused |

Tests that need Blender find it through `AETHER_BLENDER` and otherwise report that they were skipped. Blender runs no timers in the background, so the live loop is tested by calling its step directly; the real window needs a check by hand.

## 7. Platforms

| Target | Expected |
| --- | --- |
| Editor on Windows | Full; can be verified here with Blender 5.3 |
| Editor on Linux, macOS | Full; only CI can verify it |
| Browser editor | Import and export of packages by hand. No live link: browsers accept no connections and run no programs |
| Exported games | Not affected; a test makes sure that they contain no link code or data |

## 8. Risks

| Risk | Answer |
| --- | --- |
| Work is overwritten | Three-way comparison, conflicts stop, one undo step, backup of replaced actions |
| Another local program uses the connection | Off by default, key, loopback, size limits. Programs of the same user can read the key; this is documented |
| Blender's API changes | One module holds all version differences; tests on each supported version |
| Large scenes make Blender stutter | Hash only what events name; measure with 1 million vertices before calling it done |
| Hashes differ through rounding | Transforms and colours are rounded before hashing |
| Hostile `.blend` files | Scripts stay disabled in background runs |

**Rollback:** each step can be reverted alone. Scenes without links are unaffected. Scenes with links need this version or later, because older ones refuse version 9.

## 9. Decisions by the project owner (2026-12-31)

1. **License:** GPL-3.0-or-later for the add-on, in its own folder with its own `LICENSE`. The engine stays MIT.
2. **Local connection:** loopback only (127.0.0.1 or ::1), with a key, off until the user switches it on.
3. **Formats:** scene version 9 and command version 5, only where there is link data. Everything else keeps its version.
4. **Blender versions:** the add-on allows 4.2 and later. Official support and tests are for 4.5 LTS, 5.2 LTS and 5.3. No further Blender builds are downloaded, so only the installed 5.3.1 can be tested here.

## 10. Baseline

`cargo test --locked -p aether_core -p aether_dcc -p aether_interchange -p aether_agent -p aether_platform` on Windows: PASS, 169 passed, 0 failed, 2 ignored. The rest of the workspace was not run again; the last recorded full run, with the physics fix, had 506 passed, 0 failed, 15 ignored (`2026-12-31-fast-hits-wake-sleepers.md`).

## 11. What was built differently from the plan

| Plan | Built | Why |
| --- | --- | --- |
| Component `linked` on entities, command `SetLinked` | Only the `Link` asset, with `AddLink`, `SetLink`, `RemoveLink` | One place for one fact; copies of entities cannot carry it along |
| Package as `.glb` with a chunk of our own | JSON with the mesh form of scenes, ending `.aetherlink` | glTF has no polygons, so nearly everything would have been in the chunk |
| `aether convert` reads and writes packages | It reads them. Files go from Blender to Aether only | The way back needs to know what the open `.blend` has |
| Routes `changes` and `resolve` | `news`, asked every 0.5 s, `known`, `confirm`; decisions go through `push` | Fewer ways to change something |
| Changed bones offered as a new armature | Only reported in Blender. Bones on an object that is a mesh itself stay in Aether | A second armature without constraints helps little |
| Moved files | Shown as missing; link the file again | No safe way to guess |
| Compare on focus | A look at size and time once a second | Simpler, and does not miss anything |

Clips that are deleted in Blender go in Aether too, unless a blend tree plays them. Clips that are deleted in Aether stay in Blender.

## 12. Found and fixed on the way

- Each new version of a painted texture stayed in the scene, so a live link would have made scenes grow.
- An object that was deleted together with its material counted as edited, and stayed.
- Announced bodies that are too large got no answer; now they are refused at once.
- A network path with mixed slashes was taken for a local one.
- `.glb` files with accessors without data, which Blender writes, could not be imported.

## 13. Results (Windows, Blender 5.3.1)

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings` | PASS |
| `cargo check --locked --workspace`, and the editor, command line and runtime alone | PASS |
| `cargo check -p aether_runtime` and `cargo clippy -p aether_editor -- -D warnings` for `wasm32-unknown-unknown` | PASS |
| All tests of the workspace, in groups, with `AETHER_BLENDER` and `BLENDER_USER_RESOURCES` set | PASS: 540 passed, 0 failed, 15 ignored |
| Add-on: `extension validate`, `build`, `install-file` into an empty profile, enable, disable | PASS |
| Editor and Blender with their windows open | PASS: a move in each program arrived in the other; the panel was looked at |

Speed with a mesh of 1,002,001 points: 2.4 s to read it in Blender the first time, 0.3 ms if it did not change, 4.7 s for `aether convert` to read the package (81 MiB), merge it and save a scene (one run, optimized development build). Blender's window stands still during the first read.

Not done: Blender 4.2, 4.5 LTS and 5.2 LTS; Linux and macOS; clicking through both windows by hand; the CI job that packs the add-on; Rust 1.96.

## 14. Later changes

- 2027-01-01: lights and cameras are shared with their settings, and packages have format 2: [task](2027-01-01-lights-and-cameras.md).
