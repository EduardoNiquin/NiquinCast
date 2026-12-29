//! Which trouble of the user stopped this program, for the exit code.

use cast_capture::CaptureError;
use cast_core::paths::NoHomeDirectory;
use cast_core::trouble::Trouble;
use cast_identity::{IdentityError, StoreError};
use cast_input::InputError;
use cast_transport::TransportError;

/// That of `error`: what the first of its causes says that names one.
pub(crate) fn of(error: &anyhow::Error) -> Trouble {
    let mut causes = error.chain();
    let named = causes.find_map(|cause| {
        if cause.is::<CaptureError>() {
            Some(Trouble::NoScreen)
        } else if cause.is::<InputError>() {
            Some(Trouble::NoControl)
        } else if cause.is::<TransportError>() {
            // Those of a client are the matter of its own stream.
            Some(Trouble::CannotListen)
        } else if cause.is::<StoreError>()
            || cause.is::<IdentityError>()
            || cause.is::<NoHomeDirectory>()
        {
            Some(Trouble::Files)
        } else {
            None
        }
    });
    named.unwrap_or(Trouble::Other)
}

#[cfg(test)]
mod tests {
    use anyhow::Context;

    use super::*;

    #[test]
    fn what_stops_a_host_is_told_by_the_first_cause_that_has_a_name() {
        let taken = TransportError::Connect("the port is taken".to_owned());
        for (error, trouble) in [
            (anyhow::Error::new(taken), Trouble::CannotListen),
            (NoHomeDirectory.into(), Trouble::Files),
            (anyhow::anyhow!("anything"), Trouble::Other),
        ] {
            let error = Err::<(), _>(error).context("what was being done");
            assert_eq!(of(&error.unwrap_err()), trouble);
        }
    }
}
