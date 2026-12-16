//! Per-user directories of the application.

use std::path::PathBuf;

use directories::ProjectDirs;

const APPLICATION_NAME: &str = "NiquinCast";

/// The user's home directory is unknown, so the application has no place for
/// its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("could not determine the user's home directory")]
pub struct NoHomeDirectory;

/// Directory for files that record what the application did, such as logs.
///
/// # Errors
///
/// Returns [`NoHomeDirectory`] when the user's home directory is unknown.
pub(crate) fn state_dir() -> Result<PathBuf, NoHomeDirectory> {
    let dirs = project_dirs()?;
    Ok(dirs
        .state_dir()
        .unwrap_or_else(|| dirs.data_local_dir())
        .to_owned())
}

/// Directory for files the application needs to keep, such as its identity.
///
/// The directory belongs to this machine and is not synchronized to others.
///
/// # Errors
///
/// Returns [`NoHomeDirectory`] when the user's home directory is unknown.
pub fn data_dir() -> Result<PathBuf, NoHomeDirectory> {
    Ok(project_dirs()?.data_local_dir().to_owned())
}

fn project_dirs() -> Result<ProjectDirs, NoHomeDirectory> {
    ProjectDirs::from("", "", APPLICATION_NAME).ok_or(NoHomeDirectory)
}
