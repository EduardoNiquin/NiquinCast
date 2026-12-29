//! Whether others may come in as soon as the user of this computer logs in.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, SystemTime};

use cast_core::trouble::Trouble;
use cast_local::login::{AtLogin, Obstacle};

use crate::machine::Machine;

/// How often to look whether somebody has changed it outside, while it is
/// seen.
const LOOK_INTERVAL: Duration = Duration::from_secs(3);

/// The switch for it. It says what the system has, and not what was pressed.
#[derive(Default)]
pub(crate) struct Login {
    /// What the system said last, if it has by now.
    known: Option<Result<AtLogin, Trouble>>,
    /// What was asked of the system, or only how it is.
    asking: Option<Receiver<Result<AtLogin, Trouble>>>,
    /// What the user wants, until the system has answered to that.
    wanted: Option<bool>,
    /// Whether the system went on as it was.
    is_refused: bool,
    looked_at: Option<SystemTime>,
}

/// What is to be seen of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Switch {
    pub(crate) is_on: bool,
    /// Whether the user can press it.
    pub(crate) is_free: bool,
    pub(crate) obstacle: Option<Obstacle>,
    /// Whether the system did not do what was wanted, and says nothing of why.
    pub(crate) is_refused: bool,
    /// Why it is not known how it stands, if it is not.
    pub(crate) trouble: Option<Trouble>,
}

impl Login {
    pub(crate) fn switch(&self) -> Switch {
        let known = self.known.and_then(Result::ok);
        let is_on = known.is_some_and(|known| known.is_on);
        let obstacle = known.and_then(|known| known.obstacle);
        Switch {
            is_on: self.wanted.unwrap_or(is_on),
            // What is on can be turned off, whatever is in the way.
            is_free: self.wanted.is_none() && known.is_some() && (is_on || obstacle.is_none()),
            obstacle,
            is_refused: self.is_refused,
            trouble: self.known.and_then(Result::err),
        }
    }

    /// Has the system do it from now on, or no longer.
    pub(crate) fn turn(&mut self, machine: &dyn Machine, is_on: bool) {
        self.is_refused = false;
        self.wanted = Some(is_on);
        self.asking = Some(machine.set_at_login(is_on));
    }

    /// Takes in what the system says, and asks it again if it is time to and
    /// the switch `is_seen`.
    pub(crate) fn refresh(&mut self, machine: &dyn Machine, is_seen: bool) {
        if let Some(asking) = &self.asking {
            let answer = match asking.try_recv() {
                Ok(answer) => answer,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(Trouble::Other),
            };
            self.asking = None;
            if let (Some(wanted), Ok(state)) = (self.wanted.take(), answer) {
                self.is_refused = state.is_on != wanted && state.obstacle.is_none();
            }
            self.known = Some(answer);
            self.looked_at = Some(machine.now());
        }
        let now = machine.now();
        let is_fresh = |at: SystemTime| now.duration_since(at).is_ok_and(|ago| ago < LOOK_INTERVAL);
        if is_seen && !self.looked_at.is_some_and(is_fresh) {
            self.asking = Some(machine.at_login());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Pretended;

    /// The switch as somebody sees it who has just turned to it.
    fn seen(machine: &Pretended) -> Login {
        let mut login = Login::default();
        login.refresh(machine, true);
        login.refresh(machine, true);
        login
    }

    #[test]
    fn nothing_can_be_pressed_before_the_system_has_said_how_it_is() {
        let switch = Login::default().switch();

        assert!(!switch.is_free && !switch.is_on);
        assert!(seen(&Pretended::default()).switch().is_free);
    }

    #[test]
    fn it_shows_what_the_system_has_also_when_somebody_changes_it_outside() {
        let machine = Pretended::default();
        let mut login = seen(&machine);
        assert!(!login.switch().is_on);

        login.turn(&machine, true);
        assert!(login.switch().is_on && !login.switch().is_free);
        login.refresh(&machine, true);
        assert!(login.switch().is_on && login.switch().is_free);
        assert!(machine.at_login.get().is_on);

        machine.at_login.set(AtLogin {
            is_on: false,
            obstacle: None,
        });
        machine.passes(LOOK_INTERVAL);
        login.refresh(&machine, true);
        login.refresh(&machine, true);
        assert!(!login.switch().is_on);
    }

    #[test]
    fn a_system_that_goes_on_as_it_was_is_not_taken_for_one_that_did_it() {
        let machine = Pretended::default();
        machine.keeps_login_as_it_is();
        let mut login = seen(&machine);

        login.turn(&machine, true);
        login.refresh(&machine, true);

        let switch = login.switch();
        assert!(!switch.is_on && switch.is_refused && switch.is_free);
    }

    #[test]
    fn what_is_in_the_way_keeps_it_from_being_turned_on_and_not_off() {
        for is_on in [false, true] {
            let machine = Pretended::default();
            let obstacle = Some(Obstacle::SilentDesktop);
            machine.at_login.set(AtLogin { is_on, obstacle });

            let switch = seen(&machine).switch();

            assert_eq!(switch.obstacle, obstacle);
            assert_eq!((switch.is_on, switch.is_free), (is_on, is_on));
        }
    }

    #[test]
    fn a_system_that_does_not_tell_is_a_trouble() {
        let machine = Pretended::default();
        machine.breaks_its_files();

        let switch = seen(&machine).switch();

        assert!(switch.trouble.is_some() && !switch.is_free);
    }

    #[test]
    fn nobody_asks_the_system_while_it_is_not_seen() {
        let machine = Pretended::default();
        let mut login = Login::default();

        login.refresh(&machine, false);
        login.refresh(&machine, false);

        assert_eq!(login.known, None);
    }
}
