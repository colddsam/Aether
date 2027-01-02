# Glass that is right, more of Aether in Unreal, and checks in real windows

- Date: 2027-01-02
- Status: **done, except for everything inside Unity and Unreal**, which is BLOCKED because neither is installed. All six decisions of section 10 were approved as recommended; the owner left installing the engines for later. Uncommitted.
- Kind: feature, mixed (renderer, connectors, verification)
- Request: `prompts/NEW_TASK.md` of 2027-01-02 10:17

Marks: **[V]** verified in this repository or on this computer, **[S]** from a source below, seen as a search summary only, **[A]** assumption.

## 1. State at the start

- [V] Branch `unity-unreal-connectors` at `11b3e3a`. All of the last task ([limits of the exchange](2027-01-01-interchange-limits.md)) is uncommitted. The new `prompts/NEW_TASK.md` is the owner's.
- [V] Last gates, early on 2027-01-02: 657 Rust tests passed, 0 failed, 15 ignored; 37 Python tests; clippy, format and wasm checks clean. Not run again for this plan.
- [V] Neither Unity nor Unreal is installed. Free space: C: 28 GB (48 GB some hours earlier), D: 9 GB, E: 435 GB. The computer has 16 GB of memory, and ran short of it during the last full test run.
- [V] Nothing of the connectors, of scene version 12 or of see-through materials has been released. 0.6.0 writes scene version 11.

## 2. How it works today

**See-through surfaces** [V]
- `extract.rs` sorts blended objects by distance. `draw_blended` draws the far sides, then the near ones, of each. Crossing surfaces cannot be right this way.
- They are drawn after reflected light and fog are applied (`target.rs`: `ApplyLight`, `ApplyFog`, `Blended`, `Splats`). `light_surface(.., is_final)` gives them sun, lamps and the plain sky. Without TAA they are drawn with four samples at the end of the scene pass.
- They are no casters, neither for the sun nor for lamps. Surfaces with holes are, through `fragment_cut_shadow`.
- Fog exists on Tier 2 only, and reflected light from Tier 1 on. Browsers, phones and integrated cards run Tier 0, where opaque surfaces have neither.

**Unreal plugin** [V]
- `parts.py` skips every `distance` joint, and widens hinge limits to the larger side.
- `bring.py` calls `consolidate_assets` and `rename_asset`, which change assets outside of undo.
- Actors that are not loaded are missing from `get_all_level_actors`, and count as deleted by the user.
- Soft bodies are named in a warning and stay stiff.

**Checks** [V]
- `check.py` exists for both engines and has never run in one. 21 points are open in the two guides.
- The new menus and fields of the editor were only tested without a window.

## 3. Research

### 3.1 Order of see-through surfaces
| Way | Crossing surfaces | Cost | Verdict |
| --- | --- | --- | --- |
| Sort objects (now) | Wrong | None | Stays as the way out for weak devices |
| Weighted blending | Roughly; looks too clear [S1] | Two targets | Not right enough for the request |
| Moments of transmittance | Close, depends on the number of layers [S2] | Two passes over the geometry, float targets | More complex, still not exact |
| Peeling layers | Right | The geometry once per layer | Too slow for many layers |
| **List of fragments for each pixel** | Right for all that is stored [S3] | Memory with a fixed limit | **Chosen** |

- [V] wgpu 30 tells whether fragment shaders may write storage (`FRAGMENT_WRITABLE_STORAGE`). Four storage buffers are needed, and browsers guarantee eight.
- No source compares these in WebGPU, so step 1 measures it.

### 3.2 Unreal
| Need | What Unreal has | Certainty |
| --- | --- | --- |
| Uneven hinge limits | Limits are symmetric, but the two frames of a joint can be turned against each other: `set_constraint_reference_orientation` [S4]. Half of the range, around its middle, is exact | Function [S], result [A] |
| Rope | A linear limit on all three axes is a ball around the anchor [S5], so the distance has a largest value | [S] |
| Rod, spring | No joint keeps a smallest distance. A light, unseen body with a ball joint at each end is a rod; with a slider and a drive in between, a spring | [A] |
| Second anchor | `set_constraint_reference_position`, for each frame | [A], name as for the orientation |
| Cloth | Chaos Cloth assets are made from meshes in a Dataflow graph [S6]. No example in Python was found, and some of its nodes are marked experimental | Needs a trial |
| Closed soft bodies | Chaos Flesh. Nothing found about its state in 5.8 | Needs a trial |
| Undo of assets | Deleting an asset clears its undo history, as users report [S7] | Agrees with our notes |
| World Partition | `WorldPartitionBlueprintLibrary`: descriptions of all actors on disk, and `load_actors` by GUID [S8]. An older report says that loading does nothing in the editor, and level instances may be missing | Needs a trial |

