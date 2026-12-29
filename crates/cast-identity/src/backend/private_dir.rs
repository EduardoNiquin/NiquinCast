//! Directories that only the user of this machine can look into.

use std::io;
use std::path::Path;

/// Makes the directory at `path` if it is not there, with those above it
/// that are missing, for its user alone. One that is there, as an older
/// version of the program made it, is closed to the others too.
///
/// # Errors
///
/// Returns what went wrong when it is not there afterwards.
pub fn make(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    // On Windows what is in the user's profile is already private to them.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, MODE);
    builder.create(path)?;
    #[cfg(unix)]
    close_to_others(path);
    Ok(())
}

/// Nobody but the owner lists, enters or changes it.
#[cfg(unix)]
const MODE: u32 = 0o700;

/// The files in it are private by themselves, so it is no reason to go
/// without them when this fails, as where a file system has no modes.
#[cfg(unix)]
fn close_to_others(path: &Path) {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    let closed = std::fs::metadata(path).and_then(|there| {
        if there.permissions().mode() & 0o777 == MODE {
            return Ok(());
        }
        std::fs::set_permissions(path, Permissions::from_mode(MODE))
    });
    if let Err(error) = closed {
        tracing::warn!(path = %path.display(), %error, "other users can look into the directory");
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::identity::Identity;
    use crate::store::Store;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path)
            .expect("it is there")
            .permissions()
            .mode()
            & 0o777
    }

    #[test]
    fn a_directory_is_made_for_its_user_alone_and_so_are_those_above_it() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("app").join("paired");

        make(&path).unwrap();

        assert_eq!(mode(&path), 0o700);
        assert_eq!(mode(&home.path().join("app")), 0o700);
    }

    #[test]
    fn what_a_machine_keeps_of_itself_and_of_others_is_in_directories_of_its_user() {
        let home = tempfile::tempdir().unwrap();
        let [identity, paired] = ["identity", "paired"].map(|name| home.path().join(name));
        // As an older version left them.
        for path in [&identity, &paired] {
            std::fs::create_dir(path).unwrap();
            std::fs::set_permissions(path, Permissions::from_mode(0o755)).unwrap();
        }

        Identity::load_or_generate(&identity).unwrap();
        let list = Store::<String>::at(paired.join("list.json"));
        list.change(|_| Ok::<_, crate::StoreError>(())).unwrap();

        assert_eq!([mode(&identity), mode(&paired)], [0o700; 2]);
        assert_eq!(mode(&paired.join("list.lock")), 0o600);
        // Also when it is there already and only read.
        std::fs::set_permissions(&identity, Permissions::from_mode(0o755)).unwrap();
        Identity::load_or_generate(&identity).unwrap();
        assert_eq!(mode(&identity), 0o700);
    }
}
