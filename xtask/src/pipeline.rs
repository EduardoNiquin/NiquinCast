//! The runner that takes steps one after the other and reports on them.

use std::fmt;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::report::{Report, Status, StepResult};
use crate::{libtest, process};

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
            Action::Run(command) => self.run_program(&mut command(root)?, log),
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

    fn run_program(&self, command: &mut Command, log: &Path) -> anyhow::Result<Outcome> {
        // The program writes straight to the log, so one that is stopped
        // leaves its output on disk and both streams keep their order.
        let stdout = File::create(log).context("could not create the log file")?;
        let stderr = stdout.try_clone().context("could not share the log file")?;
        command.stdout(stdout).stderr(stderr);

        Ok(match process::run(command, self.time_limit)? {
            Some(status) if status.success() => Outcome::from(Status::Passed),
            Some(_) => Outcome::from(Status::Failed),
            None => {
                let output = std::fs::read(log).context("could not read the log file")?;
                let going_on = libtest::going_on(&String::from_utf8_lossy(&output));
                let note = format!(
                    "stopped after {} s, {}",
                    self.time_limit.as_secs(),
                    going_on.as_deref().unwrap_or("without a word")
                );
                append(log, &note);
                Outcome {
                    status: Status::Failed,
                    note: Some(note),
                }
            }
        })
    }
}
