//! Which trouble of the user stopped this program, for the exit code.

use std::io;

use cast_core::paths::NoHomeDirectory;
use cast_core::trouble::Trouble;
use cast_identity::{IdentityError, StoreError};
use cast_render::RenderError;
use cast_session::{NeitherWay, PairError, SessionError};
use cast_transport::TransportError;

use crate::hosts::NotPaired;

/// That of `error`: what the first of its causes says that names one.
pub(crate) fn of(error: &anyhow::Error) -> Trouble {
    let mut causes = error.chain();
    let named = causes.find_map(|cause| {
        if let Some(error) = cause.downcast_ref::<SessionError>() {
            Some(error.into())
        } else if let Some(error) = cause.downcast_ref::<PairError>() {
            Some(error.into())
        } else if let Some(error) = cause.downcast_ref::<NeitherWay>() {
            Some(error.into())
        } else if cause.is::<NotPaired>() {
            Some(Trouble::Unpaired)
        } else if cause.is::<RenderError>() {
            Some(Trouble::NoWindow)
        } else if cause.is::<StoreError>()
            || cause.is::<IdentityError>()
            || cause.is::<NoHomeDirectory>()
        {
            Some(Trouble::Files)
        } else if let Some(TransportError::AnotherHost { .. }) = cause.downcast_ref() {
            Some(Trouble::AnotherComputer)
        } else if cause.is::<TransportError>() {
            // One that breaks later is an error of the session.
            Some(Trouble::Unreachable)
        } else if cause.is::<io::Error>() {
            // The one thing here that asks the system itself.
            Some(Trouble::BadAddress)
        } else {
            None
        }
    });
    named.unwrap_or(Trouble::Other)
}

#[cfg(test)]
mod tests {
    use anyhow::Context;
    use cast_proto::Refusal;
    use cast_rendezvous::FindError;

    use super::*;

    #[test]
    fn what_stops_a_client_is_told_by_the_first_cause_that_has_a_name() {
        let lost = || TransportError::Lost("gone".to_owned());
        for (error, trouble) in [
            (anyhow::Error::new(lost()), Trouble::Unreachable),
            (
                TransportError::AnotherHost {
                    proved: [1; 32].into(),
                    expected: [2; 32].into(),
                }
                .into(),
                Trouble::AnotherComputer,
            ),
            (SessionError::Transport(lost()).into(), Trouble::Lost),
            (SessionError::Refused(Refusal::Busy).into(), Trouble::Busy),
            (
                NeitherWay {
                    at_its_address: Box::new(lost()),
                    through_the_server: FindError::NotThere.into(),
                }
                .into(),
                Trouble::NotFound,
            ),
            (NotPaired("desk".to_owned()).into(), Trouble::Unpaired),
            (io::Error::other("no such name").into(), Trouble::BadAddress),
            (anyhow::anyhow!("anything"), Trouble::Other),
        ] {
            let error = Err::<(), _>(error).context("what was being done");
            assert_eq!(of(&error.unwrap_err()), trouble);
        }
    }
}