Linear limits are reported as unreliable in some versions of Unreal 5 [S5].

### 3.3 Space for the engines
Users report 39 GB for the download of 5.8.1 and advise 150 to 200 GB free [S9]. Only E: has that. No size was found for Unity 6.3.

### Sources (searched 2027-01-02)
Pages of Epic were not opened; their automated reading needs the owner's word each time.
- S1: [Transparency by moments, Weta](https://diglib7.eg.org/bitstream/handle/10.1145/3231578-3231585/08-1047-sharpe.pdf), [WBOIT](https://therealmjp.github.io/posts/weighted-blended-oit)
- S2: [Münstermann and others 2018](https://cg.ivd.kit.edu/publications/2018/mboit/Muenstermann2018-MBOIT.pdf)
- S3: [luma.gl on transparency](https://luma.gl/next/docs/api-guide/shaders/transparency), [overview](https://en.wikipedia.org/wiki/Order-independent_transparency)
- S4: [PhysicsConstraintComponent](https://docs.unrealengine.com/5.0/en-US/PythonAPI/class/PhysicsConstraintComponent.html), [ConstraintInstance](https://docs.unrealengine.com/PythonAPI/class/ConstraintInstance.html)
- S5: [LinearConstraint](https://docs.unrealengine.com/PythonAPI/class/LinearConstraint.html), [constraint reference](https://docs.unrealengine.com/4.26/InteractiveExperiences/Physics/Constraints/ConstraintsReference), [report on limits](https://forums.unrealengine.com/t/physics-constranit-limits-broken/761847)
- S6: [Panel cloth editor](https://dev.epicgames.com/documentation/unreal-engine/panel-cloth-editor-overview), [Dataflow nodes](https://dev.epicgames.com/documentation/unreal-engine/node-reference/Dataflow?lang=en-US)
- S7: [Undo for creating and deleting assets](https://forums.unrealengine.com/t/transaction-support-for-asset-creation-deletion/238342)
- S8: [WorldPartitionBlueprintLibrary](https://docs.unrealengine.com/PythonAPI/class/WorldPartitionBlueprintLibrary.html), [report on loading](https://forums.unrealengine.com/t/editor-ulitity-api-of-world-partition/718477)
- S9: [Space for 5.8.1](https://forums.unrealengine.com/t/storage-required-to-install-unreal-engine-5-8-1/2740177)

## 4. Design

### 4.1 Glass: order
- Each blended fragment is shaded once, and stored with its depth in a list for its pixel. A pass over the screen sorts the nearest 16 and blends them; farther ones are blended first as they come. The order of objects and triangles no longer matters.
- 12 bytes for each fragment: colour, depth and opacity packed, and the next number. Room for 4 layers per pixel on average, at most 96 MiB. Made when the first blended object appears or the view changes its size, never per frame.
- When the room is used up, the remaining fragments are blended directly, in today's order. Nothing disappears.
- Shaders that write storage have no reliable early depth test in WGSL, so the fragment compares with the depth texture itself.
- **Without TAA (four samples):** the pass runs after the scene is resolved, and the share of covered samples scales the opacity, so edges stay smooth.
- **Devices that cannot write storage in fragment shaders** keep today's way. The renderer reports which way is used.

### 4.2 Glass: fog and reflected light
- **Fog:** each fragment reads the finished fog volume at its own depth. Blending `opacity * (colour * through + fog)` over the fogged image is exact.
- **Reflected light:** a grid of 32 x 18 x 24 cells in front of the camera stores light from all sides (spherical harmonics, two bands), and is smoothed over time. It is filled only if blended surfaces exist.
  - Distance fields and ReSTIR: a few rays for each cell, with the scene for rays that is already there.
  - Screen space: the rays go through the image, with the limits that this has for opaque surfaces too.
- Sharp mirror images in glass still show the sky. Rough ones use the grid.
- Tier 0 has neither for any surface. Glass then looks as its surroundings do. This stays, and is documented.

### 4.3 Glass: shadows
- Blended casters leave out a share of the texels of the shadow map, by opacity, in a pattern of 3 x 3. Our filter covers exactly this pattern wherever it lies, so flat shadows are even and do not flicker. This gives ten steps of darkness.
- The pattern is shifted for each object, so that two panes darken more than one.
- It works on all tiers and for sun and lamps, without new textures. Soft shadows of lamps use turned samples, and are grainy until TAA smooths them.
- Shadows have no colour. Tinted ones would need a second set of maps; left out.
- Cached lamp tiles get redrawn when the opacity changes.

### 4.4 Unreal: joints
- **Hinges:** half of the range as the limit, and one frame turned to its middle.
- **Ropes:** one constraint with a ball-shaped limit, and both anchors.
- **Rods and springs:** an unseen helper body, a part actor like the others. Stiffness is 1 / compliance, in Unreal's units. The anchors and the mass of the helper are tested in the engine.
- **The other way:** joints that the plugin made and somebody edited are written into the list of actors (format 2, 1 is still read) and come back as joints. Foreign constraints that fit one of our kinds come along, others are named.

### 4.5 Unreal: soft bodies
- **Recorded movement:** Aether lets the soft body move with the rest of the scene and writes it as a clip into the file for Unreal. Unreal plays it. It looks as in Aether, but does not react to anything in Unreal.
- **Real cloth:** for open sheets, if the trial in step 2 shows that a Chaos Cloth asset can be made from Python. The recording stays the way out, and the only way for closed bodies.
- Limits: 4 seconds at 24 pictures per second, and a largest number of points; what is over is reported.
- `aether_interchange` gets the recording through a function of the caller, as it does for sounds, so it needs no physics.

### 4.6 Unreal: undo
- New versions of assets get a place of their own (`.../v3/Barrel`). Actors are pointed to them inside the transaction. Old versions stay. Undo points the actors back, and the old assets are still there.
- A mark on the actors, which undo also takes back, says which import is in force. The records keep the last versions, so that the next import knows what was undone.
- **Price:** Blueprints of the user that use an imported mesh keep the old version until **Clean up old versions**. That command moves them over and deletes what nobody uses. It asks first and cannot be undone.

### 4.7 Unreal: levels that are not fully loaded
- Records store the GUID and the level of each actor. Before comparing, the plugin looks for missing ones among the descriptions of World Partition and the sublevels that are not loaded.
- Found but not loaded: if Aether changed it, the plugin tries to load just that actor. If that fails, its changes wait, and are listed. **It never counts as deleted, and is never made a second time.**
- Only what is in no description counts as deleted.

### 4.8 Datasmith
The export and the import say which way suits what: things that bend or move by themselves are named when a Datasmith scene is chosen for them. The guide gets one table for the decision. Aether still writes no Datasmith.

### 4.9 Checks
- **Editor:** started as a real window with a test scene. Only its own window is captured. Every new menu and field is opened and used, with undo, and compared with the scene through MCP. The same in the browser editor.
- **Engines:** `check.py` gets the new cases. It and the 21 points need installed engines.

## 5. What is affected

| Part | Change |
| --- | --- |
| `aether_render`, `shaders` | Lists, grid of light, fog and shadows of glass, two passes, statistics |
| `aether_interchange` | Notes: recordings, rope and rod data; list of actors format 2 |
| `aether_physics` or `aether_game` | A function that records soft bodies |
| `aether_ui`, `aether_editor`, `aether_cli`, `aether_agent` | Pass the recording on; fix what the look at the window finds |
| `integrations/unreal` | `parts.py`, `bring.py`, `engine.py`, `files.py`, stand-in, `checks_inside.py` |
| `integrations/unity` | Only what real runs find |
| `aether_core` | Nothing planned |

- **Versions:** scene 12, commands 8 and packages 6 stay. The list of actors becomes format 2. Notes and records of the plugin stay at 1, since they were never released.
- **Public Rust types:** new fields in renderer statistics, and one more argument for the export for Unreal, which was never released.
- **Dependencies:** none new.
- **Commands and undo:** rendering needs no new settings. Imports from Unreal stay one `EngineCommand::Batch`.
- **Security:** recordings and lists are limited in size. The plugin keeps loading only text and media, never code.

## 6. Order of work

0. Save the last task in a commit.
1. **Trial of the lists** on Tier 0 to 2, in a browser and on the emulator, with measurements. If a target is too slow, it keeps today's way.
2. **Trial in Unreal**, if it is installed: cloth from Python, loading single actors, joint frames, assets by version. Its result can change 4.4 to 4.7.
3. Order, fog, reflected light and shadows of glass.
4. Look at the editor in a real window; fix defects.
5. Joints, then assets by version and undo, then levels that are not loaded.
6. Recording of soft bodies; real cloth if step 2 allows.
7. Engine checks and the open points of both guides.
8. All gates, platforms, documents, ADRs 0025 (glass, replaces 0022) and 0026 (assets by version and undo, adds to 0023).

## 7. Tests

- **Glass:** two crossing panes against a picture calculated by hand for each pixel; the same picture for every order of objects; crossing within one mesh; 20 layers; overflow; with and without TAA; the way out for weak devices.
- **Fog and light:** glass with opacity 1 looks like an opaque surface at the same place, within a tolerance, for each kind of reflected light; a red wall tints glass beside it.
- **Shadows:** opacity 0, 1/3, 2/3 and 1 give even shadows of the right darkness, for sun, sharp and soft lamps; changed opacity redraws cached tiles.
- **Cost:** no new allocations per frame; scenes without glass are not slower; the six scenes of `speed.rs` and one with much glass.
- **Unreal stand-in:** each kind of joint with numbers, uneven hinges on both sides of zero, undo and then import again, clean-up, actors and sublevels that are not loaded, old records and lists.
- **Recording:** the same result each time; the last shape equals that of the simulation.
- **Platforms:** as last time, with the glass game: Windows, Android emulator, Linux in QEMU, Chrome.

A stand-in proves our logic, not how Unreal behaves. Without engines these points are reported as BLOCKED.

## 8. Risks

| Risk | Answer |
| --- | --- |
| Lists too slow on software or phone GPUs | Measured first; today's way remains per device |
| Memory on large screens | Fixed limit, overflow blends directly |
| Graphs of materials fail with the new bindings | At most 13 of 16 textures and 4 of 8 storage buffers are used; compile tests for all nodes |
| Helper bodies shake in Chaos | Trial first; otherwise rods and springs are reported as today |
| Old asset versions fill the project | The clean-up command, and a count in each report |
| Loading single actors fails | Changes wait and are listed; nothing is lost |
| Too little memory or space here | Builds with two jobs; C: is watched |

**Going back:** each step is separate. Lists, grid and shadows can each be turned off in the renderer. The plugin can read its older records.

## 9. Left out

Coloured shadows and bending of light in glass, sharp mirror images in glass, fog on Tier 0 and 1, Gaussian splats sorted among glass (they stay in front), scripts in Unreal, a renderer rewrite, other ECS, VM or deployment work.

## 10. Decisions needed

1. **Commit the last task first**, on `unity-unreal-connectors`, without `prompts/NEW_TASK.md`? Recommended: yes.
2. **Will you install Unreal 5.8 and Unity 6.3 on E:?** Recommended: yes, and before step 2. Both need your accounts and licences, so I cannot do it. Without them, the criteria for running `check.py` and the checklists **cannot be met**, and the Unreal part rests on assumptions again.
3. **Soft bodies in Unreal:** a recording that does not react, and real cloth for sheets if the trial succeeds? Recommended: yes.
4. **Asset versions side by side**, with a clean-up command, as the price for undo? Recommended: yes.
5. **Glass shadows without colour**, in ten steps? Recommended: yes.
6. **May I open the editor on your screen** for the check, and capture only its window? Recommended: yes.

## 11. Acceptance criteria

| Criterion | Met when | Can be met here |
| --- | --- | --- |
| Crossing glass | Picture tests of section 7 | Yes |
| Fog and reflected light on glass | The same, on the tiers that have them | Yes |
| Shadows of glass | The same, all tiers | Yes |
| Joints, soft bodies, undo, loading in Unreal | Stand-in tests and `check.py` in the engine | Logic only, without Unreal |
| Datasmith scope | Messages and guide | Yes |
| Editor in a real window | List of what was opened, with pictures | Yes, with decision 6 |
| `check.py` and checklists | Logs of real runs | **No, needs decision 2** |
| Tests and documents | Gates of section 6, step 8 | Yes |

## 12. Result

**What became different from the plan**
- Joints in Unreal use no second anchor: Unreal works frames out anew when a level starts [S]. Uneven hinges use `angular_rotation_offset` [S, A], and ropes, rods and springs are made of unseen bars.
- Only the last import can be undone, because deleting any asset empties the undo history [S].
- Recordings have 20 pictures per second instead of 24, so that whole ticks lie between them. They are shapes on a mesh with one bone.
- Real cloth in Unreal was not tried, as that needs the engine.
- Four samples per pixel keep 8 sorted layers, others 32.

**Criteria**

| Criterion | Result |
| --- | --- |
| Crossing glass, fog, reflected light, shadows | PASS: 14 picture tests, and looked at in the editor, Chrome, Android and Linux |
| Joints, soft bodies, undo, partly loaded levels in Unreal | Logic PASS against the stand-in (43 tests). BLOCKED inside Unreal |
| Datasmith for static things only | PASS: message and table in the guide |
| Editor in a real window | PASS: see the platform matrix |
| `check.py` and the lists in both guides | BLOCKED: no point was ticked. `check.py` for Unreal has new checks for hinges, ropes, springs, recordings and undo |
| Tests and documents | PASS |

**Speed** at 1920 x 1080 with 200 panes, sorted by pixel and by object: RTX 4060 7.22 and 5.61 ms on Tier 0, 10.09 and 7.89 on Tier 1, 14.30 and 12.28 on Tier 2. Scenes without glass did not change.

**Found beside it:** dark specks on rounded meshes, older than this task, not changed here.
