//! Windows has no limit for what waits in a connection and has not left.

use std::io;

use socket2::SockRef;

/// Does nothing: what waits there is limited by the buffer alone, together
/// with what has left and was not acknowledged.
#[allow(
    clippy::unnecessary_wraps,
    reason = "the function for Linux has the same signature"
)]
pub(crate) fn hold_back_no_more_than(_bytes: u32, _socket: &SockRef<'_>) -> io::Result<()> {
    Ok(())
}
