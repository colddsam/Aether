# Aether Connector for Unreal Engine

Exchanges levels between Unreal and the Aether engine as glTF files, through a folder of your
project. It is made of Python scripts that use Unreal's own importers and exporters, so there is
nothing to compile.

**Nobody has run it inside Unreal yet.** Its own steps are tested with every change to Aether,
against a stand-in for Unreal. Try it on a copy of your project first.

## Install

Unreal 5.8 and 5.9 are the versions it is made for.

1. Get `aether-unreal-connector-<version>.zip` from the
   [releases](https://github.com/colddsam/Aether/releases), with the same version as your editor.
2. Unpack it into the folder `Plugins` of your project, next to the `.uproject` file. Make the
   folder if there is none.
3. Open the project. If Unreal asks, let it turn on the plugins for Python and the glTF exporter.

There is an **Aether** menu in the main menu bar now.

## From Aether to Unreal

1. In Aether, choose **File > Export scene as > glTF binary**. Save the file in
   `Saved/Aether/from-aether` of your Unreal project. **Aether > Open the exchange folder** shows
   it. `aether convert` and agents can write there too.
2. In Unreal, choose **Aether > Import from Aether**, or turn on **Import by itself**.

Assets go to `/Game/Aether/<file>`. **A new version of a file replaces the actors and assets of the
last one, also what you changed in them.** Put your own work into other actors or Blueprints that
refer to the assets. One undo step brings the old actors back.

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
not the format. Datasmith has no skeletons, so animated characters need glTF or FBX.

## What goes across

| | Unreal to Aether | Aether to Unreal |
| --- | --- | --- |
| Static meshes, place, rotation, scale, hierarchy | Yes | Yes |
| Skeletal meshes, weights (four bones per point), animation sequences | What Unreal's glTF exporter writes | Yes |
| Materials | As values and images, which Unreal works out from its graphs | Base colour, metal, roughness, normal, emissive, occlusion |
| Lights and cameras | What Unreal's exporter writes | Yes |
| Names as in the list of actors | Yes | Yes |
| Physics | Whether an actor falls, and its mass | No |
| Shapes for collisions (`UCX_…`) and for the distance (`…_LOD1`) | Left out, also from FBX files | No |
| Blueprints, landscapes, foliage, Niagara, Nanite, sounds | No | No |

Aether has one set of texture coordinates per mesh, no vertex colours and no transparent materials.

Unreal measures in centimetres with Z up, and glTF in metres with Y up. Unreal's importer and
exporter convert between them.

## To be checked inside Unreal

This list is open. If you try it, please
[tell us](https://github.com/colddsam/Aether/issues) what happened, with your version of Unreal.

- [ ] The plugin loads in 5.8 and 5.9, and the menu appears
- [ ] An exported scene arrives with the right size, direction and materials
- [ ] A skinned character arrives with its clips
- [ ] A second import replaces the first, and undo brings it back
- [ ] The names in a sent `.glb` are those of the actors, as the list expects
- [ ] A sent level arrives in Aether with the right size and direction
- [ ] A Datasmith scene can be imported and sent on
