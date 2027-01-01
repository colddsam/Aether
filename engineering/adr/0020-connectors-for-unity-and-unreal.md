# 0020: Engines build their own assets, and one link serves several programs

- Status: accepted (2027-01-01). The owner chose Unreal's own importer for Datasmith, MIT for both connectors, package format 5, and to build without having the engines.

## Context
Scenes have to go to and from Unity and Unreal. Their asset files are internal to them and change with each version. The link of ADR 0016 compares by ID and is not tied to Blender, except that it knew one program at a time and had no physics.

## Decision
- **Connectors run inside the engines** and use their public functions. Aether writes no `.prefab`, `.uasset` or `.udatasmith` files.
- **Unity uses the link.** New routes `/link/v1`, one listener for each file, and package format 5 with `Body`. Format 4 is still read, and each program is answered in its own format, so the Blender add-on did not change. The same packages, as files, become prefabs through a `ScriptedImporter`.
- **Unreal uses files**, because its Python has no good way to change assets in place, and C++ would have to be built for each version and platform. Its glTF importer and exporter do the work. A list beside the `.glb` gives actors lasting IDs. Importing replaces the last version instead of merging.
- **As little as possible depends on the engines.** Unity's `Core` has no Unity types and is tested against the real server. `engine.py` is the only part that calls Unreal.
- **Z is mirrored for Unity**, not X as first planned, since both look along their own Z and lights and cameras then fit as they are.

## Alternatives
- **glTF for Unity:** needs another package there, and has no IDs, polygons or physics.
- **Own Datasmith files:** the format is not documented. The only open reader is under the GPL.

## Consequences
- Edits of imported things in Unreal are lost with the next import. The guide says so.
- Scene version 11 and command version 7 stay, since links store what was agreed by the name of the field.
- What the engines really do with our calls is unknown until somebody runs the connectors there.

## Evidence
`crates/aether_agent/tests/unity_core.rs`, `crates/aether_agent/tests/blender.rs`, `crates/aether_interchange/tests/unreal.rs`, `integrations/unreal/tests`. `UnityStubs.cs` only proves that names and types fit together as its author wrote them down.
