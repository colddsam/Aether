"""A module that only plays Unreal, as far as the plugin needs it: a level with actors and
components, assets that lie in files, and an importer. It follows Unreal's documents, not Unreal."""

import contextlib
import copy
import json
import os
import struct
import types


def glb(size=20, scene=None):
    """A file that the importer below turns into the actors and assets of `scene`."""
    body = json.dumps(scene).encode() if scene is not None else bytes(size - 12)
    return b"glTF" + struct.pack("<II", 2, 12 + len(body)) + body


class Thing:
    """Something with settings, as all objects in Unreal are."""

    def __init__(self, **values):
        self.values = values

    def get_editor_property(self, name):
        if name not in self.values:
            raise Exception(f"no property {name}")
        return self.values[name]

    def set_editor_property(self, name, value):
        if name not in self.values and not isinstance(self, Settings):
            raise Exception(f"no property {name}")
        self.values[name] = value

    def modify(self):
        pass

    def get_class(self):
        return Class(type(self))


class Class:
    def __init__(self, of):
        self.of = of

    def get_name(self):
        return self.of.__name__

    def __eq__(self, other):
        return self.of is other.of


class Settings(Thing):
    def export_text(self):
        return repr(sorted(self.values.items()))


class Guid:
    def __init__(self, text):
        self.text = text

    def to_string(self):
        return self.text


class Vector:
    def __init__(self, x=0.0, y=0.0, z=0.0, w=1.0):
        self.x, self.y, self.z, self.w = x, y, z, w

    def export_text(self):
        return f"{self.x:.6f} {self.y:.6f} {self.z:.6f}"


class Transform:
    def __init__(self, place=(0.0, 0.0, 0.0)):
        self.translation, self.rotation = Vector(*place), Vector()
        self.scale3d = Vector(1.0, 1.0, 1.0)


class ActorComponent(Thing):
    usual = {}

    def __init__(self, name="Root", **values):
        super().__init__(**{**copy.deepcopy(self.usual), **values})
        self.name = name

    def get_name(self):
        return self.name


class SceneComponent(ActorComponent):
    usual = {"mobility": "STATIC"}

    def __init__(self, name="Root", **values):
        super().__init__(name, **values)
        self.transform = Transform()

    def get_relative_transform(self):
        return copy.deepcopy(self.transform)

    def set_relative_transform(self, transform, sweep, teleport):
        self.transform = copy.deepcopy(transform)

    def set_relative_location(self, place, sweep, teleport):
        self.transform.translation = copy.deepcopy(place)

    def set_relative_rotation(self, turn, sweep, teleport):
        self.transform.rotation = Vector(turn.x, turn.y, turn.z, 0.0)

    def set_mobility(self, mobility):
        self.values["mobility"] = mobility


class MeshComponent(SceneComponent):
    def __init__(self, name="Root", **values):
        super().__init__(name, **values)
        self.values.setdefault("body_instance", Settings(
            simulate_physics=False, override_mass=False, mass_in_kg_override=1.0))
        self.materials = []

    def get_materials(self):
        return list(self.materials)

    def set_material(self, number, material):
        self.materials[number] = material

    def set_simulate_physics(self, is_on):
        assert not is_on or self.values["mobility"] == "MOVABLE"
        self.values["body_instance"].values["simulate_physics"] = is_on

    def set_mass_override_in_kg(self, bone, mass, is_on):
        self.values["body_instance"].values.update(override_mass=is_on, mass_in_kg_override=mass)


class StaticMeshComponent(MeshComponent):
    usual = {"mobility": "STATIC", "static_mesh": None}


class SkeletalMeshComponent(MeshComponent):
    usual = {"mobility": "MOVABLE", "skeletal_mesh_asset": None}


class LightComponent(SceneComponent):
    usual = {"mobility": "STATIC", "intensity": 10.0, "attenuation_radius": 1000.0}


class CameraComponent(SceneComponent):
    usual = {"mobility": "MOVABLE", "field_of_view": 90.0}


class CapsuleComponent(SceneComponent):
    usual = {"mobility": "MOVABLE", "capsule_radius": 34.0, "capsule_half_height": 88.0}

    def set_capsule_size(self, radius, half_height):
        self.values.update(capsule_radius=radius, capsule_half_height=half_height)


