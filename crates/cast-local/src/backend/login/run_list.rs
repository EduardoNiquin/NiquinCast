//! What the registry of Windows says of a program that is to start when its
//! user logs in.

use crate::login::{ALLOW_ACCESS, AtLogin, Obstacle};

/// The command of `program`, the interface, in the list.
pub(super) fn command(program: &str) -> String {
    format!("\"{program}\" {ALLOW_ACCESS}")
}

/// How it stands: `listed` is the command in the list, if there is one,
/// `approved` what Windows keeps of whether its user lets it start, if
/// anything, and it `is_forbidden` if a policy has Windows pass over the whole
/// list.
pub(super) fn state(
    program: &str,
    listed: Option<&str>,
    approved: Option<&[u8]>,
    is_forbidden: bool,
) -> AtLogin {
    let is_listed = listed.is_some_and(|listed| starts(listed, program));
    let obstacle = if is_forbidden {
        Some(Obstacle::Forbidden)
    } else if is_listed && approved.is_some_and(is_turned_off) {
        Some(Obstacle::TurnedOff)
    } else {
        None
    };
    AtLogin {
        is_on: is_listed && obstacle.is_none(),
        obstacle,
    }
}

/// Whether `listed` starts `program`, and not one that was somewhere else.
fn starts(listed: &str, program: &str) -> bool {
    let listed = listed.trim_start_matches('"').to_lowercase();
    listed.starts_with(&program.to_lowercase())
}

/// Whether the task manager, or the settings, have it turned off. Microsoft
/// does not document what they write: the first byte is odd then, and even if
/// it is on.
fn is_turned_off(approved: &[u8]) -> bool {
    approved.first().is_some_and(|first| first % 2 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = r"C:\Users\Zoë\AppData\Local\Programs\NiquinCast\niquincast.exe";

    #[test]
    fn it_is_on_if_the_list_has_this_program() {
        let own = command(PROGRAM);
        let elsewhere = command(r"D:\niquincast.exe");
        for (listed, is_on) in [
            (Some(own.as_str()), true),
            (Some(&own.to_uppercase()), true),
            (Some(&elsewhere), false),
            (None, false),
        ] {
            let obstacle = None;
            let state = state(PROGRAM, listed, None, false);
            assert_eq!(state, AtLogin { is_on, obstacle }, "{listed:?}");
        }
    }

    #[test]
    fn what_its_user_turned_off_elsewhere_is_off() {
        let own = command(PROGRAM);
        for (approved, obstacle) in [
            (&[2, 0, 0, 0][..], None),
            (&[6, 0, 0, 0], None),
            (&[], None),
            (&[3, 0, 0, 0, 0x5A], Some(Obstacle::TurnedOff)),
            (&[7, 0, 0, 0], Some(Obstacle::TurnedOff)),
        ] {
            let state = state(PROGRAM, Some(&own), Some(approved), false);
            assert_eq!(state.obstacle, obstacle, "{approved:?}");
            assert_eq!(state.is_on, obstacle.is_none());
        }
        // Left from when it was in the list, which it is not any more.
        assert_eq!(state(PROGRAM, None, Some(&[3]), false).obstacle, None);
    }

    #[test]
    fn a_policy_goes_before_everything() {
        for listed in [None, Some(command(PROGRAM))] {
            let state = state(PROGRAM, listed.as_deref(), Some(&[3]), true);

            assert!(!state.is_on);
            assert_eq!(state.obstacle, Some(Obstacle::Forbidden));
        }
    }
}
