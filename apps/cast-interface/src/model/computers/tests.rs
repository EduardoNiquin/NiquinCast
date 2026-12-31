use super::*;
use crate::testing::{Pretended, SERVER, a_client, a_host};

const DESK: &str = "192.0.2.1:47800";

/// A machine that knows the desk, and its computers.
fn known() -> (Pretended, Computers) {
    let machine = Pretended::default();
    machine.hosts.borrow_mut().push(a_host(DESK, Some("Desk")));
    let computers = Computers::of(&machine);
    (machine, computers)
}

fn connect(computers: &mut Computers, machine: &Pretended) {
    computers.connect(machine, &Settings::default(), DESK, false);
}

fn only_entry(computers: &Computers) -> Entry {
    let mut entries = computers.entries().unwrap();
    assert_eq!(entries.len(), 1);
    entries.remove(0)
}

fn adding(computers: &mut Computers) -> &mut Adding {
    match &mut computers.form {
        Form::Adding(adding) => adding,
        _ => panic!("no computer is being added"),
    }
}

fn editing(computers: &mut Computers) -> &mut Editing {
    match &mut computers.form {
        Form::Editing(editing) => editing,
        _ => panic!("no computer is being changed"),
    }
}

/// Has the user fill in a computer and add it.
fn fill_in(computers: &mut Computers, machine: &Pretended, address: &str, code: &str) {
    computers.begin_adding();
    adding(computers).address = address.to_owned();
    adding(computers).code = code.to_owned();
    computers.add(machine, None);
}

#[test]
fn a_computer_is_shown_once_at_a_time() {
    let (machine, mut computers) = known();

    connect(&mut computers, &machine);
    connect(&mut computers, &machine);

    assert_eq!(machine.client_orders.borrow().len(), 1);
    assert!(only_entry(&computers).is_running);
}

#[test]
fn a_computer_whose_window_was_closed_can_be_shown_again_and_had_no_trouble() {
    let (machine, mut computers) = known();
    connect(&mut computers, &machine);

    machine.client_ends(DESK, Ok(()));
    computers.refresh(&machine);

    let entry = only_entry(&computers);
    assert!(!entry.is_running);
    assert_eq!(entry.trouble, None);
}

#[test]
fn why_a_computer_is_not_shown_is_said_until_the_user_tries_again() {
    let (machine, mut computers) = known();
    connect(&mut computers, &machine);

    machine.client_ends(DESK, Err(Trouble::Busy));
    computers.refresh(&machine);
    computers.refresh(&machine);
    assert_eq!(only_entry(&computers).trouble, Some(Trouble::Busy));

    connect(&mut computers, &machine);
    assert_eq!(only_entry(&computers).trouble, None);
}

#[test]
fn a_client_that_cannot_be_started_is_a_trouble_of_its_computer() {
    let (machine, mut computers) = known();
    machine.starts_nothing.set(Some(Trouble::NotInstalled));

    connect(&mut computers, &machine);

    let entry = only_entry(&computers);
    assert_eq!(entry.trouble, Some(Trouble::NotInstalled));
    assert!(!entry.is_running);
}

#[test]
fn a_computer_is_added_with_its_name_once_the_two_have_paired() {
    let machine = Pretended::default();
    let mut computers = Computers::of(&machine);
    fill_in(&mut computers, &machine, "192.0.2.1", "1234 5678");
    adding(&mut computers).name = " Desk ".to_owned();
    computers.refresh(&machine);
    assert!(adding(&mut computers).is_pairing());
    assert_eq!(computers.entries().unwrap(), []);

    machine.pairing_ends(Ok(()));
    computers.refresh(&machine);

    assert!(matches!(computers.form, Form::None));
    let entry = only_entry(&computers);
    assert_eq!(entry.address, DESK);
    assert_eq!(entry.title(), "Desk");
}

#[test]
fn what_is_no_address_or_no_code_is_said_before_anybody_is_asked() {
    let machine = Pretended::default();
    let mut computers = Computers::of(&machine);

    for (address, code, wrong) in [
        ("my desk", "12345678", Wrong::Address),
        ("192.0.2.1", "1234", Wrong::Code),
    ] {
        fill_in(&mut computers, &machine, address, code);
        assert_eq!(adding(&mut computers).wrong, Some(wrong));
        assert!(!adding(&mut computers).is_pairing());
    }
}

#[test]
fn a_computer_on_another_network_is_added_by_the_number_that_it_shows() {
    let machine = Pretended::default();
    let mut computers = Computers::of(&machine);
    // Without a server nobody would know whose number it is.
    fill_in(&mut computers, &machine, "012 345 678", "1234-5678");
    assert_eq!(adding(&mut computers).wrong, Some(Wrong::NoServer));
    assert!(!adding(&mut computers).is_pairing());

    computers.add(&machine, Some(&SERVER.parse().unwrap()));
    adding(&mut computers).name = "Desk".to_owned();
    machine.pairing_ends(Ok(()));
    computers.refresh(&machine);

    let entry = only_entry(&computers);
    assert_eq!(entry.title(), "Desk");
    assert_eq!(entry.server.as_deref(), Some(SERVER));
    // It is looked for by what it is known as, and not by the number.
    assert_eq!(entry.address, "01010101");
}

#[test]
fn a_computer_that_could_not_be_added_can_be_tried_again_with_another_code() {
    let machine = Pretended::default();
    let mut computers = Computers::of(&machine);
    fill_in(&mut computers, &machine, "192.0.2.1", "12345678");

    machine.pairing_ends(Err(Trouble::WrongCode));
    computers.refresh(&machine);

    let adding = adding(&mut computers);
    assert_eq!(adding.wrong, Some(Wrong::Trouble(Trouble::WrongCode)));
    assert!(!adding.is_pairing());
    assert_eq!(adding.address, "192.0.2.1");
    assert_eq!(adding.code, "");
}

