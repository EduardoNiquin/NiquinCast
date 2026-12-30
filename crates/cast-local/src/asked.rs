//! What a program finds out about this machine for the interface, which asks
//! it on its command line and reads the answer from its output.
//!
//! The programs find it out themselves, and not the interface: a driver that
//! crashes when it is tried takes only them along.

use std::io::{self, Write};
use std::time::Duration;

use cast_core::ability::Ability;
use cast_core::displays::Displays;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::answer_of;

/// What either program is asked with for what it can do.
const CHECK: [&str; 2] = ["check", "--json"];

/// What a host is asked with for the displays there are.
const DISPLAYS: [&str; 2] = ["displays", "--json"];

/// What a host is started with to have the desktop ask its user which screen
/// others see from then on. It ends once they have answered.
pub const CHOOSE_SCREEN: [&str; 2] = ["displays", "--choose"];

/// How long a program may take to answer. To try everything takes it some
/// seconds.
const PATIENCE: Duration = Duration::from_secs(60);

/// Writes `answer` to the output of this program, for the one that started
/// it.
///
/// # Errors
///
/// Returns what the system says when it cannot be written.
pub fn hand_over(answer: &impl Serialize) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, answer)?;
    output.flush()
}

/// Has the program called `name` that lies beside this one try what it needs,
/// and returns what came of it.
///
/// # Errors
///
/// Returns what went wrong when the program did not get to say it.
pub fn abilities_of(name: &str) -> io::Result<Vec<Ability>> {
    said_by(name, &CHECK)
}

/// The displays that the host called `name`, which lies beside this program,
/// could show.
///
/// # Errors
///
/// Returns what went wrong when it did not get to say it.
pub fn displays_of(name: &str) -> io::Result<Displays> {
    said_by(name, &DISPLAYS)
}

fn said_by<T: DeserializeOwned>(name: &str, arguments: &[&str]) -> io::Result<T> {
    let answer = answer_of(name, arguments, PATIENCE)?;
    Ok(serde_json::from_slice(&answer)?)
}

#[cfg(test)]
mod tests {
    use cast_core::ability::Way;
    use cast_core::displays::Display;

    use super::*;

    #[test]
    fn what_a_program_can_do_is_read_as_it_was_written() {
        let abilities = vec![Ability {
            what: "decode HEVC".to_owned(),
            ways: vec![
                Way::tried("one", "well", Err::<(), _>(io::Error::other("no card"))),
                Way::tried("two", "well", Ok::<_, io::Error>(())),
            ],
        }];

        let written = serde_json::to_vec(&abilities).unwrap();

        let read: Vec<Ability> = serde_json::from_slice(&written).unwrap();
        assert_eq!(read, abilities);
    }

    #[test]
    fn the_displays_of_a_machine_are_read_as_they_were_written() {
        let display = Display {
            id: r"ABC1234#5&1a2b3c4d&0&UID4353".to_owned(),
            is_main: false,
            x: -1_920,
            y: 0,
            width: 1_920,
            height: 1_080,
        };
        for displays in [Displays::AskedByTheDesktop, Displays::OneOf(vec![display])] {
            let written = serde_json::to_vec(&displays).unwrap();

            let read: Displays = serde_json::from_slice(&written).unwrap();
            assert_eq!(read, displays);
        }
    }
}
