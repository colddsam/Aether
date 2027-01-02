# 0024: Packages hold what makes a game of a scene, also where others cannot run it

- Status: accepted (2027-01-01). The owner chose package format 6 and that scripts travel as text.

## Context
Packages had physics bodies, but dropped joints, soft bodies, characters, sounds and scripts with a warning.

## Decision
- **Format 6** adds all of them, with IDs of the package instead of entity numbers. Formats 4 and 5 are still read, and answered in kind: what an older program cannot say is never taken as deleted.
- **Each of these is a field of its own** in the three-way comparison of ADR 0016.
- **Engines get their own counterpart where there is one,** and a note where there is none. Notes come back as they went, and only values that the engine really has are written over them.
- **Synthesized sounds** go along as rendered files next to their recipe. The recipe comes back.
- **Scripts are text.** They run in Aether only. Unity and Unreal keep them, and never run anything from a package.

## Alternatives
- **Translating scripts** to C# or Blueprints: a compiler of its own, and two versions of each script.
- **Leaving out what has no counterpart:** the next exchange would look as if somebody had deleted it.

## Consequences
- Scripts that arrive through a link only run once the user plays the scene, and the report names them.
- Closed soft bodies stay stiff in Unity, and all soft bodies in Unreal. Both say so.
- Ropes, rods and springs become ropes in Unity, and stay in Aether for Unreal.

## Evidence
`crates/aether_interchange/tests/link.rs`, `crates/aether_agent/tests/unity_core.rs`, `integrations/unreal/tests/test_bring.py`.
