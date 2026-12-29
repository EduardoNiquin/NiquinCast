//! Runs the programs behind the gates, none of them for longer than it may.
//!
//! Whatever a program starts ends with it, whether it ended by itself or was
//! stopped: a test that hangs is a grandchild of `cargo test`, and one that
//! outlived its gate would keep files and ports from the next.

use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::backend::Tree;

/// How long a program that only answers a question may take.
const ANSWER_LIMIT: Duration = Duration::from_secs(60);
/// How often a program is asked whether it has ended.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Runs `command` to its end, or until `limit` has passed. Returns how it
/// ended, or `None` if it had to be stopped.
pub(crate) fn run(command: &mut Command, limit: Duration) -> anyhow::Result<Option<ExitStatus>> {
    // The tree ends as this returns: whoever reads what the programs wrote
    // finds all of it.
    let mut tree = Tree::start(command).context("could not start the program")?;
    wait(tree.root(), limit).context("could not wait for the program")
}

/// Runs a `command` that only answers a question, and returns what it said.
pub(crate) fn answer(command: &mut Command) -> anyhow::Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut tree = Tree::start(command).context("could not start the program")?;
    let stdout = read_aside(tree.root().stdout.take());
    let stderr = read_aside(tree.root().stderr.take());
    let status = wait(tree.root(), ANSWER_LIMIT).context("could not wait for the program")?;
    // A pipe ends once nobody is left to write into it.
    drop(tree);

    let read = |reader: thread::JoinHandle<io::Result<Vec<u8>>>| {
        reader
            .join()
            .expect("reading a pipe does not panic")
            .context("could not read what the program said")
    };
    Ok(Output {
        status: status.with_context(|| format!("no answer within {} s", ANSWER_LIMIT.as_secs()))?,
        stdout: read(stdout)?,
        stderr: read(stderr)?,
    })
}

/// Waits for `child` to end, and gives up once `limit` has passed.
fn wait(child: &mut Child, limit: Duration) -> io::Result<Option<ExitStatus>> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if started.elapsed() >= limit {
            return Ok(None);
        }
        thread::sleep(POLL_INTERVAL);
    }
}

/// Reads `pipe` to its end on a thread of its own, so that a program never
/// waits for someone to read what it says.
fn read_aside(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut content = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut content)?;
        }
        Ok(content)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{BufRead, BufReader, ErrorKind};
    use std::net::{TcpListener, TcpStream};

    use super::*;

    /// Tells the child of a test what to do; see [`the_part_of_a_child`].
    const PART: &str = "XTASK_TEST_PART";
    /// Where a child that [`HOLDS_A_LINE`] connects to.
    const LINE: &str = "XTASK_TEST_LINE";

    const ENDS: &str = "ends";
    const HANGS: &str = "hangs";
    /// Connects to the test and says so, then hangs.
    const HOLDS_A_LINE: &str = "holds a line";
    /// Starts one that holds a line, and hangs.
    const HANGS_WITH_A_CHILD: &str = "hangs with a child";
    /// Starts one that holds a line, and ends.
    const LEAVES_A_CHILD: &str = "leaves a child";

    const HELD: &str = "the line is held";
    /// Far longer than anything here takes.
    const PATIENCE: Duration = Duration::from_secs(60);

    /// This very program as a child that plays `part`: the one program that
    /// is there on every system.
    fn child(part: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "process::tests::the_part_of_a_child"])
            .args(["--ignored", "--nocapture"])
            .env(PART, part)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    /// A child that ends at once, and well.
    pub(crate) fn child_that_ends() -> Command {
        child(ENDS)
    }

    /// A child that ends at once, and badly.
    pub(crate) fn child_that_fails() -> Command {
        child("a part nobody plays")
    }

    /// A child that does not end by itself.
    pub(crate) fn child_that_hangs() -> Command {
        child(HANGS)
    }

    #[test]
    #[ignore = "played by the children of the other tests"]
    fn the_part_of_a_child() {
        // Nobody asked: someone runs every ignored test.
        let Ok(part) = std::env::var(PART) else {
            return;
        };
        match part.as_str() {
            ENDS => println!("the end"),
            HANGS => thread::sleep(PATIENCE),
            HOLDS_A_LINE => {
                let _line = TcpStream::connect(std::env::var(LINE).unwrap()).unwrap();
                println!("{HELD}");
                thread::sleep(PATIENCE);
            }
            HANGS_WITH_A_CHILD => {
                start_one_that_holds_a_line().wait().unwrap();
            }
            LEAVES_A_CHILD => drop(start_one_that_holds_a_line()),
            other => panic!("nobody plays `{other}`"),
        }
    }

    /// Starts a child that holds a line, and returns once it does.
    fn start_one_that_holds_a_line() -> Child {
        let mut holder = child(HOLDS_A_LINE).stdout(Stdio::piped()).spawn().unwrap();
        let said = BufReader::new(holder.stdout.take().unwrap()).lines();
        assert!(said.map(Result::unwrap).any(|line| line.contains(HELD)));
        holder
    }

    /// Runs a child that plays `part` for no longer than `limit`. Returns
    /// how it ended, and the line that a child of its own held meanwhile, if
    /// it got as far as starting one.
    fn run_with_a_line(part: &str, limit: Duration) -> (Option<ExitStatus>, Option<TcpStream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let ended = run(child(part).env(LINE, address), limit).unwrap();
        // Whoever connected waits to be accepted, dead or alive.
        listener.set_nonblocking(true).unwrap();
        let line = listener.accept().ok().map(|(line, _)| line);
        (ended, line)
    }

    /// Whether nobody holds the other end of `line` any more.
    fn is_broken(mut line: TcpStream) -> bool {
        line.set_nonblocking(false).unwrap();
        line.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        match line.read(&mut [0]) {
            Ok(read) => read == 0,
            Err(error) => error.kind() == ErrorKind::ConnectionReset,
        }
    }

    #[test]
    fn a_program_that_ends_says_how() {
        let good = run(&mut child_that_ends(), PATIENCE).unwrap();
        assert!(good.is_some_and(|status| status.success()));

        let bad = run(&mut child_that_fails(), PATIENCE).unwrap();
        assert!(bad.is_some_and(|status| !status.success()));
    }

    #[test]
    fn a_program_that_hangs_is_stopped_with_what_it_started() {
        // A busy machine may take a while to get as far as the grandchild.
        let mut limit = Duration::from_millis(250);
        let line = loop {
            let (ended, line) = run_with_a_line(HANGS_WITH_A_CHILD, limit);
            assert!(ended.is_none(), "it ended by itself: {ended:?}");
            if let Some(line) = line {
                break line;
            }
            limit *= 2;
            assert!(limit < PATIENCE, "no grandchild was ever started");
        };

        assert!(is_broken(line), "the grandchild goes on");
    }

    #[test]
    fn what_a_program_leaves_behind_ends_with_it() {
        let (ended, line) = run_with_a_line(LEAVES_A_CHILD, PATIENCE);

        assert!(ended.is_some_and(|status| status.success()));
        assert!(is_broken(line.unwrap()), "the grandchild goes on");
    }

    #[test]
    fn an_answer_is_what_the_program_says() {
        let output = answer(&mut child_that_ends()).unwrap();

        assert!(output.status.success());
        let said = String::from_utf8(output.stdout).unwrap();
        assert!(said.contains("the end"), "{said}");
    }
}
