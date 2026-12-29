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

/// How many tests ran, in all of the programs that `output` tells of.
pub(crate) fn tests_run(output: &str) -> u32 {
    // `test result: ok. 3 passed; 1 failed; 0 ignored; ...`
    output
        .lines()
        .filter_map(|line| line.strip_prefix("test result: "))
        .flat_map(|result| result.split([';', '.']))
        .filter_map(|count| {
            let (count, what) = count.trim().split_once(' ')?;
            matches!(what, "passed" | "failed").then(|| count.parse::<u32>().ok())?
        })
        .sum()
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
    fn the_tests_that_ran_are_counted_over_all_programs() {
        let output = "\
running 4 tests
test result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 9 filtered out; finished in 0.10s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out; finished in 0.00s
test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.00s
";

        assert_eq!(tests_run(output), 14);
        assert_eq!(tests_run("   Compiling first v0.1.0\n"), 0);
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
