//! Shows the links with Blender and other programs, and passes on what the user wants.

use std::path::Path;

use aether_agent::blender::BlenderLink;
use aether_agent::sources::{FileState, find_blender, is_blend};
use aether_core::CommandBus;
use aether_ui::{BlenderStatus, LinkedFile};

pub struct Blender {
    pub link: BlenderLink,
    found: Option<String>,
}

fn describe(state: FileState) -> &'static str {
    match state {
        FileState::Unknown => "",
        FileState::Same => "up to date",
        FileState::Changed => "changed",
        FileState::Missing => "missing",
        FileState::OutOfReach => "save the scene first, or move the file to this computer",
    }
}

impl Blender {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let folder = aether_build::user_folder();
        let found = find_blender().map(|p| p.to_string_lossy().into_owned());
        Self { link: BlenderLink::new(folder.as_deref(), wake), found }
    }

    /// Lets the add-on connect or stops that. Returns a message, and whether it is an error.
    pub fn set(&mut self, is_on: bool) -> (String, bool) {
        if !is_on {
            self.link.stop();
            return ("Blender link stopped".to_owned(), false);
        }
        match self.link.start(BlenderLink::DEFAULT_PORT) {
            Ok(()) => {
                let port = self.link.port().unwrap_or_default();
                (format!("Blender can connect on 127.0.0.1, port {port}"), false)
            }
            Err(error) => (format!("Could not start the Blender link: {error}"), true),
        }
    }

    pub fn status(&self, bus: &CommandBus, scene_file: Option<&Path>) -> BlenderStatus {
        let sources = self.link.sources();
        let files = bus.scene().links().filter_map(|(link, asset)| {
            let source = asset.link.source.as_ref()?;
            let state = sources.state(&asset.link, scene_file);
            Some(LinkedFile {
                link,
                name: asset.name.clone(),
                path: source.path.clone(),
                state: describe(state),
                is_changed: state == FileState::Changed,
                is_blend: is_blend(&source.path),
            })
        });
        BlenderStatus {
            available: true,
            port: self.link.port(),
            listener: self.link.listener(),
            last: self.link.last().cloned(),
            conflicts: self.link.conflicts().cloned().collect(),
            files: files.collect(),
            reading: sources.is_reading().map(str::to_owned),
            program: sources.program().map(|p| p.to_string_lossy().into_owned()),
            found_program: self.found.clone(),
        }
    }
}
