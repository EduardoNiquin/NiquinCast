//! The side of the interface.

use std::fs::TryLockError;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use cast_identity::private;

use super::{ASK_EXTENSION, Ask, AskId, DeskError, LOCK, STATUS, Status, about};

/// Somebody who looks what the host of a desk says, and asks it for things.
#[derive(Debug)]
pub struct Visitor {
    directory: PathBuf,
}

impl Visitor {
    /// One of the desk in `directory`.
    #[must_use]
    pub fn of(directory: &Path) -> Self {
        Self {
            directory: directory.to_owned(),
        }
    }

    /// What the host says that has the desk, or nothing if none runs.
    ///
    /// # Errors
    ///
    /// Returns a [`DeskError`] when a host runs and what it says cannot be
    /// read, or when it is not known whether one does.
    pub fn look(&self) -> Result<Option<Status>, DeskError> {
        if !self.is_taken()? {
            return Ok(None);
        }
        let path = self.directory.join(STATUS);
        match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text)
                .map(Some)
                .map_err(|source| DeskError::NotUnderstood { path, source }),
            // It has the desk and has yet to say a word.
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Some(Status::default())),
            Err(error) => Err(about(path)(error)),
        }
    }

    /// Asks the host for something. What came of it is the answer to what is
    /// returned.
    ///
    /// # Errors
    ///
    /// Returns a [`DeskError`] when it cannot be asked.
    pub fn ask(&self, ask: &Ask) -> Result<AskId, DeskError> {
        /// Tells apart what is asked at one moment.
        static ASKED: AtomicU64 = AtomicU64::new(0);

        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let id = AskId(format!(
            "{:024}-{}-{}",
            now.unwrap_or_default().as_nanos(),
            std::process::id(),
            ASKED.fetch_add(1, Ordering::Relaxed)
        ));
        let path = self.directory.join(&id.0).with_extension(ASK_EXTENSION);
        let text = serde_json::to_vec(ask).map_err(|source| DeskError::NotUnderstood {
            path: path.clone(),
            source,
        })?;
        private::write(&path, &text).map_err(about(path))?;
        Ok(id)
    }

    /// Whether a host has the desk.
    fn is_taken(&self) -> Result<bool, DeskError> {
        let path = self.directory.join(LOCK);
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(about(path)(error)),
        };
        // Together with whoever else looks, and only for this moment: a host
        // that wants the desk meanwhile tries again.
        match file.try_lock_shared() {
            // Let go of by name, for programs that this one starts meanwhile.
            Ok(()) => file.unlock().map(|()| false).map_err(about(path)),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(error)) => Err(about(path)(error)),
        }
    }
}
