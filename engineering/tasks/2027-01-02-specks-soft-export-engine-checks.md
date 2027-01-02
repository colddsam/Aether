# Dark specks, large soft bodies for Unreal, and checks in the real engines

- Date: 2027-01-02
- Status: **done, except for the checks in the engines**, which are BLOCKED: neither is installed, and both need accounts of the owner. Approved by the owner on 2027-01-02. Results: section 12.
- Kind: mixed (renderer bug, export feature, verification)
- Request: `prompts/NEW_TASK.md` of 2027-01-02

Marks: **[V]** verified in this repository or on this computer, **[S]** from a source below, seen as a search summary only, **[A]** assumption.

## 1. State at the start

- [V] Branch `unity-unreal-connectors` at `6046073`, with 95 changed or new paths: the whole last task is uncommitted, and `prompts/NEW_TASK.md` is the owner's.
- [V] Baseline on a copy of the working tree: `aether_render`, `aether_physics` and `aether_interchange` 266 passed, 0 failed, 6 ignored. Connector tests in Python: 46 passed (43 Unreal, 3 Unity). The whole workspace was not run again; the last record says 675 passed.
- [V] **Neither engine is installed.** The Epic launcher is there with an empty list of installations. No Unity Hub, no `Unity.exe`, no `UnrealEditor.exe`. Free: C: 158 GB, D: 9 GB, E: 434 GB. 16 GB of memory.

## 2. The dark specks: cause found

**Expected:** smooth light on round meshes. **Actual:** small dark patches at fixed places, such as on the round ends of the capsule.

**Reproduced** [V] with a capsule, sphere and torus, RTX 4060, 800 x 600, TAA. Each view was compared with the same view at full detail. Pixels more than 8 levels too dark, away from edges, and the worst difference:

| Tier 2 | Capsule 4 m / 6 m / 6 m right | Sphere 6 m / 6 m right | Torus 6 m / 6 m right |
| --- | --- | --- | --- |
| No reflected light | 35 (32) / 3 (9) / 1 (9) | 33 (16) / 36 (14) | 26 (24) / 103 (76) |
| ReSTIR | 90 (58) / 11 (35) / 10 (11) | 298 (132) / 67 (35) | 25 (38) / 104 (205) |

The remaining views (12 m, and 4 m for sphere and torus) had none. Tier 1 had none in any light mode.

**Cause** [V]
- Only Tier 2 draws simplified meshlets (`renderer.rs:1220`), with an error of up to one pixel (`meshlet/gpu.rs:26`).
- Rays and the sun's shadow map use finer triangles. On round shapes the coarse surface lies *below* the fine one. So the drawn point is inside of what rays and shadows know:
  1. ReSTIR starts its rays inside the mesh. They hit it from within, and the pixel gets no light.
  2. The sun's shadow map puts the point into the shadow of its own mesh.
- The room that is there does not cover this. Rays start `0.001 + 0.0015 * depth` off the surface, which is 10 mm at 6 m; a pixel is about 9 mm there, and the stated error is a mean. The real distance is up to 4.1 times larger (measured on the baked shapes).
- **It is not** the normals, the visibility buffer, or the bias of the shadow maps themselves: with full detail all specks are gone.

**Fixes tried, on the copy** [V]

| Fix | Specks left |
| --- | --- |
| Rays start 1, 2 or 4 pixels farther out | The part without sun stays: up to 101 pixels (61) |
| Finer meshlets (0.25 pixel) | None here, but only because nearer views then use full detail. More triangles everywhere |
| **Rays and sun both 1 pixel farther out** | **None in 23 of 24 views; one pixel (9 levels) in the last** |
| The same with 2 pixels | No better |

Unreal has the same conflict between Nanite and its fallback mesh for rays, and answers it with offsets, closer fallback meshes or rays through the image [S1].

