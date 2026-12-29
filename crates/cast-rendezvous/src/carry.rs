//! One end of a pipe that the server carries.

use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;

use crate::message::{MOST_WORDS, Message};

/// Bytes that wait in a pipe for whoever reads it: more than the server lets
/// through, so that nobody waits for its reader.
pub(crate) const PIPE_ROOM: usize = 32 * 1024;

/// Messages that wait on their way out of a pipe, or into it.
pub(crate) const QUEUE: usize = 32;

/// Carries what comes out of `pipe` to the server, as words of `visit`, and
/// the `words` that come from there into it, until either side is done.
pub(crate) async fn carry(
    mut pipe: DuplexStream,
    visit: u32,
    mut words: mpsc::Receiver<Vec<u8>>,
    to_server: &mpsc::Sender<Message>,
) {
    let mut said = [0; MOST_WORDS];
    loop {
        tokio::select! {
            read = pipe.read(&mut said) => {
                let Ok(read @ 1..) = read else { return };
                let message = Message::Words(visit, said[..read].to_vec());
                if to_server.send(message).await.is_err() {
                    return;
                }
            }
            came = words.recv() => {
                let Some(came) = came else { return };
                if pipe.write_all(&came).await.is_err() {
                    return;
                }
            }
        }
    }
}
