//! What a program found that it can do on this machine, handed to the
//! interface.
//!
//! The programs try it themselves, and not the interface: a driver that
//! crashes when it is tried takes only them along.

use std::io::{self, Write};
use std::time::Duration;

use cast_core::ability::Ability;

use crate::answer_of;

/// What either program is asked with.
const ARGUMENTS: [&str; 2] = ["check", "--json"];

/// How long a program may take to try everything. It takes some seconds.
const PATIENCE: Duration = Duration::from_secs(60);

/// Writes `abilities` to the output of this program, for the one that
/// started it.
///
/// # Errors
///
/// Returns what the system says when they cannot be written.
pub fn hand_over(abilities: &[Ability]) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, abilities)?;
    output.flush()
}

/// Has the program called `name` that lies beside this one try what it needs,
/// and returns what came of it.
///
/// # Errors
///
/// Returns what went wrong when the program did not get to say it.
pub fn abilities_of(name: &str) -> io::Result<Vec<Ability>> {
    let answer = answer_of(name, &ARGUMENTS, PATIENCE)?;
    Ok(serde_json::from_slice(&answer)?)
}

#[cfg(test)]
mod tests {
    use cast_core::ability::Way;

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
}
