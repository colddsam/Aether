//! Drives the real interface with synthetic pointer and keyboard input, one frame at a time,
//! running queued actions through a command bus as the application does.

use aether_core::glam::Vec3;
use aether_core::*;
use aether_render::FrameStats;
use aether_ui::*;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, pos2, vec2};

struct Harness {
    ctx: egui::Context,
    ui: EditorUi,
    state: EditorState,
    bus: CommandBus,
    time: f64,
    /// Actions other than commands, for the test to check.
    other: Vec<UiAction>,
    /// Text drawn in the latest frame, with its position.
    texts: Vec<(String, Rect)>,
}

impl Harness {
    fn new() -> Self {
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
        };
        harness.frames(3);
        harness
    }

    fn spawn(&mut self, entity: EntityDesc) -> EntityId {
        self.bus.dispatch(CommandSource::Editor, EngineCommand::spawn(entity)).unwrap().created[0]
    }

    fn frame(&mut self, mut events: Vec<Event>, modifiers: Modifiers) {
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
        let mut output = self.ctx.run_ui(input, |ui| {
            let context = UiContext {
                bus,
                stats: FrameStats::default(),
                frame_times: &frame_times,
                viewport_texture: egui::TextureId::default(),
                mcp: &mcp,
                play: PlayState::Stopped,
                play_seconds: 0.0,
                file_name: "Untitled",
                adapter: "test",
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
                    if let Ok(report) =
                        self.bus.dispatch_gesture(CommandSource::Editor, command, gesture)
                        && let Some(&first) = report.created.first()
                    {
                        self.state.selection = Some(first);
                    }
                }
                other => self.other.push(other),
            }
        }
    }

    fn frames(&mut self, count: usize) {
        (0..count).for_each(|_| self.frame(Vec::new(), Modifiers::NONE));
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
        let modifiers = Modifiers::NONE;
        self.frame(vec![Event::PointerButton { pos, button, pressed, modifiers }], modifiers);
    }

    fn move_to(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
    }

    fn click(&mut self, pos: Pos2) {
        self.move_to(pos);
        self.button(pos, PointerButton::Primary, true);
        self.button(pos, PointerButton::Primary, false);
        self.frames(1);
    }

    fn drag(&mut self, from: Pos2, to: Pos2, button: PointerButton) {
        self.move_to(from);
        self.button(from, button, true);
        for i in 1..=10 {
            self.move_to(from.lerp(to, i as f32 / 10.0));
        }
        self.button(to, button, false);
        self.frames(1);
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let event =
            |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![event(true)], modifiers);
        self.frame(vec![event(false)], Modifiers::NONE);
    }

    /// The leftmost match: the outliner's, for a name the inspector shows as well.
    fn find(&self, text: &str) -> Option<Pos2> {
        let matches = self.texts.iter().filter(|(t, _)| t == text);
        matches.map(|(_, r)| r.center()).min_by(|a, b| a.x.total_cmp(&b.x))
    }

    fn at(&self, text: &str) -> Pos2 {
        self.find(text).unwrap_or_else(|| panic!("{text:?} is not on screen: {:?}", self.texts))
    }

    fn click_text(&mut self, text: &str) {
        self.click(self.at(text));
    }

    /// Screen position of a world point, assuming the default panel layout.
    fn project(&self, world: Vec3) -> Pos2 {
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

fn cube() -> EntityDesc {
    EntityDesc::mesh(Primitive::Cube, Material::default())
}

const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };

#[test]
fn clicking_the_viewport_selects_and_deselects() {
    let mut h = Harness::new();
    let at = Vec3::new(1.5, 0.5, 0.0);
    let id = h.spawn(cube().at(Transform::from_translation(at)));
    h.click(h.project(at));
    assert_eq!(h.state.selection, Some(id));
    h.click(h.project(Vec3::new(-3.0, 0.0, 1.0)));
    assert_eq!(h.state.selection, None);
}

#[test]
fn dragging_a_gizmo_axis_is_one_undo_step() {
    let mut h = Harness::new();
    let id = h.spawn(cube());
    h.state.selection = Some(id);
    h.frames(1);
    let start = h.bus.undo_depth();
    // The X arrow is 92 pixels long: grab it at about 60.
    let origin = h.project(Vec3::ZERO);
    let along = (h.project(Vec3::X) - origin).normalized();
    h.drag(origin + along * 60.0, origin + along * 200.0, PointerButton::Primary);
    let moved = h.bus.scene().transform(id).unwrap().translation;
    assert!(moved.x > 0.8 && moved.y.abs() < 1e-3 && moved.z.abs() < 1e-3, "{moved}");
    assert_eq!(h.bus.undo_depth(), start + 1);
    assert_eq!(h.state.selection, Some(id), "a drag is not a click");
    h.key(Key::Z, CTRL);
    assert_eq!(h.bus.scene().transform(id).unwrap().translation, Vec3::ZERO);
    h.key(Key::Y, CTRL);
    assert_eq!(h.bus.scene().transform(id).unwrap().translation, moved);
}

