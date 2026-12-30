//! Every page, drawn for a person to look at.

use std::path::PathBuf;

use super::*;
use crate::look::Colours;
use crate::model::computers::Form;
use crate::testing::{a_display, canvas, fingerprint};
use cast_identity::KnownHost;

/// As narrow as the window gets.
const NARROW: Vec2 = Vec2::new(crate::LEAST_SIZE[0], HIGH);

/// Something to see: its name, the machine it is on, and how it comes about.
type Sight = (&'static str, Pretended, fn(&mut Window));

fn sights() -> Vec<Sight> {
    let mut sights = of_the_computers();
    sights.extend(of_the_streams());
    sights.extend(of_this_computer());
    sights.extend(of_the_screen());
    sights.extend(of_nobody());
    sights.extend(of_the_settings());
    sights
}

/// A computer that knows some others.
fn some_computers() -> Pretended {
    let machine = knows_a_desk();
    let more = [
        a_host("192.0.2.23:47800", Some("Portátil")),
        a_host("studio.example:47800", None),
    ];
    machine.hosts.borrow_mut().extend(more);
    machine
}

/// A computer that lets some others in, of which one is connected.
fn some_clients() -> Pretended {
    let machine = runs_a_host();
    let clients = [
        a_client(1, Some("Portátil"), Rights::Control),
        a_client(0xAB, None, Rights::Watch),
    ];
    machine.host_streams_to(&clients[0]);
    machine.clients.borrow_mut().extend(clients);
    machine
}

/// Has a stream of the laptop be open that goes `by` that way.
fn shows_the_laptop(window: &mut Window, by: By, is_path_declined: bool) {
    let settings = crate::settings::Settings::default();
    let machine = Rc::clone(&window.machine);
    let computers = &mut window.harness.state_mut().computers;
    computers.connect(machine.as_ref(), &settings, "192.0.2.23:47800", false);
    let millis = if by == By::DirectPath { 20 } else { 163 };
    machine.watched.set(Some(Watched {
        going: Some(going(by, is_path_declined)),
        latency: Some(Duration::from_millis(millis)),
    }));
}

/// How streams go, at either end.
fn of_the_streams() -> Vec<Sight> {
    vec![
        ("computers-by-a-direct-path", some_computers(), |window| {
            shows_the_laptop(window, By::DirectPath, false);
        }),
        ("computers-through-the-server", some_computers(), |window| {
            shows_the_laptop(window, By::Server, false);
        }),
        ("computers-without-a-path", some_computers(), |window| {
            shows_the_laptop(window, By::Address, true);
        }),
        ("computers-connecting-again", some_computers(), |window| {
            shows_the_laptop(window, By::DirectPath, false);
            window.machine.watched.set(Some(Watched {
                going: None,
                latency: None,
            }));
        }),
        ("this-computer-by-a-direct-path", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window.machine.host_says(|status| {
                status.going = Some(Going {
                    round_trip: Duration::from_millis(17),
                    ..going(By::DirectPath, false)
                });
            });
        }),
        ("this-computer-without-a-path", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window
                .machine
                .host_says(|status| status.going = Some(going(By::Address, true)));
        }),
    ]
}

