# 0023: Unreal imports twins, and only differences are copied

- Status: accepted (2027-01-01). ADR 0026 changes what it says about undo, assets and levels that are not loaded. Replaces the part of ADR 0020 about importing into Unreal. The owner chose that Unreal's version stays in a conflict.

## Context
A new version of a file replaced the actors and assets of the last one, with everything that was changed on them. Unreal's importer converts units, axes, lights and materials in its own way, which our plugin cannot repeat.

## Decision
- **Aether writes notes beside the file** (`<name>.aether.json`, "For the Unreal connector"): lasting IDs, one unique name for each node, checksums of assets, and the parts of a game that glTF lacks. Ordinary `.glb` exports stay as they were.
- **Unreal imports into a folder of its own.** Each new actor is the twin of one that is there already. Comparing an actor with its twin needs no knowledge of conversions, and taking something over means copying a setting.
- **Three versions are compared for each field** (`merge.py`, which knows nothing of Unreal): what was agreed, what comes, and what is there. Actors stay the same objects, so components, Blueprints that refer to them, tags and folders stay too. Conflicts keep Unreal's version until somebody chooses.
- **Assets** are compared by checksums: Aether's by content, Unreal's by file. Assets that Aether no longer has are never deleted.
- **Joints, characters and sounds are actors of their own** that hang on their thing. So nothing is added to actors of the user.
- **What was agreed lies in the project** (`Content/Aether/.state`), for each level, so that it goes along with version control.

## Alternatives
- **Unreal's own reimport:** how it treats glTF scenes and edits is not documented.
- **Setting values from our own conversion:** every difference from Unreal's importer would look like an edit.
- **Notes inside the `.glb`:** one file less, but sounds would be in a file that other programs read, and the plugin would have to take apart binary files.

## Consequences
- A change to an asset that does not matter, such as saving it again, counts as an edit. That can ask once too often, but loses nothing.
- Actors of levels that are not loaded count as deleted, so the whole level has to be loaded.
- Undo brings back actors, but not assets.
- It has only run against a module that plays Unreal. `check.py` runs the same story inside the engine.

## Evidence
`integrations/unreal/tests` (`test_merge.py`, `test_bring.py`), `crates/aether_interchange/tests/unreal.rs`. Both languages check the same notes (`game.aether.json`).
