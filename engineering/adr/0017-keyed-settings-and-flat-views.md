# 0017: Clips change settings through bones, and shaders do not assume an eye

- Status: accepted (2027-01-01). The owner approved the versions, the changed Rust types, leaving shadows out, and area lights as spot lights in `.glb`.

## Context
Scenes from Blender have spot and area lights, orthographic cameras, lights that move and lights whose strength has keys. Aether had sun and point lights, endless perspective views, and clips for bones and shapes only. Every shader that needs distance assumed `near / depth` and rays that meet in the eye.

## Decision
- **Kinds.** `LightKind` has `Spot` and `Area`. `Camera` has the optional fields `far` and `ortho_height`. Strength stays watts per steradian straight ahead.
- **Keyed settings are channels of bones.** `Property` has eleven more, such as `LightIntensity` and `CameraAngle`. They act on the lights and cameras that hang on the bone. Clips, blend trees, layers and fades work for them as for movement; the share that no clip has comes from the component.
- **Components are not written while playing.** What is shown is a derived component, `ShownLamp`, read with `shown_light`, `shown_camera` and `for_each_light`. Ending a preview or play leaves no trace, and nothing is allocated per frame.
- **Moving lights from Blender** hang on the single bone of a holder entity, as `.glb` import has always done. The `Link` remembers the holder (`LinkedItem::holder`), and packages leave it out.
- **Resting values are those of the first frame of the movement,** so the frame that Blender shows changes nothing.
- **Projection.** One vector in the frame data and a few helpers in `common.wgsl` turn depth into distance and give the direction of view, for both kinds of cameras.
- **Versions** (ADR 0012): scenes 10 and rig data 3, only where something of this is used; commands 6; Blender packages 3.

## Alternatives
- **Shape weights under special names:** no new format, but they show up as shapes and can collide with real names.
- **A second animation system for entities:** far more than was needed.
- **Linearly transformed cosines for area lights:** better reflections on rough metal, for two more textures in every lighting pass.
- **Sampling every light in Blender:** simple, but goes through the whole timeline at each change. Plain keys are read from their curves instead.

## Consequences
- Rust code that matches every `LightKind`, or builds `Camera` without `..Camera::default()`, has to be adapted. Code that shows lights has to ask for what is shown.
- Aether 0.5.0 refuses scenes that use any of this, with a message about the version.
- The editor shows keyed settings but cannot set such keys yet.
- After a clip from Aether arrives in Blender, the place at its first key can be new, so the add-on sends once more.
- Movement that Blender works out from constraints or drivers cannot be edited from Aether.

## Evidence
`crates/aether_render/tests/lamps.rs`, `crates/aether_animation/tests/{lamps,allocations}.rs`, `crates/aether_interchange/tests/{link,meshes}.rs`, `crates/aether_agent/tests/{blender_program,compatibility}.rs`. Results: [task](../tasks/2027-01-01-blender-spot-area-ortho-animation.md).
