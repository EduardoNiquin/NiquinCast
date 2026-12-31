use std::rc::Rc;
use std::time::Duration;

use cast_core::going::{By, Going};
use cast_core::trouble::Trouble;
use cast_identity::Rights;
use cast_local::Watched;
use cast_local::desk::{Ask, Status};
use cast_local::login::{AtLogin, Obstacle};
use cast_words::Language;
use eframe::egui::{Key, OutputCommand, Theme, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use super::*;
use crate::look;
use crate::testing::canvas::Textures;
use crate::testing::{Pretended, SERVER, SHORT_NAME, a_client, a_display, a_host, a_newer_version};
use crate::words;

mod pictures;

/// The window as it opens.
const SIZE: Vec2 = Vec2::new(840.0, 620.0);

/// High enough for all of a page that would have to be scrolled.
const HIGH: f32 = 1_760.0;

/// The window, with somebody in front of it who reads and presses.
struct Window {
    harness: Harness<'static, Model>,
    machine: Rc<Pretended>,
    textures: Textures,
    words: &'static Words,
}

impl Window {
    /// One that shows `machine`, in English and light.
    fn of(machine: Pretended) -> Self {
        Self::drawn(machine, Language::English, Theme::Light, SIZE, 1.0)
    }

    /// The same, with nothing in it that would have to be scrolled to.
    fn high(machine: Pretended) -> Self {
        let size = Vec2::new(SIZE.x, HIGH);
        Self::drawn(machine, Language::English, Theme::Light, size, 1.0)
    }

    fn drawn(machine: Pretended, language: Language, theme: Theme, size: Vec2, scale: f32) -> Self {
        let machine = Rc::new(machine);
        let textures = Textures::default();
        let words = words::of(language);
        let model = Model::of(machine.as_ref());
        let harness = Harness::builder()
            .with_size(size)
            .with_pixels_per_point(scale)
            .with_theme(theme)
            .with_context_setup(look::put_on)
            .renderer(textures.clone())
            .build_ui_state(
                {
                    let machine = Rc::clone(&machine);
                    move |ui, model: &mut Model| {
                        let scene = Scene {
                            machine: machine.as_ref(),
                            words,
                            logs: "~/.local/state/niquincast/logs",
                        };
                        show(ui, model, &scene);
                    }
                },
                model,
            );
        let mut window = Self {
            harness,
            machine,
            textures,
            words,
        };
        window.settle();
        window
    }

    /// Has what has changed on the machine be seen.
    fn settle(&mut self) {
        let machine = Rc::clone(&self.machine);
        self.harness.state_mut().refresh(machine.as_ref());
        self.harness.run_steps(4);
    }

    fn turn_to(&mut self, page: Page) {
        self.press(title(self.words, page));
    }

    fn press(&mut self, button: &str) {
        self.harness.get_by_label(button).click();
        self.harness.run_steps(4);
    }

    fn type_in(&mut self, field: &str, text: &str) {
        self.harness.get_by_label(field).focus();
        self.harness.run_steps(2);
        self.harness.get_by_label(field).type_text(text);
        self.harness.run_steps(2);
    }

    fn press_key(&mut self, key: Key) {
        self.harness.key_press(key);
        self.harness.run_steps(3);
    }

    fn says(&self, text: &str) -> bool {
        let mut nodes = self.harness.query_all_by_label_contains(text);
        nodes.next().is_some()
    }

    fn asked(&self) -> Vec<Ask> {
        self.machine.asked.borrow().clone()
    }
}

fn knows_a_desk() -> Pretended {
    let machine = Pretended::default();
    let desk = a_host("192.0.2.1:47800", Some("Desk"));
    machine.hosts.borrow_mut().push(desk);
    machine
}

fn runs_a_host() -> Pretended {
    let machine = Pretended::default();
    machine.runs_a_host();
    machine
}

#[test]
fn who_knows_no_computer_is_told_how_to_add_one_and_can() {
    let mut window = Window::of(Pretended::default());
    assert!(window.says("No computers yet"));

    window.press("Add a computer");
    window.type_in("Address", "192.0.2.1");
    window.type_in("Code", "4821-7730");
    window.type_in("Name (optional)", "Desk");
    window.press_key(Key::Enter);
    assert!(window.says("Talking to the other computer"));
    window.machine.pairing_ends(Ok(()));
    window.settle();

    assert!(window.says("Desk"));
    assert!(window.says("192.0.2.1:47800"));
}

#[test]
fn a_computer_on_another_network_is_added_through_the_server_of_the_settings() {
    let mut window = Window::of(Pretended::default());
    let add = |window: &mut Window| {
        window.press("Add a computer");
        window.type_in("Address", SHORT_NAME);
        window.type_in("Code", "4821-7731");
        window.press("Add");
    };
    add(&mut window);
    assert!(window.says("this computer has none"));
    window.press("Cancel");

    window.turn_to(Page::Settings);
    window.type_in("Server that finds your computers (optional)", SERVER);
    window.turn_to(Page::Computers);
    add(&mut window);
    window.machine.pairing_ends(Ok(()));
    window.settle();

    {
        let hosts = window.machine.hosts.borrow();
        assert_eq!(hosts[0].server.as_deref(), Some(SERVER));
    }
    // There is no address at which it could answer first.
    assert!(window.says("It is looked for through its server, find.example:443"));
}

#[test]
fn a_computer_is_connected_to_in_a_window_or_over_the_whole_display() {
    for (button, full_screen) in [("Connect: Desk", false), ("Full screen: Desk", true)] {
        let mut window = Window::of(knows_a_desk());

        window.press(button);

        let orders = window.machine.client_orders.borrow().clone();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].address, "192.0.2.1:47800");
        assert_eq!(orders[0].full_screen, full_screen);
        assert!(window.says("Open in a window of its own"));
        assert!(!window.says(button));
    }
}

