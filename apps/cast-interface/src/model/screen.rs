//! Which screen of this computer others see.

use std::sync::mpsc::{Receiver, TryRecvError};

use cast_core::displays::{Display, Displays};
use cast_core::trouble::Trouble;

use crate::machine::{Machine, Running};

/// The choice between the screens of this computer.
#[derive(Default)]
pub(crate) struct Screen {
    /// What there is to choose from, once this computer has said so.
    known: Option<Displays>,
    asking: Option<Receiver<Result<Displays, Trouble>>>,
    /// Whether the page with the choice was seen the last time.
    was_seen: bool,
    /// The program that has the desktop ask, until the user has answered.
    choosing: Option<Box<dyn Running>>,
    /// What came of that.
    pub(crate) outcome: Option<Result<(), Trouble>>,
}

/// What the user chooses with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Choice {
    /// The desktop asks them.
    AtTheDesktop {
        /// Whether it does so now.
        is_asking: bool,
    },
    /// One of these.
    Among {
        displays: Vec<Listed>,
        /// Whether the one that was chosen is not there.
        is_missing: bool,
    },
}

/// A display, as the user finds it among the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    /// How it is kept in the settings: the main one, whichever that is, by
    /// nothing.
    pub(crate) kept_as: Option<String>,
    pub(crate) is_chosen: bool,
    pub(crate) place: Place,
    /// Its width and height, in pixels.
    pub(crate) size: (u32, u32),
}

/// Where a display is, as somebody says who sits before them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Main,
    // Beside the main one.
    Left,
    Right,
    Above,
    Below,
}

impl Screen {
    /// What there is to choose from, if there is a choice, where `chosen` is
    /// what the settings have.
    pub(crate) fn choice(&self, chosen: Option<&str>) -> Option<Choice> {
        let displays = match self.known.as_ref()? {
            Displays::AskedByTheDesktop => {
                let is_asking = self.choosing.is_some();
                return Some(Choice::AtTheDesktop { is_asking });
            }
            Displays::OneOf(displays) => displays,
        };
        let is_missing = chosen.is_some_and(|id| displays.iter().all(|one| one.id != id));
        if displays.len() < 2 && !is_missing {
            return None;
        }
        let main = displays.iter().find(|display| display.is_main);
        let listed = displays.iter().map(|display| Listed {
            kept_as: (!display.is_main).then(|| display.id.clone()),
            is_chosen: match chosen {
                Some(id) => display.id == id,
                None => display.is_main,
            },
            place: main.map_or(Place::Main, |main| Place::of(display, main)),
            size: (display.width, display.height),
        });
        Some(Choice::Among {
            displays: listed.collect(),
            is_missing,
        })
    }

    /// Has the desktop ask the user.
    pub(crate) fn choose(&mut self, machine: &dyn Machine) {
        self.outcome = None;
        match machine.choose_screen() {
            Ok(program) => self.choosing = Some(program),
            Err(trouble) => self.outcome = Some(Err(trouble)),
        }
    }

