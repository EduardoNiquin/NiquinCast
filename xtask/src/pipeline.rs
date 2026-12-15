//! The quality gates and the runner that executes them.

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use anyhow::Context;

use crate::report::{Report, Status, StepResult};

/// Directory, relative to the workspace root, that receives logs and the report.
const OUTPUT_DIRECTORY: &str = "target/xtask";
const REPORT_FILE: &str = "report.json";

/// One quality gate: a Cargo invocation that must succeed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Step {
    /// Short identifier, also used as the log file name.
    pub(crate) name: &'static str,
    /// Arguments passed to Cargo.
    args: &'static [&'static str],
    /// Extra environment variables for the invocation.
    env: &'static [(&'static str, &'static str)],
    /// Cargo arguments that succeed only when the tool behind this gate is
    /// installed. The gate is skipped when the probe fails.
    probe: Option<&'static [&'static str]>,
}

pub(crate) const FMT: Step = Step {
    name: "fmt",
    args: &["fmt", "--all", "--check"],
    env: &[],
    probe: None,
};

pub(crate) const LINT: Step = Step {
    name: "lint",
    args: &[
        "clippy",
        "--workspace",
        "--all-targets",
        "--all-features",
        "--locked",
        "--",
        "-D",
        "warnings",
    ],
    env: &[],
    probe: None,
};

pub(crate) const TEST: Step = Step {
    name: "test",
    args: &["test", "--workspace", "--all-features", "--locked"],
    env: &[],
    probe: None,
};

pub(crate) const DOC: Step = Step {
    name: "doc",
    args: &[
        "doc",
        "--workspace",
        "--all-features",
        "--no-deps",
        "--locked",
    ],
    env: &[("RUSTDOCFLAGS", "-D warnings")],
    probe: None,
};

pub(crate) const DENY: Step = Step {
    name: "deny",
    args: &["deny", "check"],
    env: &[],
    probe: Some(&["deny", "--version"]),
};

/// Every gate, in the order continuous integration runs them.
pub(crate) const ALL: [Step; 5] = [FMT, LINT, TEST, DOC, DENY];

/// Runs `steps` from the workspace `root`, printing progress as it goes.
///
/// Every step runs even if an earlier one fails, so a single run reports all
/// problems. The report is also written to disk.
pub(crate) fn run(root: &Path, steps: &[Step]) -> anyhow::Result<Report> {
    let output_directory = root.join(OUTPUT_DIRECTORY);
    std::fs::create_dir_all(&output_directory)
        .with_context(|| format!("could not create `{}`", output_directory.display()))?;

    let mut report = Report::new();
    for step in steps {
        let result = execute(root, &output_directory, step)?;
        println!("{result}");
        report.steps.push(result);
    }

    report.write(&output_directory.join(REPORT_FILE))?;
    println!("{}", report.verdict());
    Ok(report)
}

fn execute(root: &Path, output_directory: &Path, step: &Step) -> anyhow::Result<StepResult> {
    if let Some(probe) = step.probe
        && !cargo(root)
            .args(probe)
            .output()
            .is_ok_and(|output| output.status.success())
    {
        return Ok(StepResult::skipped(step.name));
    }

    let started = Instant::now();
    let output = cargo(root)
        .args(step.args)
        .envs(step.env.iter().copied())
        .output()
        .with_context(|| format!("could not run the `{}` step", step.name))?;
    let duration = started.elapsed();

    let log = output_directory.join(format!("{}.log", step.name));
    let combined = [output.stdout, output.stderr].concat();
    std::fs::write(&log, &combined)
        .with_context(|| format!("could not write `{}`", log.display()))?;

    let status = if output.status.success() {
        Status::Passed
    } else {
        Status::Failed
    };
    if status == Status::Failed {
        println!("{}", String::from_utf8_lossy(&combined));
    }
    Ok(StepResult::finished(step.name, status, duration, log))
}

fn cargo(root: &Path) -> Command {
    // Cargo exports its own path to the processes it runs; reuse it so the
    // nested invocations use the same toolchain.
    let program = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(program);
    command.current_dir(root);
    command
}
