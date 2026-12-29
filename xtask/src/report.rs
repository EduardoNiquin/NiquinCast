//! Outcome of a pipeline run, for people (terminal) and tools (JSON).

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use serde::Serialize;

/// Outcome of a single step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Passed,
    Failed,
    /// What the step needs is not there.
    Skipped,
}

impl Status {
    const fn label(self) -> &'static str {
        match self {
            Self::Passed => "ok",
            Self::Failed => "FAILED",
            Self::Skipped => "skipped",
        }
    }
}

/// What happened when a step ran.
#[derive(Debug, Serialize)]
pub(crate) struct StepResult {
    pub(crate) name: &'static str,
    pub(crate) status: Status,
    pub(crate) duration_ms: u128,
    /// Full output of the step; absent when it was skipped.
    pub(crate) log: Option<PathBuf>,
    /// What else there is to say, in a few words.
    pub(crate) note: Option<String>,
}

impl fmt::Display for StepResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:>7}  {:<13} {:>7} ms",
            self.status.label(),
            self.name,
            self.duration_ms
        )?;
        if let Some(note) = &self.note {
            write!(f, "  {note}")?;
        }
        if let (Some(log), Status::Failed) = (&self.log, self.status) {
            write!(f, "  see {}", log.display())?;
        }
        Ok(())
    }
}

/// Outcome of a whole pipeline run.
#[derive(Debug, Serialize)]
pub(crate) struct Report {
    /// Seconds since the Unix epoch at which the run started.
    started_at_unix: u64,
    pub(crate) steps: Vec<StepResult>,
}

impl Report {
    pub(crate) fn new() -> Self {
        let started_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        Self {
            started_at_unix,
            steps: Vec::new(),
        }
    }

    /// A run passes when no step failed; skipped steps do not fail it.
    pub(crate) fn passed(&self) -> bool {
        self.steps.iter().all(|step| step.status != Status::Failed)
    }

    /// One-line summary of the run.
    pub(crate) fn verdict(&self) -> String {
        let count = |status| {
            self.steps
                .iter()
                .filter(|step| step.status == status)
                .count()
        };
        format!(
            "{}: {} passed, {} failed, {} skipped",
            if self.passed() { "PASSED" } else { "FAILED" },
            count(Status::Passed),
            count(Status::Failed),
            count(Status::Skipped),
        )
    }

    pub(crate) fn write(&self, path: &Path) -> anyhow::Result<()> {
        let json = serde_json::to_string_pretty(self).context("could not serialize the report")?;
        std::fs::write(path, json).with_context(|| format!("could not write `{}`", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report_with(statuses: &[Status]) -> Report {
        let mut report = Report::new();
        report.steps = statuses
            .iter()
            .map(|&status| StepResult {
                name: "step",
                status,
                duration_ms: 1,
                log: None,
                note: None,
            })
            .collect();
        report
    }

    #[test]
    fn skipped_steps_do_not_fail_the_run() {
        let report = report_with(&[Status::Passed, Status::Skipped]);

        assert!(report.passed());
        assert_eq!(report.verdict(), "PASSED: 1 passed, 0 failed, 1 skipped");
    }

    #[test]
    fn one_failed_step_fails_the_run() {
        let report = report_with(&[Status::Passed, Status::Failed, Status::Skipped]);

        assert!(!report.passed());
        assert_eq!(report.verdict(), "FAILED: 1 passed, 1 failed, 1 skipped");
    }

    #[test]
    fn a_step_is_told_in_one_line() {
        let mut step = report_with(&[Status::Failed]).steps.remove(0);
        step.log = Some(PathBuf::from("step.log"));
        step.note = Some("stopped after 5 s".to_owned());
        assert_eq!(
            step.to_string(),
            " FAILED  step                1 ms  stopped after 5 s  see step.log"
        );

        step.status = Status::Passed;
        step.note = None;
        assert_eq!(step.to_string(), "     ok  step                1 ms");
    }

    #[test]
    fn report_serializes_statuses_in_snake_case() {
        let json = serde_json::to_value(report_with(&[Status::Skipped])).unwrap();

        assert_eq!(json["steps"][0]["status"], "skipped");
        assert!(json["steps"][0]["log"].is_null());
    }
}
