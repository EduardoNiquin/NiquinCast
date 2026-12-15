//! Process-wide logging.
//!
//! Every event goes to two sinks:
//!
//! - **Console** (stderr): compact, human-readable. Filtered by [`CONSOLE_FILTER_ENV`].
//! - **File**: one JSON object per line, rotated daily. Filtered by [`FILE_FILTER_ENV`].
//!
//! Both filters use the [`EnvFilter`] directive syntax, e.g. `info,cast_core=trace`.
//!
//! Panics are logged as `ERROR` events before the usual panic report is
//! printed, so a crash on any thread leaves a trace in the log file.

use std::path::PathBuf;

use directories::ProjectDirs;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{EnvFilter, Layer, Registry};

/// Environment variable holding the console filter directives.
pub const CONSOLE_FILTER_ENV: &str = "CAST_LOG";
/// Environment variable holding the log file filter directives.
pub const FILE_FILTER_ENV: &str = "CAST_LOG_FILE";

const APPLICATION_NAME: &str = "NiquinCast";
const DEFAULT_CONSOLE_FILTER: &str = "info";
const DEFAULT_FILE_FILTER: &str = "debug";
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
    /// filters are read from [`CONSOLE_FILTER_ENV`] and [`FILE_FILTER_ENV`].
    ///
    /// # Errors
    ///
    /// Returns [`LogError::NoHomeDirectory`] when the user's home directory
    /// cannot be determined.
    pub fn for_app(app_name: &str) -> Result<Self, LogError> {
        let dirs = ProjectDirs::from("", "", APPLICATION_NAME).ok_or(LogError::NoHomeDirectory)?;
        let base = dirs.state_dir().unwrap_or_else(|| dirs.data_local_dir());

        Ok(Self {
            app_name: app_name.to_owned(),
            directory: base.join("logs"),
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
    #[error("could not determine a home directory for log files")]
    NoHomeDirectory,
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
    let console_filter = parse_filter(&config.console_filter)?;
    let file_filter = parse_filter(&config.file_filter)?;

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
    let (file_writer, guard) = tracing_appender::non_blocking(appender);

    let console = tracing_subscriber::fmt::layer()
        .compact()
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
    std::env::var(variable).unwrap_or_else(|_| default.to_owned())
}

fn parse_filter(directives: &str) -> Result<EnvFilter, LogError> {
    EnvFilter::try_new(directives).map_err(|source| LogError::InvalidFilter {
        directives: directives.to_owned(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
