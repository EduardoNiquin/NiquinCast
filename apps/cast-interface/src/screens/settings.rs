//! The page of the settings, and of what this computer can do.

use cast_core::ability::Ability;
use cast_core::trouble::Trouble;
use cast_updates::Version;
use eframe::egui::{RichText, Ui};

use super::Scene;
use super::parts::{card, colours, field, known_as, long_field, note, title, wrong};
use super::this_computer::offer_to_restart;
use crate::look::strong;
use crate::model::Model;
use crate::model::computers::Computers;
use crate::model::preferences::{Check, Preferences};
use crate::words::Words;

const ADDRESS_WIDTH: f32 = 220.0;
const NUMBER_WIDTH: f32 = 80.0;

pub(super) fn show(ui: &mut Ui, model: &mut Model, scene: &Scene<'_>) {
    let words = scene.words;
    let Model {
        computers,
        preferences,
        this_computer,
        ..
    } = model;
    if let Some(trouble) = preferences.trouble {
        wrong(ui, (words.trouble)(trouble));
    }
    let draft = &mut preferences.draft;
    card(ui, |ui| {
        title(ui, words.picture_and_sound);
        ui.checkbox(&mut draft.sound, words.sound);
        ui.checkbox(&mut draft.vsync, words.vsync);
        note(ui, words.vsync_note);
    });
    card(ui, |ui| {
        title(ui, words.connection);
        long_field(ui, words.server, &mut draft.server);
        if draft.has_a_server_or_none() {
            note(ui, words.server_note);
        } else {
            wrong(ui, words.wrong_server);
        }
        if draft.has_no_server() {
            offer_servers(ui, computers, &mut draft.server, words);
        }
        ui.add_space(4.0);
        ui.checkbox(&mut draft.direct_path, words.direct);
        note(ui, words.direct_note);
        ui.add_space(4.0);
        field(ui, words.listen, &mut draft.listen, ADDRESS_WIDTH);
        if draft.has_an_address() {
            note(ui, words.listen_note);
        } else {
            wrong(ui, words.wrong_listen);
        }
        ui.add_space(4.0);
        field(ui, words.megabits, &mut draft.megabits, NUMBER_WIDTH);
        if draft.has_a_rate() {
            note(ui, words.megabits_note);
        } else {
            wrong(ui, words.wrong_megabits);
        }
        note(ui, &(words.log_is_in)(scene.logs));
    });
    card(ui, |ui| {
        title(ui, words.version);
        ui.label((words.own_version)(Version::that_runs()));
        ui.checkbox(&mut draft.look_for_updates, words.look_for_updates);
        note(ui, words.look_for_updates_note);
    });
    preferences.changed(scene.machine);
    if !offer_to_restart(ui, this_computer, preferences.settings(), scene) {
        note(ui, words.from_the_next_time);
    }
    ui.add_space(12.0);
    what_it_can_do(ui, preferences, scene);
}

/// The servers that other computers are found through, each of which this one
/// could have too: `own` is that of this computer, which has none.
fn offer_servers(ui: &mut Ui, computers: &Computers, own: &mut String, words: &Words) {
    let entries = computers.entries().unwrap_or_default();
    let mut offered = Vec::new();
    for entry in &entries {
        let (Some(server), Some(at)) = (&entry.server, entry.server_at()) else {
            continue;
        };
        if offered.contains(&server) {
            continue;
        }
        offered.push(server);
        ui.add_space(4.0);
        ui.label((words.server_of_another)(entry.title(), at));
        if known_as(
            ui.button(words.use_server),
            &(words.of_computer)(words.use_server, at),
        )
        .clicked()
        {
            own.clone_from(server);
        }
    }
}

/// What this computer can do, once the user wants to know.
fn what_it_can_do(ui: &mut Ui, preferences: &mut Preferences, scene: &Scene<'_>) {
    let words = scene.words;
    card(ui, |ui| {
        title(ui, words.what_it_can_do);
        note(ui, words.what_it_can_do_note);
        match &preferences.check {
            Check::NotAsked => {
                if ui.button(words.try_it).clicked() {
                    preferences.try_everything(scene.machine);
                }
            }
            Check::Trying(_) => {
                ui.label(words.trying);
            }
            Check::Done(checked) => {
                for (what, abilities) in [
                    (words.as_client, &checked.as_client),
                    (words.as_host, &checked.as_host),
                ] {
                    ui.add_space(8.0);
                    ui.label(RichText::new(what).font(strong(15.0)));
                    show_abilities(ui, abilities, preferences.shows_details, words);
                }
                ui.add_space(8.0);
                let shows_details = &mut preferences.shows_details;
                ui.checkbox(shows_details, words.show_details);
                if ui.button(words.try_it_again).clicked() {
                    preferences.try_everything(scene.machine);
                }
            }
        }
    });
}

/// What one of the programs can do, what it means if it cannot, and with
/// `details` through what.
fn show_abilities(
    ui: &mut Ui,
    abilities: &Result<Vec<Ability>, Trouble>,
    details: bool,
    words: &Words,
) {
    let abilities = match abilities {
        Ok(abilities) => abilities,
        Err(trouble) => return wrong(ui, (words.trouble)(*trouble)),
    };
    let colours = colours(ui);
    for Ability { what, ways } in abilities {
        let used = ways.iter().find(|way| way.outcome.is_ok());
        let (answer, colour) = match used {
            Some(_) => (words.it_can, colours.open),
            None => (words.it_cannot, colours.wrong),
        };
        let known = (words.ability)(what);
        let name = known.as_ref().map_or(what.as_str(), |known| known.name);
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{name}:"));
            ui.label(RichText::new(answer).font(strong(15.0)).color(colour));
        });
        if let Some(known) = known.filter(|_| used.is_none()) {
            note(ui, known.without);
        }
        // In the words of the programs, for who has to find out why.
        for way in ways.iter().filter(|_| details) {
            let (Ok(how) | Err(how)) = &way.outcome;
            note(ui, &format!("{}: {how}", way.backend));
        }
    }
}
