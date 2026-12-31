//! A host and a client whose datagrams a server passes on, all of them real,
//! on the loopback interface.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
use cast_identity::Identity;
use cast_rendezvous::{
    FindError, Met, Presence, RelayError, Relayed, Relaying, Server, ServerAddress, ServerError,
    find,
};
use socket2::{Domain, Socket, Type};

/// Longer than anything a test waits for: one that waits it out has failed.
const PATIENCE: Duration = Duration::from_secs(20);

const LOCALHOST: Ipv4Addr = Ipv4Addr::LOCALHOST;

fn identity() -> Identity {
    Identity::generate().unwrap()
}

fn address_of(address: SocketAddr, server: &Identity) -> ServerAddress {
    format!("{address}/{}", server.fingerprint())
        .parse()
        .unwrap()
}

/// A server with a relay, a host that it is for, and a client which that host
/// knows.
struct Setting {
    home: tempfile::TempDir,
    server: Identity,
    host: Identity,
    client: Identity,
}

impl Setting {
    fn new() -> Self {
        Self {
            home: tempfile::tempdir().unwrap(),
            server: identity(),
            host: identity(),
            client: identity(),
        }
    }

    fn relaying(&self) -> Relaying {
        Relaying {
            kilobits: 20_000,
            streams: 1,
            month: None,
            ledger: self.ledger(),
        }
    }

    fn ledger(&self) -> PathBuf {
        self.home.path().join("traffic")
    }

    fn serve(&self, port: u16, relaying: Relaying) -> Server {
        let hosts = vec![self.host.fingerprint()];
        let address = (LOCALHOST, port).into();
        Server::start(address, &self.server, hosts, Some(relaying)).unwrap()
    }

    /// The host, which finds the server at `server`.
    fn attend(&self, server: SocketAddr) -> Host {
        let known = self.client.fingerprint();
        let (met, relays) = mpsc::channel();
        let presence = Presence::begin(
            address_of(server, &self.server),
            &self.host,
            move |client| client == known,
            move |_, by| {
                if let Met::Relay(relayed) = by {
                    let _ = met.send(relayed);
                }
            },
            None,
        );
        Host {
            _presence: presence.unwrap(),
            relays,
        }
    }

    /// Has the client ask for the host at the server at `server` until it is
    /// there.
    fn find(&self, server: SocketAddr) -> Result<Met<()>, FindError> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let found = find(
                &address_of(server, &self.server),
                self.host.fingerprint(),
                &self.client,
            );
            match found {
                Err(FindError::NotThere) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(50));
                }
                Ok(Met::Relay(relayed)) => return Ok(Met::Relay(relayed)),
                Ok(Met::Pipe(_)) => return Ok(Met::Pipe(())),
                Err(error) => return Err(error),
            }
        }
    }

    /// Both ends of a relay, by a server that each reaches at `server`.
    fn joined(&self, server: SocketAddr) -> (Host, Relayed, Relayed) {
        let host = self.attend(server);
        let client = relay(self.find(server));
        let of_the_host = host.relays.recv_timeout(PATIENCE).expect("nobody came");
        (host, of_the_host, client)
    }
}

struct Host {
    _presence: Presence,
    relays: mpsc::Receiver<Relayed>,
}

fn relay(found: Result<Met<()>, FindError>) -> Relayed {
    match found {
        Ok(Met::Relay(relayed)) => relayed,
        other => panic!("no relay: {other:?}"),
    }
}

/// Whether what `from` says arrives at `to` within `patience`. A network loses
/// some, so it says it again and again.
fn arrives(from: &Relayed, to: &mut Relayed, patience: Duration) -> bool {
    let word = Bytes::from(format!("{:?}", Instant::now()));
    let deadline = Instant::now() + patience;
    while Instant::now() < deadline {
        let _ = from.outgoing.try_send(word.clone());
        thread::sleep(Duration::from_millis(20));
        while let Ok(came) = to.incoming.try_recv() {
            if came == word {
                return true;
            }
        }
    }
    false
}

