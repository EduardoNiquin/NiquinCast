//! Which trouble of the user stopped this program, for the exit code.

use std::error::Error;
use std::io::{self, ErrorKind};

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
        } else if let Some(error) = cause.downcast_ref::<TransportError>() {
            // Those of a client are the matter of its own stream.
            Some(why_it_cannot_listen(error))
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

/// What keeps a host from listening. Windows keeps ranges of ports for itself
/// and says of those that they are not allowed.
fn why_it_cannot_listen(error: &TransportError) -> Trouble {
    let refused = error.source().and_then(<dyn Error>::downcast_ref);
    match refused.map(io::Error::kind) {
        Some(ErrorKind::AddrInUse | ErrorKind::PermissionDenied) => Trouble::PortTaken,
        _ => Trouble::CannotListen,
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context;
    use cast_identity::Identity;
    use cast_session::HostPipeline;
    use cast_transport::backend::quic::QuicListener;

    use super::*;

    #[test]
    fn a_host_whose_port_another_program_has_says_so() {
        let another = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let identity = Identity::generate().unwrap();

        let refused = QuicListener::bind(
            another.local_addr().unwrap(),
            &identity,
            HostPipeline::RECEIVE_LIMITS,
        );

        assert_eq!(of(&refused.unwrap_err().into()), Trouble::PortTaken);
    }

    #[test]
    fn what_stops_a_host_is_told_by_the_first_cause_that_has_a_name() {
        let refused = |kind: ErrorKind| {
            let refused = TransportError::Setup(Box::new(io::Error::from(kind)));
            anyhow::Error::new(refused)
        };
        for (error, trouble) in [
            (refused(ErrorKind::AddrInUse), Trouble::PortTaken),
            (refused(ErrorKind::PermissionDenied), Trouble::PortTaken),
            (refused(ErrorKind::AddrNotAvailable), Trouble::CannotListen),
            (NoHomeDirectory.into(), Trouble::Files),
            (anyhow::anyhow!("anything"), Trouble::Other),
        ] {
            let error = Err::<(), _>(error).context("what was being done");
            assert_eq!(of(&error.unwrap_err()), trouble);
        }
    }
}
