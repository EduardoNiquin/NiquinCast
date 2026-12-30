//! Which trouble of the user stopped this program, for the exit code.

use std::error::Error;
use std::io::{self, ErrorKind};
use std::net::SocketAddr;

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
        if let Some(error) = cause.downcast_ref::<CaptureError>() {
            Some(match error {
                CaptureError::Refused => Trouble::ScreenRefused,
                _ => Trouble::NoScreen,
            })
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

/// What is said when nobody can come in at `address`, because of `error`: with
/// what the user can do about it, where that is known.
pub(crate) fn not_listening(address: SocketAddr, error: TransportError) -> anyhow::Error {
    let remedy = match why_it_cannot_listen(&error) {
        Trouble::PortTaken => {
            ": another program has that port, perhaps another host; `--listen` takes another one"
        }
        Trouble::PortKept => {
            ": the system does not give out that port, whether a program has it or not; `--listen` \
             takes another one. Windows keeps ranges of them, for Hyper-V, WSL and others: \
             `netsh interface ipv4 show excludedportrange protocol=udp` lists those"
        }
        _ => "",
    };
    anyhow::Error::new(error).context(format!("could not listen on {address}{remedy}"))
}

/// What keeps a host from listening. Windows keeps ranges of ports for itself
/// and says of those that they are not allowed.
fn why_it_cannot_listen(error: &TransportError) -> Trouble {
    let refused = error.source().and_then(<dyn Error>::downcast_ref);
    match refused.map(io::Error::kind) {
        Some(ErrorKind::AddrInUse) => Trouble::PortTaken,
        Some(ErrorKind::PermissionDenied) => Trouble::PortKept,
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
    fn a_user_who_shares_no_screen_is_told_from_a_screen_that_cannot_be_shared() {
        let because_of = |error: CaptureError| of(&anyhow::Error::new(error).context("no stream"));

        assert_eq!(because_of(CaptureError::Refused), Trouble::ScreenRefused);
        let broken = CaptureError::Backend("no PipeWire".into());
        assert_eq!(because_of(broken), Trouble::NoScreen);
    }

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
    fn who_cannot_listen_is_told_which_ports_are_kept_and_how_to_take_another() {
        let address = "192.0.2.1:47800".parse().unwrap();
        for (kind, remedies) in [
            (ErrorKind::AddrInUse, &["another program", "--listen"][..]),
            (ErrorKind::PermissionDenied, &["netsh", "--listen"]),
            (ErrorKind::AddrNotAvailable, &[]),
        ] {
            let error = TransportError::Setup(Box::new(io::Error::from(kind)));

            let said = not_listening(address, error);

            assert!(
                said.to_string()
                    .contains("could not listen on 192.0.2.1:47800")
            );
            for remedy in remedies {
                assert!(said.to_string().contains(remedy), "{said}");
            }
            // And why, which names the trouble.
            assert_ne!(of(&said), Trouble::Other);
        }
    }

    #[test]
    fn what_stops_a_host_is_told_by_the_first_cause_that_has_a_name() {
        let refused = |kind: ErrorKind| {
            let refused = TransportError::Setup(Box::new(io::Error::from(kind)));
            anyhow::Error::new(refused)
        };
        for (error, trouble) in [
            (refused(ErrorKind::AddrInUse), Trouble::PortTaken),
            (refused(ErrorKind::PermissionDenied), Trouble::PortKept),
            (refused(ErrorKind::AddrNotAvailable), Trouble::CannotListen),
            (NoHomeDirectory.into(), Trouble::Files),
            (anyhow::anyhow!("anything"), Trouble::Other),
        ] {
            let error = Err::<(), _>(error).context("what was being done");
            assert_eq!(of(&error.unwrap_err()), trouble);
        }
    }
}
