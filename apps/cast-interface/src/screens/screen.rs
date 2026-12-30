//! The card of which screen others see, on a computer where there is a choice.

use cast_core::trouble::Trouble;
use eframe::egui::Ui;

use super::Scene;
use super::parts::{card, note, title, wrong};
use crate::model::preferences::Preferences;
use crate::model::screen::{Choice, Listed, Screen};

pub(super) fn show(
    ui: &mut Ui,
    screen: &mut Screen,
    preferences: &mut Preferences,
    scene: &Scene<'_>,
) {
    let words = scene.words;
    let Some(choice) = screen.choice(preferences.draft.display.as_deref()) else {
        return;
    };
    card(ui, |ui| {
        title(ui, words.screen);
        match choice {
            Choice::AtTheDesktop { is_asking } => at_the_desktop(ui, screen, is_asking, scene),
            Choice::Among {
                displays,
                is_missing,
            } => {
                for (index, listed) in displays.iter().enumerate() {
                    let Listed { place, size, .. } = *listed;
                    let text = (words.display)(index + 1, place, size);
                    if ui.radio(listed.is_chosen, text).clicked() {
                        preferences.draft.display.clone_from(&listed.kept_as);
                    }
                }
                if is_missing {
                    wrong(ui, words.display_missing);
                }
                note(ui, words.display_note);
            }
        }
    });
    preferences.changed(scene.machine);
    ui.add_space(12.0);
}

fn at_the_desktop(ui: &mut Ui, screen: &mut Screen, is_asking: bool, scene: &Scene<'_>) {
    let words = scene.words;
    if is_asking {
        ui.label(words.desktop_asks);
        return;
    }
    match screen.outcome {
        Some(Ok(())) => {
            ui.label(words.screen_chosen);
        }
        Some(Err(Trouble::ScreenRefused)) => {
            ui.label(words.screen_kept);
        }
        Some(Err(Trouble::NoScreen)) => wrong(ui, words.screen_failed),
        Some(Err(trouble)) => wrong(ui, (words.trouble)(trouble)),
        None => note(ui, words.screen_note),
    }
    ui.add_space(4.0);
    if ui.button(words.choose_screen).clicked() {
        screen.choose(scene.machine);
    }
}
