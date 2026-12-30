use super::*;
use cast_local::desk::Answer;

use crate::testing::{CODE, Pretended, a_client, fingerprint};

/// A computer into which others may come.
fn open() -> (Pretended, ThisComputer) {
    let machine = Pretended::default();
    machine.runs_a_host();
    let this = ThisComputer::of(&machine);
    (machine, this)
}

fn on(this: &ThisComputer, machine: &Pretended) -> On {
    match this.state(machine) {
        Ok(State::On(on)) => on,
        other => panic!("it is {other:?}"),
    }
}

/// Has the user ask for a code, and the host show it.
fn invite(this: &mut ThisComputer, machine: &Pretended) {
    this.begin_inviting();
    this.invite(machine);
    machine.host_answers(None);
    this.refresh(machine, &Settings::default());
}

#[test]
fn others_may_come_in_once_the_host_listens() {
    let machine = Pretended::default();
    let mut this = ThisComputer::of(&machine);
    assert_eq!(this.state(&machine), Ok(State::Off));

    this.start(&machine, &Settings::default());
    assert_eq!(this.state(&machine), Ok(State::Starting));
    *machine.host.borrow_mut() = Some(Status::default());
    this.refresh(&machine, &Settings::default());
    assert_eq!(this.state(&machine), Ok(State::Starting));
    machine.runs_a_host();
    this.refresh(&machine, &Settings::default());

    let on = on(&this, &machine);
    // Not the one it listens on, which nobody can connect to.
    assert_eq!(on.address.to_string(), "192.0.2.7:47800");
    assert!(!on.is_only_here);
}

#[test]
fn a_host_that_was_running_before_the_interface_is_shown_as_one_it_started() {
    let (machine, mut this) = open();
    on(&this, &machine);

    this.stop(&machine);

    assert_eq!(*machine.asked.borrow(), [Ask::Stop]);
    assert_eq!(this.state(&machine), Ok(State::Stopping));
    machine.host_ends(Ok(()));
    this.refresh(&machine, &Settings::default());
    assert_eq!(this.state(&machine), Ok(State::Off));
    assert_eq!(this.trouble, None);
}

#[test]
fn why_a_host_did_not_start_is_said_until_it_is_started_again() {
    let machine = Pretended::default();
    let mut this = ThisComputer::of(&machine);
    this.start(&machine, &Settings::default());

    machine.host_ends(Err(Trouble::CannotListen));
    this.refresh(&machine, &Settings::default());
    this.refresh(&machine, &Settings::default());
    assert_eq!(this.state(&machine), Ok(State::Off));
    assert_eq!(this.trouble, Some(Trouble::CannotListen));

    this.start(&machine, &Settings::default());
    assert_eq!(this.trouble, None);
}

#[test]
fn a_host_that_only_this_computer_reaches_is_said_to_be_one() {
    let (machine, mut this) = open();
    let loopback = "127.0.0.1:5000".parse().unwrap();
    machine.host_says(|status| status.address = Some(loopback));

    this.refresh(&machine, &Settings::default());

    let on = on(&this, &machine);
    assert!(on.is_only_here);
    assert_eq!(on.address, loopback);
}

#[test]
fn a_code_is_shown_with_the_time_it_has_left() {
    let (machine, mut this) = open();
    this.begin_inviting();
    let inviting = this.inviting.as_mut().unwrap();
    inviting.may = Rights::Control;
    inviting.name = " Laptop ".to_owned();
    this.invite(&machine);
    // A second press asks for nothing more.
    this.invite(&machine);
    this.refresh(&machine, &Settings::default());
    assert!(this.inviting.as_ref().unwrap().is_waiting());
    let asked = Ask::Invite {
        may: Rights::Control,
        name: Some("Laptop".to_owned()),
    };
    assert_eq!(*machine.asked.borrow(), [asked]);

    machine.host_answers(None);
    this.refresh(&machine, &Settings::default());
    machine.now.set(machine.now.get() + Duration::from_secs(61));

    assert!(this.inviting.is_none());
    let shown = on(&this, &machine).code.unwrap();
    assert_eq!(shown.code, CODE);
    assert_eq!(shown.may, Rights::Control);
    assert_eq!(shown.left, Duration::from_secs(239));
}

#[test]
fn a_code_that_the_desktop_does_not_agree_to_can_be_asked_for_again() {
    let (machine, mut this) = open();
    this.begin_inviting();
    this.invite(&machine);

    machine.host_answers(Some(Trouble::NoControl));
    this.refresh(&machine, &Settings::default());

    assert_eq!(this.trouble, Some(Trouble::NoControl));
    assert!(!this.inviting.as_ref().unwrap().is_waiting());
}

