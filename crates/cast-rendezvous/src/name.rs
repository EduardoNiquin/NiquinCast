//! What a host is called while it pairs, so that a client on another network
//! can ask for it without its address or its fingerprint.

use std::fmt;
use std::str::FromStr;

use ring::rand::{SecureRandom, SystemRandom};

/// Digits of a name.
///
/// They are digits because those are the same on every keyboard and can be
/// read out in any language, and one more than a code has, so that neither is
/// taken for the other. How often somebody may try names is for the server to
/// limit (ADR 0085).
const DIGITS: usize = 9;

/// How many names there are.
const NAMES: u32 = 10_u32.pow(9);

/// Digits that are written together.
const GROUP: usize = 3;

/// A short name that the server gives a host for as long as that shows a code.
///
/// The server makes it up, so it says nothing of the code, and nothing of the
/// host to whoever sees it. It is written in groups of three digits, and read
/// with spaces and dashes anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShortName(u32);

impl ShortName {
    /// Makes up a name that nobody can foresee, unless the system has no
    /// random numbers.
    pub(crate) fn generate() -> Option<Self> {
        // The numbers above the last multiple of `NAMES` would make some
        // names likelier than others.
        const FAIR: u32 = u32::MAX - u32::MAX % NAMES;
        let random = SystemRandom::new();
        loop {
            let mut bytes = [0; 4];
            random.fill(&mut bytes).ok()?;
            let number = u32::from_le_bytes(bytes);
            if number < FAIR {
                return Some(Self(number % NAMES));
            }
        }
    }

    /// The name with this `number`, if it is one.
    pub(crate) fn from_number(number: u32) -> Option<Self> {
        (number < NAMES).then_some(Self(number))
    }

    /// Its number, as it travels.
    pub(crate) const fn number(self) -> u32 {
        self.0
    }
}

impl fmt::Display for ShortName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digits = format!("{:0DIGITS$}", self.0);
        let (first, rest) = digits.split_at(GROUP);
        let (second, third) = rest.split_at(GROUP);
        write!(f, "{first}-{second}-{third}")
    }
}

impl FromStr for ShortName {
    type Err = InvalidShortName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let is_filler = |c: char| c == '-' || c.is_whitespace();
        let digits: String = text.chars().filter(|&c| !is_filler(c)).collect();
        if digits.len() != DIGITS || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
            return Err(InvalidShortName);
        }
        digits.parse().map(Self).map_err(|_| InvalidShortName)
    }
}

/// The text is not the short name of a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the name of a host that pairs is 9 digits, as the host shows them")]
pub struct InvalidShortName;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_written_in_three_groups_and_read_however_it_was_typed() {
        let name: ShortName = "012345678".parse().unwrap();

        assert_eq!(name.to_string(), "012-345-678");
        for typed in ["012-345-678", " 012 345 678 ", "01 23-45 678"] {
            assert_eq!(typed.parse(), Ok(name), "{typed:?}");
        }
    }

    #[test]
    fn an_address_or_a_code_is_no_name() {
        for text in [
            "",
            "12345678",
            "1234567890",
            "1234-5678",
            "192.0.2.123",
            "192.0.2.10:47800",
            "desk",
            "123-456-78a",
            "１２３４５６７８９",
        ] {
            assert_eq!(text.parse::<ShortName>(), Err(InvalidShortName), "{text:?}");
        }
    }

    #[test]
    fn names_that_are_made_up_can_be_read_back_and_differ() {
        let names: Vec<_> = (0..20).map(|_| ShortName::generate().unwrap()).collect();

        for name in &names {
            assert_eq!(name.to_string().parse(), Ok(*name));
            assert_eq!(ShortName::from_number(name.number()), Some(*name));
        }
        // Twenty that are all alike do not happen by chance.
        assert!(names.iter().any(|name| *name != names[0]));
        assert_eq!(ShortName::from_number(NAMES), None);
    }
}