class CharacterMovementComponent(ActorComponent):
    usual = {"max_step_height": 45.0, "gravity_scale": 1.0, "walkable_floor_angle": 44.0}

    def set_walkable_floor_angle(self, angle):
        self.values["walkable_floor_angle"] = angle


class AudioComponent(SceneComponent):
    usual = {"mobility": "MOVABLE", "sound": None, "volume_multiplier": 1.0, "pitch_multiplier": 1.0,
             "auto_activate": True, "allow_spatialization": True, "override_attenuation": False,
             "attenuation_overrides": Settings()}


class PhysicsConstraintComponent(SceneComponent):
    usual = {"mobility": "MOVABLE", "constraint_instance": Settings(), "constraint_actor1": None,
             "constraint_actor2": None}


for axis in ("linear_x", "linear_y", "linear_z", "angular_swing1", "angular_swing2", "angular_twist"):
    def set_limit(self, motion, limit, _axis=axis):
        self.values["constraint_instance"].values[_axis] = (motion, limit)
    setattr(PhysicsConstraintComponent, f"set_{axis}_limit", set_limit)


class Actor(Thing):
    root = SceneComponent

    def __init__(self, name, label, guid, **body):
        values = {"body_instance": Settings(**body)} if body else {}
        root = self.root(**values)
        super().__init__(tags=[], actor_guid=Guid(guid), root_component=root, hidden=False)
        self.name, self.label, self.parent, self.level = name, label, None, None
        self.components = [root]

    @property
    def root_component(self):
        return self.values["root_component"]

    def get_name(self):
        return self.name

    def get_path_name(self):
        return "/Game/Level." + self.name

    def get_actor_label(self):
        return self.label

    def set_actor_label(self, label):
        self.label = label

    def get_actor_location(self):
        return self.root_component.transform.translation

    def get_component_by_class(self, kind):
        return next((c for c in self.components if isinstance(c, kind)), None)

    def get_components_by_class(self, kind):
        return [c for c in self.components if isinstance(c, kind)]

    def get_attach_parent_actor(self):
        return self.parent

    def get_attach_parent_socket_name(self):
        return "None"

    def get_attached_actors(self):
        return [a for a in self.level.actors if a.parent is self]

    def attach_to_actor(self, parent, socket, *rules):
        is_still = self.root_component.values["mobility"] == "STATIC"
        assert not is_still or parent.root_component.values["mobility"] == "STATIC"
        assert self is not parent and parent in self.level.actors
        self.parent = parent

    def detach_from_actor(self, *rules):
        self.parent = None


class StaticMeshActor(Actor):
    root = StaticMeshComponent


class SkeletalMeshActor(Actor):
    root = SkeletalMeshComponent


class PointLight(Actor):
    root = LightComponent


class CameraActor(Actor):
    root = CameraComponent


class PhysicsConstraintActor(Actor):
    root = PhysicsConstraintComponent


class AmbientSound(Actor):
    root = AudioComponent


class Character(Actor):
    root = CapsuleComponent

    def __init__(self, *args):
        super().__init__(*args)
        self.components.append(CharacterMovementComponent("Movement"))


class Asset(Thing):
    def __init__(self, path, content, uses=()):
        super().__init__(looping=False)
        self.path, self.content, self.uses = path, content, list(uses)

    def get_path_name(self):
        return f"{self.path}.{self.path.rsplit('/', 1)[-1]}"


KINDS = {name: type(name, (Asset,), {}) for name in
         ("StaticMesh", "SkeletalMesh", "Material", "Texture2D", "SoundWave", "ObjectRedirector",
          "InterchangeSceneImportAsset")}
ACTORS = [StaticMeshActor, SkeletalMeshActor, PointLight, CameraActor, Actor]


