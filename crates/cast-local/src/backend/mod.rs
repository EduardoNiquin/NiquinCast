//! What differs from one system to another.

pub(crate) mod firewall;

use std::process::Command;

/// Has `program` run without a terminal of its own. Windows would open one
/// for a program of the console that is started by one without.
pub(crate) fn without_a_terminal(program: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        /// `CREATE_NO_WINDOW` of the Windows API.
        const NO_WINDOW: u32 = 0x0800_0000;
        program.creation_flags(NO_WINDOW);
    }
    program
}