#[test]
fn a_computer_is_called_by_its_address_once_it_has_no_name() {
    let (machine, mut computers) = known();
    computers.begin_editing(&only_entry(&computers), None);
    assert_eq!(editing(&mut computers).name, "Desk");
    editing(&mut computers).name = "  ".to_owned();

    computers.keep(&machine, &mut ThisComputer::of(&machine));

    assert_eq!(only_entry(&computers).title(), DESK);
    assert!(matches!(computers.form, Form::None));
}

/// The rights of the only client of `machine`.
fn rights(machine: &Pretended) -> Option<Rights> {
    machine.clients.borrow().first().map(|client| client.may)
}

/// The desk, which is connected and may watch, while a host runs. The user
/// has chosen that it may control this computer, and saved it.
fn is_to_control() -> (Pretended, Computers, ThisComputer) {
    let (machine, mut computers) = known();
    machine.runs_a_host();
    let desk = a_client(1, Some("Desk"), Rights::Watch);
    machine.clients.borrow_mut().push(desk);
    let mut this = ThisComputer::of(&machine);
    computers.begin_editing(&only_entry(&computers), Some(Rights::Watch));
    editing(&mut computers).may = Some(Rights::Control);
    computers.keep(&machine, &mut this);
    (machine, computers, this)
}

fn refresh(computers: &mut Computers, this: &mut ThisComputer, machine: &Pretended) {
    this.refresh(machine, &Settings::default());
    computers.hear_of_the_leave(machine, this);
}

#[test]
fn a_computer_may_control_this_one_only_once_the_desktop_has_said_yes() {
    let (machine, mut computers, mut this) = is_to_control();

    refresh(&mut computers, &mut this, &machine);
    // Any change would cut it off.
    assert_eq!(rights(&machine), Some(Rights::Watch));
    assert!(editing(&mut computers).is_waiting());
    computers.keep(&machine, &mut this);
    assert_eq!(machine.asked.borrow().len(), 1);

    machine.host_answers(None);
    refresh(&mut computers, &mut this, &machine);
    assert_eq!(rights(&machine), Some(Rights::Control));
    assert!(matches!(computers.form, Form::None));
}

#[test]
fn a_computer_keeps_what_it_may_do_if_the_desktop_says_no_and_the_user_hears_why() {
    let (machine, mut computers, mut this) = is_to_control();

    machine.host_answers(Some(Trouble::NoControl));
    refresh(&mut computers, &mut this, &machine);

    assert_eq!(rights(&machine), Some(Rights::Watch));
    let form = editing(&mut computers);
    assert_eq!(form.wrong, Some(Trouble::NoControl));
    assert!(!form.is_waiting());
}

#[test]
fn the_desktop_is_not_waited_for_once_the_host_has_ended() {
    let (machine, mut computers, mut this) = is_to_control();

    *machine.host.borrow_mut() = None;
    refresh(&mut computers, &mut this, &machine);

    assert_eq!(rights(&machine), Some(Rights::Control));
}

#[test]
fn what_the_user_has_not_changed_of_a_computer_stays_as_it_is_by_then() {
    let (machine, mut computers) = known();
    let mut this = ThisComputer::of(&machine);
    computers.begin_editing(&only_entry(&computers), None);
    editing(&mut computers).name = "Table".to_owned();
    // Meanwhile somebody lets it in.
    let desk = a_client(1, None, Rights::Watch);
    machine.clients.borrow_mut().push(desk);
    this.refresh(&machine, &Settings::default());

    computers.keep(&machine, &mut this);

    assert_eq!(only_entry(&computers).title(), "Table");
    assert_eq!(rights(&machine), Some(Rights::Watch));

    computers.begin_editing(&only_entry(&computers), Some(Rights::Watch));
    editing(&mut computers).may = None;
    let elsewhere = Some("Elsewhere".to_owned());
    machine.rename_host(DESK, elsewhere).unwrap();
    computers.keep(&machine, &mut this);

    assert_eq!(only_entry(&computers).title(), "Elsewhere");
    assert_eq!(rights(&machine), None);
}

#[test]
fn a_computer_that_is_forgotten_is_gone_from_the_list() {
    let (machine, mut computers) = known();
    computers.begin_editing(&only_entry(&computers), None);

    computers.forget(&machine);

    assert_eq!(computers.entries().unwrap(), []);
}

#[test]
fn a_list_that_cannot_be_read_is_not_taken_for_an_empty_one() {
    let (machine, mut computers) = known();
    machine.breaks_its_files();

    computers.refresh(&machine);

    assert_eq!(computers.entries(), Err(Trouble::Files));
}

#[test]
fn a_computer_that_was_let_in_here_is_added_by_its_address_alone() {
    let (machine, mut computers) = known();
    let laptop = a_client(7, Some("Laptop"), Rights::Watch);
    assert!(!computers.has(laptop.fingerprint));

    computers.begin_adding_known(&laptop);
    // The number that it may show is for a code, and no address.
    for no_address in ["", "012-345-678"] {
        adding(&mut computers).address = no_address.to_owned();
        computers.add(&machine, Some(&SERVER.parse().unwrap()));
        assert_eq!(adding(&mut computers).wrong, Some(Wrong::Address));
    }
    adding(&mut computers).address = "192.0.2.23".to_owned();
    computers.add(&machine, None);

    assert!(matches!(computers.form, Form::None));
    assert!(computers.has(laptop.fingerprint));
    let added = computers.entries().unwrap().remove(1);
    assert_eq!(added.address, "192.0.2.23:47800");
    assert_eq!(added.title(), "Laptop");
}