class Level:
    """The open level together with the assets of the project."""

    def __init__(self, content):
        self.actors, self.selected, self.imports, self.count = [], [], [], 0
        self.assets, self.dirty, self.content, self.name = {}, set(), content, "Harbor"
        self.works, self.fails_at, self.questions, self.answer = True, None, [], "NO"

    # Actors

    def get_all_level_actors(self):
        return list(self.actors)

    def get_selected_level_actors(self):
        return list(self.selected)

    def set_selected_level_actors(self, actors):
        self.selected = list(actors)

    def destroy_actor(self, actor):
        for child in actor.get_attached_actors():
            child.parent = None
        self.actors.remove(actor)

    def spawn(self, kind, label):
        self.count += 1
        actor = kind(f"New_{self.count}", label, str(self.count))
        actor.level = self
        self.actors.append(actor)
        return actor

    def spawn_actor_from_class(self, kind, place):
        return self.spawn(kind, kind.__name__)

    def called(self, label):
        found = [a for a in self.actors if a.label == label]
        assert len(found) == 1, f"{label}: {len(found)}"
        return found[0]

    def get_editor_world(self):
        return types.SimpleNamespace(get_name=lambda: self.name,
                                     get_path_name=lambda: f"/Game/{self.name}.{self.name}")

    # Assets

    def file(self, path):
        return os.path.join(self.content, *path.split("/")[2:]) + ".uasset"

    def add(self, kind, path, content, uses=()):
        self.assets[path] = KINDS[kind](path, content, uses)
        self.dirty.add(path)
        return self.assets[path]

    def edit(self, path, content, is_saved=True):
        """What a user does."""
        self.assets[path].content = content
        self.dirty.add(path)
        if is_saved:
            self.save_asset(path, False)

    def save_asset(self, path, only_if_dirty):
        os.makedirs(os.path.dirname(self.file(path)), exist_ok=True)
        with open(self.file(path), "w", encoding="utf-8") as file:
            file.write(self.assets[path].content)
        self.dirty.discard(path)
        return True

    def does_asset_exist(self, path):
        return path in self.assets

    def load_asset(self, path):
        return self.assets.get(path)

    def list_assets(self, folder, recursive, include_folder):
        return [a.get_path_name() for p, a in self.assets.items() if p.startswith(folder + "/")]

    def does_directory_exist(self, folder):
        return bool(self.list_assets(folder, True, False))

    def delete_directory(self, folder):
        for path in [p for p in self.assets if p.startswith(folder + "/")]:
            used = [u for a in self.users() for u in a if u is self.assets[path]]
            assert not used, f"{path} is still used"
            del self.assets[path]
        return True

    def users(self):
        for actor in self.actors:
            for c in actor.components:
                yield [*getattr(c, "materials", []), *(v for v in c.values.values() if isinstance(v, Asset))]
        for asset in self.assets.values():
            yield asset.uses

    def rename_asset(self, old, new):
        taken = self.assets.get(new)
        if self.fails_at == new or taken is not None and not isinstance(taken, KINDS["ObjectRedirector"]):
            return False
        asset = self.assets.pop(old)
        asset.path = new
        self.assets[new] = asset
        self.dirty.add(new)
        return True

    def consolidate_assets(self, new, olds):
        for old in olds:
            if type(old) is not type(new):
                return False
            for actor in self.actors:
                for c in actor.components:
                    if hasattr(c, "materials"):
                        c.materials = [new if m is old else m for m in c.materials]
                    c.values.update({k: new for k, v in c.values.items() if v is old})
            for asset in self.assets.values():
                if old in asset.uses:
                    asset.uses = [new if u is old else u for u in asset.uses]
                    self.dirty.add(asset.path)
            self.assets[old.path] = KINDS["ObjectRedirector"](old.path, "")
        return True

    # Import

    def import_scene(self, folder, source, settings):
        """A scene is a list of things: label, parent, place, mesh, material, light, camera. Meshes
        and materials are [name, content]."""
        self.imports.append((folder, os.path.basename(source), dict(settings.values)))
        with open(source, "rb") as file:
            scene = json.loads(file.read()[12:] or b"[]")
        made = {}
        self.add("InterchangeSceneImportAsset", folder + "/Scene", "")
        for one in scene:
            kind = {"mesh": StaticMeshActor, "skin": SkeletalMeshActor, "light": PointLight,
                    "camera": CameraActor}
            kind = next((k for name, k in kind.items() if name in one), Actor)
            actor = made[one["label"]] = self.spawn(kind, one["label"])
            actor.parent = made.get(one.get("parent"))
            root = actor.root_component
            root.transform = Transform(one.get("place", (0, 0, 0)))
            if "light" in one:
                root.values["intensity"] = one["light"] * 12.566
            if "camera" in one:
                root.values["field_of_view"] = one["camera"]
            shape = one.get("mesh") or one.get("skin")
            if shape:
                name, content = one["material"]
                material = self.assets.get(f"{folder}/{name}") or self.add("Material", f"{folder}/{name}", content)
                what, setting = (("StaticMesh", "static_mesh") if "mesh" in one
                                 else ("SkeletalMesh", "skeletal_mesh_asset"))
                root.values[setting] = self.add(what, f"{folder}/{shape[0]}", shape[1], [material])
                root.materials = [material]
        return self.works

    def import_asset_tasks(self, tasks):
        for task in tasks:
            v = task.values
            with open(v["filename"], "rb") as file:
                self.add("SoundWave", f"{v['destination_path']}/{v['destination_name']}", str(len(file.read())))


