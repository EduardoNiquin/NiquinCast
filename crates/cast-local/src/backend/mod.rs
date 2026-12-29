//! What differs from one system to another.

pub(crate) mod console;
pub(crate) mod firewall;
pub(crate) mod login;

use std::io;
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

/// See [`Program::hand_over`](crate::Program::hand_over). Windows has no way of
/// putting one program in the place of another: this one goes on, to end.
pub(crate) fn hand_over(program: &mut Command) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;

        // It returns only if it fails.
        Err(program.exec())
    }
    #[cfg(not(unix))]
    {
        use std::process::Stdio;

        program
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        without_a_terminal(program).spawn().map(drop)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::program;

    /// What [`a_program_that_hands_over_when_told_to`] is told by.
    const HAND_OVER: &str = "--test-threads=9";

    #[test]
    fn a_program_that_hands_over_when_told_to() {
        if std::env::args().any(|argument| argument == HAND_OVER) {
            let mut next = Command::new(std::env::current_exe().unwrap());
            panic!("{}", hand_over(next.arg("--list")).unwrap_err());
        }
    }

    #[test]
    fn who_started_a_program_that_hands_over_waits_for_the_next_one() {
        let handing_over = "backend::tests::a_program_that_hands_over_when_told_to";
        let mut first = Command::new(std::env::current_exe().unwrap());
        first.args(["--exact", handing_over, HAND_OVER]);

        let (status, said) = program::finished(&mut first, Duration::from_secs(20)).unwrap();

        // It ended well, as the next one did, and not as a test does.
        let said = String::from_utf8(said).unwrap();
        assert!(status.success() && said.contains(": test"), "{said}");
        assert!(!said.contains("test result"), "{said}");
    }
}
