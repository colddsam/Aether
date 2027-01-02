"""The list of the guide that a computer can check by itself, inside Unreal. Start it with
`integrations/unreal/check.py`, which makes a project for it. It changes the open level, so do not
run it in a project of yours.

It gets the folder for its results in AETHER_CHECK, with `first` and `second`: two versions of one
scene as Aether writes them for Unreal.
"""

import json
import os
import shutil
import traceback

import unreal

RESULTS = []


def check(what):
    def add(function):
        RESULTS.append((what, function))
        return function
    return add


def actors():
    return unreal.get_editor_subsystem(unreal.EditorActorSubsystem).get_all_level_actors()


def called(label):
    found = [a for a in actors() if a.get_actor_label() == label]
    assert len(found) == 1, f"{len(found)} actors are called {label}"
    return found[0]


def near(vector, *expected):
    now = (vector.x, vector.y, vector.z)
    assert all(abs(a - b) < 0.1 for a, b in zip(now, expected)), f"{now} instead of {expected}"


def bring(version):
    import aether_connector
    from aether_connector import bring as importer

    target = aether_connector.folder(aether_connector.FROM_AETHER)
    for end in (".aether.json", ".glb"):
        shutil.copyfile(os.path.join(os.environ["AETHER_CHECK"], version + end), os.path.join(target, "level" + end))
    result = importer.bring(os.path.join(target, "level.glb"))
    for warning in result.warnings:
        unreal.log(f"AetherCheck note: {warning}")
    return result


@check("the plugin loads")
def loads():
    import aether_connector
    assert aether_connector.ENTRIES


@check("a scene arrives with the right size and direction")
def arrives():
    result = bring("first")
    assert result.new == 5 and not result.conflicts, vars(result)
    near(called("Crate").get_actor_location(), 100, 300, 200)
    _, extent = called("Crate").get_actor_bounds(False)
    near(extent, 50, 50, 50)
    assert called("Lid").get_attach_parent_actor() == called("Crate")


@check("a material arrives see-through, and another stays solid")
def materials():
    def mode(label):
        mesh = called(label).get_component_by_class(unreal.StaticMeshComponent)
        return mesh.get_material(0).get_base_material().get_editor_property("blend_mode")

    assert mode("Glass") == unreal.BlendMode.BLEND_TRANSLUCENT, mode("Glass")
    assert mode("Crate") == unreal.BlendMode.BLEND_OPAQUE, mode("Crate")


@check("a second set of UVs and colours of vertices arrive")
def corners():
    mesh = called("Glass").get_component_by_class(unreal.StaticMeshComponent).get_editor_property("static_mesh")
    library = unreal.get_editor_subsystem(unreal.StaticMeshEditorSubsystem)
    assert library.get_num_uv_channels(mesh, 0) >= 2
    assert library.has_vertex_colors(mesh)


@check("a hinge, a body, a sound and a character are made")
def parts():
    hinge = called("Door joint").get_component_by_class(unreal.PhysicsConstraintComponent)
    assert hinge.get_editor_property("constraint_actor1") == called("Door")
    body = called("Door").root_component.get_editor_property("body_instance")
    assert body.get_editor_property("simulate_physics")
    sound = called("Door audio").get_component_by_class(unreal.AudioComponent)
    assert sound.get_editor_property("sound") is not None
    capsule = called("Walker character").get_component_by_class(unreal.CapsuleComponent)
    assert abs(capsule.get_editor_property("capsule_half_height") - 90) < 0.1


@check("the same version again changes nothing")
def again():
    before = {a.get_path_name() for a in actors()}
    result = bring("first")
    assert not (result.new or result.changed or result.deleted or result.conflicts), vars(result)
    assert before == {a.get_path_name() for a in actors()}


@check("a new version keeps what was changed in Unreal, and a conflict waits")
def merges():
    crate, lid = called("Crate"), called("Lid")
    lid.root_component.set_relative_location(unreal.Vector(0, 0, 77), False, True)
    called("Glass").set_actor_label("Window")
    subsystem = unreal.get_engine_subsystem(unreal.SubobjectDataSubsystem)
    root = subsystem.k2_gather_subobject_data_for_instance(crate)[0]
    added = unreal.AddNewSubobjectParams(parent_handle=root, new_class=unreal.PointLightComponent)
    subsystem.add_new_subobject(added)
    result = bring("second")
    assert called("Crate") == crate, "the actor was replaced"
    near(crate.get_actor_location(), 500, 300, 200)
    near(lid.root_component.get_editor_property("relative_location"), 0, 0, 77)
    assert crate.get_component_by_class(unreal.PointLightComponent) is not None, "the component is gone"
    assert called("Window")
    assert any("where it is" in text for text in result.conflicts), result.conflicts


@check("the folder for incoming assets is empty afterwards")
def tidy():
    left = unreal.EditorAssetLibrary.list_assets("/Game/Aether/Incoming", True, False)
    assert not left, [str(p) for p in left]


@check("the level can be sent")
def sends():
    import aether_connector
    aether_connector.run("send")
    folder = aether_connector.folder(aether_connector.TO_AETHER)
    with open(next(e.path for e in os.scandir(folder) if e.name.endswith(".actors.json")), encoding="utf-8") as file:
        labels = {a["label"] for a in json.load(file)["actors"]}
    assert {"Crate", "Window"} <= labels, labels


def main():
    out = {}
    for what, function in RESULTS:
        try:
            function()
            out[what] = None
        except Exception:  # The others still run.
            out[what] = traceback.format_exc()
    path = os.path.join(os.environ["AETHER_CHECK"], "results.json")
    with open(path, "w", encoding="utf-8") as file:
        json.dump({"unreal": unreal.SystemLibrary.get_engine_version(), "checks": out}, file, indent=1)
    unreal.SystemLibrary.quit_editor()


main()
