//! The page of who comes in to this computer.

use cast_core::trouble::Trouble;
use cast_identity::{KnownClient, Rights};
use eframe::egui::{RichText, Ui};

use super::parts::{
    begin_in, card, colours, dot, field, in_millis, known_as, main_button, note, title,
    was_entered, way, wrong,
};
use super::{Scene, screen, unattended};
use crate::look::strong;
use crate::model::Model;
use crate::model::this_computer::{Inviting, On, Outcome, ShownCode, State, ThisComputer, called};
use crate::settings::Settings;
use crate::words::Words;

const NAME_WIDTH: f32 = 280.0;

pub(super) fn show(ui: &mut Ui, model: &mut Model, scene: &Scene<'_>) {
    let words = scene.words;
    let settings = model.preferences.settings();
    let this = &mut model.this_computer;
    let mut wants_another_port = false;
    let mut wants_to_see = None;
    match this.state(scene.machine) {
        Ok(state) => card(ui, |ui| match state {
            State::Off if matches!(this.trouble, Some(Trouble::PortTaken | Trouble::PortKept)) => {
                wants_another_port = without_a_port(ui, this, settings, scene);
            }
            State::Off => off(ui, this, settings, scene),
            State::Starting => starting(ui, this, scene),
            State::On(on) => show_on(ui, this, &on, settings, scene),
            State::Stopping => {
                ui.label(words.stopping);
            }
        }),
        Err(trouble) => wrong(ui, (words.trouble)(trouble)),
    }
    ui.add_space(12.0);
    let is_seen = |client: &KnownClient| model.computers.has(client.fingerprint);
    clients(ui, this, is_seen, &mut wants_to_see, scene);
    ui.add_space(12.0);
    screen::show(ui, &mut model.screen, &mut model.preferences, scene);
    unattended::show(ui, &mut model.login, &mut model.preferences, scene);
    if wants_another_port {
        model.start_on_another_port(scene.machine);
    }
    if let Some(client) = wants_to_see {
        model.begin_seeing(&client);
    }
}

fn off(ui: &mut Ui, this: &mut ThisComputer, settings: &Settings, scene: &Scene<'_>) {
    let words = scene.words;
    ui.horizontal(|ui| {
        dot(ui, colours(ui).faded, false);
        title(ui, words.off);
    });
    ui.label(words.off_note);
    show_trouble(ui, this, words);
    ui.add_space(8.0);
    if main_button(ui, words.allow).clicked() {
        this.start(scene.machine, settings);
    }
}

/// Nobody can come in for want of a port. Says whether the user wants to use
/// another one.
fn without_a_port(
    ui: &mut Ui,
    this: &mut ThisComputer,
    settings: &Settings,
    scene: &Scene<'_>,
) -> bool {
    let words = scene.words;
    ui.horizontal(|ui| {
        dot(ui, colours(ui).faded, false);
        title(ui, words.off);
    });
    show_trouble(ui, this, words);
    ui.label(words.another_port_note);
    ui.add_space(8.0);
    let pressed = ui.horizontal_wrapped(|ui| {
        let wants_another = main_button(ui, words.another_port).clicked();
        if ui.button(words.try_again).clicked() {
            this.start(scene.machine, settings);
        }
        wants_another
    });
    pressed.inner
}

fn starting(ui: &mut Ui, this: &mut ThisComputer, scene: &Scene<'_>) {
    title(ui, scene.words.starting);
    ui.label(scene.words.starting_note);
    ui.add_space(8.0);
    if ui.button(scene.words.cancel).clicked() {
        this.stop(scene.machine);
    }
}

/// Others may come in.
fn show_on(ui: &mut Ui, this: &mut ThisComputer, on: &On, settings: &Settings, scene: &Scene<'_>) {
    let words = scene.words;
    ui.horizontal(|ui| {
        dot(ui, colours(ui).open, true);
        title(ui, words.on);
    });
    match &on.client {
        Some((name, may)) => {
            ui.label((words.connected)(name, *may));
            if let Some(going) = &on.going {
                way(ui, going, words);
                note(ui, &(words.network_takes)(in_millis(going.round_trip)));
            }
        }
        None => {
            ui.label(words.nobody_connected);
        }
    }
    note(ui, words.on_note);
    match on.has_icon {
        Some(true) => note(ui, words.icon),
        Some(false) => note(ui, words.no_icon),
        None => {}
    }
    ui.add_space(8.0);

    if let Some(code) = &on.code {
        show_code(ui, this, on, code, scene);
    } else if this.inviting.is_some() {
        invite(ui, this, scene);
    } else {
        match &this.outcome {
            Some(Outcome::Paired(name)) => {
                let open = colours(ui).open;
                ui.label(RichText::new((words.paired)(name)).color(open));
            }
            Some(Outcome::Unused) => {
                ui.label(words.code_unused);
            }
            None => {}
        }
        show_trouble(ui, this, words);
        show_address(ui, on, words);
        offer_to_restart(ui, this, settings, scene);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if main_button(ui, words.let_in).clicked() {
                this.begin_inviting();
            }
            if ui.button(words.stop).clicked() {
                this.stop(scene.machine);
            }
        });
    }
}

/// Says that the host runs by other settings than `settings`, if it does, and
/// has it start again if the user wants that. Says whether it does.
pub(super) fn offer_to_restart(
    ui: &mut Ui,
    this: &mut ThisComputer,
    settings: &Settings,
    scene: &Scene<'_>,
) -> bool {
    if !this.runs_otherwise(settings) {
        return false;
    }
    let words = scene.words;
    ui.add_space(4.0);
    ui.label(words.other_settings);
    if this.has_somebody() {
        note(ui, words.cuts_off);
    }
    if ui.button(words.restart).clicked() {
        this.restart(scene.machine);
    }
    true
}

