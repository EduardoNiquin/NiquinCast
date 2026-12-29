//! Memory on Windows, which nothing limits yet.

use std::process::Command;

/// Returns `command` as it is, and says so: nothing keeps it within `_limit`
/// bytes of memory here.
pub(crate) fn within_memory(command: Command, _limit: u64) -> (Command, String) {
    let note = "no limit on memory on this system";
    (command, note.to_owned())
}
