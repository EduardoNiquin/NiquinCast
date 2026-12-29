//! Whether the firewall of this system lets others reach a program.

use std::io;

use crate::{backend, program};

/// What an administrator can do for others to reach the program called `name`
/// that lies beside this one, if the firewall of this system is known to keep
/// them from it: a command, for them to run.
///
/// Nothing is changed. That nothing is known does not say that they get
/// through: there are other firewalls, also on the way.
///
/// # Errors
///
/// Returns what the system says when it does not tell.
pub fn remedy_for(name: &str) -> io::Result<Option<String>> {
    backend::firewall::remedy_for(&program::beside_this_one(name)?)
}
