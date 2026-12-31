//! Writes the reliable messages of a connection on one of its ways, while
//! they go by that one.

use std::sync::Arc;

use bytes::Bytes;
use quinn::SendStream;

use super::super::line::Line;
use super::super::reliable;
use super::{Farewell, Ways, Which};
use crate::TransportError;

/// What a way is to write next.
enum Next {
    /// The message with this number.
    Message(u64, Bytes),
    /// That there is no more.
    End,
    /// Nothing for now: the messages go by another way.
    OtherWay,
    /// Nothing ever: the connection has ended.
    Over,
}

/// Writes on `line`, the way of `which` among `ways`, what goes by it, until
/// either ends. Whenever its turn comes it begins with the oldest message
/// that the peer has not confirmed.
///
/// A message that was begun is written whole, whatever happens meanwhile: the
/// next one, however much later, follows it on the same stream.
pub(super) async fn carry(ways: Arc<Ways>, which: Which, line: Line) {
    let mut stream = None;
    loop {
        let turn = ways.until(|state| {
            let turn = state.goes_by(which).then(|| state.unconfirmed.first());
            state.ended.is_some().then_some(None).or(turn.map(Some))
        });
        let begin = tokio::select! {
            begin = turn => begin,
            // Its turn never comes again. A connection may lose many ways.
            _ = line.connection.closed() => return,
        };
        let Some(mut next) = begin else { return };
        loop {
            match ways.next_for(which, next).await {
                Next::Message(at, message) => {
                    // How the way ended is told by the task that reads it.
                    if write(&line, &mut stream, at, message).await.is_err() {
                        return;
                    }
                    next = at + 1;
                }
                Next::End => {
                    if finish(&line, &mut stream).await.is_ok() {
                        ways.farewell_was_heard();
                    }
                    return;
                }
                Next::OtherWay => break,
                Next::Over => return,
            }
        }
    }
}

impl Ways {
    /// Waits for what the way of `which`, which has written every message
    /// before `next` that the peer may lack, is to write.
    async fn next_for(&self, which: Which, next: u64) -> Next {
        self.until(|state| {
            if state.ended.is_some() {
                return Some(Next::Over);
            }
            if !state.goes_by(which) {
                return Some(Next::OtherWay);
            }
            if let Some((at, message)) = state.unconfirmed.at(next) {
                return Some(Next::Message(at, message));
            }
            (state.farewell == Farewell::Said).then_some(Next::End)
        })
        .await
    }

    /// Takes note that the peer has acknowledged all this side had to say.
    fn farewell_was_heard(&self) {
        self.state().farewell = Farewell::Heard;
        self.tell();
    }
}

/// Writes `message` on `stream`, which is opened if it is not yet.
async fn write(
    line: &Line,
    stream: &mut Option<SendStream>,
    number: u64,
    message: Bytes,
) -> Result<(), TransportError> {
    if stream.is_none() {
        *stream = Some(reliable::open(line).await?);
    }
    let Some(stream) = stream else { return Ok(()) };
    let length = u32::try_from(message.len()).unwrap_or(u32::MAX);
    let mut chunks = [
        Bytes::copy_from_slice(&length.to_le_bytes()),
        Bytes::copy_from_slice(&number.to_le_bytes()),
        message,
    ];
    let written = reliable::write_all(line, stream, &mut chunks).await?;
    written.map_err(|error| reliable::write_error(line, error))
}

/// Ends `stream`, which says that nothing more is to come, and waits until
/// the peer has acknowledged it.
async fn finish(line: &Line, stream: &mut Option<SendStream>) -> Result<(), TransportError> {
    let mut stream = match stream.take() {
        Some(stream) => stream,
        None => reliable::open(line).await?,
    };
    let _ = stream.finish();
    match stream.stopped().await {
        Ok(_) => Ok(()),
        Err(_) => Err(line.failure().unwrap_or(TransportError::Closed)),
    }
}
