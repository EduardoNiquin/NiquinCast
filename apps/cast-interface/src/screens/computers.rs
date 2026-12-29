//! The page of the computers that this one can show.

use eframe::egui::{RichText, Ui};

use super::Scene;
use super::parts::{
    begin_in, card, colours, field, in_millis, known_as, main_button, note, title, was_entered,
    way, wrong,
};
use crate::look::strong;
use crate::model::Model;
use crate::model::computers::{Adding, Computers, Editing, Entry, Form, Wrong};
use crate::settings::Settings;
use crate::words::Words;

const FIELD_WIDTH: f32 = 280.0;
const CODE_WIDTH: f32 = 140.0;

/// What the user did in a form.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Done {
    Nothing,
    Cancel,
    /// Add it, or keep what was changed.
    Accept,
    Forget,
}

pub(super) fn show(ui: &mut Ui, model: &mut Model, scene: &Scene<'_>) {
    let settings = model.preferences.settings();
    let computers = &mut model.computers;
    if let Form::Adding(adding) = &mut computers.form {
        match add(ui, adding, scene.words) {
            Done::Accept => computers.add(scene.machine),
            Done::Cancel => computers.cancel(),
            Done::Nothing | Done::Forget => {}
        }
        return;
    }
    let entries = match computers.entries() {
        Ok(entries) => entries,
        Err(trouble) => return wrong(ui, (scene.words.trouble)(trouble)),
    };
    if entries.is_empty() {
        card(ui, |ui| {
            title(ui, scene.words.no_computers);
            ui.label(scene.words.how_to_add);
            ui.add_space(8.0);
            if main_button(ui, scene.words.add_a_computer).clicked() {
                computers.begin_adding();
            }
        });
        return;
    }
    for entry in &entries {
        ui.push_id(&entry.address, |ui| {
            card(ui, |ui| show_entry(ui, computers, entry, settings, scene));
        });
    }
    ui.add_space(4.0);
    if ui.button(scene.words.add_a_computer).clicked() {
        computers.begin_adding();
    }
}

/// One computer of the list, or what the user changes of it.
fn show_entry(
    ui: &mut Ui,
    computers: &mut Computers,
    entry: &Entry,
    settings: &Settings,
    scene: &Scene<'_>,
) {
    let words = scene.words;
    title(ui, entry.title());
    if entry.name.is_some() {
        note(ui, &entry.address);
    }
    if let Form::Editing(editing) = &mut computers.form
        && editing.address == entry.address
    {
        match edit(ui, editing, entry.title(), words) {
            Done::Accept => computers.rename(scene.machine),
            Done::Forget => computers.forget(scene.machine),
            Done::Cancel => computers.cancel(),
            Done::Nothing => {}
        }
        return;
    }
    if let Some(trouble) = entry.trouble {
        wrong(ui, (words.trouble)(trouble));
    }
    if entry.is_running {
        let open = colours(ui).open;
        ui.label(RichText::new(words.is_open).color(open));
        if let Some(watched) = &entry.watched {
            way(ui, &watched.going, words);
            if let Some(latency) = watched.latency {
                note(ui, &(words.picture_takes)(in_millis(latency)));
            }
        }
        return;
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let full = |what: &str| (words.of_computer)(what, entry.title());
        let connect = main_button(ui, words.connect);
        if known_as(connect, &full(words.connect)).clicked() {
            computers.connect(scene.machine, settings, &entry.address, false);
        }
        let full_screen = ui.button(words.full_screen);
        if known_as(full_screen, &full(words.full_screen)).clicked() {
            computers.connect(scene.machine, settings, &entry.address, true);
        }
        let change = ui.button(words.change);
        if known_as(change, &full(words.change)).clicked() {
            computers.begin_editing(entry);
        }
    });
}

/// The computer that is to be called something else, or forgotten.
fn edit(ui: &mut Ui, editing: &mut Editing, called: &str, words: &Words) -> Done {
    ui.add_space(4.0);
    if editing.is_forgetting {
        ui.label(RichText::new((words.forget_computer)(called)).font(strong(15.0)));
        note(ui, words.forget_computer_note);
        let answer = ui.horizontal(|ui| {
            if ui.button(words.yes_forget).clicked() {
                Done::Forget
            } else if ui.button(words.no_keep).clicked() {
                Done::Cancel
            } else {
                Done::Nothing
            }
        });
        return answer.inner;
    }
    let name = field(ui, words.name_if_any, &mut editing.name, FIELD_WIDTH);
    begin_in(ui, &name);
    let was_entered = was_entered(ui, &name);
    let answer = ui.horizontal(|ui| {
        if main_button(ui, words.save).clicked() || was_entered {
            return Done::Accept;
        }
        if ui.button(words.cancel).clicked() {
            return Done::Cancel;
        }
        if ui.button(words.forget).clicked() {
            editing.is_forgetting = true;
        }
        Done::Nothing
    });
    answer.inner
}

/// The computer that is to be added.
fn add(ui: &mut Ui, adding: &mut Adding, words: &Words) -> Done {
    card(ui, |ui| {
        title(ui, words.add_a_computer);
        ui.label(words.how_to_add);
        ui.add_space(8.0);
        let is_pairing = adding.is_pairing();
        let entered = ui.add_enabled_ui(!is_pairing, |ui| {
            let address = field(ui, words.address, &mut adding.address, FIELD_WIDTH);
            begin_in(ui, &address);
            if adding.wrong == Some(Wrong::Address) {
                wrong(ui, words.wrong_address);
            } else {
                note(ui, words.address_note);
            }
            ui.add_space(4.0);
            let code = field(ui, words.code, &mut adding.code, CODE_WIDTH);
            if adding.wrong == Some(Wrong::Code) {
                wrong(ui, words.wrong_code);
            }
            ui.add_space(4.0);
            let name = field(ui, words.name_if_any, &mut adding.name, FIELD_WIDTH);
            [address, code, name]
                .iter()
                .any(|field| was_entered(ui, field))
        });
        if let Some(Wrong::Trouble(trouble)) = adding.wrong {
            ui.add_space(4.0);
            wrong(ui, (words.trouble)(trouble));
        }
        ui.add_space(8.0);
        let answer = ui.horizontal(|ui| {
            let add = ui.add_enabled_ui(!is_pairing, |ui| main_button(ui, words.add).clicked());
            if add.inner || entered.inner {
                return Done::Accept;
            }
            if ui.button(words.cancel).clicked() {
                return Done::Cancel;
            }
            if is_pairing {
                ui.label(words.pairing);
            }
            Done::Nothing
        });
        answer.inner
    })
}
