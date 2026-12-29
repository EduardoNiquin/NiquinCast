//! A list that a machine keeps in a file: of the clients or of the hosts it
//! knows.

use std::fs::File;
use std::io::ErrorKind;
use std::marker::PhantomData;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::backend::private_file;

/// The form in which this build keeps a list. One of another form is not
/// read: what it says of who may do what could be misunderstood.
const FORM: u32 = 1;

/// Extension of the file that is locked while a list is changed. It is not
/// the list itself, which is another file after each change.
const LOCK_EXTENSION: &str = "lock";

/// A list of `T` in a file.
///
/// It is read anew each time, so that what another program changed counts at
/// once. A file that is not there holds an empty list. One that cannot be
/// read or understood is an error and is left as it is.
#[derive(Debug)]
pub(crate) struct Store<T> {
    path: PathBuf,
    entries: PhantomData<fn() -> T>,
}

/// What is in the file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept<T> {
    form: u32,
    known: Vec<T>,
}

/// The one thing in the file that every form has.
#[derive(Deserialize)]
struct Form {
    form: u32,
}

impl<T: Serialize + DeserializeOwned> Store<T> {
    pub(crate) fn at(path: PathBuf) -> Self {
        Self {
            path,
            entries: PhantomData,
        }
    }

    pub(crate) fn read(&self) -> Result<Vec<T>, StoreError> {
        let text = match std::fs::read(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => return Err(self.io_error(source)),
        };
        let damaged = |source| StoreError::Damaged {
            path: self.path.clone(),
            source,
        };
        let Form { form } = serde_json::from_slice(&text).map_err(damaged)?;
        if form != FORM {
            return Err(StoreError::AnotherForm {
                path: self.path.clone(),
                form,
            });
        }
        let kept: Kept<T> = serde_json::from_slice(&text).map_err(damaged)?;
        Ok(kept.known)
    }

    /// Changes the list with `change`, and returns what that returned once
    /// the new one is kept. Programs that change it at once take turns, so
    /// that none brings back what another took out. If `change` fails the
    /// list stays as it was.
    pub(crate) fn change<R, E: From<StoreError>>(
        &self,
        change: impl FnOnce(&mut Vec<T>) -> Result<R, E>,
    ) -> Result<R, E> {
        if let Some(directory) = self.path.parent() {
            std::fs::create_dir_all(directory).map_err(|source| self.io_error(source))?;
        }
        let _turn = self.lock()?;
        let mut known = self.read()?;
        let changed = change(&mut known)?;
        let text = serde_json::to_vec_pretty(&Kept { form: FORM, known }).map_err(|source| {
            StoreError::Damaged {
                path: self.path.clone(),
                source,
            }
        })?;
        private_file::write(&self.path, &text).map_err(|source| self.io_error(source))?;
        Ok(changed)
    }

    /// Waits for its turn to change the list, which ends when the file that
    /// is returned is closed.
    fn lock(&self) -> Result<File, StoreError> {
        let path = self.path.with_extension(LOCK_EXTENSION);
        let locked = || {
            let mut options = File::options();
            // Windows locks no file that is opened to append to alone.
            let file = options
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)?;
            file.lock()?;
            Ok(file)
        };
        locked().map_err(|source| StoreError::Io {
            path: path.clone(),
            source,
        })
    }

    fn io_error(&self, source: std::io::Error) -> StoreError {
        StoreError::Io {
            path: self.path.clone(),
            source,
        }
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &std::path::Path {
        &self.path
    }
}

/// Reasons why what a machine knows of others cannot be read or kept.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The file could not be read or written.
    #[error("could not access `{}`", path.display())]
    Io {
        /// The file involved.
        path: PathBuf,
        /// Underlying I/O failure.
        #[source]
        source: std::io::Error,
    },
    /// What the file holds is not a list.
    #[error(
        "`{}` is damaged, so nobody in it is known; delete it, and pair again",
        path.display()
    )]
    Damaged {
        /// The file involved.
        path: PathBuf,
        /// What is wrong with it.
        #[source]
        source: serde_json::Error,
    },
    /// The file was written by another version of the program.
    #[error(
        "`{}` is of form {form}, which another version of the program wrote; use that version, or \
         delete the file and pair again",
        path.display()
    )]
    AnotherForm {
        /// The file involved.
        path: PathBuf,
        /// The form it says it has.
        form: u32,
    },
}

