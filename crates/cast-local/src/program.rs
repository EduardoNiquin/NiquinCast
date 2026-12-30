//! The other programs, started from this one.

use std::ffi::OsStr;
use std::io::{self, ErrorKind, Read};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use cast_core::trouble::Trouble;

use crate::backend;
use crate::watched::{Heard, Watched};

/// How often to look whether a program that is waited for has ended.
const LOOK_INTERVAL: Duration = Duration::from_millis(20);

/// A program that was started by this one. It goes on when this is dropped,
/// and when this program ends.
#[derive(Debug)]
pub struct Program {
    child: Child,
    /// What it says of the stream that it shows, if it is asked to.
    heard: Heard,
}

impl Program {
    /// Starts the program called `name` that lies beside this one.
    ///
    /// # Errors
    ///
    /// Returns what the system says when it cannot be started.
    pub fn start(name: &str, arguments: &[String]) -> io::Result<Self> {
        Self::spawned(beside_this_one(name)?, arguments)
    }

    /// Like [`start`](Self::start), for a client that says how its stream
    /// goes.
    ///
    /// # Errors
    ///
    /// Returns what the system says when it cannot be started.
    pub fn start_to_watch(name: &str, arguments: &[String]) -> io::Result<Self> {
        let mut command = Command::new(beside_this_one(name)?);
        let mut program = Self::run_into(command.args(arguments), Stdio::piped())?;
        if let Some(output) = program.child.stdout.take() {
            program.heard = Heard::from(output)?;
        }
        Ok(program)
    }

    /// Starts the program called `name` that lies beside this one, whose
    /// window comes to the front if the desktop gave a `token` for that.
    ///
    /// # Errors
    ///
    /// Returns what the system says when it cannot be started.
    pub fn start_in_front(name: &str, token: Option<String>) -> io::Result<Self> {
        /// Where a new window looks for it. Other systems have none.
        const TOKEN: &str = "XDG_ACTIVATION_TOKEN";

        let mut command = Command::new(beside_this_one(name)?);
        command.envs(token.map(|token| (TOKEN, token)));
        Self::run(&mut command)
    }

    /// Has the program called `name` that lies beside this one do what is left
    /// of the work of this one, which has nothing more to do. Where a system
    /// can do that, the other takes the place of this one, so that who started
    /// this one waits for that one; then this does not return.
    ///
    /// # Errors
    ///
    /// Returns what the system says when it cannot be started.
    pub fn hand_over(name: &str, arguments: &[String]) -> io::Result<()> {
        backend::hand_over(Command::new(beside_this_one(name)?).args(arguments))
    }

    fn spawned(program: impl AsRef<OsStr>, arguments: &[String]) -> io::Result<Self> {
        Self::run(Command::new(program).args(arguments))
    }

    fn run(command: &mut Command) -> io::Result<Self> {
        // What it has to say is in its log. One that writes where nobody
        // reads any more would fail.
        Self::run_into(command, Stdio::null())
    }

    fn run_into(command: &mut Command, output: Stdio) -> io::Result<Self> {
        command
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(Stdio::null());
        let child = backend::without_a_terminal(command).spawn()?;
        Ok(Self {
            child,
            heard: Heard::default(),
        })
    }

    /// What it said last of the stream that it shows, if it was started to
    /// [be watched](Self::start_to_watch) and has said anything.
    #[must_use]
    pub fn watched(&self) -> Option<Watched> {
        self.heard.last()
    }

    /// Whether it has ended, and what trouble stopped it if any did.
    pub fn ended(&mut self) -> Option<Result<(), Trouble>> {
        let ended = match self.child.try_wait() {
            Ok(status) => Trouble::of_exit(status?.code()),
            Err(error) => {
                tracing::warn!(%error, "it is not known what became of a program");
                Some(Trouble::Crashed)
            }
        };
        Some(ended.map_or(Ok(()), Err))
    }
}

