//! What becomes of a call to Windows.

use windows::core::HRESULT;

/// A call to Windows that failed: which one, and what it said.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{call} failed with {:#010x}: {said}", code.0)]
pub(crate) struct CallError {
    /// The function that was called.
    pub(super) call: &'static str,
    /// What it returned.
    pub(super) code: HRESULT,
    /// What Windows says that means.
    said: String,
}

/// `result`, that of the function `call`, with the name of the function if
/// it failed.
pub(super) fn called<T>(
    call: &'static str,
    result: windows::core::Result<T>,
) -> Result<T, CallError> {
    result.map_err(|failure| CallError {
        call,
        code: failure.code(),
        said: failure.message(),
    })
}

/// `failure` and what caused it, in one line.
pub(super) fn chain(failure: &dyn std::error::Error) -> String {
    std::iter::successors(Some(failure), |failure| failure.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::E_NOTIMPL;

    use super::*;

    #[test]
    fn a_failure_names_its_call_and_its_code() {
        let failure = called::<()>("SetOutputType", Err(E_NOTIMPL.into())).unwrap_err();

        let text = failure.to_string();
        assert!(
            text.starts_with("SetOutputType failed with 0x80004001: "),
            "{text}"
        );
    }
}