/// Reasons why a machine cannot be forgotten.
#[derive(Debug, thiserror::Error)]
pub enum ForgetError {
    /// No machine that is known is called so.
    #[error("nobody known is called `{0}`")]
    Nobody(String),
    /// More than one is.
    #[error("more than one is called `{0}`; give more of the fingerprint of the one to forget")]
    Several(String),
    /// The list could not be read or kept.
    #[error("nobody was forgotten")]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store<String>) {
        let directory = tempfile::tempdir().unwrap();
        // In a directory that does not exist yet, as on a first run.
        let path = directory.path().join("paired").join("list.json");
        (directory, Store::at(path))
    }

    fn add(store: &Store<String>, entry: &str) -> Result<(), StoreError> {
        store.change(|known| {
            known.push(entry.to_owned());
            Ok(())
        })
    }

    #[test]
    fn a_list_is_empty_at_first_and_keeps_what_is_put_in_it() {
        let (_directory, store) = store();
        assert_eq!(store.read().unwrap(), Vec::<String>::new());

        add(&store, "one").unwrap();
        add(&store, "two").unwrap();

        assert_eq!(store.read().unwrap(), ["one", "two"]);
        // And another program that looks at the file sees the same.
        let other = Store::<String>::at(store.path().to_owned());
        assert_eq!(other.read().unwrap(), ["one", "two"]);
    }

    #[test]
    fn a_change_that_fails_changes_nothing() {
        let (_directory, store) = store();
        add(&store, "one").unwrap();

        let failed = store.change(|known| {
            known.clear();
            Err::<(), _>(ForgetError::Nobody("two".to_owned()))
        });

        assert!(matches!(failed, Err(ForgetError::Nobody(_))));
        assert_eq!(store.read().unwrap(), ["one"]);
    }

    #[test]
    fn a_damaged_list_is_an_error_and_is_not_written_over() {
        for damaged in [
            "",
            "{",
            "[]",
            r#"{"form":1}"#,
            r#"{"form":1,"known":[1]}"#,
            r#"{"form":1,"known":[],"everybody":true}"#,
            // Cut off in the middle, as by a disk that is full.
            r#"{"form":1,"known":["one""#,
        ] {
            let (_directory, store) = store();
            add(&store, "one").unwrap();
            std::fs::write(store.path(), damaged).unwrap();

            let read = store.read();
            let changed = add(&store, "two");

            for failed in [read.map(drop), changed] {
                assert!(
                    matches!(failed, Err(StoreError::Damaged { .. })),
                    "{damaged:?} gave {failed:?}"
                );
            }
            assert_eq!(std::fs::read_to_string(store.path()).unwrap(), damaged);
        }
    }

    #[test]
    fn a_list_of_another_form_is_not_guessed_at() {
        let (_directory, store) = store();
        add(&store, "one").unwrap();
        std::fs::write(store.path(), r#"{"form":2,"known":["one"]}"#).unwrap();

        let read = store.read();

        assert!(matches!(read, Err(StoreError::AnotherForm { form: 2, .. })));
    }

    #[test]
    fn programs_that_change_a_list_at_once_lose_nothing_of_one_another() {
        const EACH: usize = 20;
        let (_directory, store) = store();

        std::thread::scope(|threads| {
            for program in 0..4 {
                let own = Store::<String>::at(store.path().to_owned());
                threads.spawn(move || {
                    for number in 0..EACH {
                        add(&own, &format!("{program}-{number}")).unwrap();
                    }
                });
            }
        });

        assert_eq!(store.read().unwrap().len(), 4 * EACH);
    }
}
