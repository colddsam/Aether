"""Everything that asks something of Unreal, but for `parts`. Nothing in here has run inside Unreal yet, so a name
that this version of Unreal does not have becomes a message instead of a failure without words."""

import functools
import os
from collections import Counter

import unreal

from . import files

# The mark of the first version of this plugin. It only says which file an actor came from.
TAG = "AetherFile:"
ID = "AetherId:"
REDIRECTOR = "ObjectRedirector"
LIGHT = ("intensity", "intensity_units", "light_color", "attenuation_radius", "inner_cone_angle",
         "outer_cone_angle", "source_width", "source_height")
STAY = {"PhysicsConstraintActor": "joints", "AmbientSound": "sounds", "Character": "characters"}
CAMERA = ("projection_mode", "field_of_view", "ortho_width", "aspect_ratio")


class Problem(Exception):
    """Something the user has to know, in words for them."""


def explained(function):
    @functools.wraps(function)
    def wrapped(*args):
        try:
            return function(*args)
        except (AttributeError, TypeError) as error:
            raise Problem(f"this version of Unreal does not work as expected ({error})") from error
        except RuntimeError as error:
            raise Problem(str(error)) from error
    return wrapped


def say(text, is_bad=False):
    (unreal.log_warning if is_bad else unreal.log)(text)


def saved_folder():
    return unreal.Paths.convert_relative_path_to_full(unreal.Paths.project_saved_dir())


def show_folder(path):
    unreal.SystemLibrary.launch_url("file:///" + path.replace("\\", "/"))


def add_menu(entries):
    menus = unreal.ToolMenus.get()
    main = menus.find_menu("LevelEditor.MainMenu")
    if main is None:
        # There are no menus when Unreal runs without windows.
        return
    menu = main.add_sub_menu("LevelEditor.MainMenu", "", "Aether", "Aether")
    for name, label, tip in entries:
        entry = unreal.ToolMenuEntry(name="Aether." + name, type=unreal.MultiBlockType.MENU_ENTRY)
        entry.set_label(label)
        entry.set_tool_tip(tip)
        code = f"import aether_connector; aether_connector.run({name!r})"
        entry.set_string_command(unreal.ToolMenuStringCommandType.PYTHON, "", code)
        menu.add_menu_entry("Aether", entry)
    menus.refresh_all_widgets()


def start_ticking(function):
    return unreal.register_slate_post_tick_callback(function)


def stop_ticking(handle):
    if handle is not None:
        unreal.unregister_slate_post_tick_callback(handle)


def _actors():
    return unreal.get_editor_subsystem(unreal.EditorActorSubsystem)


def _property(thing, name, usual=None):
    """A setting that not every version has."""
    try:
        return thing.get_editor_property(name)
    except Exception:  # Unreal raises a plain Exception for unknown names.
        return usual


# ---- from Aether ----


@explained
def import_glb(path, folder):
    """Imports a file into a folder for assets and the open level, and returns the new actors."""
    actors = _actors()
    known = {path_of(actor) for actor in actors.get_all_level_actors()}
    settings = unreal.ImportAssetParameters()
    settings.set_editor_property("is_automated", True)
    settings.set_editor_property("replace_existing", True)
    source = unreal.InterchangeManager.create_source_data(path)
    manager = unreal.InterchangeManager.get_interchange_manager_scripted()
    is_done = manager.import_scene(folder, source, settings)
    new = [a for a in actors.get_all_level_actors() if path_of(a) not in known]
    if not new or not is_done:
        # Half an import would look as if Aether had deleted the rest.
        remove(new)
        raise Problem("Unreal could not import it. Its message log says why" if not is_done
                      else "the file has nothing that Unreal shows in a level")
    return new


def transaction(name):
    return unreal.ScopedEditorTransaction(name)


def level():
    world = unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem).get_editor_world()
    return world.get_path_name()


def content_folder():
    return unreal.Paths.convert_relative_path_to_full(unreal.Paths.project_content_dir())


def ask(title, text):
    """Without windows the answer is no."""
    answer = unreal.EditorDialog.show_message(
        title, text, unreal.AppMsgType.YES_NO, unreal.AppReturnType.NO)
    return answer == unreal.AppReturnType.YES


