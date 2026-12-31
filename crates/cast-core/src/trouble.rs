//! What went wrong, for a program that says it to its user in words of its
//! own.
//!
//! The programs log what stops them, in English and with every cause. One
//! that was started by another also ends with an exit code that says which
//! [`Trouble`] it was, so that the other can tell its user, in their
//! language, what they can do about it (ADR 0069).

use std::fmt;
use std::process::ExitCode;

use serde::{Deserialize, Serialize};

/// The exit code of the first trouble. Those below are taken: by a failure
/// that has no name, by the command line, and by the system.
const FIRST_CODE: u8 = 40;

/// The exit code of a program that failed and says no more.
const UNNAMED: i32 = 1;

/// That of a program whose command line was not understood.
const MISUNDERSTOOD: i32 = 2;

/// That of a program ended by an interrupt, which somebody wanted.
pub(crate) const INTERRUPTED: i32 = 130;

/// Declares the troubles once, so that none is missing from the list that
/// gives each its exit code.
macro_rules! troubles {
    ($($(#[$doc:meta])* $name:ident,)+) => {
        /// Something that keeps a program from doing what its user wants, told
        /// apart by what they can do about it.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Trouble {
            $($(#[$doc])* $name,)+
        }

        impl Trouble {
            /// Every one there is, in the order of their exit codes.
            pub const ALL: &'static [Self] = &[$(Self::$name),+];
        }
    };
}

troubles! {
    /// Nobody answers at the address.
    Unreachable,
    /// Who answers at the address is not the host that is known there.
    AnotherComputer,
    /// The address is none, or no machine has that name.
    BadAddress,
    /// The server that finds hosts cannot be reached.
    ServerUnreachable,
    /// Who answers in the place of that server is not the one that the user
    /// named.
    AnotherServer,
    /// The server does not find the host, which is not there or does not
    /// know this machine: it does not say which.
    NotFound,
    /// The host was found, and no way between the two machines opens.
    NoPath,
    /// The host does not know this machine, or this machine not the host.
    Unpaired,
    /// The host streams to another client.
    Busy,
    /// The host has no screen to show.
    HostHasNoScreen,
    /// Another connection of this machine took over.
    Replaced,
    /// The host shows no code to pair with.
    NotInviting,
    /// The host shows another code.
    WrongCode,
    /// Who answered as the host does not have the code.
    Unproven,
    /// The program on the other machine is the older one.
    OtherIsOlder,
    /// The program on this machine is the older one.
    ThisIsOlder,
    /// The two share no codec.
    NoCommonCodec,
    /// The connection was lost.
    Lost,
    /// No window could be opened, or it failed.
    NoWindow,
    /// The screen of this machine cannot be captured.
    NoScreen,
    /// This machine cannot be controlled, or its user said no.
    NoControl,
    /// The port to listen on is taken by another program.
    PortTaken,
    /// The address to listen on is none of this machine.
    CannotListen,
    /// What this machine keeps in files cannot be read or written.
    Files,
    /// A program that is to do it is not beside this one.
    NotInstalled,
    /// The program ended without a word: it crashed, or was ended.
    Crashed,
    /// Anything else. The log says what.
    Other,
    /// The system does not give out the port to listen on, though perhaps no
    /// program has it. After the others, whose codes stay as they were.
    PortKept,
    /// The server that found the host passes no stream on, and this machine
    /// was told to look for no direct path, which is the only other way.
    PathOffHere,
    /// The same, and it is the host that was told so.
    PathOffThere,
    /// What this machine may do at the host was changed while it was
    /// connected.
    RightsChanged,
    /// The desktop asked the user of this machine for its screen, and they said
    /// no.
    ScreenRefused,
    /// No host has the short name that was typed: it was mistyped, or the host
    /// shows no code any more, or another server knows it.
    NoSuchName,
}

impl Trouble {
    /// What a program ends with that this stops.
    pub fn exit_code(self) -> ExitCode {
        ExitCode::from(self.code())
    }

    /// What stopped a program that ended with `code`, or with none if the
    /// system ended it. Nothing did if it ended well or somebody wanted it
    /// to end.
    #[must_use]
    pub fn of_exit(code: Option<i32>) -> Option<Self> {
        match code {
            Some(0 | INTERRUPTED) => None,
            Some(UNNAMED | MISUNDERSTOOD) => Some(Self::Other),
            code => {
                let named = Self::ALL.iter().copied();
                let mut named = named.filter(|trouble| code == Some(trouble.code().into()));
                Some(named.next().unwrap_or(Self::Crashed))
            }
        }
    }

    fn code(self) -> u8 {
        FIRST_CODE + self as u8
    }
}

impl fmt::Display for Trouble {
    /// Its name, for the log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_trouble_is_told_from_the_others_by_the_exit_code() {
        for &trouble in Trouble::ALL {
            let code = i32::from(trouble.code());

            assert_eq!(Trouble::of_exit(Some(code)), Some(trouble));
            assert!(code < 126, "{trouble} has a code that shells use");
        }
    }

    #[test]
    fn a_program_that_ended_well_or_was_told_to_end_had_no_trouble() {
        assert_eq!(Trouble::of_exit(Some(0)), None);
        assert_eq!(Trouble::of_exit(Some(INTERRUPTED)), None);
    }

    #[test]
    fn a_program_that_did_not_say_why_failed_or_crashed() {
        assert_eq!(Trouble::of_exit(Some(UNNAMED)), Some(Trouble::Other));
        assert_eq!(Trouble::of_exit(Some(2)), Some(Trouble::Other));
        // Ended by a signal, by a panic and by an access violation on Windows.
        for code in [None, Some(101), Some(0xC000_0005_u32.cast_signed())] {
            assert_eq!(Trouble::of_exit(code), Some(Trouble::Crashed), "{code:?}");
        }
    }
}