fn of_the_computers() -> Vec<Sight> {
    vec![
        ("computers-none", Pretended::default(), |_| {}),
        ("computers-new-version", knows_a_newer_version(), |_| {}),
        ("computers", some_computers(), |window| {
            let settings = crate::settings::Settings::default();
            let machine = Rc::clone(&window.machine);
            let computers = &mut window.harness.state_mut().computers;
            for address in ["192.0.2.23:47800", "studio.example:47800"] {
                computers.connect(machine.as_ref(), &settings, address, false);
            }
            machine.client_ends("studio.example:47800", Err(Trouble::NotFound));
        }),
        ("computers-adding", some_computers(), |window| {
            window.press(window.words.add_a_computer);
            window.type_in(window.words.address, "192.0.2.40");
            window.type_in(window.words.code, "4821-7731");
            window.press(window.words.add);
            window.machine.pairing_ends(Err(Trouble::WrongCode));
        }),
        (
            "computers-adding-without-a-server",
            some_computers(),
            |window| {
                window.press(window.words.add_a_computer);
                window.type_in(window.words.address, SHORT_NAME);
                window.type_in(window.words.code, "4821-7731");
                window.press(window.words.add);
            },
        ),
        ("computers-with-a-server", some_computers(), |window| {
            window.press(window.words.add_a_computer);
            window.type_in(window.words.address, "192.0.2.40");
            window.type_in(window.words.code, "4821-7731");
            window.press(window.words.add);
            window.machine.pairing_names(SERVER);
            window.settle();
        }),
        ("computers-changing", some_computers(), |window| {
            let computers = &mut window.harness.state_mut().computers;
            let entries = computers.entries().unwrap();
            computers.begin_editing(&entries[0], Some(Rights::Watch));
        }),
        (
            "computers-adding-without-a-code",
            some_clients(),
            |window| {
                window.turn_to(Page::ThisComputer);
                let see = window.words.see_from_here;
                window.press(&(window.words.of_computer)(see, "Portátil"));
                window.type_in(window.words.address, "192.0.2.23");
            },
        ),
        (
            "computers-changing-one-that-is-connected",
            knows_a_desk(),
            |window| {
                window.machine.runs_a_host();
                let desk = a_client(1, None, Rights::Watch);
                window.machine.host_streams_to(&desk);
                window.machine.clients.borrow_mut().push(desk);
                window.settle();
                let computers = &mut window.harness.state_mut().computers;
                let entries = computers.entries().unwrap();
                computers.begin_editing(&entries[0], Some(Rights::Watch));
                if let Form::Editing(editing) = &mut computers.form {
                    editing.may = Some(Rights::Control);
                }
            },
        ),
        ("computers-asking-the-desktop", knows_a_desk(), |window| {
            window.machine.runs_a_host();
            window.settle();
            let change = window.words.change;
            window.press(&(window.words.of_computer)(change, "Desk"));
            window.press((window.words.may)(Rights::Control));
            window.press(window.words.save);
        }),
        ("computers-at-a-taken-address", some_clients(), |window| {
            let desk = KnownHost {
                fingerprint: fingerprint(9),
                ..a_host("192.0.2.23:47800", Some("Desk"))
            };
            window.machine.hosts.borrow_mut().push(desk);
            window.turn_to(Page::ThisComputer);
            window.settle();
            let see = window.words.see_from_here;
            window.press(&(window.words.of_computer)(see, "Portátil"));
            window.type_in(window.words.address, "192.0.2.23");
            window.press(window.words.add);
        }),
        ("computers-forgetting", some_computers(), |window| {
            let computers = &mut window.harness.state_mut().computers;
            let entries = computers.entries().unwrap();
            computers.begin_editing(&entries[0], Some(Rights::Watch));
            if let Form::Editing(editing) = &mut computers.form {
                editing.is_forgetting = true;
            }
        }),
    ]
}

