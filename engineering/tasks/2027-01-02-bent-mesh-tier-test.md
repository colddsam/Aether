# The test of bent meshes that sometimes fails

- Date: 2027-01-02
- Status: **done**. Approved by the owner on 2027-01-02. Results: section 11. CI has not run.
- Kind: bug (debug view of the renderer, seen through a test)
- Request: `prompts/NEW_TASK.md` of 2027-01-02

Marks: **[V]** verified on this computer, **[A]** assumption.

## 1. Diagnosis

**Expected:** `bent_meshes_look_the_same_in_every_tier` passes every time. **Actual:** it rarely fails.

**Cause [V]:** the last check, not the comparison of the tiers. It looks at one pixel of the Meshlets view and takes grey for "drawn without meshlets". But `id_color` in `shaders/debug_view.wgsl` makes the colour from a hash of the meshlet's number, and about 3% of the numbers give a colour that is nearly grey.

The number differs between runs:
- Worker threads split meshes and finish in any order (`meshlet/store.rs`, `Workers`), so the same mesh started at 137, 138 or 139. This happens even when the test runs alone.
- Tests share one renderer, so their order moves the numbers too. `PROJECT_STATE.md` names only this reason.

So the view breaks its own promise: "Meshes that are drawn without meshlets stay grey". The test is right to rely on that.

## 2. Evidence [V]

Done in a copy outside of the repository, which printed numbers and could shift them.

- **Predicted, then seen:** the hash was worked out in Python and fitted to four samples. Of 2,000 shifts, 2.95% should fail. Four were chosen and the unchanged check was run there: 6 of 6 runs failed with `grey means no meshlets`, such as `138 135 135`.

| Adapter | Shifts tried | Before | With the prototype |
| --- | --- | --- | --- |
| RTX 4060, Vulkan | 147, 168, 259, 269 | 4 failed | 4 passed |
| Intel, Vulkan | 147 | failed | passed |
| Microsoft Basic Render Driver (processor), DirectX 12 | 147 | failed | passed |

- **The tiers do agree:** all eight shares were the same on the three adapters, at most 0.0020 with 0.01 allowed.
- **Not the cause:** races on the graphics card, memory that was not set, TAA, jitter, levels of detail, tolerances. The pictures do not vary, only the number.
- **Without shifts:** 10 runs of the whole unchanged file passed. With about 3% that proves nothing either way, so 20 good runs alone would not prove a fix.
- **CI:** no failure of this test in the logs of the last failed runs that were searched. Its blocking of a release was not seen there.
- **Baseline:** format, clippy for the workspace and the wasm check of `aether_runtime` pass. The tests of the whole workspace were not run again; the last record says 690 passed.

## 3. Options

| Option | Verdict |
| --- | --- |
| **A. Colours that are never grey** | **Recommended.** Repairs the cause, and the check stays word for word |
| B. Check many pixels, or count colours | Rejected: less likely to fail, but still chance; the view stays wrong |
| C. Accept nearly grey, or try again | Rejected: weakens the test |
| D. Fixed order of numbers | Rejected: workers would have to wait for each other, and 3% of the numbers would still be grey |
| E. Ask the renderer for the number of meshlets | Rejected: adds an interface, and does not show what is drawn at that pixel |

No library is needed. A search for how Bevy colours its meshlets found nothing to rely on.

## 4. Design

- `id_color` picks one channel that is always bright (0.8 to 1) and another that is always dim (0.25 to 0.45). The third stays free. Both choices come from bits of the hash that are unused today.
- In the darkest shade, the check then measures at least 25 levels where it needs more than 8 (600,000 numbers, worked out in Python).
- It uses `select`, not writing to a channel by index, because DirectX's older compiler is reported to refuse that.
- The function moves to its own file, `shaders/id_color.wgsl`, so that a test can run exactly this code.

## 5. What is affected

| File | Change |
| --- | --- |
| `shaders/id_color.wgsl` | New: the function |
| `shaders/debug_view.wgsl` | Includes it |
| `crates/aether_render/tests/meshlets.rs` | New test. Planned for `shaders.rs`, but only here it shares the lock that lets one test at a time use a device |
| `engineering/` | This record, `PROJECT_STATE.md`, `PLATFORM_MATRIX.md` |

