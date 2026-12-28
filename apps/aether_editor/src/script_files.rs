//! Mirrors the scripts of a scene to a `scripts` folder beside its file, so that they can be
//! edited in any text editor, also while the game runs.
//!
//! The scene file holds the scripts, too. If the two differ, the folder wins. Scripts made as
//! graphs have no file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use aether_core::{CommandBus, CommandSource, EngineCommand, ScriptId, ScriptSource};
use aether_platform::TextFolder;

const LARGEST: u64 = 1 << 20;

struct Known {
    name: String,
    text: Arc<str>,
}

pub struct ScriptFiles {
    folder: Option<TextFolder>,
    /// What the files should hold.
    known: BTreeMap<ScriptId, Known>,
    edits: Option<u64>,
    /// Files that cannot be used, to say so only once.
    unusable: BTreeSet<String>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

fn scripts_of(bus: &CommandBus) -> BTreeMap<ScriptId, Known> {
    let known = |(id, script): (_, &aether_core::ScriptAsset)| match &script.source {
        ScriptSource::Code { code } => {
            Some((id, Known { name: script.name.clone(), text: code.clone() }))
        }
        ScriptSource::Graph { .. } => None,
    };
    bus.scene().scripts().filter_map(known).collect()
}

impl ScriptFiles {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            folder: None,
            known: BTreeMap::new(),
            edits: None,
            unusable: BTreeSet::new(),
            wake: Arc::new(wake),
        }
    }

    /// Takes over the files beside a scene that was just opened. Writes nothing.
    pub fn open(&mut self, bus: &mut CommandBus, scene_file: Option<&Path>) {
        let wake = self.wake.clone();
        self.folder = scene_file
            .and_then(Path::parent)
            .map(|p| TextFolder::new(p.join("scripts"), "rhai", move || wake()));
        self.unusable.clear();
        self.known = scripts_of(bus);
        self.watch(bus);
        self.read(bus);
        self.edits = Some(bus.edits());
    }

    /// Call it after the scene was saved. Writes the files that are missing.
    pub fn save(&mut self, bus: &mut CommandBus, scene_file: &Path) {
        let folder = scene_file.parent().map(|p| p.join("scripts"));
        if self.folder.as_ref().map(TextFolder::path) != folder.as_deref() {
            self.open(bus, Some(scene_file));
        }
        let Some(folder) = &self.folder else { return };
        let there: BTreeSet<String> =
            folder.read(LARGEST).into_iter().map(|(name, _)| name.to_lowercase()).collect();
        let missing = |k: &&Known| !there.contains(&k.name.to_lowercase());
        for known in self.known.values().filter(missing) {
            write(bus, folder, known);
        }
        self.watch(bus);
    }

    /// Call it in every frame. It only looks at the disk after something changed.
    pub fn update(&mut self, bus: &mut CommandBus) {
        if self.folder.as_mut().is_some_and(TextFolder::take_change) {
            self.read(bus);
        }
        if self.edits == Some(bus.edits()) {
            return;
        }
        self.edits = Some(bus.edits());
        let now = scripts_of(bus);
        let Some(folder) = &self.folder else {
            self.known = now;
            return;
        };
        let mut wrote = false;
        for (id, script) in &now {
            let old = self.known.get(id);
            if old.is_some_and(|old| old.name == script.name && old.text == script.text) {
                continue;
            }
            wrote = true;
            if let Some(old) = old
                && old.name != script.name
            {
                folder.remove(&old.name, &old.text);
            }
            write(bus, folder, script);
        }
        for (_, old) in self.known.iter().filter(|(id, _)| !now.contains_key(id)) {
            folder.remove(&old.name, &old.text);
        }
        self.known = now;
        if wrote {
            self.watch(bus);
        }
    }

    fn watch(&mut self, bus: &mut CommandBus) {
        if let Some(folder) = &mut self.folder
            && let Err(error) = folder.watch()
        {
            let message = format!("Changes in {} go unnoticed: {error}", folder.path().display());
            bus.note(CommandSource::System, message, true);
        }
    }

    fn read(&mut self, bus: &mut CommandBus) {
        let Some(folder) = &self.folder else { return };
        for (name, text) in folder.read(LARGEST) {
            let known = self.known.iter_mut().find(|(_, k)| k.name.eq_ignore_ascii_case(&name));
            if let Some((&id, known)) = known {
                if *known.text != *text {
                    known.text = text.into();
                    let source = ScriptSource::code(known.text.clone());
                    // Failures are already in the log.
                    let command = EngineCommand::SetScriptSource { id, source };
                    let _ = bus.dispatch(CommandSource::System, command);
                }
                continue;
            }
            if self.unusable.contains(&name) {
                continue;
            }
            let source = ScriptSource::code(text.as_str());
            let command = EngineCommand::AddScript { id: None, name: name.clone(), source };
            match bus.dispatch(CommandSource::System, command) {
                Ok(report) => {
                    for id in report.scripts {
                        let known = Known { name: name.clone(), text: text.as_str().into() };
                        self.known.insert(id, known);
                    }
                }
                Err(_) => drop(self.unusable.insert(name)),
            }
        }
    }
}

