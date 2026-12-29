//! The card of what this computer does for others while nobody sits at it.

use eframe::egui::{Checkbox, Ui};

use super::Scene;
use super::parts::{card, note, title, wrong};
use crate::model::login::Login;
use crate::model::preferences::Preferences;

pub(super) fn show(
    ui: &mut Ui,
    login: &mut Login,
    preferences: &mut Preferences,
    scene: &Scene<'_>,
) {
    let words = scene.words;
    card(ui, |ui| {
        title(ui, words.nobody_here);
        at_login(ui, login, scene);
        ui.add_space(4.0);
        ui.checkbox(&mut preferences.draft.keep_awake, words.keep_awake);
        note(ui, words.keep_awake_note);
    });
    preferences.changed(scene.machine);
}

fn at_login(ui: &mut Ui, login: &mut Login, scene: &Scene<'_>) {
    let words = scene.words;
    let switch = login.switch();
    let mut is_on = switch.is_on;
    let shown = Checkbox::new(&mut is_on, words.at_login);
    if ui.add_enabled(switch.is_free, shown).changed() {
        login.turn(scene.machine, is_on);
    }
    if let Some(obstacle) = switch.obstacle {
        wrong(ui, (words.not_at_login)(obstacle));
    } else if let Some(trouble) = switch.trouble {
        wrong(ui, (words.trouble)(trouble));
    } else if switch.is_refused {
        wrong(ui, words.at_login_refused);
    }
    note(ui, words.at_login_note);
}
