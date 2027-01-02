# Aether Connector for Unity

Brings things from Aether into Unity as prefabs, and keeps a scene in Unity and a scene in the
Aether editor in step, in both directions. Scripts and everything else that only Unity knows stay in
Unity.

The parts that do not need Unity are tested with every change to Aether. **The parts inside Unity's
editor are only type-checked so far: nobody has run them in Unity yet.** Try it on a copy of your
project first. [Checks for inside Unity](#to-be-checked-inside-unity) are ready to be started.

## Install

Unity 6.3 LTS and 6.7 LTS are the versions it is made for.

1. Get `com.colddsam.aether-<version>.tgz` from the
   [releases](https://github.com/colddsam/Aether/releases), with the same version as your editor.
2. In Unity, open **Window > Package Manager**, then **Install package from tarball…** in the `+`
   menu, and choose the file.

Or choose **Install package from disk…** and the `package.json` in
`integrations/unity/com.colddsam.aether` of the repository.

## Import a file

In Aether, choose **File > Export scene as > Aether package**, or run
`aether convert scene.aether scene.aetherlink`. Put the `.aetherlink` file anywhere under `Assets`.
It becomes a prefab with its meshes, materials, skeletons and clips inside, and is imported again
whenever the file changes.

Unity does not let you edit what is inside imported files. **Create editable prefab from Aether
package** in the menu of the file makes files of its own for everything, with an Animator Controller
that plays the clips.

## Keep a scene in step

1. In Aether, choose **File > Blender link…** and turn the link on. Programs other than Blender use
   it too. It is off until you do this, and only reachable from this computer.
2. In Unity, open **Window > Aether**.

| Button | What it does |
| --- | --- |
| **Send to Aether** | Everything that changed here goes to Aether, as one undo step there |
| **Import changes** | Changes of linked things come here, as one undo step |
| **Import what is selected**, **Import the whole scene** | Also brings things that are not linked yet |
| **Live link** | Does both by itself shortly after each change |
| **Save as Aether package…** | Writes a file that Aether opens with **File > Import 3D file…** |

Save the scene after the first exchange: it holds the IDs by which things are found again, on a
hidden object called "Aether link" that is left out of your game. New files go to
`Assets/Aether/<scene>`.

If both sides changed the same thing, nothing is overwritten. Both programs list it, and you choose
which version stays.

Linked `.mat` and `.anim` files change when they change in Aether, also if other scenes use them.
Materials and clips inside models get a successor in `Assets/Aether` instead.

## What goes across

| | Aether to Unity | Unity to Aether |
| --- | --- | --- |
| Objects, parents, names, visibility | Yes | Yes. Things that are inside prefabs keep their parent |
| Position, rotation, scale | Yes | Yes |
| Meshes | As triangles | Yes, as triangles. Aether works out the normals from sharp and smooth edges |
| UVs and colours of vertices | Up to four sets, and linear colours. Unity's own shaders use the first set and show no such colours, so the mesh has them for shaders of yours | Yes |
| Materials | For URP, HDRP or the built-in pipeline, whichever the project uses | Lit, HDRP Lit, Standard, and shaders with the same property names. Images have to be PNG or JPEG files |
| Transparency | Opaque, with holes (alpha clipping), or see-through | Yes. All ways to blend become the plain one |
| Skeletons, weights, blend shapes | Yes, up to eight bones for each point. Set **Skin Weights** to **Unlimited** in the Quality settings to see more than four | Yes, the eight strongest. Of shapes with several frames, the last one |
| Clips | For bones, blend shapes, and lights and cameras | Yes, also of ordinary objects below an Animator. No humanoid clips, and not the object with the Animator itself |
| Lights | Directional, point, spot, area | Yes |
| Cameras | Yes | Yes, without what the pipelines add |
| Physics: box, sphere, capsule and mesh colliders, bodies, surfaces | Yes. Hollow shapes become one convex hull | Yes, the first collider of each object, if it is in its middle |
| Joints | Fixed, hinge, and configurable joints for balls and ropes. Only on objects that move. A rod becomes a rope | The same kinds. Others stay in Unity |
| Characters | `CharacterController`. A script of yours has to move it | Yes |
| Soft bodies | `Cloth` for sheets, with the same points held. Choose what it meets in its component. **Soft bodies with a volume stay stiff**, since Unity has none | Yes, if its corners, one side or nothing is held |
| Sounds | `AudioClip` and `AudioSource`, also for sounds that Aether synthesizes. Not inside `.aetherlink` files: use the live link or an editable prefab | `.wav` and `.ogg` files |
| Listeners | Yes | Yes |
| Scripts of Aether | **They do not run in Unity.** Their text is on the object, in an `AetherScript` component | Changes of the text go back |
| Particles, terrain, your own components | No | No. The window lists what stays behind |

What Unity has no place for, such as how hard a character pushes, is remembered with the scene and goes
back to Aether unchanged. The window says what looks or works differently.

See-through objects are sorted as a whole in Aether, so two that pass through each other can look
different there than in Unity.

Both programs measure in metres with Y up. Aether looks along -Z and Unity along +Z, so Z changes its
sign and what is in front stays in front. A model that faces +Z in Aether, as glTF files do, faces
-Z in Unity.

Aether divides the light that surfaces reflect by π and Unity does not, which the connector evens
out. HDRP measures light in physical units, so check how bright lights are there.

## To be checked inside Unity

This list is open. A part of it can check itself. With Unity and its license on your computer:

```
python integrations/unity/check.py --unity "<path to Unity>"
```

It makes an empty project in a new folder, runs the tests in `Tests/Editor` of this package, and says
which passed. The folder keeps the log and `results.xml`. If you try it, please
[tell us](https://github.com/colddsam/Aether/issues) what happened, with your version of Unity.

- [ ] The package installs and compiles in 6.3 and 6.7 (`check.py`)
- [ ] An `.aetherlink` file becomes a prefab with the right shapes, colours and images, in URP, HDRP
      and the built-in pipeline
- [ ] A skinned character stands and moves as in Aether
- [ ] Eight bones for a point, colours and a second set of UVs arrive (`check.py`)
- [ ] Glass and leaves with holes look right in URP, HDRP and the built-in pipeline
- [ ] A hinge with limits opens to the same side as in Aether, and cloth hangs by the same points
- [ ] Sounds play, and get quieter at the same distances
- [ ] Create editable prefab: the prefab opens (`check.py`), and keeps its files after a restart
- [ ] Live link: changes arrive on both sides, once, and undo takes back one step (the last part: `check.py`)
- [ ] Lights are about as bright as in Aether
