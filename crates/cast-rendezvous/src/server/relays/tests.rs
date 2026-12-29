use std::net::Ipv4Addr;

use super::*;
use crate::relay::knock::COOKIE_LEN;

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

fn machine(number: u8) -> Fingerprint {
    Fingerprint::from([number; 32])
}

/// The relay of a server for the streams of the host numbered 0.
fn relays(home: &tempfile::TempDir, month: Option<u64>) -> Relays {
    let relaying = Relaying {
        kilobits: 1_000,
        streams: 2,
        month,
        ledger: home.path().join("traffic"),
    };
    let identity = Identity::generate().unwrap();
    Relays::open(
        UdpSocket::bind(LOCALHOST).unwrap(),
        &identity,
        vec![machine(0)],
        relaying,
    )
    .unwrap()
}

/// A machine at an address of its own, whose relay hears it only when it is
/// told to.
struct Machine<'a> {
    relays: &'a Relays,
    pass: Pass,
    socket: UdpSocket,
}

impl<'a> Machine<'a> {
    /// The host numbered 0 and a client.
    fn both(relays: &'a Relays) -> [Self; 2] {
        let passes = relays.introduce(machine(0), machine(1)).unwrap();
        passes.map(|pass| Self {
            relays,
            pass,
            socket: UdpSocket::bind(LOCALHOST).unwrap(),
        })
    }

    fn knocks(&self, wish: Wish, cookie: &[u8; COOKIE_LEN]) -> Option<Reply> {
        let knock = Knock::write(wish, &self.pass.sealed, cookie, &self.pass.key);
        self.says(&knock);
        Reply::read(&self.hears()?, &self.pass.key)
    }

    /// Shows its pass and its address.
    fn enters(&self) -> Option<Reply> {
        match self.knocks(Wish::Enter, &[0; COOKIE_LEN]) {
            Some(Reply::Show(cookie)) => self.knocks(Wish::Enter, &cookie),
            other => other,
        }
    }

    fn says(&self, datagram: &[u8]) {
        self.relays
            .hear(datagram, self.socket.local_addr().unwrap());
    }

    /// What was sent to it, if anything was: on this interface it is there at
    /// once.
    fn hears(&self) -> Option<Vec<u8>> {
        self.socket
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut buffer = [0; 2_000];
        let len = self.socket.recv(&mut buffer).ok()?;
        Some(buffer[..len].to_vec())
    }
}

#[test]
fn an_address_is_taken_in_once_it_has_shown_that_it_receives_and_both_are_told() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [host, client] = Machine::both(&relays);

    assert_eq!(host.enters(), Some(Reply::Wait));
    host.says(b"nobody is there");
    assert!(matches!(
        client.knocks(Wish::Enter, &[0; COOKIE_LEN]),
        Some(Reply::Show(_))
    ));
    client.says(b"it has not shown anything");
    assert_eq!(host.hears(), None);
    // What was given to another address is worth nothing.
    let theirs = relays.seal.cookie(host.socket.local_addr().unwrap());
    let shown = client.knocks(Wish::Enter, &theirs);
    assert!(matches!(shown, Some(Reply::Show(_))));

    assert_eq!(client.enters(), Some(Reply::Ready));
    let told = Reply::read(&host.hears().unwrap(), &host.pass.key);
    assert_eq!(told, Some(Reply::Ready));
    client.says(b"a word");
    assert_eq!(host.hears().unwrap(), b"a word");
    host.says(b"another");
    assert_eq!(client.hears().unwrap(), b"another");
}

#[test]
fn whoever_has_no_pass_hears_nothing_and_is_passed_on_to_nobody() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [host, client] = Machine::both(&relays);
    host.enters();
    client.enters();
    host.hears();
    let [stranger, _] = [(); 2].map(|()| Machine {
        relays: &relays,
        pass: Pass {
            key: [1; 32],
            ..client.pass.clone()
        },
        socket: UdpSocket::bind(LOCALHOST).unwrap(),
    });

    // With a pass that was seen on its way, and not the key to it. Whatever is
    // answered counts, also what this one cannot read.
    let (pass, no_cookie) = (&stranger.pass, [0; COOKIE_LEN]);
    let knock = Knock::write(Wish::Enter, &pass.sealed, &no_cookie, &pass.key);
    stranger.says(&knock);
    assert_eq!(stranger.hears(), None);
    stranger.says(b"a word");
    stranger.says(&[0x40; 1_200]);
    stranger.says(b"\0nqrelay");
    assert_eq!(stranger.hears(), None);
    assert_eq!((host.hears(), client.hears()), (None, None));
}

#[test]
fn what_a_stranger_makes_the_relay_send_is_smaller_than_what_they_sent() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [host, _] = Machine::both(&relays);
    let knock = Knock::write(Wish::Enter, &host.pass.sealed, &[0; 16], &host.pass.key);

    // Seen on its way and sent again, as if from somebody else.
    let elsewhere = UdpSocket::bind(LOCALHOST).unwrap();
    relays.hear(&knock, elsewhere.local_addr().unwrap());

    let mut buffer = [0; 2_000];
    let len = elsewhere.recv(&mut buffer).unwrap();
    assert!(len < knock.len() / 2, "{len} for {}", knock.len());
}

#[test]
fn no_stream_is_passed_on_for_a_host_that_is_not_named() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);

    assert!(relays.introduce(machine(5), machine(1)).is_none());
    let identity = Identity::generate().unwrap();
    let relaying = Relaying {
        kilobits: 1,
        streams: 1,
        month: None,
        ledger: home.path().join("another"),
    };
    let for_all = Relays::open(
        UdpSocket::bind(LOCALHOST).unwrap(),
        &identity,
        Vec::new(),
        relaying,
    );
    assert!(matches!(for_all, Err(ServerError::ForAnybody)));
}

#[test]
fn whoever_leaves_gives_the_place_back_and_the_other_hears_that_it_is_closed() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [host, client] = Machine::both(&relays);
    host.enters();
    client.enters();
    host.hears();

    let cookie = relays.seal.cookie(host.socket.local_addr().unwrap());
    host.knocks(Wish::Leave, &cookie);

    assert_eq!(relays.doing().streams, 0);
    let told = Reply::read(&client.hears().unwrap(), &client.pass.key);
    assert_eq!(told, Some(Reply::Closed));
    client.says(b"a word");
    assert_eq!(host.hears(), None);
}

#[test]
fn a_month_that_is_used_up_ends_the_streams_and_begins_none() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, Some(3_000));
    let [host, client] = Machine::both(&relays);
    host.enters();
    client.enters();
    host.hears();

    for _ in 0..3 {
        host.says(&[7; 1_000]);
        assert_eq!(client.hears().unwrap().len(), 1_000);
    }
    host.says(&[7; 1_000]);

    for end in [&host, &client] {
        let told = Reply::read(&end.hears().unwrap(), &end.pass.key);
        assert_eq!(told, Some(Reply::Closed));
    }
    assert_eq!(host.enters(), Some(Reply::Closed));
    assert!(relays.introduce(machine(0), machine(1)).is_none());
    let doing = relays.doing();
    assert_eq!((doing.streams, doing.passed), (0, 3_000));
    assert_eq!(doing.of_this_month, 3 * 1_028);
}
