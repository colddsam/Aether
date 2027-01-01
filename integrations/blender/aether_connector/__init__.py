# SPDX-License-Identifier: GPL-3.0-or-later
"""Sends scenes to the Aether editor, takes over what changed there, and keeps both in step."""

import json

import bpy
from bpy.props import EnumProperty, StringProperty
from bpy_extras.io_utils import ExportHelper

from . import client, ids, reader, session


def _finish(operator, job, done):
    """Starts an exchange, or runs it at once where Blender has no window."""
    # The latest edits of a mesh are only in it after leaving Edit Mode.
    for ob in bpy.context.objects_in_mode if bpy.context.mode.startswith("EDIT") else ():
        ob.update_from_editmode()
    try:
        if bpy.app.background:
            done(session.run(job))
        else:
            session.start(job, done)
            session.say("Exchanging")
    except client.Failure as failure:
        operator.report({"ERROR"}, str(failure))
        return {"CANCELLED"}
    return {"FINISHED"}


class AETHER_OT_send(bpy.types.Operator):
    """Update the scene in Aether with everything that changed here"""
    bl_idname = "aether.send"
    bl_label = "Send to Aether"

    def execute(self, context):
        return _finish(self, session.send(), lambda r: session.say(session.describe(r)))


def _fetched(count):
    if count:
        bpy.ops.ed.undo_push(message="Import from Aether")
    session.say(f"From Aether: {count} things" if count else "Nothing new in Aether")


class AETHER_OT_fetch(bpy.types.Operator):
    """Take over what changed in Aether. Modifiers and other nodes stay as they are"""
    bl_idname = "aether.fetch"
    bl_label = "Import from Aether"

    wanted: EnumProperty(name="What", items=(
        ("shared", "Linked things", "Changes of what both programs know"),
        ("selection", "Selection in Aether", "Also what is selected in Aether"),
        ("all", "Whole scene", "Also everything else in the scene of Aether"),
    ))

    @classmethod
    def poll(cls, context):
        cls.poll_message_set("Leave Edit Mode first")
        return context.mode in session.CALM_MODES

    def execute(self, context):
        return _finish(self, session.fetch(self.wanted), _fetched)


class AETHER_OT_live(bpy.types.Operator):
    """Keep both programs in step while you work"""
    bl_idname = "aether.live"
    bl_label = "Live Link"

    def execute(self, context):
        session.stop_live() if session.state.is_live else session.go_live()
        return {"FINISHED"}


class AETHER_OT_resolve(bpy.types.Operator):
    """Decide which version stays. The other one is replaced"""
    bl_idname = "aether.resolve"
    bl_label = "Decide"

    key: StringProperty(options={"HIDDEN"})
    side: EnumProperty(items=(("other", "Blender", ""), ("aether", "Aether", "")))

    @classmethod
    def poll(cls, context):
        return context.mode in session.CALM_MODES

    def execute(self, context):
        def done(report):
            if self_side == "aether":
                bpy.ops.ed.undo_push(message="Import from Aether")
            session.say(session.describe(report))

        self_side = self.side
        return _finish(self, session.resolve(self.key, self.side), done)


class AETHER_OT_save(bpy.types.Operator, ExportHelper):
    """Save the scene as a file for Aether, such as for the editor in a browser"""
    bl_idname = "aether.save_package"
    bl_label = "Aether package"

    filename_ext = ".aetherlink"
    filter_glob: StringProperty(default="*.aetherlink", options={"HIDDEN"})

    def execute(self, context):
        save(self.filepath)
        return {"FINISHED"}


def save(path, file=None):
    """Writes the whole scene into a file. Aether starts Blender for this, too, and says which
    `file` it knows."""
    if file is not None:
        linked = [s for s in bpy.data.scenes if s.get(ids.FILE_KEY)]
        scene = next((s for s in linked if not file or s[ids.FILE_KEY] == file), None)
        if not scene:
            print("AETHER: this file does not know Aether yet. Open it in Blender, press Send to "
                  "Aether once, and save it")
            raise SystemExit(3)
        bpy.context.window.scene = scene
    package = session._quietly(
        reader.read, bpy.context, reader.Cache(), {}, None, None, None, True)
    with open(path, "w", encoding="utf-8") as file:
        json.dump(package, file, allow_nan=False)


class AETHER_PT_link(bpy.types.Panel):
    bl_label = "Aether"
    bl_idname = "AETHER_PT_link"
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = "Aether"

    def draw(self, context):
        layout, state = self.layout, session.state
        column = layout.column(align=True)
        column.enabled = not state.job or state.is_live
        column.scale_y = 1.3
        column.operator("aether.send", icon="EXPORT")
        column.operator_menu_enum("aether.fetch", "wanted", text="Import from Aether",
                                  icon="IMPORT")
        layout.operator("aether.live", text="Live Link", depress=state.is_live, icon="LINKED")
        if state.message:
            row = layout.row()
            row.alert = state.is_error
            _lines(row.column(align=True), state.message)
        if state.conflicts:
            box = layout.box()
            box.label(text="Changed on both sides", icon="ERROR")
            names = {}
            for conflict in state.conflicts:
                names.setdefault((conflict["id"], conflict["name"]), []).append(conflict["field"])
            for (key, name), fields in list(names.items())[:20]:
                box.label(text=f"{name}: {', '.join(fields)}")
                _choices(box, key)
            if len(names) > 1:
                box.label(text="All of them")
                _choices(box, "")
        if state.warnings:
            header, body = layout.panel("aether_warnings", default_closed=True)
            header.label(text=f"{len(state.warnings)} notes")
            if body:
                for text in state.warnings[:30]:
                    _lines(body.column(align=True), text)


def _choices(layout, key):
    row = layout.row(align=True)
    for side, text in (("other", "Keep Blender's"), ("aether", "Use Aether's")):
        button = row.operator("aether.resolve", text=text)
        button.key, button.side = key, side


def _lines(layout, text, width=38):
    line = ""
    for word in text.split():
        if line and len(line) + len(word) >= width:
            layout.label(text=line)
            line = ""
        line = f"{line} {word}".strip()
    layout.label(text=line)


def _menu(self, context):
    self.layout.operator(AETHER_OT_save.bl_idname, text="Aether package (.aetherlink)")


CLASSES = (
    AETHER_OT_send, AETHER_OT_fetch, AETHER_OT_live, AETHER_OT_resolve, AETHER_OT_save,
    AETHER_PT_link,
)
HANDLERS = (
    ("depsgraph_update_post", session.on_edit),
    ("undo_post", session.on_undo),
    ("redo_post", session.on_undo),
    ("load_post", session.on_load),
)


def register():
    for cls in CLASSES:
        bpy.utils.register_class(cls)
    for name, handler in HANDLERS:
        getattr(bpy.app.handlers, name).append(handler)
    bpy.types.TOPBAR_MT_file_export.append(_menu)


def unregister():
    session.stop()
    bpy.types.TOPBAR_MT_file_export.remove(_menu)
    for name, handler in HANDLERS:
        handlers = getattr(bpy.app.handlers, name)
        if handler in handlers:
            handlers.remove(handler)
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
