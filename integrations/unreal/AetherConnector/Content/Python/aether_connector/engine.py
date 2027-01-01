"""Everything that asks something of Unreal. Nothing in here has run inside Unreal yet, so a name
that this version of Unreal does not have becomes a message instead of a failure without words."""

import functools
import os

import unreal

TAG = "AetherFile:"


class Problem(Exception):
    """Something the user has to know, in words for them."""


def _explained(function):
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


@_explained
def import_glb(path, name):
    """Imports a level, and returns how many actors came and how many they replace."""
    actors = _actors()
    before = list(actors.get_all_level_actors())
    known = {actor.get_path_name() for actor in before}
    tag = TAG + name
    old = [a for a in before if tag in [str(t) for t in _property(a, "tags", [])]]

    settings = unreal.ImportAssetParameters()
    settings.set_editor_property("is_automated", True)
    settings.set_editor_property("replace_existing", True)
    source = unreal.InterchangeManager.create_source_data(path)
    manager = unreal.InterchangeManager.get_interchange_manager_scripted()
    is_done = manager.import_scene("/Game/Aether/" + asset_name(name), source, settings)
    new = [a for a in actors.get_all_level_actors() if a.get_path_name() not in known]
    if not new:
        # What was there stays, whatever went wrong.
        raise Problem("Unreal imported no actors. Its message log says why" if not is_done
                      else "the file has nothing that Unreal shows in a level")
    with unreal.ScopedEditorTransaction("Import from Aether"):
        for actor in new:
            tags = list(_property(actor, "tags", []))
            actor.set_editor_property("tags", tags + [unreal.Name(tag)])
        for actor in old:
            actors.destroy_actor(actor)
    return len(new), len(old)


def asset_name(name):
    """A folder in the project: only letters, digits and lines."""
    clean = "".join(c if c.isascii() and (c.isalnum() or c in "-_") else "_" for c in name)
    return clean[:60] or "Level"


@_explained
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


@_explained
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
