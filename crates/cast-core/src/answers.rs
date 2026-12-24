//! What the user of this machine answered when a desktop asked them.
//!
//! A desktop that asks its user whether a program may do something hands
//! out a token with the answer. Shown again the next time, it makes the
//! desktop answer the same way without asking, so it is kept in a file. A
//! token is good for one use: each answer brings the next one.

use std::path::Path;

/// The token of the last answer, if one was kept in `file`.
#[must_use]
pub fn remembered_in(file: &Path) -> Option<String> {
    let token = std::fs::read_to_string(file).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

/// Keeps `token` in `file` for the next time. If it cannot be kept, the
/// desktop asks its user again, which is all that is lost.
pub fn remember_in(file: &Path, token: &str) {
    let kept = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(file, token));
    if let Err(error) = kept {
        tracing::warn!(
            file = %file.display(),
            %error,
            "the answer of the desktop could not be remembered"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_remembered_from_one_run_to_the_next() {
        let directory = tempfile::tempdir().unwrap();
        // In a directory that does not exist yet, as on a first run.
        let file = directory.path().join("state").join("screen");
        assert_eq!(remembered_in(&file), None);

        remember_in(&file, "first");
        remember_in(&file, "second");

        assert_eq!(remembered_in(&file).as_deref(), Some("second"));
    }

    #[test]
    fn a_file_that_holds_no_token_remembers_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("screen");
        std::fs::write(&file, " \n").unwrap();

        assert_eq!(remembered_in(&file), None);
    }
}
