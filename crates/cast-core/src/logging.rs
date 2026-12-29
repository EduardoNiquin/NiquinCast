//! Process-wide logging.
//!
//! Every event goes to two sinks:
//!
//! - **Console** (stderr): compact, human-readable. Filtered by the environment variable `CAST_LOG`.
//! - **File**: one JSON object per line, rotated daily. Filtered by `CAST_LOG_FILE`.
//!
//! A file takes so much in a day and no more: whoever finds a way to have a
//! program log without end does not fill the disk with it.
//!
//! Both filters use the [`EnvFilter`] directive syntax, e.g. `info,cast_core=trace`.
//!
//! Metrics are events too ([`crate::metrics`]). They are many and made for
//! programs to read, so unless `CAST_LOG` asks for them they go to the file
//! alone. What is meant for the user in front of the console
//! ([`crate::console`]) goes there alone, whatever the filters say.
//!
//! Panics are logged as `ERROR` events before the usual panic report is
//! printed, so a crash on any thread leaves a trace in the log file.

mod bounded;

use std::io::IsTerminal;
use std::path::PathBuf;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::{FilterExt, filter_fn};
use tracing_subscriber::layer::{Filter, SubscriberExt};
use tracing_subscriber::{EnvFilter, Layer, Registry};

use self::bounded::Bounded;
use crate::console;
use crate::paths::{self, NoHomeDirectory};

/// Environment variable holding the console filter directives.
const CONSOLE_FILTER_ENV: &str = "CAST_LOG";
/// Environment variable holding the log file filter directives.
const FILE_FILTER_ENV: &str = "CAST_LOG_FILE";

const DEFAULT_CONSOLE_FILTER: &str = "info,cast::metrics=off";
/// QUIC says something at `debug` of every packet that makes no sense, which
/// anybody can send as often as they like.
const DEFAULT_FILE_FILTER: &str = "debug,quinn=warn,quinn_proto=warn,quinn_udp=warn";
const LOG_FILE_SUFFIX: &str = "jsonl";
const MAX_LOG_FILES: usize = 14;

/// Where and how verbosely a process logs.
#[derive(Debug, Clone)]
pub struct LogConfig {
    /// Prefix of the log file names, usually the binary name.
    pub app_name: String,
    /// Directory that receives the rotated log files.
    pub directory: PathBuf,
    /// Filter directives for the console sink.
    pub console_filter: String,
    /// Filter directives for the file sink.
    pub file_filter: String,
}

impl LogConfig {
    /// Builds the standard configuration for the binary called `app_name`.
    ///
    /// Log files go to the per-user state directory of the platform and the
    /// filters are read from the environment variables `CAST_LOG` and
    /// `CAST_LOG_FILE`.
    ///
    /// # Errors
    ///
    /// Returns [`LogError::NoHomeDirectory`] when the user's home directory
    /// cannot be determined.
    pub fn for_app(app_name: &str) -> Result<Self, LogError> {
        Ok(Self {
            app_name: app_name.to_owned(),
            directory: paths::state_dir()?.join("logs"),
            console_filter: filter_from_env(CONSOLE_FILTER_ENV, DEFAULT_CONSOLE_FILTER),
            file_filter: filter_from_env(FILE_FILTER_ENV, DEFAULT_FILE_FILTER),
        })
    }
}

/// Keeps the background log writer alive; buffered events are flushed on drop.
#[must_use = "dropping the guard stops the log file writer"]
#[derive(Debug)]
pub struct LogGuard {
    _file_writer: WorkerGuard,
}

/// Reasons why logging could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum LogError {
    /// The user's home directory is unknown, so there is no place for log files.
    #[error("there is no place for log files")]
    NoHomeDirectory(#[from] NoHomeDirectory),
    /// The log directory does not exist and could not be created.
    #[error("could not create the log directory `{}`", path.display())]
    CreateDirectory {
        /// Directory that could not be created.
        path: PathBuf,
        /// Underlying I/O failure.
        #[source]
        source: std::io::Error,
    },
    /// The rotating log file could not be opened.
    #[error("could not open the log file")]
    OpenFile(#[from] tracing_appender::rolling::InitError),
    /// A filter directive string could not be parsed.
    #[error("invalid log filter `{directives}`")]
    InvalidFilter {
        /// The rejected directive string.
        directives: String,
        /// Underlying parse failure.
        #[source]
        source: tracing_subscriber::filter::ParseError,
    },
    /// [`init`] was called more than once in the same process.
    #[error("logging is already initialized")]
    AlreadyInitialized(#[from] tracing::subscriber::SetGlobalDefaultError),
}

/// Installs the global logger described by `config`.
///
/// Keep the returned [`LogGuard`] alive until the process exits.
///
/// # Errors
///
/// Returns a [`LogError`] when a filter is invalid, the log file cannot be
/// created, or a global logger is already installed.
pub fn init(config: &LogConfig) -> Result<LogGuard, LogError> {
    let console_filter = console_filter(&config.console_filter)?;
    let file_filter = file_filter(&config.file_filter)?;

    std::fs::create_dir_all(&config.directory).map_err(|source| LogError::CreateDirectory {
        path: config.directory.clone(),
        source,
    })?;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(&config.app_name)
        .filename_suffix(LOG_FILE_SUFFIX)
        .max_log_files(MAX_LOG_FILES)
        .build(&config.directory)?;
    let prefix = format!("{}.", config.app_name);
    let written = bounded::size_of_the_newest(&config.directory, &prefix);
    let appender = Bounded::over(appender, written);
    let (file_writer, guard) = tracing_appender::non_blocking(appender);

    let console = tracing_subscriber::fmt::layer()
        .compact()
        // Escape codes would only litter a file or a pipe.
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr)
        .with_filter(console_filter);
    let file = tracing_subscriber::fmt::layer()
        .json()
        .with_writer(file_writer)
        .with_filter(file_filter);

    tracing::subscriber::set_global_default(Registry::default().with(console).with(file))?;
    log_panics();
    Ok(LogGuard {
        _file_writer: guard,
    })
}

/// Makes every panic emit an `ERROR` event, then run the hook that was
/// installed before, which prints the usual report and backtrace.
fn log_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(
            panic = info.payload_as_str().unwrap_or("non-string payload"),
            location = info.location().map(tracing::field::display),
            thread = std::thread::current().name().unwrap_or("unnamed"),
            "a thread panicked"
        );
        previous(info);
    }));
}

