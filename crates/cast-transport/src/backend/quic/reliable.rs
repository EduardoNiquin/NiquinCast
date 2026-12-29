//! The stream of a connection that carries its reliable messages, as the
//! side that sends them writes it.

use bytes::Bytes;
use quinn::{SendStream, WriteError};

use super::line::{Line, RELIABLE_STREAM};
use super::patience::taken;
use crate::TransportError;

/// Opens the stream that carries every reliable message.
pub(super) async fn open(line: &Line) -> Result<SendStream, TransportError> {
    let opened = taken(line, line.connection.open_uni()).await?;
    let mut stream = opened.map_err(|end| line.error(&end))?;
    let announced = taken(line, stream.write_all(&[RELIABLE_STREAM])).await?;
    announced.map_err(|error| write_error(line, error))?;
    Ok(stream)
}

/// Writes all of `chunks` on `stream`, at the pace the peer takes them.
///
/// Returns what the stream said, or the error of a peer that was given up
/// on: every part that is taken gives the peer its time again.
pub(super) async fn write_all(
    line: &Line,
    stream: &mut SendStream,
    mut chunks: &mut [Bytes],
) -> Result<Result<(), WriteError>, TransportError> {
    while !chunks.is_empty() {
        match taken(line, stream.write_chunks(chunks)).await? {
            Ok(written) => chunks = &mut chunks[written.chunks..],
            Err(error) => return Ok(Err(error)),
        }
    }
    Ok(Ok(()))
}

pub(super) fn write_error(line: &Line, error: WriteError) -> TransportError {
    match error {
        WriteError::ConnectionLost(end) => line.error(&end),
        other => TransportError::Lost(other.to_string()),
    }
}