#[test]
fn assets_can_be_dropped_into_the_viewport() {
    let mut h = Harness::new();
    let target = Vec3::new(1.0, 0.0, 1.0);
    h.drag(h.at("Sphere"), h.project(target), PointerButton::Primary);
    let id = h.state.selection.expect("the new entity is selected");
    let sphere = h.bus.scene().transform(id).unwrap().translation;
    assert!(sphere.abs_diff_eq(target + Vec3::Y * 0.5, 0.05), "{sphere}");
}

#[test]
fn camera_moves_without_touching_the_scene() {
    let mut h = Harness::new();
    let center = h.project(h.state.camera.focus);
    let before = h.state.camera;
    h.drag(center, center + vec2(80.0, 30.0), PointerButton::Middle);
    assert_ne!(h.state.camera.yaw, before.yaw);
    assert_eq!(h.state.camera.focus, before.focus);
    let eye = h.state.camera.eye();
    h.drag(center, center + vec2(80.0, 30.0), PointerButton::Secondary);
    assert!(h.state.camera.eye().abs_diff_eq(eye, 1e-3));
    assert_eq!(h.bus.revision(), 0);
}

#[test]
fn outliner_selects_and_reparents() {
    let mut h = Harness::new();
    let a = h.spawn(cube().named("Alpha"));
    let b = h.spawn(cube().named("Beta"));
    h.frames(2);
    h.click_text("Beta");
    assert_eq!(h.state.selection, Some(b));
    h.drag(h.at("Beta"), h.at("Alpha"), PointerButton::Primary);
    assert_eq!(h.bus.scene().parent(b), Some(a));
    // Parents cannot be dropped on their own children.
    h.frames(1);
    h.drag(h.at("Alpha"), h.at("Beta"), PointerButton::Primary);
    assert_eq!(h.bus.scene().parent(a), None);
}

#[test]
fn shortcuts_edit_the_selection_but_not_while_typing() {
    let mut h = Harness::new();
    let id = h.spawn(cube().named("Alpha"));
    h.state.selection = Some(id);
    h.frames(2);
    h.key(Key::D, CTRL);
    assert_eq!(h.bus.scene().len(), 2);
    h.click_text("Search");
    h.key(Key::Delete, Modifiers::NONE);
    assert_eq!(h.bus.scene().len(), 2, "Delete belongs to the text field");
    h.key(Key::Escape, Modifiers::NONE);
    h.key(Key::Delete, Modifiers::NONE);
    assert_eq!(h.bus.scene().len(), 1);
}

#[test]
fn inspector_slider_drag_is_one_undo_step() {
    let mut h = Harness::new();
    let id = h.spawn(cube());
    h.state.selection = Some(id);
    h.frames(2);
    let depth = h.bus.undo_depth();
    let label = h.at("Metallic");
    let track = pos2(label.x + 90.0, label.y);
    h.drag(track, track + vec2(60.0, 0.0), PointerButton::Primary);
    assert!(h.bus.scene().material(id).unwrap().metallic > 0.2);
    assert_eq!(h.bus.undo_depth(), depth + 1);
}

#[test]
fn unsaved_changes_prompt_reports_the_answer() {
    let mut h = Harness::new();
    for (button, expected) in [
        ("Save", Some(UiAction::SaveThen(PendingStep::NewScene))),
        ("Don't save", Some(UiAction::DiscardThen(PendingStep::NewScene))),
        ("Cancel", None),
    ] {
        h.state.confirm = Some(PendingStep::NewScene);
        h.frames(3);
        h.other.clear();
        h.click_text(button);
        assert_eq!(h.other.pop(), expected);
        assert_eq!(h.state.confirm, None);
    }
}

#[test]
fn every_mode_and_play_button_work() {
    let mut h = Harness::new();
    h.click_text("3D Studio");
    assert!(h.find("Go to Manual mode").is_some());
    h.click_text("Agent-First");
    h.frames(2);
    assert!(h.find("Agent activity").is_some() && h.find("Viewport").is_some());
    h.click_text("Manual");
    let play = h.texts.iter().find(|(t, _)| t.ends_with("Play")).unwrap().1.center();
    h.click(play);
    assert_eq!(h.other, [UiAction::SetPlay(PlayState::Playing)]);
    let top = h.at("Viewport").y;
    assert!(top < 70.0, "the top bar stays one row high, but panels start at {top}");
}