fn filter_from_env(variable: &str, default: &str) -> String {
    filter_or(std::env::var(variable).ok(), default)
}

/// The filter that `chosen` asks for, or `default` when nothing was chosen.
///
/// A variable that is set to nothing chooses nothing. Taken at its word it
/// would silence the sink, down to the error that stops the program.
fn filter_or(chosen: Option<String>, default: &str) -> String {
    chosen
        .filter(|directives| !directives.trim().is_empty())
        .unwrap_or_else(|| default.to_owned())
}

/// What the console shows: what `directives` ask for, and what is said to
/// its user.
fn console_filter(directives: &str) -> Result<impl Filter<Registry> + use<>, LogError> {
    let is_for_the_user = filter_fn(|event| event.target() == console::TARGET);
    Ok(parse_filter(directives)?.or(is_for_the_user))
}

/// What the file keeps: what `directives` ask for, but nothing of what is
/// said to the user alone.
fn file_filter<S>(directives: &str) -> Result<impl Filter<S> + use<S>, LogError> {
    let is_for_the_file = filter_fn(|event| event.target() != console::TARGET);
    Ok(parse_filter(directives)?.and(is_for_the_file))
}

fn parse_filter(directives: &str) -> Result<EnvFilter, LogError> {
    EnvFilter::try_new(directives).map_err(|source| LogError::InvalidFilter {
        directives: directives.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    #[test]
    fn a_filter_that_is_set_to_nothing_is_the_default_one() {
        assert_eq!(filter_or(None, "info"), "info");
        assert_eq!(filter_or(Some(String::new()), "info"), "info");
        assert_eq!(filter_or(Some("  ".to_owned()), "info"), "info");
        assert_eq!(filter_or(Some("debug".to_owned()), "info"), "debug");
    }

    /// Keeps what a sink would show.
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// What a sink with `filter` shows of an event, of a metric and of what
    /// is said to the user.
    fn shown_with(filter: impl Filter<Registry> + Send + Sync + 'static) -> String {
        let written = Arc::new(Mutex::new(Vec::new()));
        let sink = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer({
                let written = Arc::clone(&written);
                move || Sink(Arc::clone(&written))
            })
            .with_filter(filter);

        tracing::subscriber::with_default(Registry::default().with(sink), || {
            tracing::info!("the stream started");
            crate::metrics::count("frames_shown", 3);
            console::say("the code is 1234-5678");
        });
        let written = written.lock().unwrap().clone();
        String::from_utf8(written).unwrap()
    }

    #[test]
    fn the_console_leaves_metrics_out_unless_it_is_asked_for_them() {
        let by_default = shown_with(console_filter(DEFAULT_CONSOLE_FILTER).unwrap());
        assert!(by_default.contains("the stream started"), "{by_default}");
        assert!(!by_default.contains("frames_shown"), "{by_default}");

        let asked = shown_with(console_filter("info").unwrap());
        assert!(asked.contains("the stream started"), "{asked}");
        assert!(asked.contains("frames_shown"), "{asked}");
    }

    #[test]
    fn what_is_said_to_the_user_is_on_the_console_whatever_its_filter_and_in_no_file() {
        for directives in ["error", "off", "info,cast::console=off"] {
            let shown = shown_with(console_filter(directives).unwrap());
            assert!(shown.contains("1234-5678"), "{directives}: {shown}");
        }

        for directives in ["trace", "cast::console=trace"] {
            let kept = shown_with(file_filter(directives).unwrap());
            assert!(!kept.contains("1234-5678"), "{directives}: {kept}");
        }
        let kept = shown_with(file_filter(DEFAULT_FILE_FILTER).unwrap());
        assert!(kept.contains("the stream started"), "{kept}");
    }

    #[test]
    fn invalid_filter_is_rejected_before_touching_the_filesystem() {
        let directory = tempfile::tempdir().unwrap();
        let config = LogConfig {
            app_name: "test".to_owned(),
            directory: directory.path().join("logs"),
            console_filter: "cast_core=not-a-level".to_owned(),
            file_filter: DEFAULT_FILE_FILTER.to_owned(),
        };

        let error = init(&config).unwrap_err();

        assert!(matches!(error, LogError::InvalidFilter { .. }));
        assert!(!config.directory.exists());
    }
}
