//! The keys of a clip along its time, at the lower end of the viewport.

use aether_core::asset::rig::Clip;
use aether_core::dcc::rigging::{Chosen, ClipEdit, chosen_times};
use aether_core::{EngineCommand, RigId};
use egui::{
    Align2, Button, Color32, DragValue, FontId, Rect, Response, Sense, Stroke, Ui, pos2, vec2,
};

use crate::state::EditorState;
use crate::theme;

/// Keys that are made here are at whole frames.
pub(crate) const FRAMES: f32 = 30.0;
const HEIGHT: f32 = 64.0;
/// Room at both ends, so that the first and the last key can be taken hold of.
const EDGE: f32 = 8.0;

/// The moment that is worked on.
pub(crate) struct Times {
    pub seconds: f32,
    pub running: bool,
    /// The timeline has at least this many seconds.
    pub length: f32,
    /// Keys that are dragged along the timeline: the gesture, and where they were.
    pub moving: Option<(u64, f32)>,
    /// Where the timeline covers the viewport.
    pub covered: Rect,
}

impl Default for Times {
    fn default() -> Self {
        Self { seconds: 0.0, running: false, length: 2.0, moving: None, covered: Rect::NOTHING }
    }
}

impl Times {
    /// Returns whether that is another moment.
    pub fn go_to(&mut self, seconds: f32) -> bool {
        let seconds = (seconds.max(0.0) * FRAMES).round() / FRAMES;
        std::mem::replace(&mut self.seconds, seconds) != seconds
    }

    pub fn end(&self, clip: Option<&Clip>) -> f32 {
        clip.map_or(0.0, Clip::seconds).max(self.length)
    }

    pub fn play_or_pause(&mut self) {
        self.running = !self.running;
        if !self.running {
            self.go_to(self.seconds);
        }
    }
}

/// What the timeline shows.
pub(crate) struct Track<'a> {
    pub rig: RigId,
    pub clip: &'a Clip,
    pub number: u32,
    /// Keys that stand out.
    pub marked: Chosen<'a>,
    /// Movement is being recorded.
    pub records: bool,
}

/// `times` finds the moment in the state.
pub(crate) fn show(
    ui: &mut Ui,
    state: &mut EditorState,
    times: impl Fn(&mut EditorState) -> &mut Times,
    of: &Track<'_>,
    rect: Rect,
) {
    if rect.height() <= 160.0 {
        return;
    }
    let area = Rect::from_min_max(
        pos2(rect.left() + 10.0, rect.bottom() - 10.0 - HEIGHT),
        pos2(rect.right() - 10.0, rect.bottom() - 10.0),
    );
    times(state).covered = area;
    ui.painter_at(rect).rect_filled(area, 6.0, Color32::from_black_alpha(200));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let builder = egui::UiBuilder::new().max_rect(area.shrink(8.0)).layout(layout);
    ui.scope_builder(builder, |ui| {
        let label = if times(state).running { "Pause" } else { "Play" };
        if ui.add(Button::new(label).min_size(vec2(52.0, 24.0))).clicked() {
            times(state).play_or_pause();
        }
        let mut end = times(state).end(Some(of.clip));
        let track = vec2((ui.available_width() - 76.0).max(40.0), HEIGHT - 16.0);
        let (track, response) = ui.allocate_exact_size(track, Sense::click_and_drag());
        let field = DragValue::new(&mut end).speed(0.05).range(0.1..=600.0).max_decimals(2);
        if ui.add(field.suffix(" s")).on_hover_text("Length of the timeline").changed() {
            times(state).length = end;
        }
        scrub(ui, state, &times, of, track, &response);
        draw(ui, times(state), of, track, end);
    });
}

fn x_of(track: Rect, end: f32, seconds: f32) -> f32 {
    track.left() + EDGE + seconds / end * (track.width() - 2.0 * EDGE)
}

fn scrub(
    ui: &Ui,
    state: &mut EditorState,
    times: &impl Fn(&mut EditorState) -> &mut Times,
    of: &Track<'_>,
    track: Rect,
    response: &Response,
) {
    let (origin, held) = ui.input(|i| (i.pointer.press_origin(), i.pointer.primary_down()));
    if !held {
        times(state).moving = None;
    }
    let Some(pointer) = response.interact_pointer_pos() else { return };
    let end = times(state).end(Some(of.clip));
    let share = (pointer.x - track.left() - EDGE) / (track.width() - 2.0 * EDGE).max(1.0);
    let seconds = share.clamp(0.0, 1.0) * end;
    if response.drag_started()
        && let Some(origin) = origin
        && origin.y > track.center().y
    {
        // Below the middle are the keys.
        let far = |time: &f32| (x_of(track, end, *time) - origin.x).abs();
        let keys = chosen_times(of.clip, Chosen::default());
        let nearest = keys.into_iter().min_by(|a, b| far(a).total_cmp(&far(b)));
        if let Some(from) = nearest.filter(|t| far(t) < 7.0) {
            times(state).moving = Some((state.new_gesture(), from));
        }
    }
    let now = times(state);
    now.running = false;
    now.go_to(seconds);
    if let Some((gesture, from)) = now.moving {
        let edit = ClipEdit::MoveKeys {
            clip: of.number,
            from,
            to: now.seconds,
            bones: Vec::new(),
            shapes: Vec::new(),
            settings: Vec::new(),
        };
        let edits = vec![edit];
        state.gesture_command(EngineCommand::EditClips { id: of.rig, edits }, gesture);
    }
}

fn draw(ui: &Ui, times: &Times, of: &Track<'_>, track: Rect, end: f32) {
    let painter = ui.painter_at(track);
    let line = track.top() + 18.0;
    let faint = Stroke::new(1.0, theme::BORDER);
    painter.hline(track.x_range().shrink(EDGE), line, faint);
    // Not more names than there is room for.
    let steps = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 120.0];
    let width = track.width() / end;
    let step = steps.into_iter().find(|s| s * width > 44.0).unwrap_or(300.0);
    for i in 0..=(end / step) as u32 {
        let time = i as f32 * step;
        let x = x_of(track, end, time);
        painter.vline(x, line - 4.0..=line, faint);
        let text = format!("{time:.2}").trim_end_matches('0').trim_end_matches('.').to_owned();
        let at = pos2(x, line - 5.0);
        painter.text(at, Align2::CENTER_BOTTOM, text, FontId::proportional(10.0), theme::TEXT_WEAK);
    }
    let y = track.bottom() - 10.0;
    for (chosen, color, size) in
        [(Chosen::default(), theme::TEXT_WEAK, 3.0), (of.marked, theme::ACCENT, 4.0)]
    {
        for time in chosen_times(of.clip, chosen) {
            let center = pos2(x_of(track, end, time), y);
            painter.add(diamond(center, size, color, Stroke::NONE));
        }
    }
    let x = x_of(track, end, times.seconds);
    let color = if times.running && of.records { theme::BAD } else { theme::TEXT_STRONG };
    painter.vline(x, line - 2.0..=track.bottom(), Stroke::new(1.5, color));
}

/// The sign of a key.
pub(crate) fn diamond(
    center: egui::Pos2,
    size: f32,
    fill: Color32,
    stroke: impl Into<egui::epaint::PathStroke>,
) -> egui::Shape {
    let corner = |x: f32, y: f32| center + vec2(x, y) * size;
    let shape = vec![corner(0.0, -1.4), corner(1.4, 0.0), corner(0.0, 1.4), corner(-1.4, 0.0)];
    egui::Shape::convex_polygon(shape, fill, stroke)
}
