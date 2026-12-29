//! The runner that takes steps one after the other and reports on them.

use std::fmt;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::report::{Report, Status, StepResult};
use crate::{backend, libtest, process};

/// Directory, relative to the workspace root, that receives logs and the report.
const OUTPUT_DIRECTORY: &str = "target/xtask";
const REPORT_FILE: &str = "report.json";

/// One thing to check.
#[derive(Debug)]
pub(crate) struct Step {
    /// Short identifier, also used as the log file name.
    pub(crate) name: &'static str,
    /// How long the program behind the step may run.
    pub(crate) time_limit: Duration,
    /// How many bytes of memory it may take, where that can be limited.
    pub(crate) memory_limit: Option<u64>,
    /// What must be there for the step to run at all.
    pub(crate) need: Option<Need>,
    pub(crate) action: Action,
}

/// Something a step cannot do without, and that a machine may lack.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Need {
    /// Whether the machine has it, asked from the workspace root.
    pub(crate) is_met: fn(&Path) -> bool,
    /// What to tell whoever's machine has not.
    pub(crate) missing: &'static str,
}

/// Makes the program behind a step, for the workspace root.
pub(crate) type MakeCommand = Box<dyn Fn(&Path) -> anyhow::Result<Command>>;

/// How a step is checked.
pub(crate) enum Action {
    /// A program that must exit successfully.
    Run(MakeCommand),
    /// The same, for tests that may not exist on this system: when none runs
    /// the step has not checked anything, and is not passed.
    Tests(MakeCommand),
    /// A check implemented in this crate, returning one line per problem.
    Check(fn(&Path) -> anyhow::Result<Vec<String>>),
}

/// What to do with a step whose need is not met.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unmet {
    /// Report the step as skipped; the run can still pass.
    Skip,
    /// Report the step as failed.
    Fail,
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Run(_) => "Run",
            Self::Tests(_) => "Tests",
            Self::Check(_) => "Check",
        })
    }
}

/// Runs `steps` from the workspace `root`, printing progress as it goes.
///
/// Every step runs even if an earlier one fails, so a single run reports all
/// problems. The report is also written to disk.
pub(crate) fn run(root: &Path, steps: &[Step], unmet: Unmet) -> anyhow::Result<Report> {
    let output_directory = root.join(OUTPUT_DIRECTORY);
    std::fs::create_dir_all(&output_directory)
        .with_context(|| format!("could not create `{}`", output_directory.display()))?;

    // A run that dies half-way must not leave the previous verdict behind.
    let report_file = output_directory.join(REPORT_FILE);
    match std::fs::remove_file(&report_file) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(error)
                .with_context(|| format!("could not remove `{}`", report_file.display()));
        }
        _ => {}
    }

    let mut report = Report::new();
    for step in steps {
        let result = execute(root, &output_directory, step, unmet);
        println!("{result}");
        report.steps.push(result);
    }

    report.write(&report_file)?;
    println!("{}", report.verdict());
    Ok(report)
}

/// Runs one step. Problems running it are reported as a failed step, never as
/// an error, so the remaining steps still run and the report is still written.
fn execute(root: &Path, output_directory: &Path, step: &Step, unmet: Unmet) -> StepResult {
    let log = output_directory.join(format!("{}.log", step.name));
    // What an earlier run left must not pass for the output of this one.
    let _ = std::fs::remove_file(&log);
    let started = Instant::now();

    let Outcome { status, note } = match step.perform(root, &log) {
        Ok(Outcome {
            status: Status::Skipped,
            note,
        }) if unmet == Unmet::Fail => Outcome {
            status: Status::Failed,
            note,
        },
        Ok(outcome) => outcome,
        Err(error) => {
            append(&log, &format!("the gate could not run: {error:#}"));
            Outcome::from(Status::Failed)
        }
    };

    if status == Status::Failed
        && let Ok(output) = std::fs::read(&log)
    {
        println!("{}", String::from_utf8_lossy(&output));
    }
    StepResult {
        name: step.name,
        status,
        duration_ms: started.elapsed().as_millis(),
        log: (status != Status::Skipped).then_some(log),
        note,
    }
}

/// Adds a line to a step's log, falling back to the terminal if it cannot.
fn append(log: &Path, line: &str) {
    let written = File::options()
        .create(true)
        .append(true)
        .open(log)
        .and_then(|mut file| writeln!(file, "{line}"));
    if written.is_err() {
        eprintln!("{line}");
    }
}

/// What performing a [`Step`] led to.
struct Outcome {
    /// Skipped if the need of the step is not met, so that nothing ran.
    status: Status,
    /// What there is to say about it, in a few words.
    note: Option<String>,
}

impl Outcome {
    fn with_note(mut self, note: String) -> Self {
        self.note = Some(match self.note {
            Some(others) => format!("{note}; {others}"),
            None => note,
        });
        self
    }
}