#[test]
fn who_came_in_with_a_code_is_welcomed_by_name() {
    let (machine, mut this) = open();
    let known = a_client(1, Some("Tablet"), Rights::Watch);
    machine.clients.borrow_mut().push(known);
    this.refresh(&machine, &Settings::default());
    invite(&mut this, &machine);
    assert_eq!(this.outcome, None);

    // The list has them a moment before the code is gone.
    let new = a_client(2, Some("Laptop"), Rights::Watch);
    machine.clients.borrow_mut().push(new);
    this.refresh(&machine, &Settings::default());
    machine.host_says(|status| status.invitation = None);
    this.refresh(&machine, &Settings::default());

    assert_eq!(this.outcome, Some(Outcome::Paired("Laptop".to_owned())));
    invite(&mut this, &machine);
    assert_eq!(this.outcome, None);
}

#[test]
fn a_code_that_ran_out_is_said_to_be_no_good_and_one_that_was_taken_back_is_not() {
    let (machine, mut this) = open();
    invite(&mut this, &machine);
    machine.host_says(|status| status.invitation = None);
    this.refresh(&machine, &Settings::default());
    assert_eq!(this.outcome, Some(Outcome::Unused));

    invite(&mut this, &machine);
    this.uninvite(&machine);
    this.refresh(&machine, &Settings::default());
    assert_eq!(on(&this, &machine).code, None);
    machine.host_answers(None);
    this.refresh(&machine, &Settings::default());

    assert_eq!(this.outcome, None);
    assert_eq!(on(&this, &machine).code, None);
}

#[test]
fn an_invitation_that_was_never_asked_for_is_not_taken_back() {
    let (machine, mut this) = open();
    this.begin_inviting();

    this.uninvite(&machine);

    assert!(this.inviting.is_none());
    assert_eq!(*machine.asked.borrow(), []);
}

#[test]
fn who_is_connected_is_called_by_name_or_by_how_its_fingerprint_begins() {
    let (machine, mut this) = open();
    let laptop = a_client(1, Some("Laptop"), Rights::Control);
    let other = a_client(0xAB, None, Rights::Watch);
    *machine.clients.borrow_mut() = vec![laptop.clone(), other.clone()];

    for (client, name) in [(laptop, "Laptop"), (other, "abababab")] {
        machine.host_streams_to(&client);
        this.refresh(&machine, &Settings::default());
        let connected = on(&this, &machine).client;
        assert_eq!(connected, Some((name.to_owned(), client.may)));
    }
}

#[test]
fn only_the_client_that_the_user_was_asked_about_is_forgotten() {
    let (machine, mut this) = open();
    let clients = [1, 2].map(|number| a_client(number, None, Rights::Watch));
    machine.clients.borrow_mut().extend(clients.clone());
    this.refresh(&machine, &Settings::default());

    this.forget(&machine);
    assert_eq!(this.clients().unwrap().len(), 2);
    this.forgetting = Some(clients[0].fingerprint);
    this.forget(&machine);

    assert_eq!(this.clients().unwrap(), &clients[1..]);
    assert_eq!(this.forgetting, None);
}

#[test]
fn a_server_that_is_not_there_is_told_of_once_the_host_had_time_to_connect() {
    let (machine, mut this) = open();
    let mut findable = |is_findable, later| {
        machine.host_says(|status| status.is_findable = is_findable);
        machine.now.set(machine.now.get() + later);
        this.refresh(&machine, &Settings::default());
        on(&this, &machine).is_findable
    };

    assert_eq!(findable(None, CONNECTING), None);
    assert_eq!(findable(Some(false), Duration::ZERO), None);
    assert_eq!(findable(Some(false), CONNECTING), Some(false));
    assert_eq!(findable(Some(true), Duration::ZERO), Some(true));
    assert_eq!(findable(Some(false), CONNECTING), None);
}

#[test]
fn a_firewall_that_keeps_others_out_is_told_of_until_it_does_not() {
    let (machine, mut this) = open();
    let remedy = Some("open sesame".to_owned());
    machine.remedy.borrow_mut().clone_from(&remedy);
    let mut told = |later| {
        machine.now.set(machine.now.get() + later);
        this.refresh(&machine, &Settings::default());
        this.refresh(&machine, &Settings::default());
        on(&this, &machine).remedy
    };
    assert_eq!(told(Duration::ZERO), remedy);

    // Nobody looks all the time.
    *machine.remedy.borrow_mut() = None;
    assert_eq!(told(Duration::from_secs(1)), remedy);
    assert_eq!(told(Duration::from_secs(9)), None);
}

