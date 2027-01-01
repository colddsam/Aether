# Aether Connector for Blender

Keeps a scene in Blender and a scene in the Aether editor in step, in both directions. Modifiers,
constraints and shader nodes stay in Blender; physics, scripts and sounds stay in Aether.

## Install

1. Get `aether-blender-connector-<version>.zip` from the
   [releases](https://github.com/colddsam/Aether/releases), with the same version as your editor.
2. In Blender, open **Edit > Preferences > Get Extensions**, then **Install from Disk…** in the menu
   at the top right, and choose the file.

To build the file yourself, run this in the folder of the repository:

```sh
blender --command extension build --source-dir integrations/blender/aether_connector
```

| Blender | State |
| --- | --- |
| 5.3 | Supported, tested on Windows |
| 5.2 LTS, 4.5 LTS | Supported, not tested yet |
| 4.2 to 4.4, 5.0, 5.1 | Can be installed, without support |

## Use

1. In Aether, choose **File > Blender link…** and turn on **Let Blender connect**, or start the
   editor with `--blender-link`. It is off until you do this.
2. In Blender, press `N` in the 3D view and open the **Aether** tab.

| Button | What it does |
| --- | --- |
| **Send to Aether** | Everything that changed here goes to Aether, as one undo step there |
| **Import from Aether** | Changes of linked things come here. Can also bring the selection in Aether, or its whole scene |
| **Live Link** | Does both by itself shortly after each change |

Save the `.blend` file after the first exchange: it holds the IDs by which things are found again.

### If both sides changed the same thing

Nothing is overwritten. Both programs list the object and what differs. Choose which version stays,
for one object or for all.

### Without a connection

**File > Export > Aether package** writes an `.aetherlink` file. Open it in Aether with **File >
Blender link… > Open a file from the add-on…**, also in browsers, or with `aether convert`. This way
goes from Blender to Aether only.

### Linked files

**File > Import and keep linked…** in Aether reads a `.blend` file, or any other 3D file, and
remembers where it is. The Blender link window then shows when it changed, and **Reimport** takes
over what is new. **By itself** does that without asking, for files in the folder of the saved scene.

Aether reads `.blend` files with your Blender, without a window and with the scripts in the file
turned off. Choose the program in the same window first. The add-on has to be installed in it, and
the file has to be saved after one exchange.

Other formats have no IDs. Their parts are found again by their names, so a renamed part counts as
a new one.

## What goes across

| | Blender to Aether | Aether to Blender |
| --- | --- | --- |
| Objects, parents, names, visibility | Yes | Yes |
| Position, rotation, scale, also negative and uneven | Yes | Yes |
| Collections, also nested | As groups. An object with a parent stays below it | Yes |
| Meshes: faces of any size, UVs, seams, sharp and smooth, materials per face | As they look, with modifiers | Yes. If the object has modifiers, the new shape comes as a second object beside it |
| Materials | Principled BSDF with images and values | Only what changed; other nodes stay |
| Armatures, weights (four bones per point), shape keys | Yes | New armatures. Changed bones of existing ones are only reported |
| Actions | Yes, for bones and shape keys | Yes. The action that is replaced is kept as a backup |
| Deleted things | Yes, unless Aether's game needs them | Yes. Deleted clips stay in Blender |
| Lights: sun, point, spot and area, with colour, strength, range, angle, blend, size, shadow and softness | Yes | Yes |
| Cameras: perspective and orthographic, near and far end | Yes. Panoramas get a normal perspective | Yes. Depth of field and sensor stay |
| Lights and cameras on a mesh or an empty in Aether | Yes | Yes, as a child called "Lamp of …" or "Camera of …" |
| Movement of lights and cameras, and keys of their settings | Yes, also by constraints, drivers and parents | Yes, as actions. If more than their own keys moves them, after taking over, see below |
| Movement of other objects | No | No |
| Physics, geometry that is not a mesh | No | No |

What cannot be taken over is named under **notes** in the panel.

Lights are as bright in both programs. A sun has the same number; a point light of 100 W has 100 / 4π,
about 8, in Aether. Without a custom distance in Blender, the range ends where the light is too weak to
see. Aether's cameras know the angle from bottom to top, so changing the shape of the picture in Blender
can change it. The radius of point and spot lights makes their shadows soft in both programs.

**Lights on other objects.** An object of Blender is one thing only. So a light that Aether puts on a mesh
or an empty comes as a child of it. Change it as you like, delete it, or copy it together with its owner. If
you move it away from its owner or give it keys, it becomes an object of its own in Aether as well.

**Moving lights and cameras.** Aether gets the movement as a clip with the name of the action. Where
something begins its movement counts as its place, so it does not matter which frame is shown. Constraints,
drivers and parents that move are followed frame by frame over the range of the scene, and arrive as
plain movement. Aether shows all lights at the start of their movement until a game plays or a clip is
previewed. In Aether, the light hangs below an entity called "… movement", which plays the clip.
A clip that is changed in Aether replaces the action, and the old action is kept as a backup.

**Taking over.** Aether cannot hold constraints, drivers, strips and moving parents, so it follows what they
do, and locks the place and the keys. If something is changed there anyway, nothing arrives here, and both
programs ask which version stays. To move such a thing from Aether, press **Take over** in its inspector, or
**Let Aether move it** in the panel here. The add-on then

- mutes the constraints, drivers and strips. The panel names them as long as they are muted;
- turns the movement into an action. Below a moving parent, that has a key for each frame;
- notes on the object what it muted, which action it had and where it was.

**Give back**, in either program, restores exactly that. Aether's action stays as "… (from Aether)", which
nothing uses. Taking over is one undo step in Blender and deletes nothing. It is not possible for things
from libraries, nor for objects other than lights and cameras that also have keys or strips of their own.
Those keep their keys in Blender.

## Troubleshooting

| Message | What to do |
| --- | --- |
| Aether is not there, or does not answer | Open the editor and turn on the link in **File > Blender link…** |
| This add-on does not fit this version of Aether | Install the add-on that was released with your editor |
| … follows its keys in Blender | It was moved or changed in Aether, but has keys here. Change the keys, or the clip in Aether |
| … moves it in Blender | It was moved or changed in Aether, but a constraint, driver or parent decides here. Use **Take over**, or keep Blender's version |
| Aether is busy | The scene plays, or something is being dragged. Live Link goes on by itself |
| Leave Edit Mode first | Changes from Aether only come in outside of Edit Mode |

## Safety

The add-on only talks to the editor on the same computer (`127.0.0.1`), with a random key that the
editor makes at each start and keeps in your user folder.

## License

The add-on in `aether_connector/` is under GPL-3.0-or-later, see its [LICENSE](aether_connector/LICENSE), as add-ons
for Blender have to be. It is a program of its own that talks to Aether over a local connection. The rest of
the repository keeps its own license.

## Tests

```sh
AETHER_BLENDER=/path/to/blender cargo test -p aether_agent --test blender_program
```

Without `AETHER_BLENDER`, these tests say that they were skipped, so CI does not run them. The test of
closed `.blend` files also needs `BLENDER_USER_RESOURCES`: a folder of settings in which the add-on is installed.