/// What the program called `name` that lies beside this one writes to its
/// output when it is started with `arguments`. One that has not ended after
/// `patience` is ended.
///
/// # Errors
///
/// Returns what the system says when it cannot be started, and an error of
/// its own when the program fails or takes too long.
pub fn answer_of(name: &str, arguments: &[&str], patience: Duration) -> io::Result<Vec<u8>> {
    answer(beside_this_one(name)?, arguments, patience)
}

fn answer(
    program: impl AsRef<OsStr>,
    arguments: &[&str],
    patience: Duration,
) -> io::Result<Vec<u8>> {
    let (status, answer) = finished(Command::new(program).args(arguments), patience)?;
    if !status.success() {
        return Err(io::Error::other(format!("it ended with {status}")));
    }
    Ok(answer)
}

/// How `command` ends, and what it writes to its output. If it has not ended
/// after `patience` it is ended, which is an error.
pub(crate) fn finished(
    command: &mut Command,
    patience: Duration,
) -> io::Result<(ExitStatus, Vec<u8>)> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = backend::without_a_terminal(command).spawn()?;
    // Read while it runs: a pipe holds little, and it would wait for room.
    let output = child.stdout.take();
    let reading = thread::spawn(move || {
        let mut answer = Vec::new();
        output.map_or(Ok(0), |mut output| output.read_to_end(&mut answer))?;
        Ok::<_, io::Error>(answer)
    });

    let deadline = Instant::now() + patience;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            return Err(ErrorKind::TimedOut.into());
        }
        thread::sleep(LOOK_INTERVAL);
    };
    let answer = reading
        .join()
        .map_err(|_| io::Error::other("its output could not be read"))??;
    Ok((status, answer))
}

/// Where the program called `name` is that was installed with this one.
pub(crate) fn beside_this_one(name: &str) -> io::Result<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    Ok(std::env::current_exe()?.with_file_name(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Longer than any program here takes.
    const PATIENCE: Duration = Duration::from_secs(20);

    /// This very program, which lists its tests or runs one of them.
    fn this() -> PathBuf {
        std::env::current_exe().unwrap()
    }

    fn end_of(mut program: Program) -> Result<(), Trouble> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(ended) = program.ended() {
                return ended;
            }
            assert!(Instant::now() < deadline, "it never ended");
            thread::sleep(LOOK_INTERVAL);
        }
    }

    #[test]
    fn a_program_is_known_to_have_ended_and_how() {
        let well = Program::spawned(this(), &["--list".to_owned()]).unwrap();
        assert_eq!(end_of(well), Ok(()));

        // What a test program ends with that does not know an option.
        let badly = Program::spawned(this(), &["--no-such-option".to_owned()]).unwrap();
        assert!(end_of(badly).is_err());
    }

    #[test]
    fn a_program_that_is_not_there_is_not_started() {
        let failed = Program::start("no-such-program", &[]).unwrap_err();

        assert_eq!(failed.kind(), ErrorKind::NotFound);
    }

    #[test]
    fn what_a_program_answers_is_read_whole() {
        let answer = answer(this(), &["--list"], PATIENCE).unwrap();

        let answer = String::from_utf8(answer).unwrap();
        assert!(answer.contains("what_a_program_answers"), "{answer}");
    }

    /// What [`a_program_that_hangs_when_told_to`] is told by.
    const HANG: &str = "--test-threads=7";

    #[test]
    fn a_program_that_hangs_when_told_to() {
        if std::env::args().any(|argument| argument == HANG) {
            thread::sleep(PATIENCE);
        }
    }

    #[test]
    fn a_program_that_takes_too_long_is_not_waited_for() {
        let hanging = "program::tests::a_program_that_hangs_when_told_to";
        let arguments = ["--exact", hanging, HANG];
        let started = Instant::now();

        let failed = answer(this(), &arguments, Duration::from_millis(300));

        assert_eq!(failed.unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(started.elapsed() < PATIENCE / 2);
    }
}