# Actors, and how they are marked.


def path_of(thing):
    return thing.get_path_name()


def label_of(actor):
    return actor.get_actor_label()


def _tags(actor):
    return [str(tag) for tag in _property(actor, "tags", [])]


def add_tag(actor, tag):
    if tag not in _tags(actor):
        actor.modify()
        tags = list(_property(actor, "tags", []))
        actor.set_editor_property("tags", tags + [unreal.Name(tag)])


def with_tag(tag):
    return [a for a in _actors().get_all_level_actors() if tag in _tags(a)]


def is_linked(actor):
    return any(tag.startswith(ID) for tag in _tags(actor))


def link(actor, name, id):
    add_tag(actor, f"{ID}{name}|{id}")


def unlink(actor):
    actor.modify()
    left = [tag for tag in _property(actor, "tags", []) if not str(tag).startswith((ID, TAG))]
    actor.set_editor_property("tags", left)


def linked(name, stem, places):
    """The actors of a file by ID, and by label those that an older version of the plugin made.
    Copies have the same tags: the one that was there before counts."""
    found, old, start = {}, {}, f"{ID}{name}|"
    for actor in _actors().get_all_level_actors():
        tags = _tags(actor)
        ids = [tag[len(start):] for tag in tags if tag.startswith(start)]
        for id in ids:
            if id not in found or path_of(actor) == places.get(id):
                found[id] = actor
        if not ids and TAG + stem in tags:
            old.setdefault(label_of(actor), actor)
    return found, old


def selected(name):
    """The IDs of the selected actors, and the paths of all assets that they use."""
    ids, assets, start = set(), set(), f"{ID}{name}|"
    for actor in _actors().get_selected_level_actors():
        ids.update(tag[len(start):] for tag in _tags(actor) if tag.startswith(start))
        fields = read(actor, {}, lambda path: path)
        assets.update([fields.get("mesh"), *fields.get("materials", [])])
    return ids, assets


def has_selection():
    return bool(_actors().get_selected_level_actors())


def select(ids_by_name):
    chosen = [a for a in _actors().get_all_level_actors()
              if any(f"{ID}{name}|{id}" in _tags(a) for name, ids in ids_by_name.items() for id in ids)]
    _actors().set_selected_level_actors(chosen)


def remove(actors):
    for actor in actors:
        _actors().destroy_actor(actor)


@explained
def spawn(kind, parent):
    """A new actor that hangs on another, at the same place."""
    made = _actors().spawn_actor_from_class(kind, parent.get_actor_location())
    if made is None:
        raise Problem("Unreal could not make an actor")
    _attach(made, parent, "")
    made.root_component.set_relative_transform(unreal.Transform(), False, True)
    return made


# What an actor is like.


def get(thing, name):
    return _property(thing, name)


def simple(value):
    """Something that can be compared and stored."""
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    if hasattr(value, "export_text"):
        return value.export_text()
    return path_of(value) if hasattr(value, "get_path_name") else str(value)


def package_of(asset):
    """`/Game/Barrel` instead of `/Game/Barrel.Barrel`."""
    return None if asset is None else path_of(asset).split(".")[0]


def place_of(actor):
    t = actor.root_component.get_relative_transform()
    p, q, s = t.translation, t.rotation, t.scale3d
    turn = [q.w, q.x, q.y, q.z]
    # A rotation and its negative are the same. Hundredfold, so that small turns count.
    sign = next((1.0 if v > 0 else -1.0 for v in turn if abs(v) > 1e-4), 1.0)
    return [p.x, p.y, p.z, *(100.0 * sign * v for v in turn), s.x, s.y, s.z]


def _shown(actor):
    """The component with the mesh, and the name of the setting that says which."""
    for kind, name in ((unreal.SkeletalMeshComponent, "skeletal_mesh_asset"),
                       (unreal.StaticMeshComponent, "static_mesh")):
        component = actor.get_component_by_class(kind)
        if component is not None:
            return component, name
    return None, None


def _optics(actor):
    """Settings of lights and cameras, each by itself: {field: (component, name)}."""
    out = {}
    for kind, what, names in ((unreal.LightComponent, "light", LIGHT),
                              (unreal.CameraComponent, "camera", CAMERA)):
        component = actor.get_component_by_class(kind)
        for name in names if component is not None else ():
            if _property(component, name) is not None:
                out[f"{what} {name}"] = (component, name)
    return out


