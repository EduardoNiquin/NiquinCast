//! Which trouble of the user an error is.

use cast_core::trouble::Trouble;
use cast_proto::Refusal;
use cast_rendezvous::{FindError, ReachError, RelayError};
use cast_transport::TransportError;

use crate::{NeitherWay, NoConnection, PairError, SearchError, SessionError};

impl From<&SessionError> for Trouble {
    fn from(error: &SessionError) -> Self {
        match error {
            SessionError::Refused(why) => match why {
                Refusal::Busy => Self::Busy,
                Refusal::NoScreen | Refusal::ScreenLost => Self::HostHasNoScreen,
                Refusal::Replaced => Self::Replaced,
                Refusal::Unpaired => Self::Unpaired,
                Refusal::NotInviting => Self::NotInviting,
                Refusal::WrongCode => Self::WrongCode,
                Refusal::RightsChanged => Self::RightsChanged,
            },
            SessionError::IncompatibleVersion { ours, theirs } if theirs < ours => {
                Self::OtherIsOlder
            }
            SessionError::IncompatibleVersion { .. } => Self::ThisIsOlder,
            SessionError::NoCommonCodec { .. } => Self::NoCommonCodec,
            SessionError::Unproven => Self::Unproven,
            SessionError::Render(_) => Self::NoWindow,
            SessionError::NotReachedAgain(why) => why.into(),
            SessionError::Transport(TransportError::BrokenRules(_))
            | SessionError::Capture(_)
            | SessionError::Codec(_)
            | SessionError::Protocol(_)
            | SessionError::TooMuchBeforeHandshake(_)
            | SessionError::AnotherCodec { .. }
            | SessionError::Pairing(_)
            | SessionError::UnexpectedMessage(_)
            | SessionError::Thread(_) => Self::Other,
            SessionError::Transport(_)
            | SessionError::ClosedBeforeHandshake
            | SessionError::HandshakeTimedOut(_)
            | SessionError::ClosedWhilePairing
            | SessionError::PairingTimedOut(_) => Self::Lost,
        }
    }
}

impl From<&PairError> for Trouble {
    fn from(error: &PairError) -> Self {
        match error {
            PairError::Reach(_) => Self::Unreachable,
            PairError::Find(why) => of_the_search(why),
            // The server found somebody, who then did not go on.
            PairError::Meet(_) => Self::Lost,
            PairError::Pair(why) => why.into(),
            PairError::Keep(_) => Self::Files,
        }
    }
}

/// Which it is that a server did not find a host.
fn of_the_search(why: &FindError) -> Trouble {
    match why {
        FindError::Server(ReachError::AnotherServer { .. }) => Trouble::AnotherServer,
        FindError::Server(ReachError::Identity(_)) => Trouble::Files,
        FindError::Server(
            ReachError::NoAddress(_) | ReachError::NoAnswer(_) | ReachError::TurnedAway(_),
        )
        | FindError::HungUp(_) => Trouble::ServerUnreachable,
        FindError::NotThere => Trouble::NotFound,
        FindError::NoSuchName => Trouble::NoSuchName,
        FindError::Relay(RelayError::Closed | RelayError::NotBothThere) => Trouble::NoPath,
        FindError::Relay(RelayError::Setup(_)) | FindError::Setup(_) => Trouble::Other,
    }
}

impl From<&SearchError> for Trouble {
    fn from(error: &SearchError) -> Self {
        match error {
            SearchError::NotFound(why) => of_the_search(why),
            SearchError::NotReached(TransportError::Connect(_)) => Self::NoPath,
            SearchError::NotReached(TransportError::PathOff { by_the_host: false }) => {
                Self::PathOffHere
            }
            SearchError::NotReached(TransportError::PathOff { by_the_host: true }) => {
                Self::PathOffThere
            }
            SearchError::NotReached(TransportError::AnotherHost { .. }) => Self::AnotherComputer,
            SearchError::NotReached(_) => Self::Other,
        }
    }
}

