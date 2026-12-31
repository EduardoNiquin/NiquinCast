//! The page of the computers that this one can show.

use cast_identity::Rights;
use eframe::egui::{RichText, Ui};

use super::Scene;
use super::parts::{
    begin_in, card, colours, field, in_millis, known_as, main_button, note, title, was_entered,
    way, wrong,
};
use crate::look::strong;
use crate::model::Model;
use crate::model::computers::{Adding, Computers, Editing, Entry, Form, Wrong};
use crate::model::this_computer::ThisComputer;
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
    let settings = model.preferences.settings().clone();
    let Model {
        computers,
        this_computer,
        ..
    } = model;
    if let Form::Adding(adding) = &mut computers.form {
        match add(ui, adding, scene.words) {
            Done::Accept => computers.add(scene.machine, settings.server.as_ref()),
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
            card(ui, |ui| {
                show_entry(ui, computers, this_computer, entry, &settings, scene);
            });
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
    this_computer: &mut ThisComputer,
    entry: &Entry,
    settings: &Settings,
    scene: &Scene<'_>,
) {
    let words = scene.words;
    title(ui, entry.title());
    if entry.name.is_some() {
        note(ui, &entry.address);
    }
    if let Some(at) = entry.server_at() {
        let how = if entry.has_address {
            words.found_through
        } else {
            words.found_only_through
        };
        note(ui, &how(at));
    }
    if let Form::Editing(editing) = &mut computers.form
        && editing.address == entry.address
    {
        let is_connected = this_computer.is_connected(entry.fingerprint);
        match edit(ui, editing, entry.title(), is_connected, words) {
            Done::Accept => computers.keep(scene.machine, this_computer),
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
            match &watched.going {
                Some(going) => way(ui, going, words),
                None => {
                    ui.label(words.stream_lost);
                }
            }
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
            computers.begin_editing(entry, this_computer.rights_of(entry.fingerprint));
        }
    });
}

/// The computer that is to be called something else, let in to this one, or
/// forgotten. If it `is_connected` to this one, other rights cut it off.
fn edit(
    ui: &mut Ui,
    editing: &mut Editing,
    called: &str,
    is_connected: bool,
    words: &Words,
) -> Done {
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
    let is_waiting = editing.is_waiting();
    let entered = ui.add_enabled_ui(!is_waiting, |ui| {
        let name = field(ui, words.name_if_any, &mut editing.name, FIELD_WIDTH);
        begin_in(ui, &name);
        ui.add_space(4.0);
        ui.label(words.may_here);
        ui.radio_value(&mut editing.may, None, words.may_nothing);
        for may in [Rights::Watch, Rights::Control] {
            ui.radio_value(&mut editing.may, Some(may), (words.may)(may));
        }
        was_entered(ui, &name)
    });
    if is_waiting {
        ui.label(words.asking_for_leave);
    } else if is_connected && editing.has_other_rights() {
        ui.label(words.saving_cuts_off);
    } else {
        note(ui, words.may_here_note);
    }
    if let Some(trouble) = editing.wrong {
        wrong(ui, (words.trouble)(trouble));
    }
    ui.add_space(4.0);
    let answer = ui.horizontal(|ui| {
        let save = ui.add_enabled_ui(!is_waiting, |ui| main_button(ui, words.save).clicked());
        if save.inner || entered.inner {
            return Done::Accept;
        }
        if ui.button(words.cancel).clicked() {
            return Done::Cancel;
        }
        if !is_waiting && ui.button(words.forget).clicked() {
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
        let needs_code = adding.known.is_none();
        let (how, where_from) = if needs_code {
            (words.how_to_add, words.address_note)
        } else {
            (words.how_to_add_known, words.address_known_note)
        };
        ui.label(how);
        ui.add_space(8.0);
        let is_pairing = adding.is_pairing();
        let entered = ui.add_enabled_ui(!is_pairing, |ui| {
            let address = field(ui, words.address, &mut adding.address, FIELD_WIDTH);
            begin_in(ui, &address);
            match &adding.wrong {
                Some(Wrong::Address) => wrong(ui, words.wrong_address),
                Some(Wrong::NoServer) => wrong(ui, words.needs_a_server),
                Some(Wrong::TakenBy(name)) => wrong(ui, &(words.address_taken)(name)),
                _ => note(ui, where_from),
            }
            ui.add_space(4.0);
            let mut fields = vec![address];
            if needs_code {
                fields.push(field(ui, words.code, &mut adding.code, CODE_WIDTH));
                if adding.wrong == Some(Wrong::Code) {
                    wrong(ui, words.wrong_code);
                }
                ui.add_space(4.0);
            }
            fields.push(field(ui, words.name_if_any, &mut adding.name, FIELD_WIDTH));
            fields.iter().any(|field| was_entered(ui, field))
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
