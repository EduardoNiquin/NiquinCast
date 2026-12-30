//! How what the interface knows is drawn, and what its buttons do.
//!
//! What is shown when is for the [model](crate::model) to say.

mod computers;
mod parts;
mod screen;
mod settings;
mod this_computer;
mod unattended;

use cast_updates::Version;
use eframe::egui::{
    Align, Button, CentralPanel, Frame, Layout, Margin, Panel, RichText, ScrollArea, Ui,
};

use self::parts::colours;
use crate::look;
use crate::machine::Machine;
use crate::model::{Model, Page};
use crate::words::Words;

/// How wide the list of the pages is.
const PAGES_WIDTH: f32 = 184.0;
/// How wide a page gets, at the most. Longer lines are hard to read.
const PAGE_WIDTH: f32 = 580.0;

/// What a page is drawn from, and acts upon.
pub(crate) struct Scene<'a> {
    pub(crate) machine: &'a dyn Machine,
    pub(crate) words: &'a Words,
    /// Where the logs are, for the user to find them.
    pub(crate) logs: &'a str,
}

/// Draws the whole window.
pub(crate) fn show(ui: &mut Ui, model: &mut Model, scene: &Scene<'_>) {
    let colours = colours(ui);
    let pages = Frame::new()
        .fill(colours.card)
        .inner_margin(Margin::symmetric(12, 16));
    Panel::left("pages")
        .frame(pages)
        .resizable(false)
        .exact_size(PAGES_WIDTH)
        .show(ui, |ui| {
            for page in Page::ALL {
                if page_button(ui, scene.words, page, model.page == page) {
                    model.page = page;
                }
            }
            if let Some(version) = model.newer_version() {
                let at_the_bottom = Layout::bottom_up(Align::Min);
                ui.with_layout(at_the_bottom, |ui| newer_version(ui, scene.words, version));
            }
        });
    let page = Frame::new().fill(colours.back);
    CentralPanel::default().frame(page).show(ui, |ui| {
        // One place to scroll to for each page.
        ScrollArea::vertical()
            .id_salt(model.page as u8)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Inside, so that the bar to scroll with is at the very edge.
                let margin = Frame::new().inner_margin(Margin::symmetric(28, 24));
                margin.show(ui, |ui| show_page(ui, model, scene));
            });
    });
}

fn show_page(ui: &mut Ui, model: &mut Model, scene: &Scene<'_>) {
    ui.set_max_width(PAGE_WIDTH.min(ui.available_width()));
    ui.heading(title(scene.words, model.page));
    ui.add_space(8.0);
    match model.page {
        Page::Computers => computers::show(ui, model, scene),
        Page::ThisComputer => this_computer::show(ui, model, scene),
        Page::Settings => settings::show(ui, model, scene),
    }
}

fn title(words: &Words, page: Page) -> &'static str {
    match page {
        Page::Computers => words.computers,
        Page::ThisComputer => words.this_computer,
        Page::Settings => words.settings,
    }
}

/// The button that turns to `page`. Says whether it was pressed.
fn page_button(ui: &mut Ui, words: &Words, page: Page, is_seen: bool) -> bool {
    let colours = colours(ui);
    let mut text = RichText::new(title(words, page)).color(colours.ink);
    let mut fill = colours.card;
    if is_seen {
        text = text.font(look::strong(15.0));
        fill = colours.under_pointer;
    }
    let button = Button::selectable(is_seen, text).fill(fill);
    let across = Layout::top_down_justified(Align::Min);
    ui.with_layout(across, |ui| ui.add(button).clicked()).inner
}

/// That there is a newer `version`, and where. From the bottom up.
fn newer_version(ui: &mut Ui, words: &Words, version: Version) {
    ui.hyperlink_to(words.see_newer_version, version.page());
    ui.label((words.newer_version)(version));
}

#[cfg(test)]
mod tests;