/// Whether nothing comes and goes by `end` any more.
fn is_over(end: &Relayed) -> bool {
    let deadline = Instant::now() + PATIENCE;
    while !end.outgoing.is_closed() {
        if Instant::now() > deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
    true
}

/// A way to the server at `to` by TCP alone: at the same port nothing answers
/// by UDP. It is never closed, as nothing of a test is there for long.
fn by_tcp_alone(to: SocketAddr) -> SocketAddr {
    by_tcp_that_may_stop(to, &Arc::default())
}

/// The same, where nothing arrives for as long as it `is_stopped`, and little
/// waits on the way.
fn by_tcp_that_may_stop(to: SocketAddr, is_stopped: &Arc<AtomicBool>) -> SocketAddr {
    let listener = TcpListener::bind((LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let is_stopped = Arc::clone(is_stopped);
    thread::spawn(move || {
        for from in listener.incoming() {
            let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
            socket.set_recv_buffer_size(16 * 1024).unwrap();
            let (Ok(from), Ok(())) = (from, socket.connect(&to.into())) else {
                continue;
            };
            let to = TcpStream::from(socket);
            for (from, to) in [
                (from.try_clone().unwrap(), to.try_clone().unwrap()),
                (to, from),
            ] {
                let is_stopped = Arc::clone(&is_stopped);
                thread::spawn(move || {
                    let _ = carry(&from, &to, &is_stopped);
                    let _ = to.shutdown(std::net::Shutdown::Both);
                    let _ = from.shutdown(std::net::Shutdown::Both);
                });
            }
        }
    });
    address
}

/// Writes to `to` what comes `from` there until that ends, but nothing while it
/// `is_stopped`.
fn carry(mut from: &TcpStream, mut to: &TcpStream, is_stopped: &AtomicBool) -> io::Result<()> {
    let mut chunk = [0; 8 * 1024];
    loop {
        let read = from.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        while is_stopped.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(1));
        }
        to.write_all(&chunk[..read])?;
    }
}

#[test]
fn two_that_were_introduced_hear_each_other_through_the_server() {
    let setting = Setting::new();
    let server = setting.serve(0, setting.relaying());
    let (_presence, mut host, mut client) = setting.joined(server.local_address());

    assert_eq!((host.rate, client.rate), (20_000_000, 20_000_000));
    assert!(arrives(&host, &mut client, PATIENCE));
    assert!(arrives(&client, &mut host, PATIENCE));
}

#[test]
fn where_udp_does_not_get_through_it_goes_by_tcp_whoever_the_other_is() {
    let setting = Setting::new();
    let server = setting.serve(0, setting.relaying());
    let at = server.local_address();
    let host = setting.attend(at);

    let mut client = relay(setting.find(by_tcp_alone(at)));

    let mut of_the_host = host.relays.recv_timeout(PATIENCE).unwrap();
    assert!(arrives(&of_the_host, &mut client, PATIENCE));
    assert!(arrives(&client, &mut of_the_host, PATIENCE));
    // In the order they were sent, and whole.
    let sent: Vec<Bytes> = (0..30_u8).map(|n| vec![n; 1_200].into()).collect();
    for datagram in &sent {
        client.outgoing.blocking_send(datagram.clone()).unwrap();
    }
    let came: Vec<Bytes> = (0..30)
        .map(|_| of_the_host.incoming.blocking_recv().unwrap())
        .collect();
    assert_eq!(came, sent);
}

#[test]
fn what_could_not_leave_by_tcp_for_a_while_is_left_out_and_does_not_come_late() {
    const RATE: f64 = 2_500_000.0;
    let setting = Setting::new();
    let server = setting.serve(0, setting.relaying());
    let at = server.local_address();
    let host = setting.attend(at);
    let is_stopped = Arc::default();
    let mut client = relay(setting.find(by_tcp_that_may_stop(at, &is_stopped)));
    let of_the_host = host.relays.recv_timeout(PATIENCE).unwrap();
    // Says for `time`, at nearly the rate, how long after `began_at` it is.
    let began_at = Instant::now();
    let says_for = |time: Duration| {
        let (since, mut sent) = (Instant::now(), 0.0);
        while since.elapsed() < time {
            if sent < since.elapsed().as_secs_f64() * RATE * 0.9 {
                let mut datagram = vec![0; 1_200];
                let now = u64::try_from(began_at.elapsed().as_millis()).unwrap();
                datagram[..8].copy_from_slice(&now.to_le_bytes());
                let _ = of_the_host.outgoing.try_send(datagram.into());
                sent += 1_228.0;
            } else {
                thread::sleep(Duration::from_micros(200));
            }
        }
    };
    let listening = thread::spawn(move || {
        let mut late = 0;
        while let Some(datagram) = client.incoming.blocking_recv() {
            let said = u64::from_le_bytes(datagram[..8].try_into().unwrap());
            let age = began_at
                .elapsed()
                .saturating_sub(Duration::from_millis(said));
            late += usize::from(age > Duration::from_millis(500)) * datagram.len();
        }
        late
    });

    // It has found its pace by then, and the system what room it gives.
    says_for(Duration::from_secs(1));
    is_stopped.store(true, Ordering::Relaxed);
    says_for(Duration::from_secs(2));
    is_stopped.store(false, Ordering::Relaxed);
    says_for(Duration::from_millis(500));

    drop(of_the_host);
    let late = listening.join().unwrap();
    // Of the five megabytes that were said meanwhile, as much as the server lets
    // the system have.
    assert!((1..1_500_000).contains(&late), "{late}");
}

#[test]
fn a_server_that_is_started_anew_goes_on_with_those_it_had() {
    for by_tcp in [false, true] {
        let setting = Setting::new();
        let server = setting.serve(0, setting.relaying());
        let at = server.local_address();
        let to = if by_tcp { by_tcp_alone(at) } else { at };
        let (_presence, mut host, mut client) = setting.joined(to);
        assert!(arrives(&host, &mut client, PATIENCE));

        drop(server);
        thread::sleep(Duration::from_millis(500));
        let _server = setting.serve(at.port(), setting.relaying());

        // Well before QUIC gives a connection up.
        let soon = Duration::from_secs(4);
        assert!(arrives(&host, &mut client, soon), "by TCP: {by_tcp}");
        assert!(arrives(&client, &mut host, soon), "by TCP: {by_tcp}");
    }
}

#[test]
fn whoever_leaves_ends_it_for_the_other_too_and_gives_the_place_back() {
    for by_tcp in [false, true] {
        let setting = Setting::new();
        let server = setting.serve(0, setting.relaying());
        let at = server.local_address();
        let to = if by_tcp { by_tcp_alone(at) } else { at };
        let (presence, host, client) = setting.joined(to);

        drop(client);
        assert!(is_over(&host), "by TCP: {by_tcp}");

        // There is one place.
        relay(setting.find(to));
        drop(presence);
    }
}

#[test]
fn without_a_place_or_traffic_there_is_a_pipe_as_ever() {
    let mut setting = Setting::new();
    let relaying = Relaying {
        streams: 0,
        ..setting.relaying()
    };
    let server = setting.serve(0, relaying);
    let host = setting.attend(server.local_address());
    let found = setting.find(server.local_address());
    assert!(matches!(found, Ok(Met::Pipe(()))), "{found:?}");
    drop((host, server));

    setting.host = identity();
    let relaying = Relaying {
        month: Some(0),
        ..setting.relaying()
    };
    let server = setting.serve(0, relaying);
    let _host = setting.attend(server.local_address());
    let found = setting.find(server.local_address());
    assert!(matches!(found, Ok(Met::Pipe(()))), "{found:?}");
}

#[test]
fn when_the_traffic_of_the_month_is_used_up_both_are_told_and_it_stays_so() {
    let setting = Setting::new();
    let relaying = Relaying {
        month: Some(50_000),
        ..setting.relaying()
    };
    let server = setting.serve(0, relaying.clone());
    let at = server.local_address();
    let (presence, host, client) = setting.joined(at);

    while !host.outgoing.is_closed() {
        let _ = host.outgoing.try_send(vec![0; 1_200].into());
        thread::sleep(Duration::from_millis(1));
    }
    assert!(is_over(&client));

    drop((presence, server));
    let written = std::fs::read_to_string(setting.ledger()).unwrap();
    let bytes: u64 = written
        .trim_end()
        .split_once(' ')
        .unwrap()
        .1
        .parse()
        .unwrap();
    assert!((50_000..52_000).contains(&bytes), "{written}");
    let server = setting.serve(0, relaying);
    let _host = setting.attend(server.local_address());
    let found = setting.find(server.local_address());
    assert!(matches!(found, Ok(Met::Pipe(()))), "{found:?}");
}

#[test]
fn a_machine_cannot_have_the_server_send_more_than_the_rate() {
    let setting = Setting::new();
    let relaying = Relaying {
        kilobits: 1_000,
        ..setting.relaying()
    };
    let server = setting.serve(0, relaying);
    let (_presence, host, mut client) = setting.joined(server.local_address());

    let began_at = Instant::now();
    let mut came = 0;
    while began_at.elapsed() < Duration::from_secs(2) {
        let _ = host.outgoing.try_send(vec![0; 1_200].into());
        thread::sleep(Duration::from_micros(200));
        while client.incoming.try_recv().is_ok() {
            came += 1_200;
        }
    }

    // The rate, and what may come at once.
    let most = began_at.elapsed().as_secs_f64() * 125_000.0 + 62_500.0;
    let came = f64::from(came);
    assert!((most * 0.7..=most + 5_000.0).contains(&came), "{came}");
}

#[test]
fn a_server_that_nobody_reaches_by_either_way_is_given_up() {
    // It introduces the two, and then passes nothing on.
    let setting = Setting::new();
    let server = setting.serve(0, setting.relaying());
    let host = setting.attend(server.local_address());
    let mut client = relay(setting.find(server.local_address()));
    let mut of_the_host = host.relays.recv_timeout(PATIENCE).unwrap();
    assert!(arrives(&of_the_host, &mut client, PATIENCE));

    drop(server);

    assert!(is_over(&client) && is_over(&of_the_host));
    assert!(client.incoming.blocking_recv().is_none());
    assert!(of_the_host.incoming.blocking_recv().is_none());
}

#[test]
fn a_host_that_answers_and_does_not_come_is_not_waited_for_without_end() {
    // The host is told where nobody is: only what it says to the server by TCP
    // gets there, and it never gets to the relay.
    let setting = Setting::new();
    let server = setting.serve(0, setting.relaying());
    let at = server.local_address();
    let once = {
        let listener = TcpListener::bind((LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let mut from = listener.accept().unwrap().0;
            drop(listener);
            let mut to = TcpStream::connect(at).unwrap();
            let (mut back_from, mut back_to) = (to.try_clone().unwrap(), from.try_clone().unwrap());
            thread::spawn(move || std::io::copy(&mut back_from, &mut back_to));
            let _ = std::io::copy(&mut from, &mut to);
        });
        address
    };
    let _host = setting.attend(once);

    let found = setting.find(at);

    let error = found.expect_err("there is a relay");
    assert!(
        matches!(error, FindError::Relay(RelayError::NotBothThere)),
        "{error}"
    );
}

#[test]
fn a_server_that_cannot_count_its_traffic_has_hosts_found_all_the_same() {
    let setting = Setting::new();
    // There is a directory where the file is to be, or another file.
    for is_in_the_way in [true, false] {
        if is_in_the_way {
            std::fs::create_dir(setting.ledger()).unwrap();
        } else {
            std::fs::remove_dir(setting.ledger()).unwrap();
            std::fs::write(setting.ledger(), "a lot").unwrap();
        }

        let server = setting.serve(0, setting.relaying());

        assert!(!server.is_relaying());
        let _host = setting.attend(server.local_address());
        let found = setting.find(server.local_address());
        assert!(matches!(found, Ok(Met::Pipe(()))), "{found:?}");
    }
    // What it did not understand is still there for its user.
    assert_eq!(std::fs::read_to_string(setting.ledger()).unwrap(), "a lot");
}

#[test]
fn a_server_passes_nothing_on_for_whoever_comes() {
    let setting = Setting::new();
    let address = (LOCALHOST, 0).into();

    let started = Server::start(
        address,
        &setting.server,
        Vec::new(),
        Some(setting.relaying()),
    );

    assert!(matches!(started, Err(ServerError::ForAnybody)));
}

#[test]
fn a_stranger_hears_nothing_from_the_port_of_the_relay() {
    let setting = Setting::new();
    let server = setting.serve(0, setting.relaying());
    let (_presence, host, mut client) = setting.joined(server.local_address());
    let stranger = UdpSocket::bind((LOCALHOST, 0)).unwrap();
    stranger.connect(server.local_address()).unwrap();
    stranger
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();

    let mut sent = HashSet::new();
    for len in 1..1_500 {
        let mut datagram = vec![u8::try_from(len % 251).unwrap(); len];
        if len % 2 == 0 {
            for (byte, mark) in datagram.iter_mut().zip(b"\0nqrelay") {
                *byte = *mark;
            }
        }
        stranger.send(&datagram).unwrap();
        sent.insert(datagram);
    }

    assert!(stranger.recv(&mut [0; 2_000]).is_err());
    assert!(arrives(&host, &mut client, PATIENCE));
    while let Ok(came) = client.incoming.try_recv() {
        assert!(!sent.contains(&came[..]), "it was passed on");
    }
}