    /// Looks what has become of everything, and which displays there are each
    /// time that the user turns to the page with the choice.
    pub(crate) fn refresh(&mut self, machine: &dyn Machine, is_seen: bool) {
        if is_seen && !self.was_seen {
            self.asking = Some(machine.displays());
        }
        self.was_seen = is_seen;
        if let Some(asking) = &self.asking {
            match asking.try_recv() {
                Ok(answer) => {
                    self.asking = None;
                    // Whoever cannot say it shows no screen either, and says
                    // why when it is started.
                    self.known = answer.ok();
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.asking = None,
            }
        }
        if let Some(ended) = self.choosing.as_mut().and_then(|program| program.ended()) {
            self.choosing = None;
            self.outcome = Some(ended);
        }
    }
}

impl Place {
    fn of(display: &Display, main: &Display) -> Self {
        let ends = |start: i32, length: u32| i64::from(start) + i64::from(length);
        if display.is_main {
            Self::Main
        } else if ends(display.x, display.width) <= i64::from(main.x) {
            Self::Left
        } else if i64::from(display.x) >= ends(main.x, main.width) {
            Self::Right
        } else if display.y < main.y {
            Self::Above
        } else {
            Self::Below
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Pretended, a_display};

    fn seen(machine: &Pretended) -> Screen {
        let mut screen = Screen::default();
        screen.refresh(machine, true);
        screen
    }

    /// The displays to choose from on `machine`, and whether the chosen one is
    /// missing.
    fn among(machine: &Pretended, chosen: Option<&str>) -> (Vec<Listed>, bool) {
        match seen(machine).choice(chosen) {
            Some(Choice::Among {
                displays,
                is_missing,
            }) => (displays, is_missing),
            other => panic!("there is {other:?}"),
        }
    }

    #[test]
    fn there_is_nothing_to_choose_with_one_display_that_was_never_chosen() {
        let machine = Pretended::default();
        machine.has_displays(vec![a_display("a", 0, 0)]);

        assert_eq!(seen(&machine).choice(None), None);
        assert_eq!(Screen::default().choice(None), None);
    }

    #[test]
    fn each_display_is_told_by_where_it_is_from_the_main_one() {
        let machine = Pretended::default();
        machine.has_displays(vec![
            a_display("a", -1_920, 300),
            a_display("b", 0, 0),
            a_display("c", 200, -1_080),
            a_display("d", 0, 1_080),
            a_display("e", 1_920, -5),
        ]);

        let (displays, _) = among(&machine, None);

        let places: Vec<_> = displays.iter().map(|listed| listed.place).collect();
        let expected = [
            Place::Left,
            Place::Main,
            Place::Above,
            Place::Below,
            Place::Right,
        ];
        assert_eq!(places, expected);
    }

    #[test]
    fn the_main_display_is_kept_by_nothing_and_any_other_by_its_name() {
        let machine = Pretended::default();
        machine.has_displays(vec![a_display("a", 0, 0), a_display("b", 1_920, 0)]);

        let chosen = |id| {
            let (displays, is_missing) = among(&machine, id);
            assert!(!is_missing);
            let chosen: Vec<_> = displays.into_iter().filter(|d| d.is_chosen).collect();
            assert_eq!(chosen.len(), 1);
            chosen[0].kept_as.clone()
        };

        assert_eq!(chosen(None), None);
        assert_eq!(chosen(Some("b")).as_deref(), Some("b"));
        // It was no main one when it was chosen.
        assert_eq!(chosen(Some("a")), None);
    }

    #[test]
    fn a_chosen_display_that_is_not_there_is_missed() {
        let machine = Pretended::default();
        machine.has_displays(vec![a_display("a", 0, 0)]);

        let (displays, is_missing) = among(&machine, Some("b"));

        assert!(is_missing && !displays[0].is_chosen);
    }

    #[test]
    fn the_displays_are_looked_for_each_time_the_user_turns_to_them() {
        let machine = Pretended::default();
        let mut screen = seen(&machine);
        machine.has_displays(vec![a_display("a", 0, 0), a_display("b", 1_920, 0)]);

        screen.refresh(&machine, true);
        let while_seen = screen.choice(None);
        screen.refresh(&machine, false);
        screen.refresh(&machine, true);

        assert_eq!(while_seen, None);
        assert!(screen.choice(None).is_some());
    }

    #[test]
    fn the_desktop_asks_until_the_user_has_answered() {
        let machine = Pretended::default();
        machine.asks_for_its_screen();
        let mut screen = seen(&machine);
        let asking = |is_asking| Some(Choice::AtTheDesktop { is_asking });
        assert_eq!(screen.choice(None), asking(false));

        for outcome in [Err(Trouble::ScreenRefused), Ok(())] {
            screen.choose(&machine);
            screen.refresh(&machine, true);
            assert_eq!(screen.choice(None), asking(true));
            assert_eq!(screen.outcome, None);

            machine.user_answers_the_desktop(outcome);
            screen.refresh(&machine, true);
            assert_eq!(screen.choice(None), asking(false));
            assert_eq!(screen.outcome, Some(outcome));
        }
    }
}
