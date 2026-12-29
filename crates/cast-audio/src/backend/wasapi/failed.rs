//! Calls of Windows that fail.

use windows::core::Error;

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
