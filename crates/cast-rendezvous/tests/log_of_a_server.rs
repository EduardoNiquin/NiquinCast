//! What is written down of who finds whom, which is a program of its own
//! because a log belongs to the whole process.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cast_identity::Identity;
use cast_rendezvous::{Presence, Server, ServerAddress, find};

const PATIENCE: Duration = Duration::from_secs(20);

/// Everything that was logged, at any level.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn nobody_is_named_in_the_log_whoever_asks_for_whom() {
    let log = Log::default();
    let written = log.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || written.clone())
        .init();
    let [own, host, client, stranger] = [(); 4].map(|()| Identity::generate().unwrap());
    let server = Server::start((Ipv4Addr::LOCALHOST, 0).into(), &own, Vec::new(), None).unwrap();
    let at = server.local_address();
    let address: ServerAddress = format!("{at}/{}", own.fingerprint()).parse().unwrap();

    let known = client.fingerprint();
    let is_known = move |who| who == known;
    let presence = Presence::begin(address.clone(), &host, is_known, drop).unwrap();
    let deadline = Instant::now() + PATIENCE;
    while find(&address, host.fingerprint(), &client).is_err() {
        assert!(Instant::now() < deadline, "the host is not found");
    }
    assert!(find(&address, host.fingerprint(), &stranger).is_err());
    let mut nonsense = TcpStream::connect(at).unwrap();
    nonsense.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
    // More than one address may have at once.
    let _flood: Vec<_> = (0..40).map(|_| TcpStream::connect(at)).collect();
    thread::sleep(Duration::from_millis(300));
    drop((server, presence));

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("find this host"), "nothing was logged: {log}");
    for who in [&host, &client, &stranger] {
        let who = who.fingerprint().to_string();
        assert!(!log.contains(&who[..8]), "{who} is named: {log}");
    }
    assert!(!log.contains("127.0.0.1"), "an address is named: {log}");
}
