//! How a stream goes that a client shows, for whoever started the client.
//!
//! The client writes a line to its output each time that it has something to
//! say. Nobody need read it: a client goes on when the interface that started
//! it is closed.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use cast_core::going::Going;
use serde::{Deserialize, Serialize};

/// What a client says of its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watched {
    /// How the stream gets to it. None while the connection is lost, and is
    /// made again.
    pub going: Option<Going>,
    /// How long a picture takes from its capture to the screen, if that is
    /// known.
    pub latency: Option<Duration>,
}

/// Tells whoever started this program how the stream goes that it shows.
#[derive(Debug)]
pub struct Teller(SyncSender<Watched>);

impl Teller {
    /// Writes to the output of this program from now on, on a thread of its
    /// own: whoever is to read it may not, and the stream does not wait for
    /// them.
    ///
    /// # Errors
    ///
    /// Returns what the system says when there is no thread to be had.
    pub fn begin() -> io::Result<Self> {
        Self::writing_to(io::stdout())
    }

    fn writing_to(mut output: impl Write + Send + 'static) -> io::Result<Self> {
        let (teller, said) = sync_channel(1);
        let work = move || {
            for watched in said {
                if let Err(error) = write_line(&mut output, &watched) {
                    // As when the interface was closed.
                    tracing::debug!(%error, "nobody reads how the stream goes any more");
                    return;
                }
            }
        };
        thread::Builder::new()
            .name("cast-tell".to_owned())
            .spawn(work)?;
        Ok(Self(teller))
    }

    /// Says that it goes like this now, unless what was said before still
    /// waits to be read.
    pub fn tell(&self, watched: Watched) {
        let _ = self.0.try_send(watched);
    }
}

fn write_line(output: &mut impl Write, watched: &Watched) -> io::Result<()> {
    let mut line = serde_json::to_vec(watched)?;
    line.push(b'\n');
    output.write_all(&line)?;
    output.flush()
}

/// What a client that was started by this program said last.
#[derive(Debug, Clone, Default)]
pub(crate) struct Heard(Arc<Mutex<Option<Watched>>>);

impl Heard {
    /// What is written into `output` from now on, until that ends.
    pub(crate) fn from(output: impl Read + Send + 'static) -> io::Result<Self> {
        let heard = Self::default();
        let last = heard.clone();
        let listen = move || {
            // A library that the client uses may write there too, and what it
            // says is no news.
            for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
                if let Ok(watched) = serde_json::from_slice(&line) {
                    *last.lock() = Some(watched);
                }
            }
        };
        thread::Builder::new()
            .name("cast-hear".to_owned())
            .spawn(listen)?;
        Ok(heard)
    }

    pub(crate) fn last(&self) -> Option<Watched> {
        *self.lock()
    }

    fn lock(&self) -> MutexGuard<'_, Option<Watched>> {
        // It is always whole, so it is usable even if a thread panicked while
        // holding it.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::io::pipe;
    use std::time::Instant;

    use cast_core::going::By;

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(20);

    fn takes(latency: Duration) -> Watched {
        Watched {
            going: Some(Going {
                by: By::DirectPath,
                round_trip: Duration::from_micros(8_400),
                is_path_declined: false,
            }),
            latency: Some(latency),
        }
    }

    fn hears(heard: &Heard, wanted: Watched) -> bool {
        let deadline = Instant::now() + PATIENCE;
        while heard.last() != Some(wanted) {
            if Instant::now() > deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(2));
        }
        true
    }

    #[test]
    fn the_last_that_a_client_says_is_heard_whatever_else_comes_between() {
        let (reader, mut writer) = pipe().unwrap();
        let heard = Heard::from(reader).unwrap();
        assert_eq!(heard.last(), None);

        writer.write_all(b"a library says hello\n\xFF\n").unwrap();
        let teller = Teller::writing_to(writer).unwrap();

        for latency in [20, 25].map(Duration::from_millis) {
            teller.tell(takes(latency));
            assert!(hears(&heard, takes(latency)), "{latency:?}");
        }
    }

    #[test]
    fn a_client_goes_on_whether_what_it_says_is_read_or_nobody_is_there() {
        /// Takes nothing until it is let go of, or for long.
        struct Stuck(std::sync::mpsc::Receiver<()>);
        impl Write for Stuck {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                let _ = self.0.recv_timeout(PATIENCE);
                Err(io::ErrorKind::BrokenPipe.into())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (let_go, stuck) = std::sync::mpsc::channel();
        let teller = Teller::writing_to(Stuck(stuck)).unwrap();
        let started = Instant::now();

        for _ in 0..1_000 {
            teller.tell(takes(Duration::ZERO));
        }
        drop(let_go);
        for _ in 0..1_000 {
            teller.tell(takes(Duration::ZERO));
        }

        assert!(started.elapsed() < PATIENCE / 2);
    }
}
