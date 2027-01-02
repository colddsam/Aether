# DCC_SPEC.md — `aether_dcc` Architecture & Invariants

## 1. Topology Kernel (Arena-Based BMesh)
- NEVER use raw pointers or `Rc<RefCell<...>>` for mesh topology.
- Store `Vertex`, `Edge`, `Loop` (half-edge / radial-edge), and `Face` in `slotmap::SlotMap` generational arenas with strongly typed keys (`VertId`, `EdgeId`, `LoopId`, `FaceId`).
- Maintain topological invariants via atomic Euler operators (`make_vert`, `make_edge`, `kill_edge`, `split_edge`, `make_face`, `kill_face`).
- Include a `validate_topology(&self) -> Result<(), TopologyError>` invariant checker run in every unit test.
- Convert n-gons to renderable triangles via a dirty-flagged tessellator (ear-clipping for concave n-gons, fan for convex) feeding `aether_render` vertex/index buffers without per-frame heap allocations.

## 2. Non-Destructive History & Command Bus
- **Edit Mode:** Every modeling op (`Extrude`, `Bevel`, `LoopCut`, `Inset`, `Subdivide`, `TransformSelection`) is an `EngineCommand::Dcc(...)` variant dispatched through `aether_core::CommandBus`.
- **Sculpt Mode:** Do NOT push a command on every mouse-move event. Accumulate vertex position deltas during a stroke (`StrokeBegin` -> `StrokeSample` -> `StrokeEnd`) and commit a single compressed `DccSculptStroke` delta command on pointer release for O(changed_verts) Undo/Redo.

## 3. Sculpting & Spatial Acceleration
- Maintain a dynamic BVH over face/vertex chunks for ray-mesh brush picking and radius queries.
- Support X/Y/Z mirror symmetry, smoothstep/cubic brush falloff, and live partial GPU buffer updates (only upload dirty vertex ranges).

## 4. PBR Shader Node Graph -> WGSL Compiler
- Represent the material graph as a typed DAG (`NodeId`, `SocketId`, `ValueType::{Float, Vec2, Vec3, Vec4}`).
- Enforce cycle detection on edge insertion.
- Compile via topological sort into a deterministic WGSL fragment entry point injected into `aether_render`'s PBR material pipeline template, hot-reloading the `wgpu::RenderPipeline` on graph change with graceful fallback to a magenta error shader if validation fails.

## 5. Rigging (`aether_dcc::rigging`)
- Bones are edited with `RigEdit` lists. Parents always come before children; every edit reports the new number of each old bone, so that `aether_core` can update everything that uses it in one undoable step.
- Editing bones never changes the shape of a mesh at rest (binds are corrected) nor the movement of clips relative to the resting pose (keys are corrected).
- Automatic weights use heat diffusion over the surface (Baran and Popović 2007). Weights of a vertex always add up to one, over at most eight bones; automatic weights use up to four. `WeightJob` solves all bones together in short steps, so that no frame waits: on a thread, or a few milliseconds per frame in browsers. The studio starts over if the mesh or the rig changes meanwhile.
- Weights are painted by re-running the whole stroke within one gesture; `DccOp::SetWeights` is the exact inverse of itself.
- Clips are edited with `ClipEdit` lists (`edit_clips`): add, copy, remove and rename clips; set, move and remove keys of bones (`bones`) and of shapes (`shapes`, weights from -10 to 10). Moving and removing without either list means all keys at that moment. Whatever plays a clip follows it to its new number. A pose in the studio is a preview until it is keyed. See ADR 0010.

## 6. Exchange (`aether_interchange`)
- `aether_dcc::glb` stays the only reader and writer of `.glb`. All other formats live in `aether_interchange`, which exported games never contain.
- `.glb` files carry sun, point and spot lights (`KHR_lights_punctual`, 683 lumens per watt as in Blender) and both kinds of cameras. glTF has no area lights, so they are written as spot lights of 180 degrees, with a note, and our own readers find the rest in `extras`. Lights and cameras that clips move hang on the bone that moves them.
- Keys of lights and cameras are read and written with `KHR_animation_pointer`. Pointers that mean something else are left out and counted in a note. Blender up to at least 5.3 writes the keyed strength of point and spot lights 4π times too high; files that say they come from it are corrected if the light itself shows that.
- FBX and OpenUSD carry the kinds of lights and cameras, but no keys of their settings. The export says so.
- Faces with many corners stay faces in FBX, OBJ, PLY and OpenUSD. Sharp edges are found from normals. Weights are cut to the strongest eight bones per point.
- Each corner of a face has up to four UVs and a linear colour (`Corner`). All operations mix them together, and glTF, FBX, OpenUSD and packages carry them. Materials choose between the first two sets for each image. Colours that a material does not use are written to `.glb` under a name that other programs ignore, because they would tint everything otherwise. See ADR 0021.
- Materials are opaque, have holes (`mask` with a cutoff) or are see-through (`blend`). See-through surfaces are sorted for each pixel, and get light, fog and shadows like others. See ADR 0025.
- Materials are translated between node graphs, OpenPBR in MaterialX, `UsdPreviewSurface`, and the values of FBX and MTL. Procedural nodes that a format has no word for become flat values.
- Values that equal the templates of an FBX file are missing in its objects, so the reader looks there too. The writer adds a bind pose and `TransformAssociateModel`, without which Blender gets the size and rest of skeletons wrong.
- Meshes called `UCX_`, `UBX_`, `USP_` or `UCP_` and then the name of another mesh, and `<name>_LOD1` and higher, are left out of glTF and FBX imports with a note, if the mesh that they belong to is there.
- CAD faces (planes, cylinders, cones, balls, rings, splines, extrusions, revolutions) are cut into triangles with at most 11.25 degrees between two of them. Edges are sampled once for both faces, so solids stay closed. STEP and IGES are written with flat faces.
- One face can have at most 20,000 corners. A CAD file may have about 140,000 outline points in one face, or many smaller faces.