**Design**
- `common.wgsl` gets the size of a pixel at a distance, also for flat views. ReSTIR adds it to the start of its rays (three places in `restir_gi.wgsl`).
- `cascade_light` adds it along the normal, behind a new frame flag (32) that is set only where detail levels are drawn. **Tier 0 and 1, browsers and phones keep their exact images.**
- `lamp_visibility` has the same rule by its construction, but was not measured [A]. A test comes first; it gets the same change only if it fails.
- The tolerance and this distance come from one constant, so they cannot drift apart.

## 3. Soft bodies for Unreal: what really happens

Measured [V], optimised build, one cloth, 4 seconds of 20 pictures:

| Points | Vertices in the file | Recording | Writing | `.glb` | Result |
| --- | --- | --- | --- | --- | --- |
| 1,024 | 3,844 | 0.2 s | 0.04 s | 5 MB | Recorded |
| 4,096 | 15,876 | 1.0 s | 0.1 s | 21 MB | Recorded |
| 10,201 | 40,000 | 2.5 s | | | **Stiff** |
| 25,921 | 102,400 | 7.8 s | | | **Stiff** |
| 65,536 | 260,100 | 27 s | | | **Stiff** |

Six ran at once, so single runs may be faster.

- **The limit is lower than it looks.** It counts vertices of the file. Flat faces split each corner, so about 5,000 points are already too many.
- It is not silent: two warnings name the mesh. But they come **after** the whole recording, which is thrown away.
- The editor does all of it in one frame (`app.rs:606`), also for agents through `asset_export` (`app.rs:999`).
- In a browser the recording runs too, and then the export is refused because it needs two files.
- Each vertex costs 16 bytes per picture, of which 4 only say its number, although nearly all move.
- The checksum turns all numbers into text first (`for_unreal.rs`), which is many times their size.

**Design**
- **A budget instead of a limit:** all recordings of a file share 128 MB. All vertices are written without numbers where that is smaller (12 bytes). If 20 pictures per second do not fit, it takes 10, then 5, and says so:

  | Vertices | 20 per second | 10 | 5 |
  | --- | --- | --- | --- |
  | Up to about | 139,000 | 279,000 | 559,000 |

  Above that the body stays stiff, and the message says how many vertices fit. This is known from the mesh **before** anything is simulated.
- **In the background:** the editor copies the scene (`SceneDocument`) and works on another thread, as its game exports do (`lab.rs`). The status bar shows progress and **Cancel**. The scene can be edited meanwhile; the file holds it as it was. One export at a time.
- **How:** `record_soft_bodies` gets a function that hears the progress and may say stop. All model exports of the editor use this way, not only those for Unreal.
- **Agents:** `asset_export` answers when the file is there, without holding up the window. The command line prints the progress.
- **Browser:** it refuses before recording. Other exports there stay as they are, since there are no threads.
- The export changes nothing in the scene, so there is no new `EngineCommand` and no undo step.
- Simplifying the mesh by itself is left out: it would change the user's shape and its UVs without asking.

## 4. Glass: smooth reflections (optional)

- Today [V]: rough glass reflects the grid of light, smooth glass (roughness below 0.2) the sky only (`lighting.wgsl`, `traced_gloss`).
- **Proposal:** on Tier 1 and 2, smooth see-through surfaces march a ray through the image, as `screen_march.wgsl` does for other light, and fall back to the sky at the edges. That is common practice, with the known flaw that things outside of the image are missing [S2].
- It needs a copy of the colour image, because glass is drawn into the original, and 2 more textures where 13 of 16 are used [V, from the last plan].
- Measured with the 200 panes of `speed.rs`. **If it costs more than 1.5 ms there, it is dropped.**
- **Tier 0: no.** It stores neither normals nor a copy of the image, and opaque surfaces have no fog or reflected light there either. Glass alone would look out of place. This stays documented.

## 5. Checks in the engines