impl From<&NoConnection> for Trouble {
    fn from(error: &NoConnection) -> Self {
        match error {
            NoConnection::AtItsAddress(TransportError::AnotherHost { .. }) => Self::AnotherComputer,
            NoConnection::AtItsAddress(_) => Self::Unreachable,
            NoConnection::NeitherWay(neither) => neither.into(),
        }
    }
}

impl From<&NeitherWay> for Trouble {
    /// That nobody answers at the address is no news to who is away from it.
    /// What came of the server is, unless it found nobody and somebody else
    /// is at the address.
    fn from(error: &NeitherWay) -> Self {
        match (&*error.at_its_address, &error.through_the_server) {
            (TransportError::AnotherHost { .. }, SearchError::NotFound(_)) => Self::AnotherComputer,
            (_, by_server) => by_server.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_meets_another_version_is_in_trouble_with_the_older_of_the_two_programs() {
        let met = |ours, theirs| Trouble::from(&SessionError::IncompatibleVersion { ours, theirs });

        assert_eq!(met(12, 10), Trouble::OtherIsOlder);
        assert_eq!(met(12, 13), Trouble::ThisIsOlder);
    }

    #[test]
    fn each_refusal_is_a_trouble_of_its_own() {
        let troubles: Vec<_> = [
            Refusal::Busy,
            Refusal::NoScreen,
            Refusal::Replaced,
            Refusal::Unpaired,
            Refusal::NotInviting,
            Refusal::WrongCode,
            Refusal::RightsChanged,
        ]
        .map(|why| Trouble::from(&PairError::Pair(SessionError::Refused(why))))
        .into();

        for (at, trouble) in troubles.iter().enumerate() {
            assert!(!troubles[..at].contains(trouble), "{trouble} twice");
            assert_ne!(*trouble, Trouble::Other);
        }
    }

    #[test]
    fn what_keeps_a_client_from_a_host_that_a_server_finds_is_told_apart() {
        let unreachable = |why| SearchError::NotFound(FindError::Server(why));
        let another = ReachError::AnotherServer {
            proved: [1; 32].into(),
            expected: [2; 32].into(),
        };
        let no_way = TransportError::Connect("no way opened".to_owned());
        for (error, trouble) in [
            (
                unreachable(ReachError::NoAnswer("silence".to_owned())),
                Trouble::ServerUnreachable,
            ),
            (
                FindError::HungUp("too soon".to_owned()).into(),
                Trouble::ServerUnreachable,
            ),
            (unreachable(another), Trouble::AnotherServer),
            (FindError::NotThere.into(), Trouble::NotFound),
            (FindError::NoSuchName.into(), Trouble::NoSuchName),
            (no_way.into(), Trouble::NoPath),
            (
                TransportError::PathOff { by_the_host: false }.into(),
                Trouble::PathOffHere,
            ),
            (
                TransportError::PathOff { by_the_host: true }.into(),
                Trouble::PathOffThere,
            ),
            (
                FindError::Relay(RelayError::NotBothThere).into(),
                Trouble::NoPath,
            ),
        ] {
            assert_eq!(Trouble::from(&error), trouble);
            let neither = NeitherWay {
                at_its_address: Box::new(TransportError::Connect("nobody there".to_owned())),
                through_the_server: error,
            };
            assert_eq!(Trouble::from(&neither), trouble);
        }
    }

    #[test]
    fn a_host_that_was_set_up_anew_is_told_apart_from_one_that_is_off() {
        let neither = |through_the_server| NeitherWay {
            at_its_address: Box::new(TransportError::AnotherHost {
                proved: [1; 32].into(),
                expected: [2; 32].into(),
            }),
            through_the_server,
        };
        let no_way = TransportError::Connect("no way opened".to_owned());

        let off = Trouble::from(&neither(FindError::NotThere.into()));
        assert_eq!(off, Trouble::AnotherComputer);
        // The one that was meant is somewhere else.
        let away = Trouble::from(&neither(no_way.into()));
        assert_eq!(away, Trouble::NoPath);
    }
}
