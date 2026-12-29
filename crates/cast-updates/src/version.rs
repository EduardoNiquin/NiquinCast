//! A version of the program, as its releases are called.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Where the releases are described, each by its tag.
const RELEASES: &str = "https://github.com/EduardoNiquin/NiquinCast/releases/tag/";

/// The most digits of each of the three numbers.
const DIGITS: usize = 6;

/// Three numbers, of which the first that differs says which is newer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version([u32; 3]);

/// Something else than a version of a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("that is not a version of three numbers")]
pub struct NoVersion;

impl Version {
    /// The one that runs.
    ///
    /// # Panics
    ///
    /// Never: the version of the workspace has three numbers.
    #[must_use]
    pub fn that_runs() -> Self {
        let own = Self::read(env!("CARGO_PKG_VERSION"));
        own.expect("the version of the workspace has three numbers")
    }

    /// The one that `tag` marks, as `v1.2.3`.
    pub(crate) fn of_tag(tag: &str) -> Result<Self, NoVersion> {
        tag.strip_prefix('v').and_then(Self::read).ok_or(NoVersion)
    }

    /// Where a person reads what is in it and gets it.
    #[must_use]
    pub fn page(self) -> String {
        format!("{RELEASES}v{self}")
    }

    fn read(text: &str) -> Option<Self> {
        let mut numbers = text.split('.').map(number);
        let version = [numbers.next()??, numbers.next()??, numbers.next()??];
        numbers.next().is_none().then_some(Self(version))
    }
}

/// The number that `text` is, written in the one way there is.
fn number(text: &str) -> Option<u32> {
    let is_plain = text.len() <= DIGITS
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    is_plain.then(|| text.parse().ok()).flatten()
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

impl TryFrom<String> for Version {
    type Error = NoVersion;

    fn try_from(text: String) -> Result<Self, NoVersion> {
        Self::read(&text).ok_or(NoVersion)
    }
}

impl From<Version> for String {
    fn from(version: Version) -> Self {
        version.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_version_is_greater_by_its_numbers_and_not_by_its_letters() {
        let versions = ["v0.2.0", "v0.10.0", "v0.10.1", "v1.0.0"].map(Version::of_tag);

        assert!(versions.is_sorted_by(|a, b| a.unwrap() < b.unwrap()));
    }

    #[test]
    fn what_has_not_the_form_of_a_version_is_none() {
        for tag in [
            "",
            "v",
            "1.2.3",
            "v1.2",
            "v1.2.3.4",
            "v1.2.3-beta",
            "v1.2.+3",
            "v1.2. 3",
            "v01.2.3",
            "v1..3",
            "v1.2.3\n",
            "v1.2.\u{0663}",
            "v1.2.9999999",
            "v1.2.3/../../../other",
        ] {
            assert_eq!(Version::of_tag(tag), Err(NoVersion), "{tag:?}");
        }
    }

    #[test]
    fn the_page_of_a_version_is_that_of_its_release() {
        let version = Version::of_tag("v1.20.3").unwrap();

        assert_eq!(
            version.page(),
            "https://github.com/EduardoNiquin/NiquinCast/releases/tag/v1.20.3"
        );
        assert!(version.page().starts_with(env!("CARGO_PKG_REPOSITORY")));
    }

    #[test]
    fn a_version_in_a_file_is_checked_like_any_other() {
        let version = Version::of_tag("v1.2.3").unwrap();

        let written = serde_json::to_string(&version).unwrap();

        assert_eq!(written, r#""1.2.3""#);
        assert_eq!(serde_json::from_str::<Version>(&written).unwrap(), version);
        assert!(serde_json::from_str::<Version>(r#""1.2.3?x=y""#).is_err());
    }

    #[test]
    fn the_program_knows_its_own_version() {
        assert_eq!(Version::that_runs().to_string(), env!("CARGO_PKG_VERSION"));
    }
}