## 7. Round trips with Blender (`aether_interchange::link`)
- Polygons, UVs, seams, sharp edges, smoothness, materials per face, weights and shapes survive Blender -> Aether -> Blender.
- An object with several materials becomes one entity for each. Edited parts go back as one mesh.
- Blender's meshes arrive as they look, with modifiers. A shape that was edited here goes back into the mesh, or beside the object if it has modifiers.
- Fields are merged one by one: name, parent, transform, visibility, light, camera, mesh, material values, bones and each clip. Conflicts change nothing until somebody decides.
- Lights and cameras look along -Z of their own axes in both programs, so the add-on turns everything but them. Watts per steradian here are watts divided by 4π there (π for areas). Depth of field, and sensors stay in Blender, since Aether has no word for them. Whether a light casts shadows, and the radius of point and spot lights, go across.
- An object of Blender is one thing only. The light of a mesh or an empty is a child there, "Lamp of <name>", which carries the ID of its owner (`aether_lamp_of`) and is never shared as an object. Moved away from its owner, it becomes one.
- Moving lights and cameras have a skeleton with one bone in the package. It rests where the movement begins, and the settings are those of that moment too, whichever frame Blender shows. Plain keys are read from their curves; constraints, drivers, strips and moving parents are sampled at each frame, once for each change. Clips from here become actions, except for lights that more than their own keys move while Blender leads.
- What moves an object besides its keys is listed with it (`driven`). Taking over (`LeadMovement`) mutes constraints, drivers and strips in Blender and writes the movement as a new action. Under a moving parent it gets a key for each frame that makes up for the parent. What was muted, the old action and the old numbers are noted on the object, and giving back restores them exactly. Things from libraries, and other objects than lights and cameras that also have keys, cannot be taken over.
- `AnimateLamp` gives a light or camera a holder, a rig with one bone and an empty clip. `ClipEdit::SetKeys` and its relatives take `settings` besides bones and shapes.
- Bones that were changed here are only reported in Blender, because rebuilding an armature would lose its constraints and drivers.
- A texture that is replaced by a new version is removed if no material uses it any more.

## 8. Unity and Unreal
- Unity gets packages in format 6, with `Body` and its collider, and joints, soft bodies, characters, sounds and scripts. See ADR 0024. Z changes its sign: Aether looks along -Z and Unity along +Z, so lights, cameras and forward directions need no turn. Faces run the other way around. Models that face +Z here face -Z there.
- Unity has triangles only. A mesh that did not change over there is never sent back, so polygons here stay. One that did change comes back as triangles; sharp edges are found from its normals.
- The strength of lights is divided by π for Unity, because surfaces there do not do it. HDRP uses physical units, and lights have to be checked.
- Roughness and metal go into the mask of the pipeline (metal in red, smoothness in alpha, for HDRP shade in green), and back.
- Transforms that bones or clips move are the bones of a rig here. Things on them are attached to bones. Names are made unique.
- What one side has no word for stays as a note beside the ID (`AetherLinked`): the radius of lights, the exact collider, the scale of gravity, how hard a character pushes, and soft bodies with a volume.
- Cloth in Unity has a stiffness from 0 to 1 instead of our compliance c: 1 / (1 + 100 c), and back. Values that nobody changed there come back exactly.
- Unreal exchanges `.glb` files, which its own importer and exporter convert to centimetres and Z up. Actors stay and get what changed (ADR 0023). Hinges turn around Unreal's X. Their limits there are the same to both sides, so uneven ones get half of their range and an offset to its middle; angles grow the other way round. Ropes are two unseen bars with balls between, rods one, and springs one with a drive of 1 / compliance. New versions of assets lie beside the old ones, so that undo works. See ADR 0026.
- Soft bodies go to Unreal as a clip: 80 shapes, one for each twentieth of a second, and a bone so that Unreal makes a mesh that can move. The list of actors that Unreal sends (format 2, 1 is still read) has joints, and says whether the whole level was loaded.
- Datasmith goes through Unreal's own importer, for things that do not move only: it has no skeletons. The guide of the plugin says when to use which way. Aether does not read or write it.
