//! Process bootstrap shared by every binary.

use std::error::Error;
use std::process::ExitCode;

use crate::logging::{self, LogConfig, LogError};

/// Starts logging, runs `body` and turns its outcome into an exit code.
///
/// An error returned by `body` is logged with all of its causes before the
/// process exits with a failure code, so it reaches the log file as well as
/// the console.
pub fn run<E>(app_name: &str, body: impl FnOnce() -> Result<(), E>) -> ExitCode
where
    E: Into<Box<dyn Error + Send + Sync>>,
{
    let _log_guard = match start_logging(app_name) {
        Ok(guard) => guard,
        Err(error) => {
            #[allow(
                clippy::print_stderr,
                reason = "there is no logger to report this through"
            )]
            {
                eprintln!("{app_name}: logging could not start: {}", chain(&error));
            }
            return ExitCode::FAILURE;
        }
    };

    match body() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let error = error.into();
            tracing::error!(error = chain(error.as_ref()), "stopped by an error");
            ExitCode::FAILURE
        }
    }
}

/// Describes `error` followed by each of its causes, outermost first.
#[must_use]
pub fn chain(error: &(dyn Error + 'static)) -> String {
    let mut description = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        description.push_str(": ");
        description.push_str(&error.to_string());
        cause = error.source();
    }
    description
}

fn start_logging(app_name: &str) -> Result<logging::LogGuard, LogError> {
    logging::init(&LogConfig::for_app(app_name)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, thiserror::Error)]
    #[error("the stream stopped")]
    struct Outer(#[source] Middle);

    #[derive(Debug, thiserror::Error)]
    #[error("the transport failed")]
    struct Middle(#[source] std::io::Error);

    #[test]
    fn chain_lists_every_cause_outermost_first() {
        let error = Outer(Middle(std::io::Error::other("connection reset")));

        assert_eq!(
            chain(&error),
            "the stream stopped: the transport failed: connection reset"
        );
    }

    #[test]
    fn an_error_without_causes_is_described_alone() {
        assert_eq!(chain(&std::io::Error::other("disk full")), "disk full");
    }
}