fn write(bus: &mut CommandBus, folder: &TextFolder, script: &Known) {
    if let Err(error) = folder.write(&script.name, &script.text) {
        let message = format!("Could not write the script {}: {error}", script.name);
        bus.note(CommandSource::System, message, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn scripts_and_files_stay_alike() {
        let root = std::env::temp_dir().join(format!("aether-scripts-{}", std::process::id()));
        let folder = root.join("scripts");
        std::fs::create_dir_all(&root).unwrap();
        let scene = root.join("game.aether");
        let mut bus = CommandBus::default();
        let mut files = ScriptFiles::new(|| {});
        let run =
            |bus: &mut CommandBus, command| bus.dispatch(CommandSource::Editor, command).unwrap();
        let source = ScriptSource::code("let a = 1;");
        let add = EngineCommand::AddScript { id: None, name: "Player".into(), source };
        let id = run(&mut bus, add).scripts[0];
        files.open(&mut bus, Some(&scene));
        files.update(&mut bus);
        assert!(!folder.exists(), "opening a scene writes nothing");
        files.save(&mut bus, &scene);
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
        assert_eq!(read("Player.rhai").unwrap(), "let a = 1;");

        // A change on disk arrives in the scene, and a new file becomes a script.
        let edits = bus.edits();
        std::fs::write(folder.join("Player.rhai"), "let a = 2;\r\n").unwrap();
        std::fs::write(folder.join("Enemy.rhai"), "let b = 1;").unwrap();
        std::fs::write(folder.join("con.rhai.txt"), "no script").unwrap();
        let text = |bus: &CommandBus, name: &str| {
            let (_, script) = bus.scene().scripts().find(|(_, s)| s.name == name)?;
            match &script.source {
                ScriptSource::Code { code } => Some(code.to_string()),
                ScriptSource::Graph { .. } => None,
            }
        };
        let start = Instant::now();
        while text(&bus, "Enemy").is_none() && start.elapsed() < Duration::from_secs(10) {
            files.update(&mut bus);
            std::thread::sleep(Duration::from_millis(5));
        }
        println!("noticed after {:?}", start.elapsed());
        assert_eq!(text(&bus, "Player").unwrap(), "let a = 2;\n");
        assert_eq!(text(&bus, "Enemy").unwrap(), "let b = 1;");
        assert!(bus.edits() > edits);

        // Changes in the scene arrive on disk.
        let source = ScriptSource::code("let a = 3;");
        run(&mut bus, EngineCommand::SetScriptSource { id, source });
        run(&mut bus, EngineCommand::RenameScript { id, name: "Hero".into() });
        files.update(&mut bus);
        assert_eq!(
            (read("Hero.rhai").unwrap().as_str(), read("Player.rhai")),
            ("let a = 3;", None)
        );
        run(&mut bus, EngineCommand::RemoveScript { id });
        files.update(&mut bus);
        assert_eq!(read("Hero.rhai"), None);
        run(&mut bus, EngineCommand::Undo);
        files.update(&mut bus);
        assert!(read("Hero.rhai").is_some());

        // Without a scene file there is no folder to touch.
        files.open(&mut bus, None);
        run(&mut bus, EngineCommand::RemoveScript { id });
        files.update(&mut bus);
        assert!(read("Hero.rhai").is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