/// What the other computer is told to connect to.
fn show_address(ui: &mut Ui, on: &On, words: &Words) {
    let address = on.address.to_string();
    ui.horizontal_wrapped(|ui| {
        ui.label(words.own_address);
        ui.label(RichText::new(&address).font(strong(15.0)));
        if known_as(
            ui.button(words.copy),
            &(words.of_computer)(words.copy, &address),
        )
        .clicked()
        {
            ui.copy_text(address);
        }
    });
    if on.is_only_here {
        wrong(ui, words.only_here);
    }
    if let Some(remedy) = &on.remedy {
        wrong(ui, words.firewall);
        if ui.button(words.copy_command).clicked() {
            ui.copy_text(remedy.clone());
        }
    }
    match on.is_findable {
        Some(true) => note(ui, words.findable),
        Some(false) => wrong(ui, words.not_findable),
        None => {}
    }
}

/// What the user says of whom they want to let in.
fn invite(ui: &mut Ui, this: &mut ThisComputer, scene: &Scene<'_>) {
    let words = scene.words;
    let Some(inviting) = &mut this.inviting else {
        return;
    };
    let is_waiting = inviting.is_waiting();
    let entered = ui.add_enabled_ui(!is_waiting, |ui| {
        let Inviting { may, name, .. } = inviting;
        title(ui, words.let_in);
        ui.label(words.let_in_to);
        for each in [Rights::Watch, Rights::Control] {
            ui.radio_value(may, each, (words.may)(each));
        }
        note(ui, words.control_note);
        ui.add_space(4.0);
        let name = field(ui, words.name_if_any, name, NAME_WIDTH);
        begin_in(ui, &name);
        was_entered(ui, &name)
    });
    if is_waiting {
        ui.label(words.asking_for_code);
    }
    show_trouble(ui, this, words);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let show = ui.add_enabled_ui(!is_waiting, |ui| main_button(ui, words.show_code).clicked());
        if show.inner || entered.inner {
            this.invite(scene.machine);
        }
        if ui.button(words.cancel).clicked() {
            this.uninvite(scene.machine);
        }
    });
}

/// The code, big enough to be read from the other computer.
fn show_code(ui: &mut Ui, this: &mut ThisComputer, on: &On, shown: &ShownCode, scene: &Scene<'_>) {
    let words = scene.words;
    title(ui, words.type_this_code);
    show_address(ui, on, words);
    if let Some(name) = &shown.short_name {
        ui.label((words.elsewhere)(name));
    }
    ui.label(RichText::new(&shown.code).font(strong(44.0)));
    let left = shown.left.as_secs();
    let time = (words.time_left)(left / 60, left % 60);
    ui.label(format!("{time} · {}", (words.may)(shown.may)));
    ui.add_space(8.0);
    if ui.button(words.take_code_back).clicked() {
        this.uninvite(scene.machine);
    }
}

fn show_trouble(ui: &mut Ui, this: &ThisComputer, words: &Words) {
    if let Some(trouble) = this.trouble {
        wrong(ui, (words.trouble)(trouble));
    }
}

/// Those that are let in. The one that the user wants to see from here is put
/// into `wants_to_see`, which is offered of those that are not `is_seen`.
fn clients(
    ui: &mut Ui,
    this: &mut ThisComputer,
    is_seen: impl Fn(&KnownClient) -> bool,
    wants_to_see: &mut Option<KnownClient>,
    scene: &Scene<'_>,
) {
    let words = scene.words;
    title(ui, words.who_may_come_in);
    let clients = match this.clients() {
        Ok(clients) => clients.to_vec(),
        Err(trouble) => return wrong(ui, (words.trouble)(trouble)),
    };
    if clients.is_empty() {
        note(ui, words.nobody_may);
        return;
    }
    for client in &clients {
        ui.push_id(client.fingerprint.to_string(), |ui| {
            card(ui, |ui| {
                if show_client(ui, this, client, !is_seen(client), scene) {
                    *wants_to_see = Some(client.clone());
                }
            });
        });
    }
}

/// One that is let in. Says whether the user wants to see it from here, if it
/// is `offered`.
fn show_client(
    ui: &mut Ui,
    this: &mut ThisComputer,
    client: &KnownClient,
    offered: bool,
    scene: &Scene<'_>,
) -> bool {
    let words = scene.words;
    let name = called(client.name.as_deref(), client.fingerprint);
    if this.forgetting == Some(client.fingerprint) {
        title(ui, &(words.forget_client)(&name));
        note(ui, words.forget_client_note);
        ui.horizontal(|ui| {
            if ui.button(words.yes_forget).clicked() {
                this.forget(scene.machine);
            }
            if ui.button(words.no_keep).clicked() {
                this.forgetting = None;
            }
        });
        return false;
    }
    let mut wants_to_see = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            title(ui, &name);
            note(ui, (words.may)(client.may));
        });
        let at_the_end = eframe::egui::Layout::right_to_left(eframe::egui::Align::Center);
        ui.with_layout(at_the_end, |ui| {
            let full = (words.of_computer)(words.forget, &name);
            if known_as(ui.button(words.forget), &full).clicked() {
                this.forgetting = Some(client.fingerprint);
            }
            let full = (words.of_computer)(words.see_from_here, &name);
            wants_to_see = offered && known_as(ui.button(words.see_from_here), &full).clicked();
        });
    });
    wants_to_see
}
