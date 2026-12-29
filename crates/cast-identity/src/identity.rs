//! The identity a host proves to its clients, and a client to its host.
//!
//! An identity is a self-signed certificate with its private key. Peers do
//! not trust it through a certificate authority: they recognize it by its
//! [`Fingerprint`], which pairing brings from one machine to the other.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::Fingerprint;
use crate::backend::private_file;

const CERTIFICATE_FILE: &str = "certificate.der";
const PRIVATE_KEY_FILE: &str = "private-key.der";

/// Name written into the certificate. Peers ignore it: only the fingerprint
/// identifies a machine.
const SUBJECT_NAME: &str = "niquincast";

/// A certificate and the private key that proves ownership of it.
pub struct Identity {
    certificate: Vec<u8>,
    private_key: Vec<u8>,
}

impl Identity {
    /// Creates a new identity that exists only in memory.
    ///
    /// # Errors
    ///
    /// Returns [`IdentityError::Generate`] when the key or the certificate
    /// cannot be generated.
    pub fn generate() -> Result<Self, IdentityError> {
        let generated = rcgen::generate_simple_self_signed([SUBJECT_NAME.to_owned()])
            .map_err(IdentityError::Generate)?;
        Ok(Self {
            certificate: generated.cert.der().to_vec(),
            private_key: generated.signing_key.serialize_der(),
        })
    }

    /// Loads the identity stored in `directory`, creating and storing a new
    /// one the first time.
    ///
    /// # Errors
    ///
    /// Returns an [`IdentityError`] when the files cannot be read or written,
    /// or when only one of the two files exists. A damaged identity is never
    /// replaced silently: peers would stop recognizing this machine.
    pub fn load_or_generate(directory: &Path) -> Result<Self, IdentityError> {
        let certificate_path = directory.join(CERTIFICATE_FILE);
        let private_key_path = directory.join(PRIVATE_KEY_FILE);

        let stored = |path: &Path| path.try_exists().map_err(io_error(path));
        match (stored(&certificate_path)?, stored(&private_key_path)?) {
            (true, true) => Ok(Self {
                certificate: read(&certificate_path)?,
                private_key: read(&private_key_path)?,
            }),
            (false, false) => {
                let identity = Self::generate()?;
                std::fs::create_dir_all(directory).map_err(io_error(directory))?;
                // The key goes first: a certificate without its key is useless.
                store(&private_key_path, &identity.private_key)?;
                store(&certificate_path, &identity.certificate)?;
                Ok(identity)
            }
            _ => Err(IdentityError::Incomplete(directory.to_owned())),
        }
    }

    /// The fingerprint by which peers recognize this identity.
    #[must_use]
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint::of_certificate(&self.certificate)
    }

    /// The X.509 certificate that peers are shown, DER-encoded.
    #[must_use]
    pub fn certificate(&self) -> &[u8] {
        &self.certificate
    }

    /// The private key that proves the certificate to be this machine's, as
    /// DER-encoded PKCS#8. For whoever signs with it, and nobody else.
    #[must_use]
    pub fn private_key(&self) -> &[u8] {
        &self.private_key
    }
}

impl fmt::Debug for Identity {
    /// Shows the fingerprint only; the private key must never reach a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("fingerprint", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

/// Reasons why an identity cannot be created or loaded.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    /// The key or the certificate could not be generated.
    #[error("could not generate an identity")]
    Generate(#[source] rcgen::Error),
    /// A file or directory of the identity could not be read or written.
    #[error("could not access `{}`", path.display())]
    Io {
        /// The file or directory involved.
        path: PathBuf,
        /// Underlying I/O failure.
        #[source]
        source: std::io::Error,
    },
    /// Only one of the two identity files exists.
    #[error("the identity stored in `{}` is incomplete", .0.display())]
    Incomplete(PathBuf),
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> IdentityError {
    |source| IdentityError::Io {
        path: path.to_owned(),
        source,
    }
}

fn read(path: &Path) -> Result<Vec<u8>, IdentityError> {
    std::fs::read(path).map_err(io_error(path))
}

fn store(path: &Path, contents: &[u8]) -> Result<(), IdentityError> {
    private_file::write(path, contents).map_err(io_error(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_generated_identity_is_different() {
        let first = Identity::generate().unwrap();
        let second = Identity::generate().unwrap();

        assert_ne!(first.fingerprint(), second.fingerprint());
    }

    #[test]
    fn a_stored_identity_is_loaded_again_unchanged() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("identity");

        let created = Identity::load_or_generate(&path).unwrap();
        let loaded = Identity::load_or_generate(&path).unwrap();

        assert_eq!(created.fingerprint(), loaded.fingerprint());
        assert_eq!(created.private_key, loaded.private_key);
    }

    #[test]
    fn an_incomplete_identity_is_reported_and_left_untouched() {
        let directory = tempfile::tempdir().unwrap();
        Identity::load_or_generate(directory.path()).unwrap();
        std::fs::remove_file(directory.path().join(PRIVATE_KEY_FILE)).unwrap();
        let certificate = std::fs::read(directory.path().join(CERTIFICATE_FILE)).unwrap();

        let error = Identity::load_or_generate(directory.path()).unwrap_err();

        assert!(matches!(error, IdentityError::Incomplete(_)));
        assert_eq!(
            std::fs::read(directory.path().join(CERTIFICATE_FILE)).unwrap(),
            certificate
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_private_key_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        Identity::load_or_generate(directory.path()).unwrap();

        let metadata = std::fs::metadata(directory.path().join(PRIVATE_KEY_FILE)).unwrap();

        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn debug_output_never_contains_the_private_key() {
        let identity = Identity::generate().unwrap();

        let text = format!("{identity:?}");

        assert!(text.contains(&identity.fingerprint().to_string()));
        assert!(!text.contains("private_key"));
        assert!(!text.contains(&format!("{:?}", identity.private_key)));
    }
}