- I cannot install them: both need your accounts and licences. Unity Personal can only be activated by logging in to the Hub [S3]. Unreal 5.8 needs 39 GB to download, with 150 to 200 GB advised [S4, from the last plan].
- **Recommended:** Unreal 5.8 on E:, Unity 6.3 LTS on C:.
- Then I run both `check.py`, with `--folder` on E:, fix what fails, and run again. Only points that a log proves get a tick. Points that need eyes, such as how a character moves, stay open unless you allow me to open the editors on your screen.
- Until then these criteria are **BLOCKED**, and nothing else waits for them.
- `check.py` for Unreal gets a case with more than 20,000 vertices. Whether Unreal takes 80 shapes of 139,000 vertices is unknown [A]; no official limit was found [S5].

## 6. What is affected

| Part | Change |
| --- | --- |
| `shaders/` | `common`, `restir_gi`, `shadow_sampling`, perhaps `lamp_shadows`; for step 4 the glass shaders |
| `aether_render` | New flag, one shared constant, tests |
| `aether_core` | `interchange.rs`: the rate of a recording may differ |
| `aether_physics` | `record.rs`: progress, stop, rate |
| `aether_dcc` | `glb_motion.rs`: shapes without numbers |
| `aether_interchange` | `for_unreal.rs`: budget, checksum |
| `aether_ui`, `aether_editor`, `aether_agent`, `aether_cli` | Background job, progress, cancel, late answer |
| `integrations/` | Checks and guides; code only where real runs fail |

- **Formats:** scene 12, commands 8, packages 6 and notes 1 stay. The checksum of recordings is worked out differently, so recorded bodies count as changed once. This was never released.
- **Public Rust functions:** `record_soft_bodies` and the type `RecordSoft` change. Neither was released.
- **Dependencies:** none new. **Security:** the budget also bounds memory; file names and paths are unchanged.

## 7. Order of work

0. Commit the last task (decision 1).
1. Test for the specks, which has to fail. Then the fix. Then the same test for lamps.
2. Budget, shapes without numbers, checksum.
3. Background job in the editor, then agents and command line.
4. Smooth glass, if wanted.
5. Engines, as soon as they are there.
6. All gates, platforms, documents, ADR 0027 (drawn detail and rays) and an addition to 0026.

Each step stands alone and can be taken back alone.

## 8. Tests

- **Specks:** capsule, sphere and torus, scaled unevenly too, at several distances, also in a flat view, with and without ReSTIR, compared with full detail. Cube and cylinder: contact shadows stay, within a tolerance.
- **No change elsewhere:** Tier 0 and 1 images are the same byte for byte, before and after.
- **Speed:** the scenes of `speed.rs` before and after, three runs each. No new allocations per frame.
- **Soft bodies:** just below and above each step of the budget; the file read back moves as the simulation; refusal happens without a single tick; stopping leaves no file; the same bytes each time.
- **Editor:** the window answers during a long export; cancel; a scene that is changed or closed meanwhile; the agent's answer.
- **Gates:** format, check, tests, clippy, for the workspace and for wasm, in parts side by side.

| Platform | Plan |
| --- | --- |
| Windows | Everything |
| Browser | Specks cannot occur on Tier 0 [V, by the code]; one image in Chrome shows that nothing changed |
| Android emulator, Linux in QEMU | The glass game once more |
| macOS, iOS, real phones | BLOCKED: no devices |

## 9. Risks

| Risk | Answer |
| --- | --- |
| Light leaks at contacts, since rays start one pixel farther out | Contact tests; the distance shrinks as one comes closer |
| Detail far away is off by more than a pixel | Tests at long distances and narrow views; otherwise the meshlets store their largest error, not the mean |
| Large recordings are too much for Unreal | The budget is one constant; the engine check decides |
| 5 pictures per second look rough | It is said in the message; Unreal blends between pictures |
| The project changes during an export | The job works on a copy |

## 10. Decisions needed

1. **Commit the last task first**, without `prompts/NEW_TASK.md`? Recommended: yes. Uncommitted work was lost here once.
2. **Large soft bodies:** fewer pictures per second within 128 MB, instead of simplifying the mesh? Recommended: yes.
3. **Smooth glass reflections** on Tier 1 and 2, dropped if too slow, and nothing on Tier 0? Recommended: yes, as the last step.
4. **Will you install Unreal 5.8 and Unity 6.3?** Without them the engine criterion cannot be met.