- **What users see:** other colours in the Meshlets and Triangles views. The finished picture, the speed of normal frames, and Tier 0 stay as they are.
- **Nothing changes in** `aether_animation`, the ECS, commands, undo, agents, file formats, public functions or dependencies. Security is not touched.
- `tests/animation.rs` stays **unchanged**.
- No ADR: this is no lasting decision about the architecture.

## 6. Steps

1. Move the function as it is, and add the test: a compute shader works out the colours of many numbers, and each has to pass the same check as in `animation.rs`, in the darkest shade. **It has to fail first.**
2. Change the function. The test passes.
3. Shift the numbers again in a copy, with its own build folder, on all three adapters.
4. Stress, gates, documents.

To take it back, revert the two shaders and the test.

## 7. Tests and acceptance

| Criterion | How |
| --- | --- |
| Reproduced, cause found | Done, sections 1 and 2 |
| Fixed without weaker checks | New test fails before and passes after; `animation.rs` has no changes |
| 20 or more runs in a row | The file 30 times on NVIDIA, 20 on Intel, 5 on the processor, which needs about 30 seconds for this test alone |
| Gates | `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo check -p aether_runtime --target wasm32-unknown-unknown` |
| Documents | Cause and evidence in this record and in `PROJECT_STATE.md` |

| Platform | Plan |
| --- | --- |
| Windows, Vulkan and DirectX 12 | Run here |
| Browser | Checked by compiling. Tier 0 does not have these two views |
| Linux with Mesa's processor driver | BLOCKED here: no WSL. CI runs it after a push, which needs your word |
| macOS | BLOCKED here: no device. CI, as above |
| Android, iOS | Not run: only two debug views change |

## 8. Risks

- **Neighbours look more alike:** fewer colours are possible. In the prototype's picture, neighbours are easy to tell apart.
- **Another limit in the same tests:** `prepare` gives up after 30 seconds. A very slow runner could reach that. No such failure was found, so it stays as it is.
- **The tree holds the uncommitted work of the last task** (49 paths). This change touches `PROJECT_STATE.md` and `PLATFORM_MATRIX.md`, which are among them.

## 9. Note on the investigation

The copy first shared the build folder `C:/Users/SAMRAT/.cargo-target/aether`, and cargo gave both the same names. The renderer that was cached there was overwritten by the instrumented one. It was removed with `cargo clean -p aether_render` (5.7 GiB) and built again from the real files; a search found nothing of the copy left. Sources were never touched. Copies need their own build folder.

## 10. Decisions needed

1. **Option A**, with new colours in the two debug views? Recommended: yes.
2. **Commit the last task first**, without `prompts/NEW_TASK.md`? Recommended: yes, so that this fix is a commit of its own.

## 11. Results

- **The new test** `no_meshlet_looks_grey` failed with the old colours (6,253 of 262,144 numbers looked grey) and passes with the new ones, on NVIDIA (Vulkan, DirectX 12), Intel (Vulkan) and Microsoft's processor renderer.
- **Shifted onto the numbers that failed:** 9 of 9 runs passed: 4 on NVIDIA, 4 on Intel, 1 on the processor.
- **Stress without shifts:** the whole file 30 times on NVIDIA and 20 times on Intel, and the one test 5 times on the processor: no failures. Nine different colours were seen on each card, so the numbers did differ. The tiers differed by at most 0.0020 in every run.
- The shifts and stress ran in the copy, where the adapter can be chosen; its shaders were the same.
- **Gates:** 691 tests passed, 0 failed, 16 ignored; 43 and 3 tests of the connectors; format, check, clippy, and the wasm check of `aether_runtime`.
- `tests/animation.rs` is unchanged.

## Sources (searched 2027-01-02, summaries only)

- DirectX and writing to a channel by index: [naga 1702](https://github.com/gfx-rs/naga/issues/1702), [lightcraft 7778](https://github.com/storytold/lightcraft/pull/7778)
