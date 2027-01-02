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
- Undo brings back actors, but not assets. An import that was undone looks like edits of yours.
- Load the whole level first. With World Partition, actors that are not loaded count as deleted.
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

Keep both files together. Without the list, actors are found by their names, and physics is left out.

## Datasmith

Put `.udatasmith` files with their folders into `Saved/Aether/from-aether` and choose **Aether >
Import Datasmith files**. Unreal's own importer reads them, so the plugin **Datasmith Importer** has
to be on. Then send the level to Aether.

Aether itself neither reads nor writes Datasmith files: Epic documents a C++ library for them, but
not the format. **Use Datasmith for things that do not move only**, such as buildings and machines. It has
no skeletons, so characters need glTF or FBX. The merge above is not for Datasmith: Unreal's own
reimport decides there.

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
| Joints | No | Fixed joints, hinges and balls, as physics constraints. Hinges open equally far to both sides. Ropes, rods and springs stay in Aether |
| Characters | No | A `Character` with the capsule and how it walks, beside the mesh |
| Sounds | No | Ambient sounds, also those that Aether synthesizes |
| Soft bodies | No | **No, they stay stiff.** Aether keeps them |
| Scripts of Aether | No | **They do not run in Unreal.** Their text is kept with the import |
| Shapes for collisions (`UCX_…`) and for the distance (`…_LOD1`) | Left out, also from FBX files | No |
| Blueprints, landscapes, foliage, Niagara, Nanite | No | No |

Both sides say what stays behind. Joints, characters and sounds are actors of their own that hang on the
actor they belong to.

Aether sorts see-through objects as a whole, so two that pass through each other can look different there.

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
- [ ] A skinned character arrives with its clips
- [ ] A new version keeps edits, added components and conflicts (`check.py`), also on an actor made of a
      Blueprint, and undo brings back the actors
- [ ] Keep Unreal's, Take Aether's and Replace everything do what they say
- [ ] An asset that was changed in Unreal stays, and one that was not gets the new content
- [ ] The names in a sent `.glb` are those of the actors, as the list expects
- [ ] A sent level arrives in Aether with the right size and direction
- [ ] A Datasmith scene can be imported and sent on
