//! The code that a user carries from a host to a client to pair the two.

use std::fmt;
use std::str::FromStr;

use ring::rand::{SecureRandom, SystemRandom};

/// Digits of a code.
///
/// Nobody can try codes without the host, which lets three be tried
/// (ADR 0064): one in 33 million gets in so. Digits are the same on every
/// keyboard and can be read out in any language.
const DIGITS: usize = 8;

/// How many codes there are.
const CODES: u32 = 10_u32.pow(8);

/// Where a code is written in two halves.
const HALF: usize = DIGITS / 2;

/// A short secret that a host shows and a client is given.
///
/// It is written as two groups of four digits. What is read may have spaces
/// and dashes anywhere.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(String);

impl Code {
    /// Makes up a code that nobody can foresee.
    pub(crate) fn generate() -> Result<Self, NoRandomness> {
        // The numbers above the last multiple of `CODES` would make some
        // codes likelier than others.
        const FAIR: u32 = u32::MAX - u32::MAX % CODES;
        let random = SystemRandom::new();
        loop {
            let mut bytes = [0; 4];
            random.fill(&mut bytes).map_err(|_| NoRandomness)?;
            let number = u32::from_le_bytes(bytes);
            if number < FAIR {
                return Ok(Self(format!("{:0DIGITS$}", number % CODES)));
            }
        }
    }

    /// What the two sides of the exchange are to have in common.
    pub(crate) fn secret(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (first, second) = self.0.split_at(HALF);
        write!(f, "{first}-{second}")
    }
}

impl fmt::Debug for Code {
    /// Says nothing of the code: it must never reach a log by accident.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Code").finish_non_exhaustive()
    }
}

impl FromStr for Code {
    type Err = InvalidCode;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let is_filler = |c: char| c == '-' || c.is_whitespace();
        let digits: String = text.chars().filter(|&c| !is_filler(c)).collect();
        if digits.len() == DIGITS && digits.bytes().all(|digit| digit.is_ascii_digit()) {
            Ok(Self(digits))
        } else {
            Err(InvalidCode)
        }
    }
}

/// The text is not a code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a code is 8 digits, as the host shows them")]
pub struct InvalidCode;

/// The system gave no random numbers to make a code of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the system has no random numbers to make a code of")]
pub struct NoRandomness;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_written_in_two_halves_and_read_however_it_was_typed() {
        let code: Code = "04821730".parse().unwrap();

        assert_eq!(code.to_string(), "0482-1730");
        for typed in ["0482-1730", " 0482 1730 ", "04 82-17 30"] {
            assert_eq!(typed.parse(), Ok(code.clone()), "{typed:?}");
        }
    }

    #[test]
    fn text_that_is_no_code_is_rejected() {
        for text in ["", "1234567", "123456789", "1234-567a", "１２３４５６７８"] {
            assert_eq!(text.parse::<Code>(), Err(InvalidCode), "{text:?}");
        }
    }

    #[test]
    fn codes_that_are_made_up_can_be_read_back_and_differ() {
        let codes: Vec<_> = (0..20).map(|_| Code::generate().unwrap()).collect();

        for code in &codes {
            assert_eq!(code.to_string().parse().as_ref(), Ok(code));
        }
        // Twenty that are all alike do not happen by chance.
        assert!(codes.iter().any(|code| *code != codes[0]));
    }

    #[test]
    fn debug_output_never_contains_the_code() {
        let code: Code = "48217730".parse().unwrap();

        let text = format!("{code:?}");

        assert!(!text.contains("4821") && !text.contains("7730"), "{text}");
    }
}