#[test]
fn a_computer_that_is_known_is_let_in_here_where_it_is_changed() {
    let mut window = Window::of(knows_a_desk());

    window.press("Change: Desk");
    window.press("Watch and control");
    assert!(!window.says("saving ends its connection"));
    window.press("Save");

    let clients = window.machine.clients.borrow().clone();
    assert_eq!(clients, [a_client(1, Some("Desk"), Rights::Control)]);
    window.press("Change: Desk");
    window.press("Nothing");
    window.press("Save");
    assert_eq!(*window.machine.clients.borrow(), []);
}

#[test]
fn who_changes_what_a_connected_computer_may_do_is_told_that_it_is_cut_off() {
    let machine = knows_a_desk();
    machine.runs_a_host();
    let desk = a_client(1, Some("Desk"), Rights::Watch);
    machine.clients.borrow_mut().push(desk.clone());
    machine.host_streams_to(&desk);
    let mut window = Window::of(machine);
    let warning = "saving ends its connection";

    window.press("Change: Desk");
    assert!(!window.says(warning));
    window.press("Watch and control");
    assert!(window.says(warning));
    window.press("Save");
    assert!(window.says("Your desktop may ask you"));
    window.machine.host_answers(Some(Trouble::NoControl));
    window.settle();

    assert!(window.says("Your desktop does not let this computer be controlled"));
    assert_eq!(*window.machine.clients.borrow(), [desk]);
}

#[test]
fn a_computer_that_was_let_in_is_seen_from_here_once_the_user_says_where_it_is() {
    let machine = runs_a_host();
    let laptop = a_client(7, Some("Laptop"), Rights::Watch);
    machine.clients.borrow_mut().push(laptop.clone());
    let mut window = Window::of(machine);
    window.turn_to(Page::ThisComputer);

    window.press("See it from here: Laptop");
    assert!(window.says("you need no code"));
    window.type_in("Address", "192.0.2.23");
    window.press_key(Key::Enter);

    let hosts = window.machine.hosts.borrow().clone();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].fingerprint, laptop.fingerprint);
    assert!(window.says("192.0.2.23:47800"));
    window.turn_to(Page::ThisComputer);
    assert!(!window.says("See it from here"));
}

