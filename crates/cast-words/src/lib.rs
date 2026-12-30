//! What the programs say to their user, in the language of the user.
//!
//! Logs, errors and command lines are in English, for whoever looks into
//! them. What is said to somebody who only wants to see another computer is
//! here, as far as more than one program says it: which [`Language`] theirs
//! is, a sentence for each [`Trouble`], and what the window of a stream says.
//! The window of `niquincast` has the rest of its words itself.
//!
//! Each language has all of it, which the compiler sees to.

mod english;
mod language;
mod spanish;

use cast_core::trouble::Trouble;
use cast_identity::Rights;

pub use self::language::Language;

/// All that is said in one language.
#[derive(Debug, Clone, Copy)]
pub struct Words {
    /// What went wrong, and what the user can do.
    pub trouble: fn(Trouble) -> &'static str,
    /// The window of a stream.
    pub stream: Stream,
    /// This computer, which others may come in to.
    pub host: Host,
}

/// What is said of a computer that others may come in to, to its own user.
#[derive(Debug, Clone, Copy)]
pub struct Host {
    /// Others may come in, and nobody has.
    pub nobody: &'static str,
    /// Who is connected, by their name, and what they may do.
    pub connected: fn(&str, Rights) -> String,
    /// Why it is kept from going to sleep, for a system that says what does
    /// that.
    pub awake: &'static str,
    /// To open the window of `niquincast`.
    pub open: &'static str,
    /// To let nobody in any more.
    pub stop: &'static str,
}

/// What the window of a stream says. It has letters for the languages of
/// western Europe alone.
#[derive(Debug, Clone, Copy)]
pub struct Stream {
    /// The host takes long to show its screen.
    pub waiting: &'static str,
    /// The connection was lost, and is being made again.
    pub again: &'static str,
    /// Which keys close the window.
    pub way_out: &'static str,
    /// What the parts of the time are called that a picture takes.
    pub stages: Stages,
    /// What the time that sound takes is called.
    pub sound: &'static str,
    /// The stream goes through the server of the user.
    pub relayed: &'static str,
    /// It goes by a direct path.
    pub direct_path: &'static str,
    /// It goes a long way, and the other computer looks for no shorter one.
    pub no_path: &'static str,
}

/// The parts of the time that a picture takes to get here, in their order.
#[derive(Debug, Clone, Copy)]
pub struct Stages {
    /// Until its host sent it.
    pub host: &'static str,
    /// On the way, at its fastest.
    pub path: &'static str,
    /// On the way, beyond that.
    pub queue: &'static str,
    /// Until it was decoded.
    pub decode: &'static str,
    /// Until the window had it.
    pub show: &'static str,
    /// Until the display refreshed next.
    pub screen: &'static str,
    /// Refreshes after that one before the desktop showed it.
    pub desktop: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_trouble_is_said_in_a_sentence_of_its_own() {
        for language in Language::ALL {
            let mut said = Vec::new();
            for &trouble in Trouble::ALL {
                let sentence = (language.words().trouble)(trouble);
                assert!(sentence.ends_with('.'), "{sentence}");
                assert!(!said.contains(&sentence), "said twice: {sentence}");
                said.push(sentence);
            }
        }
    }

    #[test]
    fn the_window_of_a_stream_has_a_letter_for_all_that_it_says() {
        for language in Language::ALL {
            let Words {
                trouble, stream, ..
            } = language.words();
            let stages = &stream.stages;
            let own = [
                stream.waiting,
                stream.again,
                stream.way_out,
                stream.sound,
                stream.relayed,
                stream.direct_path,
                stream.no_path,
                stages.host,
                stages.path,
                stages.queue,
                stages.decode,
                stages.show,
                stages.screen,
                stages.desktop,
            ];
            let said = Trouble::ALL.iter().map(|&each| trouble(each)).chain(own);
            for letter in said.flat_map(str::chars) {
                // Those of ASCII and Latin-1 that can be seen.
                let is_drawn = matches!(letter, ' '..='~' | '\u{a1}'..='\u{ff}');
                assert!(is_drawn, "no letter for {letter:?}");
            }
        }
    }
}
