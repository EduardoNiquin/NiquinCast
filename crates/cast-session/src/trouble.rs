//! Which trouble of the user an error is.

use cast_core::trouble::Trouble;
use cast_proto::Refusal;

use crate::{PairError, SearchError, SessionError};

impl From<&SessionError> for Trouble {
    fn from(error: &SessionError) -> Self {
        match error {
            SessionError::Refused(why) => match why {
                Refusal::Busy => Self::Busy,
                Refusal::NoScreen => Self::HostHasNoScreen,
                Refusal::Replaced => Self::Replaced,
                Refusal::Unpaired => Self::Unpaired,
                Refusal::NotInviting => Self::NotInviting,
                Refusal::WrongCode => Self::WrongCode,
            },
            SessionError::IncompatibleVersion { ours, theirs } if theirs < ours => {
                Self::OtherIsOlder
            }
            SessionError::IncompatibleVersion { .. } => Self::ThisIsOlder,
            SessionError::NoCommonCodec { .. } => Self::NoCommonCodec,
            SessionError::Unproven => Self::Unproven,
            SessionError::Render(_) => Self::NoWindow,
            SessionError::Transport(_)
            | SessionError::ClosedBeforeHandshake
            | SessionError::HandshakeTimedOut(_)
            | SessionError::ClosedWhilePairing
            | SessionError::PairingTimedOut(_) => Self::Lost,
            SessionError::Capture(_)
            | SessionError::Codec(_)
            | SessionError::Protocol(_)
            | SessionError::TooMuchBeforeHandshake(_)
            | SessionError::AnotherCodec { .. }
            | SessionError::Pairing(_)
            | SessionError::UnexpectedMessage(_)
            | SessionError::Thread(_) => Self::Other,
        }
    }
}

impl From<&PairError> for Trouble {
    fn from(error: &PairError) -> Self {
        match error {
            PairError::Reach(_) => Self::Unreachable,
            PairError::Pair(why) => why.into(),
            PairError::Keep(_) => Self::Files,
        }
    }
}

impl From<&SearchError> for Trouble {
    fn from(error: &SearchError) -> Self {
        match error {
            // The server is not there, the host is not, or no way leads there:
            // the log says which.
            SearchError::NotFound(_) | SearchError::NotReached(_) => Self::Unreachable,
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
        ]
        .map(|why| Trouble::from(&PairError::Pair(SessionError::Refused(why))))
        .into();

        for (at, trouble) in troubles.iter().enumerate() {
            assert!(!troubles[..at].contains(trouble), "{trouble} twice");
            assert_ne!(*trouble, Trouble::Other);
        }
    }
}