#[test]
fn a_firewall_is_of_no_interest_to_a_host_for_this_computer_alone_or_that_somebody_reached() {
    let (machine, mut this) = open();
    *machine.remedy.borrow_mut() = Some("open sesame".to_owned());
    let mut told = || {
        this.refresh(&machine, &Settings::default());
        this.refresh(&machine, &Settings::default());
        on(&this, &machine).remedy
    };

    machine.host_streams_to(&a_client(1, None, Rights::Watch));
    assert_eq!(told(), None);
    let loopback = "127.0.0.1:5000".parse().unwrap();
    machine.host_says(|status| {
        status.client = None;
        status.address = Some(loopback);
    });
    assert_eq!(told(), None);
}

#[test]
fn a_host_is_started_again_with_the_settings_that_have_changed() {
    let (machine, mut this) = open();
    let before = Settings::default();
    machine.host_says(|status| status.order = Some(before.host_order()));
    this.refresh(&machine, &before);
    assert!(!this.runs_otherwise(&before));
    // How this computer shows others is no matter of its host.
    let mut settings = Settings {
        vsync: false,
        ..before
    };
    assert!(!this.runs_otherwise(&settings));
    settings.sound = false;
    assert!(this.runs_otherwise(&settings));

    this.restart(&machine);
    this.refresh(&machine, &settings);
    assert_eq!(*machine.asked.borrow(), [Ask::Stop]);
    assert_eq!(this.state(&machine), Ok(State::Stopping));
    assert!(!this.runs_otherwise(&settings));
    machine.host_ends(Ok(()));
    this.refresh(&machine, &settings);

    assert_eq!(*machine.host_orders.borrow(), [settings.host_order()]);
    assert_eq!(this.state(&machine), Ok(State::Starting));
}

#[test]
fn a_host_that_is_told_to_stop_stays_so() {
    let (machine, mut this) = open();

    this.stop(&machine);
    machine.host_ends(Ok(()));
    this.refresh(&machine, &Settings::default());

    assert_eq!(*machine.host_orders.borrow(), []);
    assert_eq!(this.state(&machine), Ok(State::Off));
}

#[test]
fn a_computer_that_is_known_is_let_in_without_a_code_as_far_as_the_user_says() {
    let machine = Pretended::default();
    let mut this = ThisComputer::of(&machine);
    let desk = fingerprint(1);
    let mut lets = |may| {
        this.let_in(&machine, desk, Some("Desk".to_owned()), may)
            .unwrap();
        this.rights_of(desk)
    };

    for may in [Some(Rights::Watch), Some(Rights::Control)] {
        assert_eq!(lets(may), may);
        let clients = machine.clients.borrow().clone();
        assert_eq!(clients, [a_client(1, Some("Desk"), may.unwrap())]);
    }
    assert_eq!(lets(None), None);
    assert_eq!(*machine.clients.borrow(), []);
}

#[test]
fn the_desktop_is_asked_for_its_leave_by_the_host_that_runs_and_by_nobody_if_none_does() {
    let (machine, mut this) = open();
    let asked = this.ask_for_leave(&machine).unwrap().unwrap();
    assert_eq!(*machine.asked.borrow(), [Ask::AllowControl]);
    assert_eq!(this.leave(&asked), None);

    machine.host_answers(Some(Trouble::NoControl));
    this.refresh(&machine, &Settings::default());
    assert_eq!(this.leave(&asked), Some(Err(Trouble::NoControl)));

    *machine.host.borrow_mut() = None;
    this.refresh(&machine, &Settings::default());
    assert_eq!(this.leave(&asked), Some(Ok(())));
    assert_eq!(this.ask_for_leave(&machine), Ok(None));
    assert_eq!(machine.asked.borrow().len(), 1);
}

#[test]
fn an_answer_counts_also_when_the_host_has_given_another_since() {
    let (machine, mut this) = open();
    invite(&mut this, &machine);
    machine.host_answers(None);
    let other = this.ask_for_leave(&machine).unwrap().unwrap();
    machine.host_says(|status| {
        status.answers_before = status.answer.take().into_iter().collect();
        status.answer = Some(Answer {
            to: other,
            trouble: Some(Trouble::NoControl),
        });
    });

    this.refresh(&machine, &Settings::default());

    assert!(this.inviting.is_none(), "the form still waits");
    assert_eq!(this.trouble, None);
}
