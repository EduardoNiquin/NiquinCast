//! Calls of Windows that fail, and what that says of the display.

use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
};
use windows::core::{Error, HRESULT};

use super::follow::Failure;

/// What Windows answers once the graphics card is gone. A device does not
/// come back from it.
const GONE: [HRESULT; 4] = [
    DXGI_ERROR_DEVICE_HUNG,
    DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
];

/// A call that failed, by its name in the documentation of Windows.
#[derive(Debug, thiserror::Error)]
#[error("{call} failed with {}", .source.code())]
pub(super) struct CallFailed {
    call: &'static str,
    source: Error,
}

/// Says that it was `call` that failed.
pub(super) fn failed(call: &'static str) -> impl FnOnce(Error) -> CallFailed {
    move |source| CallFailed { call, source }
}

impl From<CallFailed> for Failure {
    /// Whatever else a call fails with, the display may come back from:
    /// Windows answers in many ways while a display changes, and the
    /// answers it documents are not all it gives.
    fn from(failure: CallFailed) -> Self {
        if GONE.contains(&failure.source.code()) {
            Self::CardLost(Box::new(failure))
        } else {
            Self::Away(Box::new(failure))
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::E_ACCESSDENIED;
    use windows::Win32::Graphics::Dxgi::{
        DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_UNSUPPORTED,
    };

    use super::*;

    #[test]
    fn a_display_comes_back_from_all_but_the_loss_of_its_card() {
        let failure = |code: HRESULT| Failure::from(failed("a call")(Error::from(code)));

        for code in [
            DXGI_ERROR_ACCESS_LOST,
            DXGI_ERROR_SESSION_DISCONNECTED,
            DXGI_ERROR_UNSUPPORTED,
            E_ACCESSDENIED,
        ] {
            assert!(matches!(failure(code), Failure::Away(_)), "{code}");
        }
        for code in GONE {
            assert!(matches!(failure(code), Failure::CardLost(_)), "{code}");
        }
    }

    #[test]
    fn a_failure_says_which_call_failed_and_with_what() {
        let failure = failed("IDXGIOutputDuplication::ReleaseFrame")(DXGI_ERROR_ACCESS_LOST.into());

        let said = failure.to_string().to_uppercase();

        assert!(said.contains("RELEASEFRAME"), "{said}");
        assert!(said.contains("887A0026"), "{said}");
    }
}
