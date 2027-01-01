# 0019: One program moves what constraints and drivers move

- Status: accepted (2027-01-01). The owner approved muting constraints and drivers when the user chooses to take over, if the interface makes clear that they were muted.

## Context
Blender moves objects with constraints, drivers, strips and parents. Aether has none of these and gets the result as plain movement. Edits of that movement here did not arrive in Blender. Clips were refused with a note there and then differed in silence, and places were written although a constraint overruled them.

## Decision
- **Say it.** Packages list for each object what moves it and who leads (`Object::driven`). The link remembers it (`LinkedItem::driven`), and both programs show it.
- **Blender leads at first.** The editor locks place and keys. Edits that commands make anyway are conflicts (`Conflict::driven`) and are never sent.
- **Taking over is a choice**, made with `EngineCommand::LeadMovement`, a button in Blender, or by keeping Aether's version of such a conflict, with a note of what that does. The leader is one more field that is merged three ways, so undo, conflicts and confirmation work as for all others.
- **Mute, note, restore.** The add-on mutes, writes the movement as an action, and notes on the object what it did. Giving back restores it exactly.
- **Moving parents** stay parents. Each frame gets a key that makes up for what the parent does, because Aether has the parent standing still.
- **Versions:** scene 11 if a link holds this, commands 7, Blender packages 4.

## Alternatives
- **Overwrite always:** destroys rigs of the user. **Refuse always:** no way to edit such lights here.
- **Constraints in Aether:** a large feature of its own, and never the same as Blender's.

## Consequences
- After taking over, a lamp below a moving parent has keys on whole frames only, and only for the length of its clip.
- A colour temperature becomes a plain colour while Aether leads.
- Objects other than lights and cameras that also have keys cannot be taken over, since their keys are not shared.

## Evidence
`movement_is_taken_over_and_given_back` in `crates/aether_agent/tests/blender_program.rs` compares places at several frames and every restored number. Merging: `crates/aether_interchange/tests/link.rs`.