impl From<Status> for Outcome {
    fn from(status: Status) -> Self {
        Self { status, note: None }
    }
}

impl Step {
    /// Performs the step, sending everything it reports to the `log` file.
    fn perform(&self, root: &Path, log: &Path) -> anyhow::Result<Outcome> {
        if let Some(need) = &self.need
            && !(need.is_met)(root)
        {
            return Ok(Outcome {
                status: Status::Skipped,
                note: Some(need.missing.to_owned()),
            });
        }
        match &self.action {
            Action::Run(command) => self.run_program(command(root)?, log),
            Action::Tests(command) => {
                let outcome = self.run_program(command(root)?, log)?;
                let output = std::fs::read(log).context("could not read the log file")?;
                let tests = libtest::tests_run(&String::from_utf8_lossy(&output));
                Ok(match (outcome.status, tests) {
                    (Status::Passed, 0) => Outcome {
                        status: Status::Skipped,
                        note: Some("none of its tests exists on this system".to_owned()),
                    },
                    _ => outcome.with_note(format!("tests run: {tests}")),
                })
            }
            Action::Check(check) => {
                let problems = check(root)?;
                std::fs::write(log, problems.join("\n")).context("could not write the log file")?;
                Ok(Outcome::from(if problems.is_empty() {
                    Status::Passed
                } else {
                    Status::Failed
                }))
            }
        }
    }

