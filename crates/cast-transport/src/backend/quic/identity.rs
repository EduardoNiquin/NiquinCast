//! The identity a host proves to its clients, and a client to its host.
//!
//! An identity is a self-signed certificate with its private key. Peers do
//! not trust it through a certificate authority: they recognize it by its
//! [`Fingerprint`], which the user carries from one machine to the other.

use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use ring::digest::{SHA256, SHA256_OUTPUT_LEN, digest};

const CERTIFICATE_FILE: &str = "certificate.der";
const PRIVATE_KEY_FILE: &str = "private-key.der";
/// Extension of a file of the identity while it is being written.
const UNFINISHED_EXTENSION: &str = "unfinished";

/// Name written into the certificate. Peers ignore it: only the fingerprint
/// identifies a machine.
const SUBJECT_NAME: &str = "niquincast";

/// SHA-256 digest of a certificate, by which a peer is recognized.
///
/// It is written as 64 hexadecimal digits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint([u8; SHA256_OUTPUT_LEN]);

impl Fingerprint {
    /// Computes the fingerprint of a DER-encoded certificate.
    pub(super) fn of(certificate: &[u8]) -> Self {
        let mut bytes = [0; SHA256_OUTPUT_LEN];
        bytes.copy_from_slice(digest(&SHA256, certificate).as_ref());
        Self(bytes)
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({self})")
    }
}

impl FromStr for Fingerprint {
    type Err = InvalidFingerprint;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digits = text.as_bytes();
        // Checked digit by digit: the number parser below would also take a sign.
        if digits.len() != SHA256_OUTPUT_LEN * 2 || !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err(InvalidFingerprint);
        }

        let mut bytes = [0; SHA256_OUTPUT_LEN];
        for (byte, pair) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
            let pair = std::str::from_utf8(pair).map_err(|_| InvalidFingerprint)?;
            *byte = u8::from_str_radix(pair, 16).map_err(|_| InvalidFingerprint)?;
        }
        Ok(Self(bytes))
    }
}

/// The text is not a fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a fingerprint is 64 hexadecimal digits")]
pub struct InvalidFingerprint;

/// A certificate and the private key that proves ownership of it.
pub struct Identity {
    /// DER-encoded X.509 certificate.
    pub(super) certificate: Vec<u8>,
    /// DER-encoded PKCS#8 private key.
    pub(super) private_key: Vec<u8>,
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
        Fingerprint::of(&self.certificate)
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

/// Stores a new file that only the current user can read.
///
/// The file gets its name once it is complete, so an interrupted run never
/// leaves half an identity to be loaded later.
fn store(path: &Path, contents: &[u8]) -> Result<(), IdentityError> {
    let unfinished = path.with_extension(UNFINISHED_EXTENSION);
    match std::fs::remove_file(&unfinished) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            return Err(io_error(&unfinished)(error));
        }
        // Nothing was left behind, or it is gone now.
        _ => {}
    }
    write_private(&unfinished, contents)?;
    std::fs::rename(&unfinished, path).map_err(io_error(path))
}

/// Writes a new file that only the current user can read.
fn write_private(path: &Path, contents: &[u8]) -> Result<(), IdentityError> {
    let mut options = File::options();
    options.write(true).create_new(true);
    // On Windows a file in the user's profile is already private to the user.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    options
        .open(path)
        .and_then(|mut file| file.write_all(contents))
        .map_err(io_error(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_round_trips_through_text() {
        let fingerprint = Identity::generate().unwrap().fingerprint();

        let text = fingerprint.to_string();

        assert_eq!(text.len(), 64);
        assert_eq!(text.parse(), Ok(fingerprint));
        assert_eq!(text.to_uppercase().parse(), Ok(fingerprint));
    }

    #[test]
    fn text_that_is_not_a_fingerprint_is_rejected() {
        let valid = "ab".repeat(32);

        for text in [
            "",
            "abcd",
            &valid[1..],
            &format!("{valid}ab"),
            &valid.replace('a', "g"),
            // A sign and a digit, which a number parser takes for a byte.
            &"+a".repeat(32),
        ] {
            assert_eq!(
                text.parse::<Fingerprint>(),
                Err(InvalidFingerprint),
                "accepted {text:?}"
            );
        }
        // Two bytes of UTF-8 that must not be mistaken for two hex digits.
        assert_eq!(
            format!("é{}", &valid[2..]).parse::<Fingerprint>(),
            Err(InvalidFingerprint)
        );
    }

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
    fn what_an_interrupted_run_left_behind_does_not_get_in_the_way() {
        let directory = tempfile::tempdir().unwrap();
        let unfinished = directory
            .path()
            .join(PRIVATE_KEY_FILE)
            .with_extension(UNFINISHED_EXTENSION);
        std::fs::write(&unfinished, b"half a key").unwrap();

        let created = Identity::load_or_generate(directory.path()).unwrap();
        let loaded = Identity::load_or_generate(directory.path()).unwrap();

        assert_eq!(created.fingerprint(), loaded.fingerprint());
        assert!(!unfinished.exists());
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
