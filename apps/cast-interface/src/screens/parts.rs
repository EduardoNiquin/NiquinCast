//! The parts that the pages are made of.

use std::time::Duration;

use cast_core::going::Going;
use eframe::egui::{
    Button, Color32, Frame, Key, Margin, Response, RichText, Stroke, TextEdit, Ui, Vec2, WidgetInfo,
};

use crate::look::{Colours, strong};
use crate::words::Words;

pub(super) fn colours(ui: &Ui) -> &'static Colours {
    Colours::of(ui.theme())
}

/// Things that belong together.
pub(super) fn card<R>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
    let colours = colours(ui);
    let frame = Frame::new()
        .fill(colours.card)
        .stroke(Stroke::new(1.0, colours.line))
        .corner_radius(8)
        .inner_margin(Margin::same(16));
    let shown = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        contents(ui)
    });
    shown.inner
}

/// What a part of a page is about.
pub(super) fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(strong(16.0)));
}

/// What is read second.
pub(super) fn note(ui: &mut Ui, text: &str) {
    let faded = colours(ui).faded;
    ui.label(RichText::new(text).size(13.0).color(faded));
}

/// What went wrong.
pub(super) fn wrong(ui: &mut Ui, text: &str) {
    let colour = colours(ui).wrong;
    ui.label(RichText::new(text).color(colour));
}

/// By which way a stream goes, and what keeps it from a shorter one.
pub(super) fn way(ui: &mut Ui, going: &Going, words: &Words) {
    note(ui, (words.goes_by)(going.by));
    if going.misses_a_path() {
        ui.label(words.no_path);
    }
}

/// `time` for a person: in milliseconds, of which there is always one.
pub(super) fn in_millis(time: Duration) -> u64 {
    let rounded = (time + Duration::from_micros(500)).as_millis();
    u64::try_from(rounded).unwrap_or(u64::MAX).max(1)
}

/// The one thing to do. At most one in a card is one.
pub(super) fn main_button(ui: &mut Ui, text: &str) -> Response {
    let colours = colours(ui);
    let text = RichText::new(text)
        .font(strong(15.0))
        .color(colours.on_accent);
    ui.add(Button::new(text).fill(colours.accent))
}

/// Has a button that says `short` be known as `full` to who cannot see
/// beside what it is.
pub(super) fn known_as(button: Response, full: &str) -> Response {
    let role = eframe::egui::accesskit::Role::Button;
    button.widget_info(|| WidgetInfo::labeled(role, button.enabled(), full));
    button
}

/// A line to type in, with what it is for above it.
pub(super) fn field(ui: &mut Ui, label: &str, text: &mut String, width: f32) -> Response {
    let label = ui.label(label);
    ui.add(TextEdit::singleline(text).desired_width(width))
        .labelled_by(label.id)
}

/// A line that is too long for one, all of which is to be seen.
pub(super) fn long_field(ui: &mut Ui, label: &str, text: &mut String) -> Response {
    let label = ui.label(label);
    let edit = TextEdit::multiline(text).desired_rows(2);
    ui.add(edit.desired_width(f32::INFINITY))
        .labelled_by(label.id)
}

/// Puts the keyboard into `first`, the first field of something that was
/// opened just now. Not in the moment in which it leaves that field: whether it
/// [was entered](was_entered) could not be told any more.
pub(super) fn begin_in(ui: &Ui, first: &Response) {
    if ui.memory(|memory| memory.focused().is_none()) && !first.lost_focus() {
        first.request_focus();
    }
}

/// Whether the user has finished typing in `field` with the key that says so.
pub(super) fn was_entered(ui: &Ui, field: &Response) -> bool {
    field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
}

/// A dot that is full or hollow, for something that is so or not.
pub(super) fn dot(ui: &mut Ui, colour: Color32, is_full: bool) {
    const RADIUS: f32 = 5.0;
    let size = Vec2::new(2.0 * RADIUS + 2.0, ui.spacing().interact_size.y);
    let (place, _) = ui.allocate_exact_size(size, eframe::egui::Sense::hover());
    let painter = ui.painter();
    if is_full {
        painter.circle_filled(place.center(), RADIUS, colour);
    } else {
        painter.circle_stroke(place.center(), RADIUS - 1.0, Stroke::new(2.0, colour));
    }
}