## 11. Acceptance criteria

| Criterion | Can be met here |
| --- | --- |
| Cause of the specks identified | Done |
| Fix without harm to shadows, regression test | Yes |
| More than 20,000 vertices | Yes; inside Unreal only with decision 4 |
| No frozen editor, progress, cancel | Yes on the desktop. Browsers refuse at once |
| Smooth glass | Yes, with decision 3 |
| `check.py` in the engines, checklists | **No, needs decision 4** |
| Documents | Yes |

## 12. Results

- **Specks:** gone. `tests/rounded.rs` fails without the fix and passes with it. See [ADR 0027](../adr/0027-detail-rays-and-shadows.md).
- **Soft bodies:** 32,761 and 90,601 points were exported on the command line and through the editor's `asset_export`, in 9 to 10 and 34 to 35 seconds (release build). The larger one got 5 pictures per second. Both ways wrote the same bytes for the smaller one.
- **The editor meanwhile:** requests were answered in about 30 ms (17 ms when idle), the slowest in 38 ms, and an object was added during the export. Cancelling is covered by tests, not by a click in a real window.
- **Smooth glass:** kept. 200 smooth panes at 1920 x 1080 cost 1.25 to 1.5 ms more on an RTX 4060, just within the limit. At first it was 4.5 ms; far sides of closed meshes and steps that hardly show were left out.
- **Found in review and fixed, with tests:** mirrored glass objects, and glass around the camera, lost their reflections through that shortcut.
- **Other scenes:** no difference in speed beyond that between runs. The copy of the image takes 16 MiB at 1920 x 1080 on Tier 1 and 2.
- **Gates:** 690 tests passed, 0 failed, 16 ignored; 43 and 3 tests of the connectors; format, clippy for the workspace and for wasm, checks. Platforms: [PLATFORM_MATRIX.md](../PLATFORM_MATRIX.md).
- **Found on GitHub, when 0.7.0 was tried:** `tests/rounded.rs` drew so many large pictures that computers without a graphics card ran out of time. The pictures are cropped now, with objects as large as before. Without the fix, 33 of 42 views show specks, before it were 25, and none is missed that was found before.
- **Not done:** `check.py` has no case with more than 20,000 vertices; the guide lists it as a check by hand.
- **Seen once, older than this task:** `bent_meshes_look_the_same_in_every_tier` failed once with the code from before. It compares colours made from meshlet numbers, which depend on the order of tests. Left as it is.

## Sources (searched 2027-01-02, summaries only)

- S1: [UE-316311](https://issues.unrealengine.com/issue/UE-316311), [ray tracing and Nanite artefacts](https://forums.unrealengine.com/t/raytracing-create-nanite-artefacts/2704982), [ray tracing guide](https://dev.epicgames.com/documentation/en-us/unreal-engine/ray-tracing-performance-guide-in-unreal-engine)
- S2: [refraction that fades to the sky, Unity](https://issuetracker.unity3d.com/issues/hdrp-refraction-fades-to-sky-color-on-the-edges-of-the-screen), [McGuire and Mara 2017](https://research.nvidia.com/sites/default/files/pubs/2017-03_Phenomenological-Transparency/McGuire2017Transparency.pdf)
- S3: [Unity licences](https://docs.unity3d.com/Manual/ManagingYourUnityLicense.html), [Unity CLI](https://docs.unity.com/en-us/unity-cli/use-unity-cli)
- S4: [space for Unreal 5.8.1](https://forums.unrealengine.com/t/storage-required-to-install-unreal-engine-5-8-1/2740177)
- S5: [cost of morph targets](https://forums.unrealengine.com/t/morph-target-performance-question/29848), [Vertex Animation Tool](https://dev.epicgames.com/documentation/en-us/unreal-engine/vertex-animation-tool-in-unreal-engine)