class Names:
    """Enums: every name stands for itself."""

    def __getattr__(self, name):
        return name


def module(level, saved, said, ticks, menu):
    """Everything of `unreal` that the plugin calls."""
    u = types.ModuleType("unreal")
    for kind in [*ACTORS, PhysicsConstraintActor, AmbientSound, Character, ActorComponent, SceneComponent,
                 StaticMeshComponent, SkeletalMeshComponent, LightComponent, CameraComponent, Transform,
                 CapsuleComponent, CharacterMovementComponent, AudioComponent, PhysicsConstraintComponent,
                 Vector]:
        setattr(u, kind.__name__, kind)
    u.log = lambda text: said.append(("good", text))
    u.log_warning = lambda text: said.append(("bad", text))
    u.Paths = types.SimpleNamespace(
        project_saved_dir=lambda: saved, project_content_dir=lambda: level.content,
        convert_relative_path_to_full=lambda p: p)
    u.EditorActorSubsystem = u.UnrealEditorSubsystem = object
    u.get_editor_subsystem = lambda _: level
    u.EditorAssetLibrary = level
    u.EditorLoadingAndSavingUtils = types.SimpleNamespace(get_dirty_content_packages=lambda: [
        types.SimpleNamespace(get_path_name=lambda p=p: p) for p in level.dirty])
    u.ImportAssetParameters = u.GLTFExportOptions = u.AssetImportTask = Settings
    u.SoundAttenuationSettings = Settings
    u.AssetToolsHelpers = types.SimpleNamespace(get_asset_tools=lambda: level)
    u.InterchangeManager = types.SimpleNamespace(
        create_source_data=lambda path: path, get_interchange_manager_scripted=lambda: level)
    u.ScopedEditorTransaction = lambda _: contextlib.nullcontext()
    u.MathLibrary = types.SimpleNamespace(make_rot_from_x=lambda v: v)
    u.ComponentMobility = u.AttachmentRule = u.DetachmentRule = u.AppMsgType = u.AppReturnType = Names()
    u.LinearConstraintMotion = u.AngularConstraintMotion = Names()
    u.EditorDialog = types.SimpleNamespace(
        show_message=lambda title, text, kind, usual: level.questions.append(text) or level.answer)
    u.Name = str
    u.register_slate_post_tick_callback = lambda f: ticks.append(f) or f
    u.unregister_slate_post_tick_callback = ticks.remove
    sub = types.SimpleNamespace(add_menu_entry=lambda _, entry: menu.append(entry))
    main = types.SimpleNamespace(add_sub_menu=lambda *_: sub)
    tools = types.SimpleNamespace(find_menu=lambda _: main, refresh_all_widgets=lambda: None)
    u.ToolMenus = types.SimpleNamespace(get=lambda: tools)
    u.MultiBlockType = types.SimpleNamespace(MENU_ENTRY=1)
    u.ToolMenuStringCommandType = types.SimpleNamespace(PYTHON=1)

    class Entry:
        def __init__(self, name, type):
            self.name = name

        def set_label(self, text):
            self.label = text

        def set_tool_tip(self, text):
            self.tip = text

        def set_string_command(self, kind, custom, code):
            self.code = code

    u.ToolMenuEntry = Entry
    return u