#[test]
fn the_server_of_a_computer_is_for_that_one_until_the_user_wants_it_for_this_one_too() {
    let mut window = Window::of(knows_a_desk());
    window.press("Add a computer");
    window.type_in("Address", "192.0.2.9");
    window.type_in("Code", "4821-7730");
    window.press("Add");
    window.machine.pairing_names(SERVER);
    window.settle();
    let own = |window: &Window| {
        let settings = window.machine.settings().unwrap();
        assert_eq!(
            settings.host_order().server,
            settings.server.as_ref().map(ToString::to_string)
        );
        settings.host_order().server
    };
    assert_eq!(own(&window), None);
    assert!(window.says("looked for through its server, find.example:443"));

    // Each is asked of the server that it named, and the other of none.
    window.press("Connect: 192.0.2.9:47800");
    window.press("Connect: Desk");
    let asked: Vec<_> = {
        let orders = window.machine.client_orders.borrow();
        orders.iter().map(|order| order.server.clone()).collect()
    };
    assert_eq!(asked, [Some(SERVER.to_owned()), None]);

    // It says so for as long as nobody has decided, also to who comes back.
    let mut again = Window::of(knows_a_desk());
    again.machine.hosts.borrow_mut()[0].server = Some(SERVER.to_owned());
    again.settle();
    again.turn_to(Page::Settings);
    assert!(again.says("“Desk” is found through find.example:443"));
    assert_eq!(own(&again), None);
    again.press("Use it here too: find.example:443");
    assert_eq!(own(&again).as_deref(), Some(SERVER));
    assert!(!again.says("Use it here too"));
}

#[test]
fn a_screen_that_nobody_chose_is_told_from_one_that_cannot_be_shown() {
    let machine = Pretended::default();
    machine.asks_for_its_screen();
    let mut window = Window::of(machine);
    window.turn_to(Page::ThisComputer);
    window.settle();

    for (trouble, said) in [
        (Trouble::ScreenRefused, "You chose none"),
        (Trouble::NoScreen, "The one that you chose cannot be shown"),
    ] {
        window.press(window.words.choose_screen);
        window.machine.user_answers_the_desktop(Err(trouble));
        window.settle();
        assert!(window.says(said), "{trouble}");
        assert!(window.says("still see the one from before"), "{trouble}");
    }
}

#[test]
fn an_address_where_another_computer_is_known_is_not_taken_for_a_known_one() {
    let machine = knows_a_desk();
    let laptop = a_client(7, Some("Laptop"), Rights::Watch);
    machine.clients.borrow_mut().push(laptop.clone());
    machine.runs_a_host();
    let before = machine.hosts.borrow().clone();
    let mut window = Window::of(machine);
    window.turn_to(Page::ThisComputer);

    window.press("See it from here: Laptop");
    window.type_in("Address", "192.0.2.1");
    window.press("Add");

    assert!(window.says("You know “Desk” at that address already"));
    assert_eq!(*window.machine.hosts.borrow(), before);
    window.type_in("Address", "9");
    window.press("Add");
    assert!(window.machine.hosts.borrow().iter().any(|host| {
        host.fingerprint == laptop.fingerprint && host.address == "192.0.2.19:47800"
    }));
}

/// A stream that goes `by` that way, 150 ms there and back, to somebody who
/// would look for a path, whether the other side would or not.
fn going(by: By, is_path_declined: bool) -> Going {
    Going {
        by,
        round_trip: Duration::from_millis(150),
        is_path_declined,
    }
}

#[test]
fn how_a_stream_goes_is_said_while_it_is_open() {
    let mut window = Window::of(knows_a_desk());
    window.press("Connect: Desk");
    let no_path = "the other computer has the direct path turned off";
    let ways = [
        (going(By::Address, false), "by the address", false),
        (going(By::Address, true), "by the address", true),
        (going(By::Server, false), "through your server", false),
        (going(By::DirectPath, true), "by a direct path", false),
    ];
    for (going, said, misses_a_path) in ways {
        window.machine.watched.set(Some(Watched {
            going: Some(going),
            latency: Some(Duration::from_micros(20_400)),
        }));
        window.settle();

        assert!(window.says(said), "{going:?}");
        assert!(window.says("about 20 ms late"));
        assert_eq!(window.says(no_path), misses_a_path, "{going:?}");
    }

    // Nothing that was true of the connection before is said while it is lost.
    window.machine.watched.set(Some(Watched {
        going: None,
        latency: None,
    }));
    window.settle();
    assert!(window.says("The connection was lost, and is made again"));
    assert!(!window.says("by a direct path") && !window.says("ms late"));

    window.machine.client_ends("192.0.2.1:47800", Ok(()));
    window.settle();
    assert!(!window.says("The connection was lost"));
}

