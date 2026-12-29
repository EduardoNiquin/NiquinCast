//! Files that only the user of this machine can read, written so that a
//! crash leaves the old one or the new one, and never half of either.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// Extension of a file while it is being written.
const UNFINISHED_EXTENSION: &str = "unfinished";

/// Puts `contents` in the file at `path`, in place of what it held.
///
/// The new file gets the name once all of it has reached the disk. Two that
/// write the same file at once have to take turns.
pub(crate) fn write(path: &Path, contents: &[u8]) -> io::Result<()> {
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
    keep_the_name(path)
}

/// Creates a file that must not be there yet and that only the current user
/// can read.
fn create(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    // On Windows a file in the user's profile is already private to the user.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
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
