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
    assert result.new == 8 and not result.conflicts, vars(result)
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


def constraint(label):
    return called(label).get_component_by_class(unreal.PhysicsConstraintComponent)


def limits(joint):
    instance = joint.get_editor_property("constraint_instance")
    return instance, instance.get_editor_property("profile_instance")


@check("an uneven hinge has half of its range as the limit, and is turned to the middle")
def uneven():
    instance, profile = limits(constraint("Door joint"))
    twist = profile.get_editor_property("twist_limit")
    assert twist.get_editor_property("twist_motion") == unreal.AngularConstraintMotion.ACM_LIMITED
    assert abs(twist.get_editor_property("twist_limit_degrees") - 60) < 0.01
    offset = instance.get_editor_property("angular_rotation_offset")
    assert abs(offset.roll - 30) < 0.01 and abs(offset.pitch) + abs(offset.yaw) < 0.01, str(offset)


@check("a rope and a spring are made of bars and joints")
def chains():
    near(called("Bucket joint 1").get_actor_location(), 800, 0, 900)
    near(called("Bucket joint").get_actor_location(), 950, 0, 900)
    assert constraint("Bucket joint 3") is not None
    bar = called("Bucket joint 2").get_component_by_class(unreal.StaticMeshComponent)
    assert bar.is_simulating_physics() or bar.get_editor_property("body_instance").get_editor_property("simulate_physics")
    _, profile = limits(constraint("Weight joint"))
    drive = profile.get_editor_property("linear_drive").get_editor_property("x_drive")
    assert abs(drive.get_editor_property("stiffness") - 100) < 0.1, drive.export_text()


@check("a soft body arrives with its recording")
def recording():
    mesh = called("Jelly").get_component_by_class(unreal.SkeletalMeshComponent)
    assert mesh is not None, "it did not become a mesh that can move"
    clip = mesh.get_editor_property("animation_data").get_editor_property("anim_to_play")
    assert clip is not None, "nothing plays"
    assert abs(clip.get_play_length() - 2) < 0.1, clip.get_play_length()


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


def undo():
    world = unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem).get_editor_world()
    unreal.SystemLibrary.execute_console_command(world, "TRANSACTION UNDO")


@check("an import can be undone, and the next one knows that")
def undone():
    crate = called("Crate")
    undo()
    near(crate.get_actor_location(), 100, 300, 200)
    result = bring("second")
    assert any("was undone" in text for text in result.warnings), result.warnings
    near(crate.get_actor_location(), 500, 300, 200)
    near(called("Lid").root_component.get_editor_property("relative_location"), 0, 0, 77)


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
        found = {a["label"]: a for a in json.load(file)["actors"]}
    assert {"Crate", "Window"} <= found.keys(), found.keys()
    assert found["Door"]["joint"]["kind"]["limits"] == [-30, 90], found["Door"]
    assert found["Bucket"]["joint"]["kind"]["rope"], found["Bucket"]


# What needs time. The level plays, and the functions below look at it when it is their turn.


class Play:
    """Lets the level play, and measures how joints move."""

    SECONDS = 9.0

    def __init__(self, done):
        self.done, self.time, self.yaw, self.pushed = done, 0.0, {1: 0.0, -1: 0.0}, 0
        unreal.get_editor_subsystem(unreal.LevelEditorSubsystem).editor_play_simulate()
        self.handle = unreal.register_slate_post_tick_callback(self.tick)

    def called(self, label):
        world = unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem).get_game_world()
        everyone = unreal.GameplayStatics.get_all_actors_of_class(world, unreal.Actor) if world else []
        return next((a for a in everyone if a.get_actor_label() == label), None)

    def tick(self, seconds):
        problem = None
        try:
            door = self.called("Door")
            if door is None:
                # It has not started yet, or never does.
                self.time += min(seconds, 0.1)
                if self.time < 60.0:
                    return
                raise AssertionError("the level does not play")
            self.time = self.time + min(seconds, 0.1) if self.pushed else 0.0
            way = 1 if self.time < self.SECONDS / 2 else -1
            if self.pushed != way:
                self.pushed = way
                door.root_component.set_physics_angular_velocity_in_degrees(unreal.Vector(0, 0, 300 * way))
            yaw = door.get_actor_rotation().yaw
            self.yaw[way] = max(self.yaw[way], yaw * way)
            if self.time < self.SECONDS:
                return
            self.judge()
        except Exception:
            problem = traceback.format_exc()
        unreal.unregister_slate_post_tick_callback(self.handle)
        unreal.get_editor_subsystem(unreal.LevelEditorSubsystem).editor_request_end_play()
        self.done(problem)

    def judge(self):
        # Angles grow the other way round in Unreal: -30 to 90 is -90 to 30.
        assert 20 < self.yaw[1] < 40 and 70 < self.yaw[-1] < 100, f"the door turned {self.yaw}"
        bucket, weight = (self.called(label).get_actor_location() for label in ("Bucket", "Weight"))
        rope = ((bucket.x - 800) ** 2 + bucket.y ** 2 + (bucket.z - 900) ** 2) ** 0.5
        assert 280 < rope < 310, f"the rope is {rope} cm long instead of 300"
        # 2 kg pull with 19.6 N, which is 19.6 cm.
        assert abs(900 - weight.z - 119.6) < 5, f"the spring is {900 - weight.z} cm long instead of 119.6"


def main():
    out = {}
    for what, function in RESULTS:
        try:
            function()
            out[what] = None
        except Exception:  # The others still run.
            out[what] = traceback.format_exc()

    def write(problem):
        out["hinges, ropes and springs move as in Aether when the level plays"] = problem
        path = os.path.join(os.environ["AETHER_CHECK"], "results.json")
        with open(path, "w", encoding="utf-8") as file:
            json.dump({"unreal": unreal.SystemLibrary.get_engine_version(), "checks": out}, file, indent=1)

    def done(problem):
        write(problem)
        unreal.EditorPythonScripting.set_keep_python_script_alive(False)
        unreal.SystemLibrary.quit_editor()

    # In case that Unreal ends before.
    write("it did not come to an end")
    try:
        unreal.EditorPythonScripting.set_keep_python_script_alive(True)
        Play(done)
    except Exception:
        done(traceback.format_exc())


main()
