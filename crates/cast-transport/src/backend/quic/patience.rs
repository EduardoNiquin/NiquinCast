//! How long a side waits for a peer that has to take data, or to acknowledge
//! it: for as long as it does, and not for one that has stopped.

use super::line::{Line, Loss};
use crate::TransportError;

pub(super) const NOT_TAKING: &str = "the peer stopped taking data";
const NOT_ACKNOWLEDGING: &str = "the peer stopped acknowledging data";

/// Waits for one step of a send that needs the peer to take data: a stream
/// to open, or room for some bytes.
///
/// A step that takes longer than the peer may stall ends the connection.
pub(super) async fn taken<T>(
    line: &Line,
    step: impl Future<Output = T>,
) -> Result<T, TransportError> {
    let waited = tokio::time::timeout(line.stall_timeout, step).await;
    waited.map_err(|_| line.give_up(Loss::gone(NOT_TAKING)))
}

/// Waits for `step`, which ends once the peer has acknowledged enough of
/// what it was sent.
///
/// The time it takes has no limit: a slow link needs as long as it needs.
/// What has one is the time the peer may go without acknowledging anything,
/// after which the connection ends. A peer that vanishes ends the wait
/// sooner, through the idle timeout.
pub(super) async fn while_acknowledging<T>(
    line: &Line,
    step: impl Future<Output = T>,
) -> Result<T, TransportError> {
    tokio::pin!(step);
    let mut seen = line.acknowledgements();
    loop {
        if let Ok(done) = tokio::time::timeout(line.stall_timeout, &mut step).await {
            return Ok(done);
        }
        let acknowledgements = line.acknowledgements();
        if acknowledgements == seen {
            return Err(line.give_up(Loss::gone(NOT_ACKNOWLEDGING)));
        }
        seen = acknowledgements;
    }
}