#[test]
fn how_the_stream_of_somebody_who_came_in_goes_is_said_too() {
    let machine = runs_a_host();
    let laptop = a_client(1, Some("Laptop"), Rights::Watch);
    machine.host_streams_to(&laptop);
    let mut window = Window::of(machine);
    window.turn_to(Page::ThisComputer);

    window
        .machine
        .host_says(|status| status.going = Some(going(By::Address, true)));
    window.settle();

    assert!(window.says("about 150 ms there and back"));
    assert!(window.says("the other computer has the direct path turned off"));
}

#[test]
fn why_a_computer_is_not_shown_is_said_beside_it() {
    let mut window = Window::of(knows_a_desk());
    window.press("Connect: Desk");

    let busy = Err(Trouble::Busy);
    window.machine.client_ends("192.0.2.1:47800", busy);
    window.settle();

    assert!(window.says("only one can be at a time"));
    assert!(window.says("Connect: Desk"));
}

#[test]
fn a_computer_is_forgotten_only_once_the_user_has_said_so_twice() {
    let mut window = Window::of(knows_a_desk());
    window.press("Change: Desk");
    window.press("Forget");
    assert_eq!(window.machine.hosts.borrow().len(), 1);

    window.press("Yes, forget");

    assert_eq!(window.machine.hosts.borrow().len(), 0);
    assert!(window.says("No computers yet"));
}

#[test]
fn others_are_let_in_with_a_button_and_a_code() {
    let mut window = Window::of(Pretended::default());
    window.turn_to(Page::ThisComputer);
    assert!(window.says("Nobody can get into this computer"));

    window.press("Allow access");
    window.settle();
    assert!(window.says("Your desktop may ask you"));
    window.machine.runs_a_host();
    window.settle();
    window.press("Let somebody in");
    window.press("Watch and control");
    window.press("Show the code");
    let asked = Ask::Invite {
        may: Rights::Control,
        name: None,
    };
    assert_eq!(window.asked(), [asked]);
    window.machine.short_name.set(Some(SHORT_NAME));
    window.machine.host_answers(None);
    window.settle();

    for said in ["4821-7730", "192.0.2.7:47800", SHORT_NAME, "Good for 5:00"] {
        assert!(window.says(said), "{said}");
    }
}

#[test]
fn a_host_whose_port_cannot_be_had_is_started_on_another_with_a_button() {
    for (trouble, said) in [
        (Trouble::PortTaken, "taken by another program"),
        (Trouble::PortKept, "The system does not give out the port"),
    ] {
        let mut window = Window::of(Pretended::default());
        window.turn_to(Page::ThisComputer);
        window.press("Allow access");
        window.machine.host_ends(Err(trouble));
        window.settle();
        assert!(window.says(said), "{trouble}");

        window.press("Use another port");

        let orders = window.machine.host_orders.borrow().clone();
        assert_eq!(orders.len(), 2);
        assert_ne!(orders[1].listen.port(), orders[0].listen.port());
    }
}

#[test]
fn it_is_said_whether_an_icon_shows_that_others_may_come_in() {
    let mut window = Window::of(runs_a_host());
    window.turn_to(Page::ThisComputer);
    let Words { icon, no_icon, .. } = window.words;
    // Not known yet.
    assert!(!window.says(icon) && !window.says(no_icon));

    for (has_icon, said, unsaid) in [(true, icon, no_icon), (false, no_icon, icon)] {
        window
            .machine
            .host_says(|status| status.has_icon = Some(has_icon));
        window.settle();
        assert!(window.says(said) && !window.says(unsaid));
    }
}

