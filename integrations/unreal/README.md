# Aether Connector for Unreal Engine

Exchanges levels between Unreal and the Aether engine as glTF files, through a folder of your
project. It is made of Python scripts that use Unreal's own importers and exporters, so there is
nothing to compile.

**Nobody has run it inside Unreal yet.** Its own steps are tested with every change to Aether,
against a stand-in for Unreal. Try it on a copy of your project first.
[Checks for inside Unreal](#to-be-checked-inside-unreal) are ready to be started.

## Install

Unreal 5.8 and 5.9 are the versions it is made for.

1. Get `aether-unreal-connector-<version>.zip` from the
   [releases](https://github.com/colddsam/Aether/releases), with the same version as your editor.
2. Unpack it into the folder `Plugins` of your project, next to the `.uproject` file. Make the
   folder if there is none.
3. Open the project. If Unreal asks, let it turn on the plugins for Python and the glTF exporter.

There is an **Aether** menu in the main menu bar now.

## From Aether to Unreal

1. In Aether, choose **File > Export scene as > For the Unreal connector**. Save the file in
   `Saved/Aether/from-aether` of your Unreal project. **Aether > Open the exchange folder** shows
   it. This writes `<name>.glb` and its notes, `<name>.aether.json`. Keep both together.
   `aether convert --unreal --force scene.aether <folder>/<name>.glb` does the same.
2. In Unreal, choose **Aether > Import from Aether**, or turn on **Import by itself**.

Assets go to `/Game/Aether/<file>`.

### New versions

Export the scene under the same name again, and import it. Only what changed in Aether changes in
Unreal. Actors stay the same actors, with the components, tags and materials that you gave them, and
with everything that refers to them.

| | Result |
| --- | --- |
| Changed in Aether only | Taken over |
| Changed in Unreal only | Stays |
| Changed on both sides | **Unreal's version stays**, and the output log names the conflict |
| Deleted in Aether | Deleted, unless you changed the actor: then it is a conflict |
| Deleted in Unreal | Stays deleted. If Aether changes it later, it is a conflict |

Name, parent, place, visibility, mesh, materials, physics and each setting of a light or camera are
compared one by one.

- **Show conflicts** lists them and selects their actors.
- **Keep Unreal's version** and **Take Aether's version** settle those of the selected actors, or all
  of them if nothing is selected.
- **Replace everything with Aether's version** gives up all edits. It asks first.

What to know:

- An asset counts as changed in Unreal once its file changed, also if you only saved it again.
- Assets that Aether no longer has are never deleted.
- **Undo** takes back the last import as a whole: actors, and which assets they show. The next import
  knows about it. Imports before the last one cannot be undone, since Unreal forgets them.
- For that, a changed asset gets a new path, such as `/Game/Aether/level/v3/Barrel`, and the old one stays.
  Actors in the open level change over by themselves. Your Blueprints and materials that use the old
  one do so with **Aether > Clean up old versions**, which also deletes the old ones. It asks first. It
  and everything before it cannot be undone.
- **Levels that are not fully loaded** are fine. Actors of World Partition or of sublevels that are not
  loaded never count as deleted. If Aether changed one, the plugin asks Unreal to load it. If that does not
  work, the log says so, and the change waits: load it and choose **Import from Aether** again.
- What both sides agreed on is stored in `Content/Aether/.state`. Put it under version control together
  with the rest.
- Files without notes, such as plain glTF exports, work too. Then things are found by their names.
- Actors of the first version of this plugin are found by their names. Where they differ, you are asked.

Unreal can also import the FBX and OpenUSD files that Aether exports, with its usual **Import**.

## From Unreal to Aether

1. Choose **Aether > Send the level to Aether**, or **Send the selection to Aether**. This writes
   `Saved/Aether/to-aether/<level>.glb`, and next to it a list of the actors.
2. In Aether, choose **File > Import and keep linked…** and open that file.

When you send the level again, the window of the link in Aether shows that the file changed, and
**Reimport** takes over what is new. It compares both sides: physics, scripts and edits that you made
in Aether stay, and where both changed the same thing you choose. Actors are found again by their
ID, also under a new name.

If a part of the level is not loaded, the log says what is missing, and Aether deletes nothing because of it.

Keep both files together. Without the list, actors are found by their names, and physics is left out.

## Datasmith

Put `.udatasmith` files with their folders into `Saved/Aether/from-aether` and choose **Aether >
Import Datasmith files**. Unreal's own importer reads them, so the plugin **Datasmith Importer** has
to be on. Then send the level to Aether.

Aether itself neither reads nor writes Datasmith files: Epic documents a C++ library for them, but
not the format. **Use Datasmith for things that do not move only.** The merge above is not for Datasmith:
Unreal's own reimport decides there.

| You have | Use |
| --- | --- |
| Buildings, machines or interiors from CAD and 3ds Max, for Unreal | Datasmith |
| The same, needed in Aether too | Datasmith into Unreal, then **Send the level to Aether** |
| Characters, skeletons, shapes or clips | The `.glb` of Aether, or FBX |
| Joints, physics, characters, sounds | The `.glb` of Aether with its notes |
| Cloth and jelly | The `.glb` of Aether, as a recording |
| Scenes that change often on both sides | The `.glb` of Aether: only it is merged |

## What goes across

| | Unreal to Aether | Aether to Unreal |
| --- | --- | --- |
| Static meshes, place, rotation, scale, hierarchy | Yes | Yes |
| Skeletal meshes, weights, animation sequences | What Unreal's glTF exporter writes, up to eight bones per point | Yes, up to eight bones per point |
| Materials | As values and images, which Unreal works out from its graphs | Base colour, metal, roughness, normal, emissive, occlusion, see-through and holes |
| UVs and colours of vertices | Up to four sets, and colours | The same |
| Lights and cameras | What Unreal's exporter writes | Yes |
| Names as in the list of actors | Yes | Yes |
| Physics | Whether an actor falls, and its mass | The same. What collides is up to the mesh in Unreal |
| Joints | Welds, hinges and balls between actors, if one of them falls, and the ropes, rods and springs that came from Aether. One for each actor | All, as physics constraints, also hinges that open further to one side. Ropes, rods and springs get bars that nobody sees. Only springs give way |
| Characters | No | A `Character` with the capsule and how it walks, beside the mesh |
| Sounds | No | Ambient sounds, also those that Aether synthesizes |
| Soft bodies | No | **As a recording** of 4 seconds that plays once. It reacts to nothing in Unreal. Large meshes get 10 or 5 pictures per second instead of 20, and those with more than about 559,000 vertices stay stiff. Aether tells you which |
| Scripts of Aether | No | **They do not run in Unreal.** Their text is kept with the import |
| Shapes for collisions (`UCX_…`) and for the distance (`…_LOD1`) | Left out, also from FBX files | No |
| Blueprints, landscapes, foliage, Niagara, Nanite | No | No |

Both sides say what stays behind. Joints, characters and sounds are actors of their own that hang on the
actor they belong to.

Unreal measures in centimetres with Z up, and glTF in metres with Y up. Unreal's importer and
exporter convert between them.

## To be checked inside Unreal

This list is open. A part of it can check itself. With Unreal on your computer:

```
python integrations/unreal/check.py --editor "<path to UnrealEditor-Cmd>"
```

It makes an empty project in a new folder, imports a scene, changes it, imports the next version, and
says which checks passed. The folder keeps the log and `results.json`. If you try it, please
[tell us](https://github.com/colddsam/Aether/issues) what happened, with your version of Unreal.

- [ ] The plugin loads in 5.8 and 5.9 (`check.py`), and the menu appears
- [ ] An exported scene arrives with the right size and direction (`check.py`), and looks right
- [ ] Glass, a second set of UVs and colours of vertices arrive (`check.py`)
- [ ] Joints, a character and a sound are made (`check.py`), and work when you play
- [ ] An uneven hinge stops at the right angles, a rope and a spring have the right length (`check.py`),
      and heavy things on them do not shake
- [ ] A soft body plays its recording (`check.py`) and looks right
- [ ] One with more than 20,000 vertices does so too, and how long Unreal takes to import it
- [ ] Joints that were made in Unreal arrive in Aether
- [ ] A skinned character arrives with its clips
- [ ] A new version keeps edits, added components and conflicts (`check.py`), also on an actor made of a
      Blueprint
- [ ] Undo takes back an import with its assets (`check.py`), and redo brings it again
- [ ] Clean up old versions moves Blueprints over and deletes the old assets
- [ ] With World Partition, an actor that is not loaded is neither deleted nor made twice, also one that
      you deleted without saving, and one in a sublevel that is not loaded
- [ ] Keep Unreal's, Take Aether's and Replace everything do what they say
- [ ] An asset that was changed in Unreal stays, and one that was not gets the new content
- [ ] The names in a sent `.glb` are those of the actors, as the list expects
- [ ] A sent level arrives in Aether with the right size and direction
- [ ] A Datasmith scene can be imported and sent on
