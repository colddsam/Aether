//! Drives the real interface with synthetic pointer and keyboard input, one frame at a time,
//! running queued actions through a command bus as the application does.
#![allow(dead_code, reason = "each test file uses a part")]

use aether_animation::Animations;
use aether_core::glam::Vec3;
use aether_core::*;
use aether_physics::Physics;
use aether_render::{FrameStats, MemoryUse, PassTime};
use aether_script::Scripts;
use aether_ui::*;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, pos2, vec2};

pub struct Harness {
    pub ctx: egui::Context,
    pub ui: EditorUi,
    pub state: EditorState,
    pub bus: CommandBus,
    pub time: f64,
    /// Actions other than commands, for the test to check.
    pub other: Vec<UiAction>,
    /// Text drawn in the latest frame, with its position.
    pub texts: Vec<(String, Rect)>,
    /// What the renderer claims to have measured.
    pub stats: FrameStats,
    pub pass_times: Option<Vec<PassTime>>,
    pub memory: [MemoryUse; 6],
    pub scripts: Scripts,
    pub physics: Physics,
    pub animations: Animations,
    pub play: PlayState,
    pub model_export: Option<ModelExport<'static>>,
    pub export: Option<ExportView>,
    pub lab: Option<LabView>,
    pub blender: BlenderStatus,
}

impl Harness {
    pub fn new() -> Self {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let mut harness = Self {
            ctx,
            ui: EditorUi::default(),
            state: EditorState::default(),
            bus: CommandBus::default(),
            time: 0.0,
            other: Vec::new(),
            texts: Vec::new(),
            stats: FrameStats::default(),
            pass_times: None,
            memory: Default::default(),
            scripts: Scripts::default(),
            physics: Physics::default(),
            animations: Animations::default(),
            play: PlayState::Stopped,
            model_export: None,
            export: None,
            lab: None,
            blender: BlenderStatus::default(),
        };
        harness.frames(3);
        harness
    }

    pub fn spawn(&mut self, entity: EntityDesc) -> EntityId {
        self.bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap().created[0]
    }

    pub fn frame(&mut self, mut events: Vec<Event>, modifiers: Modifiers) {
        events.insert(0, Event::ModifiersChanged(modifiers));
        self.time += 1.0 / 60.0;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1500.0, 900.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let Self { ui: editor, state, bus, .. } = self;
        let frame_times = FrameTimes::default();
        let mcp = McpStatus::default();
        let blender = self.blender.clone();
        let mut output = self.ctx.run_ui(input, |ui| {
            let context = UiContext {
                bus,
                stats: self.stats,
                pass_times: self.pass_times.as_deref(),
                cpu_milliseconds: 0.5,
                memory: self.memory,
                frame_times: &frame_times,
                viewport_texture: egui::TextureId::default(),
                mcp: &mcp,
                blender: &blender,
                play: self.play,
                play_seconds: 0.0,
                file_name: "Untitled",
                adapter: "test",
                scripts: &self.scripts,
                physics: &self.physics,
                animations: &self.animations,
                graph_error: None,
                model_export: self.model_export,
                export: self.export.as_ref(),
                lab: self.lab.as_ref(),
            };
            editor.show(ui, state, &context);
        });
        // Nothing is painted, so texture uploads are not needed.
        output.textures_delta.clear();
        self.texts.clear();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut self.texts);
        }
        for action in std::mem::take(&mut self.state.actions) {
            match action {
                UiAction::Command { command, gesture, .. } => {
                    let source = CommandSource::Editor;
                    let _ = self.state.dispatch(&mut self.bus, source, *command, gesture);
                }
                UiAction::CancelGesture(gesture) => self.bus.cancel_gesture(gesture).unwrap(),
                other => self.other.push(other),
            }
        }
        self.scripts.check(&mut self.bus);
    }

    pub fn frames(&mut self, count: usize) {
        (0..count).for_each(|_| self.frame(Vec::new(), Modifiers::NONE));
    }

    /// Runs frames until no automatic weights are on their way.
    pub fn wait_for_weights(&mut self) {
        let start = std::time::Instant::now();
        loop {
            self.frames(2);
            if !self.texts.iter().any(|(text, _)| text == "Finding weights") {
                // Commands run after a frame is drawn, so the next one shows what they did.
                self.frames(1);
                return;
            }
            assert!(start.elapsed().as_secs() < 30, "weights take too long");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Presses or releases a button.
    pub fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
        let modifiers = Modifiers::NONE;
        self.frame(vec![Event::PointerButton { pos, button, pressed, modifiers }], modifiers);
    }

    pub fn click_with(&mut self, pos: Pos2, button: PointerButton, modifiers: Modifiers) {
        self.frame(vec![Event::PointerMoved(pos)], modifiers);
        for pressed in [true, false] {
            let event = Event::PointerButton { pos, button, pressed, modifiers };
            self.frame(vec![event], modifiers);
        }
        self.frames(1);
    }

    pub fn move_to(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
    }

    pub fn click(&mut self, pos: Pos2) {
        self.move_to(pos);
        self.button(pos, PointerButton::Primary, true);
        self.button(pos, PointerButton::Primary, false);
        self.frames(1);
    }

    pub fn drag(&mut self, from: Pos2, to: Pos2, button: PointerButton) {
        self.move_to(from);
        self.button(from, button, true);
        for i in 1..=10 {
            self.move_to(from.lerp(to, i as f32 / 10.0));
        }
        self.button(to, button, false);
        self.frames(1);
    }

    pub fn key(&mut self, key: Key, modifiers: Modifiers) {
        let event =
            |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![event(true)], modifiers);
        self.frame(vec![event(false)], Modifiers::NONE);
    }

    /// The leftmost match: the outliner's, for a name the inspector shows as well.
    pub fn find(&self, text: &str) -> Option<Pos2> {
        let matches = self.texts.iter().filter(|(t, _)| t == text);
        matches.map(|(_, r)| r.center()).min_by(|a, b| a.x.total_cmp(&b.x))
    }

    pub fn at(&self, text: &str) -> Pos2 {
        self.find(text).unwrap_or_else(|| panic!("{text:?} is not on screen: {:?}", self.texts))
    }

    pub fn click_text(&mut self, text: &str) {
        self.click(self.at(text));
    }

    /// Screen position of a world point, assuming the default panel layout.
    pub fn project(&self, world: Vec3) -> Pos2 {
        let size = self.state.viewport_pixels.map(|v| v as f32);
        let ndc = self.state.camera.view().view_proj(size[0] / size[1]).project_point3(world);
        let tab = self.texts.iter().find(|(t, _)| t == "Viewport").unwrap().1;
        // The viewport starts at the left edge of its tab, right below the tab bar.
        let origin = pos2(tab.left() - 8.0, tab.center().y + 14.0);
        origin + vec2((ndc.x * 0.5 + 0.5) * size[0], (0.5 - ndc.y * 0.5) * size[1])
    }
}

fn collect_text(shape: &Shape, out: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Text(t) => out.push((t.galley.text().to_owned(), t.visual_bounding_rect())),
        Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_text(s, out)),
        _ => {}
    }
}

pub fn cube() -> EntityDesc {
    EntityDesc::mesh(Primitive::Cube, Material::default())
}

pub const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