#[test]
fn a_host_that_runs_is_told_to_stop() {
    let mut window = Window::of(runs_a_host());
    window.turn_to(Page::ThisComputer);

    window.press("Stop allowing it");

    assert_eq!(window.asked(), [Ask::Stop]);
    assert!(window.says("Closing access"));
}

#[test]
fn a_client_is_forgotten_only_once_the_user_has_said_so_twice() {
    let machine = runs_a_host();
    let laptop = a_client(1, Some("Laptop"), Rights::Control);
    machine.clients.borrow_mut().push(laptop);
    let mut window = Window::of(machine);
    window.turn_to(Page::ThisComputer);

    window.press("Forget: Laptop");
    assert_eq!(window.machine.clients.borrow().len(), 1);
    window.press("Yes, forget");

    assert_eq!(window.machine.clients.borrow().len(), 0);
    assert!(window.says("Nobody yet."));
}

#[test]
fn a_setting_counts_as_soon_as_it_is_changed() {
    let mut window = Window::of(knows_a_desk());
    window.turn_to(Page::Settings);
    window.press("Send and play sound");

    window.turn_to(Page::Computers);
    window.press("Connect: Desk");

    assert!(!window.machine.client_orders.borrow()[0].sound);
}

#[test]
fn a_server_is_checked_while_it_is_typed_and_finds_computers_from_then_on() {
    let mut window = Window::of(knows_a_desk());
    window.turn_to(Page::Settings);
    let field = "Server that finds your computers (optional)";
    let (first, rest) = SERVER.split_at(40);

    window.type_in(field, first);
    assert!(window.says("it does not count yet"));
    window.type_in(field, rest);
    assert!(!window.says("it does not count yet"));

    window.turn_to(Page::Computers);
    window.press("Connect: Desk");
    let orders = window.machine.client_orders.borrow();
    assert_eq!(orders[0].server.as_deref(), Some(SERVER));
}

#[test]
fn what_a_computer_can_do_is_said_plainly_and_in_the_words_of_the_programs_when_asked() {
    let mut window = Window::high(Pretended::default());
    window.turn_to(Page::Settings);
    window.press("Check");
    window.machine.finishes_the_check();
    window.settle();
    assert!(window.says("Compress H.264 video"));
    assert!(window.says("HEVC takes its place"));
    // It can do that, whatever else could not.
    assert!(!window.says("H.264 takes its place"));
    assert!(!window.says("NVIDIA"));

    window.press("Show the technical details (in English)");

    assert!(window.says("nvdec: no NVIDIA driver is installed"));
}

#[test]
fn settings_that_change_while_others_may_come_in_count_with_a_button() {
    let machine = runs_a_host();
    let order = crate::settings::Settings::default().host_order();
    machine.host_says(|status| status.order = Some(order));
    let mut window = Window::of(machine);
    window.turn_to(Page::Settings);
    assert!(window.says("Changes count from the next time"));

    window.press("Send and play sound");
    window.turn_to(Page::ThisComputer);
    window.press("Start it again with these");
    window.machine.host_ends(Ok(()));
    window.settle();

    let orders = window.machine.host_orders.borrow();
    assert_eq!(orders.len(), 1);
    assert!(!orders[0].sound);
}

#[test]
fn another_display_is_shown_once_the_user_has_chosen_it_and_the_host_starts_again() {
    let machine = runs_a_host();
    machine.has_displays(vec![a_display("a", 0, 0), a_display("b", 1_920, 0)]);
    let order = crate::settings::Settings::default().host_order();
    machine.host_says(|status| status.order = Some(order));
    let mut window = Window::high(machine);
    window.turn_to(Page::ThisComputer);
    window.settle();
    assert!(window.says("1: the main one, 1920 × 1080"));

    window.press("2: on the right, 1920 × 1080");
    window.press("Start it again with these");
    window.machine.host_ends(Ok(()));
    window.settle();

    let orders = window.machine.host_orders.borrow();
    assert_eq!(orders[0].display.as_deref(), Some("b"));
}

