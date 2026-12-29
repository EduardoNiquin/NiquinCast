//! What the interface says, in the language of its user.
//!
//! Each language has all of it, which the compiler sees to.

mod english;
mod spanish;

use cast_core::trouble::Trouble;
use cast_identity::Rights;

/// A language that the interface speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Language {
    English,
    Spanish,
}

impl Language {
    /// The first of the languages of the system that the interface speaks,
    /// or else English.
    pub(crate) fn of_the_system() -> Self {
        Self::first_of(sys_locale::get_locales())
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

    pub(crate) fn words(self) -> &'static Words {
        match self {
            Self::English => &english::WORDS,
            Self::Spanish => &spanish::WORDS,
        }
    }
}

/// All that the interface says.
pub(crate) struct Words {
    // The pages.
    pub(crate) computers: &'static str,
    pub(crate) this_computer: &'static str,
    pub(crate) settings: &'static str,

    // What more than one of them says.
    pub(crate) cancel: &'static str,
    pub(crate) forget: &'static str,
    pub(crate) yes_forget: &'static str,
    pub(crate) no_keep: &'static str,
    pub(crate) name_if_any: &'static str,
    /// What went wrong, and what the user can do.
    pub(crate) trouble: fn(Trouble) -> &'static str,

    // The computers.
    pub(crate) no_computers: &'static str,
    pub(crate) how_to_add: &'static str,
    pub(crate) add_a_computer: &'static str,
    pub(crate) connect: &'static str,
    pub(crate) full_screen: &'static str,
    pub(crate) change: &'static str,
    /// What a button does to the computer of this name, for who cannot see
    /// beside which it is.
    pub(crate) of_computer: fn(&str, &str) -> String,
    pub(crate) is_open: &'static str,
    pub(crate) address: &'static str,
    pub(crate) address_note: &'static str,
    pub(crate) code: &'static str,
    pub(crate) add: &'static str,
    pub(crate) pairing: &'static str,
    pub(crate) wrong_address: &'static str,
    pub(crate) wrong_code: &'static str,
    pub(crate) save: &'static str,
    pub(crate) forget_computer: fn(&str) -> String,
    pub(crate) forget_computer_note: &'static str,

    // This computer.
    pub(crate) off: &'static str,
    pub(crate) off_note: &'static str,
    pub(crate) allow: &'static str,
    pub(crate) starting: &'static str,
    pub(crate) starting_note: &'static str,
    pub(crate) on: &'static str,
    pub(crate) on_note: &'static str,
    pub(crate) stop: &'static str,
    pub(crate) stopping: &'static str,
    pub(crate) own_address: &'static str,
    pub(crate) copy: &'static str,
    pub(crate) only_here: &'static str,
    pub(crate) findable: &'static str,
    pub(crate) not_findable: &'static str,
    pub(crate) nobody_connected: &'static str,
    /// Who is connected, and what they may do.
    pub(crate) connected: fn(&str, Rights) -> String,
    pub(crate) let_in: &'static str,
    pub(crate) let_in_to: &'static str,
    /// What somebody may do.
    pub(crate) may: fn(Rights) -> &'static str,
    pub(crate) control_note: &'static str,
    pub(crate) show_code: &'static str,
    pub(crate) asking_for_code: &'static str,
    pub(crate) type_this_code: &'static str,
    /// How many minutes and seconds a code is good for.
    pub(crate) time_left: fn(u64, u64) -> String,
    pub(crate) take_code_back: &'static str,
    pub(crate) paired: fn(&str) -> String,
    pub(crate) code_unused: &'static str,
    pub(crate) who_may_come_in: &'static str,
    pub(crate) nobody_may: &'static str,
    pub(crate) forget_client: fn(&str) -> String,
    pub(crate) forget_client_note: &'static str,

    // The settings.
    pub(crate) picture_and_sound: &'static str,
    pub(crate) sound: &'static str,
    pub(crate) vsync: &'static str,
    pub(crate) vsync_note: &'static str,
    pub(crate) connection: &'static str,
    pub(crate) server: &'static str,
    pub(crate) server_note: &'static str,
    pub(crate) wrong_server: &'static str,
    pub(crate) direct: &'static str,
    pub(crate) direct_note: &'static str,
    pub(crate) listen: &'static str,
    pub(crate) listen_note: &'static str,
    pub(crate) wrong_listen: &'static str,
    pub(crate) megabits: &'static str,
    pub(crate) megabits_note: &'static str,
    pub(crate) wrong_megabits: &'static str,
    pub(crate) from_the_next_time: &'static str,
    pub(crate) what_it_can_do: &'static str,
    pub(crate) what_it_can_do_note: &'static str,
    pub(crate) try_it: &'static str,
    pub(crate) try_it_again: &'static str,
    pub(crate) trying: &'static str,
    pub(crate) as_client: &'static str,
    pub(crate) as_host: &'static str,
    pub(crate) it_can: &'static str,
    pub(crate) it_cannot: &'static str,
    /// What the programs call something that they do, in this language. They
    /// may do things that this does not know.
    pub(crate) ability: fn(&str) -> Option<&'static str>,
    pub(crate) log_is_in: fn(&str) -> String,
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

    #[test]
    fn every_trouble_is_said_in_a_sentence_of_its_own() {
        for words in [Language::English.words(), Language::Spanish.words()] {
            let mut said = Vec::new();
            for &trouble in Trouble::ALL {
                let sentence = (words.trouble)(trouble);
                assert!(sentence.ends_with('.'), "{sentence}");
                assert!(!said.contains(&sentence), "said twice: {sentence}");
                said.push(sentence);
            }
        }
    }

    #[test]
    fn what_the_programs_do_has_a_name_in_every_language() {
        // As the layers call it.
        let abilities = [
            "show the stream in a window",
            "decode HEVC",
            "decode H.264",
            "play sound",
            "capture the screen",
            "encode HEVC",
            "encode H.264",
            "capture what is played",
            "use the pointer and the keyboard",
            "plug in gamepads",
        ];
        for words in [Language::English.words(), Language::Spanish.words()] {
            for ability in abilities {
                assert!((words.ability)(ability).is_some(), "{ability}");
            }
        }
    }
}
