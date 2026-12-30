# 0012: Files and commands say which version they need

- Status: accepted (2026-12-30). Replaces the parts of [0011](0011-renderer-settings-in-scenes.md) about versions and unknown names.

## Context
Renderer settings were added to scenes without a new version. Aether 0.3.0 opened such scenes and lost the settings without a word when it saved them. Names that a build did not know became the default in silence. Commands had a version, but nothing checked it or made sure that it was raised.

## Decision
- **Scenes:** the version in a file is the oldest one that has everything in it. Scenes without renderer settings are still written as version 6, others as version 7. This build reads 1 to 7. Unknown settings are an error.
- Files of version 6 with settings, which only unreleased builds wrote, still open and become version 7.
- **Whoever adds something to scenes** raises `SceneDocument::VERSION` and extends `needed_version`. New names of settings count as something new.
- **Commands:** `EngineCommand::VERSION` is 3. `scene_mutate` takes an optional `command_version` and refuses commands that were written for a later version, before anything changes. Errors about unknown commands name the version of the editor.
- `crates/aether_agent/tests/data` keeps the schema of each command version. A test fails if commands or scenes change without a new version, and another one if anything that an older version could send is no longer understood.

## Alternatives
- **Version 7 for every scene:** 0.3.0 would refuse scenes that it understands completely.
- **Opening files with unknown settings and warning about them:** saving would still lose them.
- **Making `command_version` required:** it would break every existing agent.

## Consequences
- Aether 0.3.0 refuses scenes with renderer settings, with a message about the version. This is on purpose. Resetting the settings to their defaults makes such a scene version 6 again.
- Commands refuse unknown fields, as before, so nothing newer is left out in silence (`commands_refuse_what_they_do_not_know`). `command_version` says why, before any of them is read.

## Evidence
`files_say_which_version_they_need` in `crates/aether_core/tests/commands.rs`, `crates/aether_agent/tests/compatibility.rs`, `files_of_older_versions_open` in `crates/aether_animation/tests/playing.rs`.
