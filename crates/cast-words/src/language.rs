//! Which language the user of this machine speaks.

use crate::{Words, english, spanish};

/// A language that the programs speak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// Also for who speaks none of these.
    English,
    /// Spanish.
    Spanish,
}

impl Language {
    /// Every one there is.
    pub const ALL: [Self; 2] = [Self::English, Self::Spanish];

    /// The first of the languages of the system that the programs speak, or
    /// else English.
    #[must_use]
    pub fn of_the_system() -> Self {
        Self::first_of(sys_locale::get_locales())
    }

    /// What is said in it.
    #[must_use]
    pub const fn words(self) -> &'static Words {
        match self {
            Self::English => &english::WORDS,
            Self::Spanish => &spanish::WORDS,
        }
    }

    /// The first that is spoken of `locales`, as in "es-ES".
    fn first_of(locales: impl IntoIterator<Item = String>) -> Self {
        let mut spoken = locales.into_iter().filter_map(|locale| {
            let language = locale.split(['-', '_', '.']).next()?;
            match language.to_ascii_lowercase().as_str() {
                "en" => Some(Self::English),
                "es" => Some(Self::Spanish),
                _ => None,
            }
        });
        spoken.next().unwrap_or(Self::English)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_is_the_first_of_the_system_that_is_spoken() {
        for (locales, language) in [
            (&["es-ES"][..], Language::Spanish),
            (&["es_AR.UTF-8", "en-US"], Language::Spanish),
            (&["fr-FR", "es"], Language::Spanish),
            (&["en-GB", "es-ES"], Language::English),
            (&["de-DE"], Language::English),
            (&["C"], Language::English),
            (&[], Language::English),
        ] {
            let locales = locales.iter().map(|&locale| locale.to_owned());
            assert_eq!(Language::first_of(locales), language);
        }
    }
}