@explained
def read(actor, ids, asset_id):
    """All that is compared. `ids` are those of actors by path, and `asset_id` names assets."""
    parent = actor.get_attach_parent_actor()
    if parent is not None:
        known = ids.get(path_of(parent), "unreal:" + path_of(parent))
        parent = f"{known}|{actor.get_attach_parent_socket_name()}"
    out = {"kind": actor.get_class().get_name(), "label": label_of(actor), "parent": parent,
           "place": place_of(actor), "visible": not _property(actor, "hidden", False),
           "body": _body(actor)}
    component, name = _shown(actor)
    if component is not None:
        out["mesh"] = asset_id(package_of(_property(component, name)))
        out["materials"] = [asset_id(package_of(m)) for m in component.get_materials()]
    for field, (component, name) in _optics(actor).items():
        out[field] = simple(_property(component, name))
    # Somebody who added a component does not want to lose the actor.
    all_of_them = actor.get_components_by_class(unreal.ActorComponent)
    out["components"] = sorted(f"{c.get_class().get_name()} {c.get_name()}" for c in all_of_them)
    return out


def _body(actor):
    body = _property(_property(actor, "root_component"), "body_instance")
    if body is None or not _property(body, "simulate_physics", False):
        return [False, None]
    return [True, _property(body, "mass_in_kg_override") if _property(body, "override_mass", False) else None]


def _attach(actor, parent, socket):
    movable = unreal.ComponentMobility.MOVABLE
    if _property(parent.root_component, "mobility") == movable:
        _make_movable(actor)
    rule = unreal.AttachmentRule.KEEP_RELATIVE
    actor.attach_to_actor(parent, socket, rule, rule, rule, False)


def _make_movable(actor):
    # Unreal does not let things that stand still hang on things that move.
    for child in actor.get_attached_actors():
        _make_movable(child)
    actor.root_component.set_mobility(unreal.ComponentMobility.MOVABLE)


@explained
def apply(actor, twin, field, value, parent):
    """Changes one thing of an actor to how its twin has it. Says whether that worked."""
    actor.modify()
    root = actor.root_component
    root.modify()
    if field == "label":
        actor.set_actor_label(value)
    elif field == "visible":
        actor.set_editor_property("hidden", not value)
    elif field == "place":
        root.set_relative_transform(twin.root_component.get_relative_transform(), False, True)
    elif field == "parent":
        if value is None or parent is None:
            rule = unreal.DetachmentRule.KEEP_RELATIVE if value is None else unreal.DetachmentRule.KEEP_WORLD
            actor.detach_from_actor(rule, rule, rule)
            return value is None
        _attach(actor, parent, value.rsplit("|", 1)[1])
    elif field == "body":
        if value[0]:
            if not hasattr(root, "set_simulate_physics"):
                return False
            _make_movable(actor)
            root.set_mass_override_in_kg("", value[1] or 1.0, value[1] is not None)
        if hasattr(root, "set_simulate_physics"):
            root.set_simulate_physics(value[0])
    elif field in ("mesh", "materials"):
        (old, name), (new, _) = _shown(actor), _shown(twin)
        if old is None or new is None or old.get_class() != new.get_class():
            return False
        old.modify()
        if field == "mesh":
            old.set_editor_property(name, _property(new, name))
        else:
            for number, material in enumerate(new.get_materials()):
                old.set_material(number, material)
    elif field in _optics(twin) and field in _optics(actor):
        (old, name), (new, _) = _optics(actor)[field], _optics(twin)[field]
        old.modify()
        old.set_editor_property(name, _property(new, name))
    else:
        return False
    return True


# Assets. A path has the form `/Game/Folder/Name`.


def _library():
    return unreal.EditorAssetLibrary


def load(path):
    return _library().load_asset(path) if _library().does_asset_exist(path) else None


def asset_kind(path):
    """The class of an asset, or None if there is none."""
    asset = load(path)
    return None if asset is None or asset.get_class().get_name() == REDIRECTOR else asset.get_class().get_name()


