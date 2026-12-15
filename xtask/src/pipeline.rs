//! The quality gates and the runner that executes them.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use anyhow::Context;

use crate::report::{Report, Status, StepResult};
use crate::{architecture, cargo};

/// Directory, relative to the workspace root, that receives logs and the report.
const OUTPUT_DIRECTORY: &str = "target/xtask";
const REPORT_FILE: &str = "report.json";

/// One quality gate.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Step {
    /// Short identifier, also used as the log file name.
    pub(crate) name: &'static str,
    action: Action,
}

/// How a gate is checked.
#[derive(Debug, Clone, Copy)]
enum Action {
    /// A Cargo invocation that must exit successfully.
    Cargo {
        args: &'static [&'static str],
        /// Extra environment variables for the invocation.
        env: &'static [(&'static str, &'static str)],
        /// Cargo arguments that succeed only when the tool behind the gate is
        /// installed.
        probe: Option<&'static [&'static str]>,
    },
    /// A check implemented in this crate, returning one line per problem.
    Check(fn(&Path) -> anyhow::Result<Vec<String>>),
}

/// What to do with a gate whose tool is not installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MissingTool {
    /// Report the gate as skipped; the run can still pass.
    Skip,
    /// Report the gate as failed.
    Fail,
}

impl Step {
    const fn cargo(name: &'static str, args: &'static [&'static str]) -> Self {
        Self {
            name,
            action: Action::Cargo {
                args,
                env: &[],
                probe: None,
            },
        }
    }
}

pub(crate) const FMT: Step = Step::cargo("fmt", &["fmt", "--all", "--check"]);

pub(crate) const ARCH: Step = Step {
    name: "arch",
    action: Action::Check(architecture::check),
};

pub(crate) const LINT: Step = Step::cargo(
    "lint",
    &[
        "clippy",
        "--workspace",
        "--all-targets",
        "--all-features",
        "--locked",
        "--",
        "-D",
        "warnings",
    ],
);

pub(crate) const TEST: Step = Step::cargo(
    "test",
    &[
        "test",
        "--workspace",
        "--all-features",
        "--locked",
        // Every failing test of the workspace is reported, not only those of
        // the first crate that has one.
        "--no-fail-fast",
    ],
);

pub(crate) const DOC: Step = Step {
    name: "doc",
    action: Action::Cargo {
        args: &[
            "doc",
            "--workspace",
            "--all-features",
            "--no-deps",
            // Most of the code is private; its documentation is checked too.
            "--document-private-items",
            "--locked",
        ],
        env: &[("RUSTDOCFLAGS", "-D warnings")],
        probe: None,
    },
};

pub(crate) const DENY: Step = Step {
    name: "deny",
    action: Action::Cargo {
        args: &["deny", "check"],
        env: &[],
        probe: Some(&["deny", "--version"]),
    },
};

/// Every gate, cheapest first.
pub(crate) const ALL: [Step; 6] = [FMT, ARCH, LINT, TEST, DOC, DENY];

/// Runs `steps` from the workspace `root`, printing progress as it goes.
///
/// Every step runs even if an earlier one fails, so a single run reports all
/// problems. The report is also written to disk.
pub(crate) fn run(
    root: &Path,
    steps: &[Step],
    missing_tool: MissingTool,
) -> anyhow::Result<Report> {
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
        let result = execute(root, &output_directory, step, missing_tool);
        println!("{result}");
        report.steps.push(result);
    }

    report.write(&report_file)?;
    println!("{}", report.verdict());
    Ok(report)
}

/// Runs one step. Problems running it are reported as a failed step, never as
/// an error, so the remaining steps still run and the report is still written.
fn execute(
    root: &Path,
    output_directory: &Path,
    step: &Step,
    missing_tool: MissingTool,
) -> StepResult {
    let log = output_directory.join(format!("{}.log", step.name));
    // What an earlier run left must not pass for the output of this one.
    let _ = std::fs::remove_file(&log);
    let started = Instant::now();

    let status = match step.action.perform(root, &log) {
        Ok(Outcome::Passed) => Status::Passed,
        Ok(Outcome::Failed) => Status::Failed,
        Ok(Outcome::ToolMissing) if missing_tool == MissingTool::Skip => {
            return StepResult::skipped(step.name);
        }
        Ok(Outcome::ToolMissing) => {
            append(&log, "the tool behind this gate is not installed");
            Status::Failed
        }
        Err(error) => {
            append(&log, &format!("the gate could not run: {error:#}"));
            Status::Failed
        }
    };

    if status == Status::Failed
        && let Ok(output) = std::fs::read(&log)
    {
        println!("{}", String::from_utf8_lossy(&output));
    }
    StepResult::finished(step.name, status, started.elapsed(), log)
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

/// What performing an [`Action`] led to.
enum Outcome {
    Passed,
    Failed,
    /// The tool the action needs is not installed, so nothing ran.
    ToolMissing,
}

impl Action {
    /// Performs the action, sending everything it reports to the `log` file.
    fn perform(self, root: &Path, log: &Path) -> anyhow::Result<Outcome> {
        match self {
            Self::Cargo { args, env, probe } => {
                if let Some(probe) = probe
                    && !cargo::command(root)
                        .args(probe)
                        .output()
                        .is_ok_and(|o| o.status.success())
                {
                    return Ok(Outcome::ToolMissing);
                }

                // The child writes straight to the log, so a gate that hangs
                // leaves its output on disk and both streams keep their order.
                let stdout = File::create(log).context("could not create the log file")?;
                let stderr = stdout.try_clone().context("could not share the log file")?;
                let status = cargo::command(root)
                    .args(args)
                    .envs(env.iter().copied())
                    .stdout(stdout)
                    .stderr(stderr)
                    .status()
                    .context("could not start Cargo")?;
                Ok(if status.success() {
                    Outcome::Passed
                } else {
                    Outcome::Failed
                })
            }
            Self::Check(check) => {
                let problems = check(root)?;
                std::fs::write(log, problems.join("\n")).context("could not write the log file")?;
                Ok(if problems.is_empty() {
                    Outcome::Passed
                } else {
                    Outcome::Failed
                })
            }
        }
    }
}
