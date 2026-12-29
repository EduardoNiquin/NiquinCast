//! Reads what `cargo test` prints.

/// How Cargo announces each program of tests that it runs.
const ANNOUNCEMENTS: [&str; 2] = ["Running ", "Doc-tests "];
const TEST: &str = "test ";
/// What follows the name of a test once it has run for a minute.
const LATE: &str = " has been running for over ";
/// What stands between the name of a test and how it went.
const OUTCOME: &str = " ... ";

/// What was going on when `output` ended: the tests that had been running
/// for long, if any, or else the last thing that was said.
///
/// A test program names a test once it is done, or once it has run for a
/// minute, so one that was stopped earlier than that has no name.
pub(crate) fn going_on(output: &str) -> Option<String> {
    let output = without_colours(output);
    let lines: Vec<&str> = output.lines().map(str::trim).collect();
    let announced = lines
        .iter()
        .rposition(|line| ANNOUNCEMENTS.iter().any(|start| line.starts_with(start)));

    let Some(announced) = announced else {
        let last = lines.iter().rfind(|line| !line.is_empty())?;
        return Some(format!("the last it said was `{last}`"));
    };
    let program = lines[announced];
    let mut late: Vec<&str> = Vec::new();
    for test in lines[announced..]
        .iter()
        .filter_map(|line| line.strip_prefix(TEST))
    {
        if let Some((name, _)) = test.split_once(LATE) {
            late.push(name);
        } else if let Some((name, _)) = test.split_once(OUTCOME) {
            late.retain(|test| *test != name);
        }
    }
    Some(if late.is_empty() {
        format!("in `{program}`, whose tests still running had not been named yet")
    } else {
        format!("still running `{}`, in `{program}`", late.join("`, `"))
    })
}

/// Whether `output` says that a program was killed, as the kernel does to one
/// that goes past a limit on memory.
pub(crate) fn tells_of_a_kill(output: &str) -> bool {
    output.contains("(signal: 9, SIGKILL")
}

/// `text` without the escape codes that colour it, which Cargo writes to a
/// file too when it is told to.
fn without_colours(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut pieces = text.split("\x1b[");
    plain.extend(pieces.next());
    for piece in pieces {
        // A code goes on up to its first letter.
        let code = piece.find(|c: char| c.is_ascii_alphabetic());
        plain.push_str(code.map_or("", |end| &piece[end + 1..]));
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST_PROGRAM: &str = "\
\x1b[1m\x1b[92m    Finished\x1b[0m `test` profile in 0.24s
\x1b[1m\x1b[92m     Running\x1b[0m unittests src/lib.rs (target/debug/deps/first-1)

running 2 tests
test waits has been running for over 60 seconds
test quick ... ok
";

    #[test]
    fn a_test_that_runs_for_long_is_named() {
        assert_eq!(
            going_on(FIRST_PROGRAM).unwrap(),
            "still running `waits`, in `Running unittests src/lib.rs (target/debug/deps/first-1)`"
        );
    }

    #[test]
    fn a_test_that_ended_after_all_is_not_named() {
        let output = format!("{FIRST_PROGRAM}test waits ... ok\n");

        let going_on = going_on(&output).unwrap();

        assert!(!going_on.contains("waits"), "{going_on}");
        assert!(going_on.contains("deps/first-1"), "{going_on}");
    }

    #[test]
    fn only_the_program_that_ran_last_counts() {
        let output = format!("{FIRST_PROGRAM}   Doc-tests first\n\nrunning 1 test\n");

        let going_on = going_on(&output).unwrap();

        assert!(!going_on.contains("waits"), "{going_on}");
        assert!(going_on.contains("`Doc-tests first`"), "{going_on}");
    }

    #[test]
    fn a_program_that_was_killed_is_told_from_one_that_failed() {
        let ended = |how: &str| {
            format!(
                "error: test failed, to rerun pass `-p first --lib`\n\n\
                 Caused by:\n  process didn't exit successfully: `first-1` ({how})\n"
            )
        };

        assert!(tells_of_a_kill(&ended("signal: 9, SIGKILL: kill")));
        assert!(!tells_of_a_kill(&ended(
            "signal: 6, SIGABRT: process abort signal"
        )));
        assert!(!tells_of_a_kill(&ended("exit status: 101")));
    }

    #[test]
    fn a_build_that_hangs_is_told_by_the_last_it_said() {
        let output = "   Compiling first v0.1.0\n\n";

        assert_eq!(
            going_on(output).unwrap(),
            "the last it said was `Compiling first v0.1.0`"
        );
        assert_eq!(going_on("\n"), None);
    }
}
