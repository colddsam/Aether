# 0026: New versions of assets lie beside the old ones in Unreal

- Status: accepted (2027-01-02). Adds to ADR 0023, and replaces its consequences about undo and about levels that are not loaded. The owner chose versions side by side with a command that cleans up.

## Context
Undo brought back actors, but not assets: Unreal does not record changes of assets, and forgets all that it could undo when an asset is deleted. Actors of parts of a level that were not loaded counted as deleted. Ropes, rods and springs had no counterpart, and hinges opened equally far to both sides.

## Decision
- **A changed asset gets a new path** (`.../v3/Barrel`). Whatever shows it gets a new version too, so the notes name what each asset uses. All of that happens first. Then actors change over in one transaction, as the last step.
- **New actors are copies of the twins,** since copies can be undone and what an importer made cannot.
- **A mark on a changed actor** holds the number of the import. Undo takes it back, so the next import sees that, and compares with the record of the import before.
- **Old versions stay** until **Clean up old versions**, which asks first and cannot be undone.
- **Actors that are not loaded** are looked up by GUID among the descriptions of World Partition, and by their level among the sublevels. What Aether changed is loaded if Unreal allows it, and otherwise waits. Nothing of it counts as deleted or is made twice. In the other direction the list of actors (format 2) says that a level was not whole, and Aether then deletes nothing.
- **Joints only use frames that meet when the level starts.** Unreal works them out anew from where the constraint is, so a second anchor that we set would be lost. Uneven hinges use the stored offset between both frames. Ropes are two hinged bars, rods are one, and springs are one with a drive.
- **Soft bodies are recordings:** Aether lets the scene play for 4 seconds with 20 pictures per second and writes shapes that follow each other. One bone makes sure that Unreal sees a mesh that can move.
- **Recordings of a file share 128 MiB** (added later on 2027-01-02, in place of a limit of 20,000 vertices). If they need more, they get 10 or 5 pictures per second. What still does not fit stays stiff, beginning with the largest, which is known before anything is simulated. Meshes are never simplified, since that would change their shape and UVs.

## Alternatives
- **Replacing assets and keeping backups of files:** restoring them would delete assets too, and that empties the undo history.
- **A ball-shaped linear limit as a rope:** needs a second anchor, see above, and users report that linear limits are unreliable.
- **Chaos Cloth and Chaos Flesh:** no way was found to make their assets from Python. Left for a trial in the engine.

## Consequences
- Only the last import can be undone. Each import deletes the twins of unchanged assets, and with them what could be undone before.
- Blueprints that use an imported mesh show the old version until the clean-up.
- Assets that were edited in Unreal go on using old versions of others until then. The import says so.
- At 20, 10 and 5 pictures per second there is room for about 139,000, 279,000 and 559,000 vertices. Corners count one by one where faces are flat. Whether Unreal copes with that much has not been tried.
- Exports run on another thread with a copy of the scene, one after the other. They can be cancelled while they record.
- Bars weigh a tenth of the actor each. They add a little inertia.

## Evidence
`integrations/unreal/tests` against a stand-in, whose undo history is emptied as Unreal's is. **Nothing of it has run inside Unreal.** `check.py` measures it there: angles of a hinge, lengths of a rope and a spring, undo and the recording.
