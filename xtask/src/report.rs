//! Outcome of a pipeline run, for people (terminal) and tools (JSON).

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use serde::Serialize;

/// Outcome of a single step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Passed,
    Failed,
    /// The tool behind the step is not installed.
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
    name: &'static str,
    status: Status,
    duration_ms: u128,
    /// Full output of the step; absent when it was skipped.
    log: Option<PathBuf>,
}

impl StepResult {
    pub(crate) fn finished(
        name: &'static str,
        status: Status,
        duration: Duration,
        log: PathBuf,
    ) -> Self {
        Self {
            name,
            status,
            duration_ms: duration.as_millis(),
            log: Some(log),
        }
    }

    pub(crate) fn skipped(name: &'static str) -> Self {
        Self {
            name,
            status: Status::Skipped,
            duration_ms: 0,
            log: None,
        }
    }
}

impl fmt::Display for StepResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:>7}  {:<5} {:>7} ms",
            self.status.label(),
            self.name,
            self.duration_ms
        )?;
        match (&self.log, self.status) {
            (Some(log), Status::Failed) => write!(f, "  see {}", log.display()),
            (None, _) => write!(f, "  tool not installed"),
            _ => Ok(()),
        }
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
    fn report_serializes_statuses_in_snake_case() {
        let json = serde_json::to_value(report_with(&[Status::Skipped])).unwrap();

        assert_eq!(json["steps"][0]["status"], "skipped");
        assert!(json["steps"][0]["log"].is_null());
    }
}