#[test]
fn where_the_desktop_asks_for_the_screen_it_does_so_again_with_a_button() {
    let machine = runs_a_host();
    machine.asks_for_its_screen();
    let mut window = Window::high(machine);
    window.turn_to(Page::ThisComputer);
    window.settle();

    window.press("Choose another");
    assert!(window.says("in the window that your desktop has opened"));
    window.machine.user_answers_the_desktop(Ok(()));
    window.settle();

    assert!(window.says("the one that you chose from the next time"));
    // Whoever is connected goes on seeing the one from before.
    assert_eq!(window.asked(), []);
}

/// A machine that knew of a newer version the last time it was started.
fn knows_a_newer_version() -> Pretended {
    let machine = Pretended::default();
    let mut known = cast_updates::Known::nothing(machine.now());
    known.learn(Some(a_newer_version()));
    machine.keep_known_versions(&known).unwrap();
    machine
}

#[test]
fn a_newer_version_is_told_on_every_page_with_a_link_to_it() {
    let mut window = Window::of(knows_a_newer_version());
    for page in Page::ALL {
        window.harness.state_mut().page = page;
        window.settle();
        assert!(window.says("There is a new version: NiquinCast 99.2.0"));
    }

    window.harness.get_by_label("See it on GitHub").click();
    window.harness.step();

    let commands = &window.harness.output().platform_output.commands;
    let opened: Vec<_> = commands
        .iter()
        .filter_map(|command| match command {
            OutputCommand::OpenUrl(open) => Some(open.url.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(opened, [a_newer_version().page()]);
}

#[test]
fn who_does_not_want_to_hear_of_new_versions_says_so_once() {
    let mut window = Window::high(knows_a_newer_version());
    window.turn_to(Page::Settings);
    assert!(window.says("GitHub is asked"));

    window.press("Say when there is a new version");
    window.machine.passes(Duration::from_hours(48));
    window.settle();

    assert!(!window.says("There is a new version"));
    assert_eq!(window.machine.times_asked_for_versions(), 0);
    assert!(!window.machine.settings().unwrap().look_for_updates);
}

#[test]
fn a_host_starts_at_login_and_stays_awake_only_if_the_user_wants_that() {
    let mut window = Window::high(Pretended::default());
    window.turn_to(Page::ThisComputer);
    window.settle();
    window.settle();
    assert!(!window.machine.at_login.get().is_on);
    assert!(!window.machine.settings().unwrap().keep_awake);

    window.press("Allow access when I log in");
    window.press("Keep it from going to sleep while others may come in");
    assert!(window.machine.at_login.get().is_on);
    // Nobody comes in for that now.
    assert!(window.machine.host_orders.borrow().is_empty());

    window.press("Allow access");
    assert!(window.machine.host_orders.borrow()[0].keep_awake);
}

#[test]
fn what_keeps_a_host_from_starting_at_login_is_said() {
    let obstacles = [
        Obstacle::NoSystemd,
        Obstacle::NotInstalled,
        Obstacle::SilentDesktop,
        Obstacle::Forbidden,
        Obstacle::TurnedOff,
    ];
    for obstacle in obstacles {
        let machine = Pretended::default();
        machine.at_login.set(AtLogin {
            is_on: false,
            obstacle: Some(obstacle),
        });
        let mut window = Window::high(machine);
        window.turn_to(Page::ThisComputer);
        window.settle();
        window.settle();

        assert!(window.says((window.words.not_at_login)(obstacle)));
        window.press("Allow access when I log in");
        assert!(!window.machine.at_login.get().is_on);
    }
}

#[test]
fn everything_is_reached_with_the_keyboard_alone() {
    let mut window = Window::of(knows_a_desk());

    // Past the three pages, to the first computer.
    for _ in 0..4 {
        window.press_key(Key::Tab);
    }
    let focused = window.harness.get_by_label("Connect: Desk");
    assert!(focused.accesskit_node().is_focused());
    window.press_key(Key::Enter);

    assert_eq!(window.machine.client_orders.borrow().len(), 1);
}
