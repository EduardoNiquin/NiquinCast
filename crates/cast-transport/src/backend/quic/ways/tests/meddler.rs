//! Somebody on the path between two machines, who can change what they send
//! each other but not read it.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How often a meddler that took the path over sends something.
const INTERVAL: Duration = Duration::from_millis(20);

/// Passes on what comes from either of two addresses to the other, until it
/// takes over what they hear.
pub(super) struct Meddler {
    took_over: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Meddler {
    /// One that stands at `socket`, between the two of `sides`.
    pub(super) fn at(socket: UdpSocket, sides: [SocketAddr; 2]) -> Self {
        let (took_over, over) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
        socket.set_read_timeout(Some(INTERVAL)).unwrap();
        let thread = thread::spawn({
            let (took_over, over) = (Arc::clone(&took_over), Arc::clone(&over));
            move || {
                // The last that went to each side.
                let mut last = [Vec::new(), Vec::new()];
                let mut datagram = vec![0; 65_535];
                while !over.load(Ordering::Relaxed) && !took_over.load(Ordering::Relaxed) {
                    // On Windows an error may say that a datagram found nobody.
                    if let Ok((len, from)) = socket.recv_from(&mut datagram) {
                        let to = usize::from(from == sides[0]);
                        last[to] = datagram[..len].to_vec();
                        let _ = socket.send_to(&last[to], sides[to]);
                    }
                }
                // The end of a packet of QUIC is what proves whose it is.
                for byte in last.iter_mut().filter_map(|last| last.last_mut()) {
                    *byte ^= 1;
                }
                while !over.load(Ordering::Relaxed) {
                    for (last, side) in last.iter().zip(sides) {
                        let _ = socket.send_to(last, side);
                    }
                    thread::sleep(INTERVAL);
                }
            }
        });
        Self {
            took_over,
            over,
            thread: Some(thread),
        }
    }

    /// Passes nothing on any more, and sends both sides again and again what
    /// looks as if it came from the other and proves to be nobody's.
    pub(super) fn take_over(&self) {
        self.took_over.store(true, Ordering::Relaxed);
    }
}

impl Drop for Meddler {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
