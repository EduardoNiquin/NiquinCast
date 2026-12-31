//! What gives a machine the address that others see, and may give it another.

use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How long it waits for a datagram before it looks whether it is over.
const LOOKS: Duration = Duration::from_millis(20);

/// The machine's own, and one that differs in more than the port: QUIC takes that
/// for another network.
const OUTSIDE: [&str; 2] = ["127.0.0.1:0", "127.0.0.2:0"];

/// Passes on what a machine behind it and a host send each other. The host sees
/// it at the first of two addresses, and later at the second alone.
pub(super) struct Router {
    inside: Arc<UdpSocket>,
    address: Arc<AtomicUsize>,
    over: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Router {
    pub(super) fn before(host: SocketAddr) -> Self {
        let bind = |address: &str| {
            let socket = UdpSocket::bind(address).unwrap();
            socket.set_read_timeout(Some(LOOKS)).unwrap();
            Arc::new(socket)
        };
        let inside = bind("127.0.0.1:0");
        let outside = OUTSIDE.map(bind);
        let (address, over) = (Arc::<AtomicUsize>::default(), Arc::<AtomicBool>::default());
        let machine = Arc::new(Mutex::new(None));

        let mut threads = vec![thread::spawn({
            let (inside, outside) = (Arc::clone(&inside), outside.clone());
            let (address, over) = (Arc::clone(&address), Arc::clone(&over));
            let machine = Arc::clone(&machine);
            move || {
                passing_on(&inside, &over, |datagram, from| {
                    *machine.lock().unwrap() = Some(from);
                    let _ = outside[address.load(Ordering::Relaxed)].send_to(datagram, host);
                });
            }
        })];
        threads.extend(outside.into_iter().enumerate().map(|(own, outside)| {
            let (inside, machine) = (Arc::clone(&inside), Arc::clone(&machine));
            let (address, over) = (Arc::clone(&address), Arc::clone(&over));
            thread::spawn(move || {
                passing_on(&outside, &over, |datagram, _| {
                    let machine = *machine.lock().unwrap();
                    if let Some(machine) = machine
                        && address.load(Ordering::Relaxed) == own
                    {
                        let _ = inside.send_to(datagram, machine);
                    }
                });
            })
        }));
        Self {
            inside,
            address,
            over,
            threads,
        }
    }

    /// Where the machine behind it finds the host.
    pub(super) fn address(&self) -> SocketAddr {
        self.inside.local_addr().unwrap()
    }

    /// From now on what comes to the address until now is lost.
    pub(super) fn gives_another_address(&self) {
        self.address.store(1, Ordering::Relaxed);
    }
}

/// Gives `pass_on` what comes to `socket`, and from where, until it is `over`.
fn passing_on(socket: &UdpSocket, over: &AtomicBool, mut pass_on: impl FnMut(&[u8], SocketAddr)) {
    let mut datagram = vec![0; 65_535];
    while !over.load(Ordering::Relaxed) {
        // On Windows an error may say that a datagram found nobody.
        if let Ok((len, from)) = socket.recv_from(&mut datagram) {
            pass_on(&datagram[..len], from);
        }
    }
}

impl Drop for Router {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
