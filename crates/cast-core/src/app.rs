//! Process bootstrap shared by every binary.

use std::error::Error;
use std::process::ExitCode;

use crate::logging::{self, LogConfig, LogError};
use crate::trouble::{INTERRUPTED, Trouble};
use crate::undo;

/// Starts logging, runs `body` and turns its outcome into an exit code.
///
/// An error returned by `body` is logged with all of its causes before the
/// process exits with a failure code, so it reaches the log file as well as
/// the console.
pub fn run<E>(app_name: &str, body: impl FnOnce() -> Result<(), E>) -> ExitCode
where
    E: Into<Box<dyn Error + Send + Sync>>,
{
    run_telling(app_name, body, |_| ExitCode::FAILURE)
}

/// Like [`run`], for a program that others start: an error that stops it
/// also gives the exit code, which says which [`Trouble`] `named` takes it
/// for.
pub fn run_naming_trouble<E>(
    app_name: &str,
    body: impl FnOnce() -> Result<(), E>,
    named: impl FnOnce(&E) -> Trouble,
) -> ExitCode
where
    E: Into<Box<dyn Error + Send + Sync>>,
{
    run_telling(app_name, body, |error| named(error).exit_code())
}

fn run_telling<E>(
    app_name: &str,
    body: impl FnOnce() -> Result<(), E>,
    code_of: impl FnOnce(&E) -> ExitCode,
) -> ExitCode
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
            let code = code_of(&error);
            let error = error.into();
            tracing::error!(error = chain(error.as_ref()), "stopped by an error");
            code
        }
    }
}

/// Runs `stop` when the process is asked to stop: Ctrl-C in its terminal, or
/// a request from the system to end.
///
/// `stop` should start an orderly end and return at once; it runs on a
/// thread of its own. If the process is asked again, it ends immediately,
/// so one that cannot finish in an orderly way can still be stopped.
///
/// # Errors
///
/// Returns an [`InterruptError`] when the requests cannot be watched for,
/// or already are.
pub fn on_interrupt(stop: impl FnOnce() + Send + 'static) -> Result<(), InterruptError> {
    let react = first_then(
        || {
            tracing::info!("asked to stop; ask again to stop at once");
            stop();
        },
        || {
            tracing::warn!("asked to stop again: stopping at once");
            stop_at_once()
        },
    );
    ctrlc::set_handler(react).map_err(InterruptError)
}

/// Ends the process here and now, as one that was asked to stop and has
/// nothing to end in an orderly way. What it changed outside of itself is put
/// back first ([`undo`]).
pub fn stop_at_once() -> ! {
    undo::all();
    std::process::exit(INTERRUPTED)
}

/// The process could not be set up to react to a request to stop.
#[derive(Debug, thiserror::Error)]
#[error("could not watch for requests to stop")]
pub struct InterruptError(#[source] ctrlc::Error);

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

/// Returns a reaction that runs `first` the first time it is called and
/// `after` every time after that.
fn first_then(first: impl FnOnce(), mut after: impl FnMut()) -> impl FnMut() {
    let mut first = Some(first);
    move || match first.take() {
        Some(first) => first(),
        None => after(),
    }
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
    fn the_second_request_to_stop_is_treated_differently_from_the_first() {
        let reactions = std::cell::RefCell::new(Vec::new());
        let mut react = first_then(
            || reactions.borrow_mut().push("orderly"),
            || reactions.borrow_mut().push("at once"),
        );

        react();
        assert_eq!(*reactions.borrow(), ["orderly"]);
        react();
        react();
        assert_eq!(*reactions.borrow(), ["orderly", "at once", "at once"]);
    }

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
