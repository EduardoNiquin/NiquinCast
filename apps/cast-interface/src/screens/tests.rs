use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use cast_core::trouble::Trouble;
use cast_identity::Rights;
use cast_local::desk::{Ask, Status};
use eframe::egui::{Key, Theme, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use super::*;
use crate::look::{self, Colours};
use crate::model::computers::Form;
use crate::testing::canvas::{self, Textures};
use crate::testing::{Pretended, a_client, a_host};
use crate::words::Language;

/// The window as it opens.
const SIZE: Vec2 = Vec2::new(840.0, 620.0);
/// High enough for all of a page that would have to be scrolled.
const HIGH: f32 = 1_260.0;
/// As narrow as the window gets.
const NARROW: Vec2 = Vec2::new(crate::LEAST_SIZE[0], HIGH);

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

    fn drawn(machine: Pretended, language: Language, theme: Theme, size: Vec2, scale: f32) -> Self {
        let machine = Rc::new(machine);
        let textures = Textures::default();
        let words = language.words();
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
fn why_a_computer_is_not_shown_is_said_beside_it() {
    let mut window = Window::of(knows_a_desk());
    window.press("Connect: Desk");

    let busy = Err(Trouble::Busy);
    window.machine.client_ends("192.0.2.1:47800", busy);
    window.settle();

    assert!(window.says("busy with somebody else"));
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
    window.machine.host_answers(None);
    window.settle();

    for said in ["4821-7730", "192.0.2.7:47800", "Good for 5:00"] {
        assert!(window.says(said), "{said}");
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

/// Something to see: its name, the machine it is on, and how it comes about.
type Sight = (&'static str, Pretended, fn(&mut Window));

fn sights() -> Vec<Sight> {
    let some_computers = || {
        let machine = knows_a_desk();
        let more = [
            a_host("192.0.2.23:47800", Some("Portátil")),
            a_host("studio.example:47800", None),
        ];
        machine.hosts.borrow_mut().extend(more);
        machine
    };
    let some_clients = || {
        let machine = runs_a_host();
        let clients = [
            a_client(1, Some("Portátil"), Rights::Control),
            a_client(0xAB, None, Rights::Watch),
        ];
        machine.host_streams_to(&clients[0]);
        machine.clients.borrow_mut().extend(clients);
        machine
    };
    vec![
        ("computers-none", Pretended::default(), |_| {}),
        ("computers", some_computers(), |window| {
            let settings = crate::settings::Settings::default();
            let machine = Rc::clone(&window.machine);
            let computers = &mut window.harness.state_mut().computers;
            for address in ["192.0.2.23:47800", "studio.example:47800"] {
                computers.connect(machine.as_ref(), &settings, address, false);
            }
            machine.client_ends("studio.example:47800", Err(Trouble::Unreachable));
        }),
        ("computers-adding", some_computers(), |window| {
            window.press(window.words.add_a_computer);
            window.type_in(window.words.address, "192.0.2.40");
            window.type_in(window.words.code, "4821-7731");
            window.press(window.words.add);
            window.machine.pairing_ends(Err(Trouble::WrongCode));
        }),
        ("computers-changing", some_computers(), |window| {
            let computers = &mut window.harness.state_mut().computers;
            let entries = computers.entries().unwrap();
            computers.begin_editing(&entries[0]);
        }),
        ("computers-forgetting", some_computers(), |window| {
            let computers = &mut window.harness.state_mut().computers;
            let entries = computers.entries().unwrap();
            computers.begin_editing(&entries[0]);
            if let Form::Editing(editing) = &mut computers.form {
                editing.is_forgetting = true;
            }
        }),
        ("this-computer-off", Pretended::default(), |window| {
            window.turn_to(Page::ThisComputer);
        }),
        ("this-computer-failed", Pretended::default(), |window| {
            window.turn_to(Page::ThisComputer);
            window.press(window.words.allow);
            window.machine.host_ends(Err(Trouble::CannotListen));
        }),
        ("this-computer-starting", Pretended::default(), |window| {
            window.turn_to(Page::ThisComputer);
            window.press(window.words.allow);
            *window.machine.host.borrow_mut() = Some(Status::default());
        }),
        ("this-computer-on", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
        }),
        ("this-computer-letting-in", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window.press(window.words.let_in);
        }),
        ("this-computer-code", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window.press(window.words.let_in);
            window.press(window.words.show_code);
            window.machine.host_answers(None);
            let now = window.machine.now.get();
            window.machine.now.set(now + Duration::from_secs(28));
        }),
        ("this-computer-paired", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window.press(window.words.let_in);
            window.press(window.words.show_code);
            window.machine.host_answers(None);
            window.settle();
            let tablet = a_client(3, Some("Tablet"), Rights::Watch);
            window.machine.clients.borrow_mut().push(tablet);
            window.machine.host_says(|status| status.invitation = None);
        }),
        ("settings", Pretended::default(), |window| {
            window.turn_to(Page::Settings);
        }),
        ("settings-checked", Pretended::default(), |window| {
            window.turn_to(Page::Settings);
            window.harness.state_mut().preferences.draft.megabits = "0".to_owned();
            let machine = Rc::clone(&window.machine);
            let preferences = &mut window.harness.state_mut().preferences;
            preferences.try_everything(machine.as_ref());
            machine.finishes_the_check();
        }),
    ]
}

/// Where a person finds the pictures.
fn pictures() -> PathBuf {
    let target = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/interface");
    std::fs::create_dir_all(&target).unwrap();
    target
}

/// Draws every page for a person to look at. That it can be done says that
/// there is a letter for all that is said.
fn draw_every_page(language: Language, theme: Theme) {
    /// Sharper than most displays, for who looks at them closely.
    const SCALE: f32 = 1.5;

    let directory = pictures();
    let in_short = match language {
        Language::Spanish => "es",
        Language::English => "en",
    };
    let look = match theme {
        Theme::Light => "light",
        Theme::Dark => "dark",
    };
    for (name, machine, act) in sights() {
        let mut size = SIZE;
        if name.starts_with("settings") {
            size.y = HIGH;
        }
        let mut window = Window::drawn(machine, language, theme, size, SCALE);
        act(&mut window);
        window.settle();

        let back = Colours::of(theme).back;
        let picture = canvas::picture(&window.harness, &window.textures, back);

        let file = format!("{name}-{in_short}-{look}.png");
        picture.save(directory.join(file)).unwrap();
    }
}

#[test]
fn every_page_is_drawn_in_spanish_and_light() {
    draw_every_page(Language::Spanish, Theme::Light);
}

#[test]
fn every_page_is_drawn_in_spanish_and_dark() {
    draw_every_page(Language::Spanish, Theme::Dark);
}

#[test]
fn every_page_is_drawn_in_english_and_light() {
    draw_every_page(Language::English, Theme::Light);
}

#[test]
fn every_page_is_drawn_in_english_and_dark() {
    draw_every_page(Language::English, Theme::Dark);
}

#[test]
fn nothing_is_cut_off_in_the_narrowest_window() {
    for language in [Language::Spanish, Language::English] {
        for (name, machine, act) in sights() {
            let mut window = Window::drawn(machine, language, Theme::Light, NARROW, 1.0);
            act(&mut window);
            window.settle();

            for node in window.harness.root().children_recursive() {
                let node = node.accesskit_node();
                // What has no place holds others that have one.
                let right = node.bounding_box().map_or(0.0, |place| place.x1);
                assert!(
                    right <= f64::from(NARROW.x) + 0.5,
                    "{name} in {language:?}: {:?} ends at {right}",
                    node.label(),
                );
            }
        }
    }
}