fn of_this_computer() -> Vec<Sight> {
    vec![
        ("this-computer-off", Pretended::default(), |window| {
            window.turn_to(Page::ThisComputer);
        }),
        ("this-computer-failed", Pretended::default(), |window| {
            window.turn_to(Page::ThisComputer);
            window.press(window.words.allow);
            window.machine.host_ends(Err(Trouble::NoScreen));
        }),
        ("this-computer-port-taken", Pretended::default(), |window| {
            window.turn_to(Page::ThisComputer);
            window.press(window.words.allow);
            window.machine.host_ends(Err(Trouble::PortKept));
        }),
        ("this-computer-firewall", runs_a_host(), |window| {
            window.turn_to(Page::ThisComputer);
            *window.machine.remedy.borrow_mut() = Some("New-NetFirewallRule".to_owned());
            window
                .machine
                .now
                .set(window.machine.now.get() + Duration::from_secs(9));
            window.settle();
        }),
        ("this-computer-starting", Pretended::default(), |window| {
            window.turn_to(Page::ThisComputer);
            window.press(window.words.allow);
            *window.machine.host.borrow_mut() = Some(Status::default());
        }),
        ("this-computer-on", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window
                .machine
                .host_says(|status| status.has_icon = Some(true));
        }),
        ("this-computer-no-icon", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window
                .machine
                .host_says(|status| status.has_icon = Some(false));
        }),
        ("this-computer-findable", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window
                .machine
                .host_says(|status| status.is_findable = Some(true));
        }),
        ("this-computer-not-findable", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window
                .machine
                .host_says(|status| status.is_findable = Some(false));
            window.settle();
            let later = window.machine.now.get() + Duration::from_secs(9);
            window.machine.now.set(later);
        }),
        ("this-computer-restart", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            let mut order = crate::settings::Settings::default().host_order();
            order.sound = false;
            window
                .machine
                .host_says(|status| status.order = Some(order));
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
        ("this-computer-code-elsewhere", some_clients(), |window| {
            window.turn_to(Page::ThisComputer);
            window.press(window.words.let_in);
            window.press(window.words.show_code);
            window.machine.short_name.set(Some(SHORT_NAME));
            window.machine.host_answers(None);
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
    ]
}

/// The screen of this computer that others see.
fn of_the_screen() -> Vec<Sight> {
    let with_displays = || {
        let machine = runs_a_host();
        machine.has_displays(vec![
            a_display("a", -1_920, 0),
            a_display("b", 0, 0),
            a_display("c", 1_920, 0),
        ]);
        machine
    };
    let at_a_desktop = || {
        let machine = runs_a_host();
        machine.asks_for_its_screen();
        machine
    };
    vec![
        ("this-computer-displays", with_displays(), |window| {
            window.turn_to(Page::ThisComputer);
            window.settle();
            let draft = &mut window.harness.state_mut().preferences.draft;
            draft.display = Some("c".to_owned());
        }),
        ("this-computer-display-missing", with_displays(), |window| {
            window.turn_to(Page::ThisComputer);
            window.settle();
            let draft = &mut window.harness.state_mut().preferences.draft;
            draft.display = Some("unplugged".to_owned());
        }),
        ("this-computer-screen", at_a_desktop(), |window| {
            window.turn_to(Page::ThisComputer);
        }),
        ("this-computer-screen-asking", at_a_desktop(), |window| {
            window.turn_to(Page::ThisComputer);
            window.settle();
            window.press(window.words.choose_screen);
        }),
        ("this-computer-screen-chosen", at_a_desktop(), |window| {
            window.turn_to(Page::ThisComputer);
            window.settle();
            window.press(window.words.choose_screen);
            window.machine.user_answers_the_desktop(Ok(()));
        }),
        ("this-computer-screen-kept", at_a_desktop(), |window| {
            window.turn_to(Page::ThisComputer);
            window.settle();
            window.press(window.words.choose_screen);
            let no = Err(Trouble::ScreenRefused);
            window.machine.user_answers_the_desktop(no);
        }),
        ("this-computer-screen-failed", at_a_desktop(), |window| {
            window.turn_to(Page::ThisComputer);
            window.settle();
            window.press(window.words.choose_screen);
            let broken = Err(Trouble::NoScreen);
            window.machine.user_answers_the_desktop(broken);
        }),
    ]
}

/// What this computer does while nobody is at it.
fn of_nobody() -> Vec<Sight> {
    fn turned_to_with(window: &mut Window, is_on: bool, obstacle: Option<Obstacle>) {
        window.machine.at_login.set(AtLogin { is_on, obstacle });
        window.turn_to(Page::ThisComputer);
        window.settle();
    }
    vec![
        ("this-computer-at-login", Pretended::default(), |window| {
            turned_to_with(window, true, None);
            let draft = &mut window.harness.state_mut().preferences.draft;
            draft.keep_awake = true;
        }),
        ("this-computer-refused", Pretended::default(), |window| {
            turned_to_with(window, false, None);
            window.settle();
            window.machine.keeps_login_as_it_is();
            window.press(window.words.at_login);
        }),
        ("this-computer-no-systemd", Pretended::default(), |window| {
            turned_to_with(window, false, Some(Obstacle::NoSystemd));
        }),
        ("this-computer-not-installed", Pretended::default(), |w| {
            turned_to_with(w, false, Some(Obstacle::NotInstalled));
        }),
        ("this-computer-silent-desktop", Pretended::default(), |w| {
            turned_to_with(w, true, Some(Obstacle::SilentDesktop));
        }),
        ("this-computer-forbidden", Pretended::default(), |window| {
            turned_to_with(window, false, Some(Obstacle::Forbidden));
        }),
        ("this-computer-turned-off", Pretended::default(), |window| {
            turned_to_with(window, false, Some(Obstacle::TurnedOff));
        }),
    ]
}

fn of_the_settings() -> Vec<Sight> {
    vec![
        ("settings-new-version", knows_a_newer_version(), |window| {
            window.turn_to(Page::Settings);
        }),
        ("settings", Pretended::default(), |window| {
            window.turn_to(Page::Settings);
        }),
        ("settings-server-of-another", some_computers(), |window| {
            for host in window.machine.hosts.borrow_mut().iter_mut() {
                host.server = Some(SERVER.to_owned());
            }
            window.turn_to(Page::Settings);
        }),
        ("settings-restart", runs_a_host(), |window| {
            window.turn_to(Page::Settings);
            let order = crate::settings::Settings::default().host_order();
            window
                .machine
                .host_says(|status| status.order = Some(order));
            window.press(window.words.sound);
        }),
        ("settings-details", Pretended::default(), |window| {
            window.turn_to(Page::Settings);
            window.press(window.words.try_it);
            window.machine.finishes_the_check();
            window.settle();
            window.press(window.words.show_details);
        }),
        ("settings-checked", Pretended::default(), |window| {
            window.turn_to(Page::Settings);
            let draft = &mut window.harness.state_mut().preferences.draft;
            draft.megabits = "0".to_owned();
            draft.server = SERVER.to_owned();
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
        } else if name.starts_with("this-computer") {
            size.y = HIGH / 1.6;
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
