//! Files that only the user of this machine can read, written so that a
//! crash leaves the old one or the new one, and never half of either.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// Extension of a file while it is being written.
const UNFINISHED_EXTENSION: &str = "unfinished";

/// Puts `contents` in the file at `path`, in place of what it held.
///
/// The new file gets the name once all of it has reached the disk. Two that
/// write the same file at once have to take turns.
///
/// # Errors
///
/// Returns what went wrong when the file still holds what it held. Once it
/// holds the new contents this has done what it was asked to, also if it is
/// not known whether they outlive a loss of power, which is logged.
pub fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let unfinished = unfinished(path);
    // What an interrupted run left behind may be readable by others.
    match std::fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = create(&unfinished)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&unfinished, path)?;
    if let Err(error) = keep_the_name(path) {
        tracing::warn!(
            path = %path.display(),
            %error,
            "the file has changed, and may be the old one again after a loss of power"
        );
    }
    Ok(())
}

/// Opens the file at `path` to lock it, and makes an empty one if there is
/// none.
///
/// # Errors
///
/// Returns what went wrong when it cannot be opened.
pub fn open_to_lock(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    // Windows locks no file that is opened to append to alone.
    options.write(true).create(true).truncate(false);
    for_the_user_alone(&mut options).open(path)
}

/// Creates a file that must not be there yet and that only the current user
/// can read.
fn create(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    for_the_user_alone(&mut options).open(path)
}

/// Has `options` create files that only the current user can read. On
/// Windows a file in the user's profile is already private to them.
fn for_the_user_alone(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

/// The name a file has while it is written.
fn unfinished(path: &Path) -> PathBuf {
    let mut extension = path.extension().map_or_default(OsStr::to_owned);
    if !extension.is_empty() {
        extension.push(".");
    }
    extension.push(UNFINISHED_EXTENSION);
    path.with_extension(extension)
}

/// Has the disk keep the name that the file at `path` was just given.
#[cfg(unix)]
fn keep_the_name(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(directory) => File::open(directory)?.sync_all(),
        None => Ok(()),
    }
}

/// Windows opens no directory for this, and its file system keeps the order
/// of what is done to names by itself.
#[cfg(not(unix))]
#[allow(
    clippy::unnecessary_wraps,
    reason = "it takes the place of one that can fail"
)]
fn keep_the_name(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_replaced_whole_and_leaves_nothing_beside_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("list.json");

        write(&path, b"a long first content").unwrap();
        write(&path, b"second").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn what_an_interrupted_write_left_behind_is_neither_read_nor_in_the_way() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("list.json");
        write(&path, b"old").unwrap();
        std::fs::write(unfinished(&path), b"ne").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"old");

        write(&path, b"new").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(!unfinished(&path).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_has_changed_is_said_to_have_though_its_name_may_not_be_kept() {
        use std::os::unix::fs::PermissionsExt;

        let home = tempfile::tempdir().unwrap();
        let directory = home.path().join("paired");
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("list.json");
        write(&path, b"old").unwrap();
        // Names in it can be changed, and it cannot be opened to flush it.
        let mode = |mode| std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&directory, mode(0o300)).unwrap();

        let written = write(&path, b"new");

        std::fs::set_permissions(&directory, mode(0o700)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(written.is_ok(), "it was said to have failed: {written:?}");
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_can_read_a_file_whatever_was_there_before() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("list.json");
        for open_to_all in [path.clone(), unfinished(&path)] {
            std::fs::write(&open_to_all, b"old").unwrap();
            let all = std::fs::Permissions::from_mode(0o666);
            std::fs::set_permissions(&open_to_all, all).unwrap();
        }

        write(&path, b"new").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn the_private_key_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        use crate::identity::{Identity, PRIVATE_KEY_FILE};

        let directory = tempfile::tempdir().unwrap();
        Identity::load_or_generate(directory.path()).unwrap();

        let metadata = std::fs::metadata(directory.path().join(PRIVATE_KEY_FILE)).unwrap();

        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }
}