@explained
def assets_in(folder):
    """Paths and classes. What only belongs to the import itself is left out."""
    if not _library().does_directory_exist(folder):
        return []
    paths = [path.split(".")[0] for path in _library().list_assets(folder, True, False)]
    kinds = [(path, asset_kind(path)) for path in paths]
    return [(path, kind) for path, kind in kinds if kind and "SceneImportAsset" not in kind]


def free_folder(path):
    """What an import that failed left behind stays until somebody looks at it."""
    number, out = 1, path
    while _library().does_directory_exist(out):
        number += 1
        out = f"{path}_{number}"
    return out


@explained
def move_asset(old, new):
    return bool(_library().rename_asset(old, new))


@explained
def replace_asset(old, new):
    """Everything that uses `old` uses `new` afterwards, and `old` is gone."""
    return bool(_library().consolidate_assets(load(new), [load(old)]))


@explained
def drop_staging(folder):
    """Unreal deletes folders without asking who uses them, so this only takes empty ones."""
    if _library().does_directory_exist(folder) and not assets_in(folder):
        _library().delete_directory(folder)


def unsaved():
    return {path_of(p) for p in unreal.EditorLoadingAndSavingUtils.get_dirty_content_packages()}


def save(paths):
    for path in paths:
        _library().save_asset(path, False)


def fingerprint(path, dirty):
    """Changes with the file of an asset. Its settings are more than could be compared."""
    if path in dirty:
        return "unsaved"
    file = os.path.join(content_folder(), *path.split("/")[2:]) + ".uasset"
    return files.checksum(file) if os.path.isfile(file) else "no file"


def asset_name(name):
    """A folder in the project: only letters, digits and lines."""
    clean = "".join(c if c.isascii() and (c.isalnum() or c in "-_") else "_" for c in name)
    return clean[:60] or "Level"


@explained
def import_datasmith(path, name):
    """Through Unreal's importer, which knows the format. Returns how many actors came."""
    if not hasattr(unreal, "DatasmithSceneElement"):
        raise Problem("turn on the plugin Datasmith Importer under Edit > Plugins first")
    scene = unreal.DatasmithSceneElement.construct_datasmith_scene_from_file(path)
    if scene is None:
        raise Problem(f"{os.path.basename(path)} cannot be read")
    # Unreal throws the scene away by itself after this.
    result = scene.import_scene("/Game/Datasmith/" + asset_name(name))
    if not result.import_succeed:
        raise Problem("Unreal could not import it. Its message log says why")
    return len(result.imported_actors)


# ---- to Aether ----


@explained
def export_level(folder, only_selected):
    """Writes `<level>.glb` and returns the name of the level, its actors and what was lost."""
    actors = _actors()
    chosen = list(actors.get_selected_level_actors() if only_selected else actors.get_all_level_actors())
    if not chosen:
        raise Problem("nothing is selected" if only_selected else "the level is empty")
    world = unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem).get_editor_world()
    name = world.get_name()
    options = unreal.GLTFExportOptions()
    path = os.path.join(folder, name + ".glb")
    messages = unreal.GLTFExporter.export_to_gltf(world, path, options, set(chosen) if only_selected else set())
    if messages is None or not os.path.isfile(path):
        raise Problem("Unreal could not write the file. Its message log says why")
    lost = [str(text) for kind in ("errors", "warnings") for text in _property(messages, kind, [])]
    count = Counter(a.get_class().get_name() for a in chosen)
    stay = [f"{count[kind]} {what}" for kind, what in STAY.items() if count[kind]]
    if stay:
        lost.append("these stay in Unreal: " + ", ".join(stay))
    return name, [describe(actor) for actor in chosen], lost


def describe(actor):
    guid = _property(actor, "actor_guid")
    # Paths change when an actor is renamed in files, but not when it gets another label.
    out = {"id": guid.to_string() if guid is not None else actor.get_path_name()[-64:],
           "name": actor.get_name(), "label": actor.get_actor_label()}
    body = _property(_property(actor, "root_component"), "body_instance")
    if body is not None and _property(body, "simulate_physics", False):
        out["simulates"] = True
        if _property(body, "override_mass", False):
            out["mass"] = _property(body, "mass_in_kg_override")
    return out
