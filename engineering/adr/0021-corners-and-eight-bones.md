# 0021: Corners of faces carry everything that belongs to them, and points up to eight bones

- Status: accepted (2027-01-01). The owner approved four sets of UVs, eight bones, scene version 12, commands 8 and rig data 4.

## Context
A face corner had one UV, and a point at most four bones. Both were fixed in the types from the modeling kernel to the vertex buffer. Colours and further UVs of files were lost without a word.

## Decision
- **One type for a corner** (`aether_dcc::Corner`: four UVs and a linear colour) goes through all modeling operations, so each of them mixes and copies everything at once.
- **Files only grow if they use it.** `MeshDocument::more_uvs` and `colors`, and ties with eight bones, are left out when empty. Scenes get version 12 and rigs version 4 only then, and older ones are written byte for byte as before.
- **Materials use two of the sets.** The others are kept and exported.
- **The usual vertex stays as small as it was.** What is more lies in a second buffer, which plain meshes do not have.
- **Old partners get what they can take.** Packages in formats 4 and 5 get the four strongest bones and a warning. Points that they did not change keep their eight.

## Alternatives
- **More parallel lists in `BMesh`:** every operation that forgets one of them would shift values to other corners.
- **Any number of bones per point:** uneven data in the loop that bends meshes, for a case that files hardly have.

## Consequences
- `PointWeights` and some structs in Rust have new fields, which code that builds them has to name.
- Older versions of Aether refuse scenes that use any of this, with a clear message.

## Evidence
`crates/aether_dcc/tests/corners.rs`, `crates/aether_interchange/tests/corners.rs`, `crates/aether_animation/tests/many_bones.rs`. Bending 10,000 points took 47.7 µs before and 44.0 µs after.
