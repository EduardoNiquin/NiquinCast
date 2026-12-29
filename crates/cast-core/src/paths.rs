//! Per-user directories of the application.

use std::path::PathBuf;

use directories::ProjectDirs;

const APPLICATION_NAME: &str = "NiquinCast";

/// Directory, inside the one for files the application keeps, that holds
/// the identity of this machine.
const IDENTITY_DIRECTORY: &str = "identity";

/// The same, for the lists of the machines this one was paired with.
const PAIRED_DIRECTORY: &str = "paired";

/// The same, for what a host that runs and the interface leave for each
/// other.
const DESK_DIRECTORY: &str = "desk";

/// Directory, inside the one for what the application did, of its logs.
const LOG_DIRECTORY: &str = "logs";

/// The user's home directory is unknown, so the application has no place for
/// its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("could not determine the user's home directory")]
pub struct NoHomeDirectory;

/// Directory for the logs of every program of the application.
///
/// # Errors
///
/// Returns [`NoHomeDirectory`] when the user's home directory is unknown.
pub fn log_dir() -> Result<PathBuf, NoHomeDirectory> {
    let dirs = project_dirs()?;
    Ok(dirs
        .state_dir()
        .unwrap_or_else(|| dirs.data_local_dir())
        .join(LOG_DIRECTORY))
}

/// Directory for files the application needs to keep, such as what its user
/// agreed to.
///
/// The directory belongs to this machine and is not synchronized to others.
///
/// # Errors
///
/// Returns [`NoHomeDirectory`] when the user's home directory is unknown.
pub fn data_dir() -> Result<PathBuf, NoHomeDirectory> {
    Ok(project_dirs()?.data_local_dir().to_owned())
}

/// Directory for the identity this machine proves to its peers, which is the
/// same whether it is a host or a client.
///
/// # Errors
///
/// Returns [`NoHomeDirectory`] when the user's home directory is unknown.
pub fn identity_dir() -> Result<PathBuf, NoHomeDirectory> {
    Ok(data_dir()?.join(IDENTITY_DIRECTORY))
}

/// Directory for the lists of the machines this one was paired with: the
/// clients it knows as a host, and the hosts it knows as a client.
///
/// # Errors
///
/// Returns [`NoHomeDirectory`] when the user's home directory is unknown.
pub fn paired_dir() -> Result<PathBuf, NoHomeDirectory> {
    Ok(data_dir()?.join(PAIRED_DIRECTORY))
}

/// Directory through which the interface and a host that runs speak to each
/// other.
///
/// # Errors
///
/// Returns [`NoHomeDirectory`] when the user's home directory is unknown.
pub fn desk_dir() -> Result<PathBuf, NoHomeDirectory> {
    Ok(data_dir()?.join(DESK_DIRECTORY))
}

fn project_dirs() -> Result<ProjectDirs, NoHomeDirectory> {
    ProjectDirs::from("", "", APPLICATION_NAME).ok_or(NoHomeDirectory)
}
