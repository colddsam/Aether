# 0016: Links remember what both sides agreed on, and an add-on exchanges only differences

- Status: accepted (2026-12-31). The owner decided the license, the connection, the file versions and the versions of Blender.

## Context
Scenes went from Blender to Aether as `.glb` files. Importing again made a second copy, and nothing could go back without losing modifiers and shader nodes.

## Decision
- A scene asset, `Link`, holds for each shared thing its ID, what it is here, and checksums of its fields on both sides at the last exchange. Fields are compared with these. What changed on one side is taken over; what changed on both waits until someone chooses. Clocks play no part.
- An exchange is one `EngineCommand::Batch` that also changes the `Link`, so undo takes back both.
- Entities know nothing of links, and exported games contain none.
- The package is JSON with the same mesh form as scenes. It carries polygons, IDs and collections, which glTF has no place for.
- The add-on writes only fields that differ. It never rebuilds existing objects, node trees or armatures.
- The connection is a small HTTP server on `127.0.0.1`, off by default, with a random key per start.
- Links need scene version 9 and command version 5 (ADR 0012). Other scenes keep their version.
- The add-on is GPL-3.0-or-later in a folder of its own. The engine stays MIT.
- Linked files are watched by looking at size and time once a second, and compared by checksum. `.blend` files are read by the user's Blender in the background with scripts turned off.

- Since 2027-01-01 packages have format 2, with lights and cameras. Programs of format 1 would refuse the new parts without saying why, or seem to have deleted them, so both sides ask for the same format. No release had format 1.
- Format 3 followed on the same day, with spot and area lights, more of cameras, and the movement of both ([0017](0017-keyed-settings-and-flat-views.md)).

## Alternatives
- **`.glb` with extra data:** polygons and IDs would need a second format inside the first.
- **A component on entities:** a second place for the same fact, which copies of entities would carry along.
- **Newest change wins:** silently deletes work.
- **`notify` for watching files:** another dependency for a handful of files, where a look once a second is enough.
- **Reading `.blend` files ourselves:** the format follows Blender's memory and changes with it, and modifiers would be missing.

## Consequences
- A `.blend` file has to be saved after the first exchange, since it holds the IDs.
- Files without IDs are matched by names, so renamed parts count as new ones.
- Any program of the same user can read the key.
- The add-on must follow changes in Blender's Python interface. CI has no Blender, so its tests run by hand.

## Evidence
`crates/aether_interchange/tests/link.rs`, `crates/aether_agent/tests/{blender,sources,blender_program}.rs`, `crates/aether_ui/tests/blender.rs`. Results: [task](../tasks/2026-12-31-blender-connector.md).