    fn run_program(&self, mut command: Command, log: &Path) -> anyhow::Result<Outcome> {
        let mut notes = Vec::new();
        if let Some(limit) = self.memory_limit {
            let (within_limit, note) = backend::within_memory(command, limit);
            command = within_limit;
            notes.push(note);
        }
        // The program writes straight to the log, so one that is stopped
        // leaves its output on disk and both streams keep their order.
        let stdout = File::create(log).context("could not create the log file")?;
        let stderr = stdout.try_clone().context("could not share the log file")?;
        command.stdout(stdout).stderr(stderr);

        let ended = process::run(&mut command, self.time_limit)?;
        let passed = ended.is_some_and(|status| status.success());
        if !passed {
            let output = std::fs::read(log).context("could not read the log file")?;
            let output = String::from_utf8_lossy(&output);
            let reason = if ended.is_none() {
                Some(format!(
                    "stopped after {} s, {}",
                    self.time_limit.as_secs(),
                    libtest::going_on(&output)
                        .as_deref()
                        .unwrap_or("without a word")
                ))
            } else if self.memory_limit.is_some() && libtest::tells_of_a_kill(&output) {
                Some("a program was killed, as one that goes past the limit is".to_owned())
            } else {
                None
            };
            if let Some(reason) = reason {
                append(log, &reason);
                notes.push(reason);
            }
        }
        Ok(Outcome {
            status: if passed {
                Status::Passed
            } else {
                Status::Failed
            },
            note: (!notes.is_empty()).then(|| notes.join("; ")),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::process::tests::{child_that_ends, child_that_fails, child_that_hangs};

    /// A step that runs the program `command` makes, which has all the time
    /// it needs.
    fn step(name: &'static str, command: fn() -> Command) -> Step {
        Step {
            name,
            time_limit: Duration::from_secs(60),
            memory_limit: None,
            need: None,
            action: Action::Run(Box::new(move |_| Ok(command()))),
        }
    }

    fn check(name: &'static str, check: fn(&Path) -> anyhow::Result<Vec<String>>) -> Step {
        Step {
            action: Action::Check(check),
            ..step(name, child_that_ends)
        }
    }

    fn lacking(what: &'static str) -> Need {
        Need {
            is_met: |_| false,
            missing: what,
        }
    }

    /// The report on disk of the workspace at `root`.
    fn report_in(root: &Path) -> Value {
        let file = root.join(OUTPUT_DIRECTORY).join(REPORT_FILE);
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
    }

    fn log_in(root: &Path, step: &str) -> String {
        let file = root.join(OUTPUT_DIRECTORY).join(format!("{step}.log"));
        std::fs::read_to_string(file).unwrap()
    }

    #[test]
    fn every_step_runs_and_is_reported_whatever_came_of_those_before_it() {
        let root = tempfile::tempdir().unwrap();
        let steps = [
            step("bad", child_that_fails),
            check("wrong", |_| {
                Ok(vec!["one".to_owned(), "another".to_owned()])
            }),
            check("broken", |_| anyhow::bail!("no such luck")),
            step("good", child_that_ends),
            check("right", |_| Ok(Vec::new())),
        ];

        let report = run(root.path(), &steps, Unmet::Skip).unwrap();

        assert!(!report.passed());
        let report = report_in(root.path());
        let statuses: Vec<(&str, &str)> = report["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| {
                let text = |field: &str| step[field].as_str().unwrap();
                (text("name"), text("status"))
            })
            .collect();
        assert_eq!(
            statuses,
            [
                ("bad", "failed"),
                ("wrong", "failed"),
                ("broken", "failed"),
                ("good", "passed"),
                ("right", "passed"),
            ]
        );
        assert_eq!(log_in(root.path(), "wrong"), "one\nanother");
        assert!(log_in(root.path(), "broken").contains("no such luck"));
        assert!(log_in(root.path(), "good").contains("the end"));
    }

    #[test]
    fn a_step_that_hangs_is_stopped_and_reported_and_the_next_one_runs() {
        let root = tempfile::tempdir().unwrap();
        let hangs = Step {
            time_limit: Duration::from_millis(500),
            ..step("hangs", child_that_hangs)
        };
        let steps = [hangs, step("next", child_that_ends)];

        let report = run(root.path(), &steps, Unmet::Skip).unwrap();

        assert!(!report.passed());
        let report = report_in(root.path());
        assert_eq!(report["steps"][0]["status"], "failed");
        let note = report["steps"][0]["note"].as_str().unwrap();
        assert!(note.starts_with("stopped after"), "{note}");
        assert!(log_in(root.path(), "hangs").contains(note));
        assert_eq!(report["steps"][1]["status"], "passed");
    }

    #[test]
    fn a_step_with_a_limit_on_memory_says_what_became_of_it() {
        let root = tempfile::tempdir().unwrap();
        let limited = Step {
            memory_limit: Some(1 << 30),
            ..step("limited", child_that_ends)
        };

        let report = run(root.path(), &[limited], Unmet::Skip).unwrap();

        assert!(report.passed());
        let report = report_in(root.path());
        let note = report["steps"][0]["note"].as_str().unwrap();
        assert!(
            note.contains("at most 1 GiB") || note.contains("no limit"),
            "{note}"
        );
        assert!(log_in(root.path(), "limited").contains("the end"));
    }

    #[test]
    fn tests_of_which_none_ran_have_not_passed() {
        let root = tempfile::tempdir().unwrap();
        let tests = |name: &'static str, command: fn() -> Command| Step {
            action: Action::Tests(Box::new(move |_| Ok(command()))),
            ..step(name, command)
        };
        let steps = [
            tests("some", child_that_ends),
            tests("none", || {
                let mut command = child_that_ends();
                command.args(["--skip", "process::tests::the_part_of_a_child"]);
                command
            }),
        ];

        let everything = run(root.path(), &steps, Unmet::Skip).unwrap();

        assert!(everything.passed());
        let report = report_in(root.path());
        assert_eq!(report["steps"][0]["status"], "passed");
        assert_eq!(report["steps"][0]["note"], "tests run: 1");
        assert_eq!(report["steps"][1]["status"], "skipped");
        let by_name = run(root.path(), &steps[1..], Unmet::Fail).unwrap();
        assert!(!by_name.passed());
    }

    #[test]
    fn a_step_that_lacks_what_it_needs_is_skipped_unless_it_was_asked_for_by_name() {
        let root = tempfile::tempdir().unwrap();
        let steps = [Step {
            need: Some(lacking("there is no such tool")),
            ..step("picky", child_that_fails)
        }];

        let everything = run(root.path(), &steps, Unmet::Skip).unwrap();
        assert!(everything.passed());
        let step = &report_in(root.path())["steps"][0];
        assert_eq!(step["status"], "skipped");
        assert_eq!(step["note"], "there is no such tool");
        assert!(step["log"].is_null());

        let by_name = run(root.path(), &steps, Unmet::Fail).unwrap();
        assert!(!by_name.passed());
        assert_eq!(
            report_in(root.path())["steps"][0]["note"],
            "there is no such tool"
        );
    }

    #[test]
    fn a_run_leaves_nothing_of_the_one_before_it() {
        let root = tempfile::tempdir().unwrap();
        run(root.path(), &[step("it", child_that_ends)], Unmet::Skip).unwrap();
        assert!(log_in(root.path(), "it").contains("the end"));

        let steps = [
            check("report", |root| {
                let report = root.join(OUTPUT_DIRECTORY).join(REPORT_FILE);
                Ok(report
                    .exists()
                    .then(|| "the old verdict".to_owned())
                    .into_iter()
                    .collect())
            }),
            Step {
                need: Some(lacking("nothing runs")),
                ..step("it", child_that_ends)
            },
        ];
        let report = run(root.path(), &steps, Unmet::Skip).unwrap();

        assert!(report.passed(), "the old report was still there");
        let log = root.path().join(OUTPUT_DIRECTORY).join("it.log");
        assert!(!log.exists(), "the old output was still there");
    }
}
