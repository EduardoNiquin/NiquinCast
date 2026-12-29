use std::cell::Cell;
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
    .unwrap()
}

/// A machine at an address of its own, whose relay hears it only when it is
/// told to.
struct Machine<'a> {
    relays: &'a Relays,
    pass: Pass,
    socket: UdpSocket,
    /// How often it has knocked.
    knocks: Cell<u64>,
}

impl<'a> Machine<'a> {
    /// The host numbered 0 and a client.
    fn both(relays: &'a Relays) -> [Self; 2] {
        let passes = relays.introduce(machine(0), machine(1)).unwrap();
        passes.map(|pass| Self {
            relays,
            pass,
            socket: UdpSocket::bind(LOCALHOST).unwrap(),
            knocks: Cell::new(0),
        })
    }

    /// Another knock, as it is sent.
    fn knock(&self, wish: Wish, cookie: &[u8; COOKIE_LEN]) -> Vec<u8> {
        self.knocks.set(self.knocks.get() + 1);
        let Pass { key, sealed, .. } = &self.pass;
        Knock::write(wish, self.knocks.get(), sealed, cookie, key)
    }

    fn knocks(&self, wish: Wish, cookie: &[u8; COOKIE_LEN]) -> Option<Reply> {
        self.says(&self.knock(wish, cookie));
        self.hears_of_the_relay()
    }

    /// What the relay said to it about itself.
    fn hears_of_the_relay(&self) -> Option<Reply> {
        Reply::read(&self.hears()?, &self.pass.key)
    }

    /// What it has to show at the address where it is.
    fn cookie(&self) -> [u8; COOKIE_LEN] {
        self.relays.seal.cookie(self.socket.local_addr().unwrap())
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
    let shown = client.knocks(Wish::Enter, &host.cookie());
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
        // More than the client has.
        knocks: Cell::new(100),
    });

    // With a pass that was seen on its way, and not the key to it. Whatever is
    // answered counts, also what this one cannot read.
    stranger.says(&stranger.knock(Wish::Enter, &[0; COOKIE_LEN]));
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
    let knock = host.knock(Wish::Enter, &[0; COOKIE_LEN]);

    // Held back on its way, and sent as if from somebody else.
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

    host.knocks(Wish::Leave, &host.cookie());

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

/// Has the relay forget that it was started a moment ago, when it takes
/// passes from before.
fn has_run_for_long(relays: &Relays) {
    let started = Instant::now().checked_sub(Duration::from_mins(2)).unwrap();
    relays.state().pairs = Pairs::new(2, 125_000, started);
}

#[test]
fn a_knock_that_was_recorded_is_worth_nothing_when_it_is_sent_again() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [host, client] = Machine::both(&relays);
    host.enters();
    client.enters();
    host.hears();
    let elsewhere = UdpSocket::bind(LOCALHOST).unwrap();
    let elsewhere = Machine {
        relays: &relays,
        pass: client.pass.clone(),
        socket: elsewhere,
        knocks: Cell::new(0),
    };

    // Somebody has the client sign what was given to their own address, and
    // sends that from there once it has reached the relay from the client too.
    let shown = client.knock(Wish::Enter, &elsewhere.cookie());
    client.says(&shown);
    assert!(matches!(client.hears_of_the_relay(), Some(Reply::Show(_))));
    for _ in 0..2 {
        elsewhere.says(&shown);
    }
    assert_eq!(elsewhere.hears(), None);
    host.says(b"a word");
    assert_eq!(client.hears().unwrap(), b"a word");

    // One that came first moves the client, until it knocks again.
    let first = client.knock(Wish::Enter, &elsewhere.cookie());
    elsewhere.says(&first);
    assert_eq!(elsewhere.hears_of_the_relay(), Some(Reply::Ready));
    client.says(&first);
    assert_eq!(client.hears(), None);
    assert_eq!(client.enters(), Some(Reply::Ready));
    elsewhere.says(&first);
    host.hears();
    host.hears();
    host.says(b"another");
    assert_eq!(client.hears().unwrap(), b"another");
    assert_eq!(elsewhere.hears(), None);
}

#[test]
fn an_old_pass_is_answered_for_a_while_after_the_start_and_never_beside_a_new_one() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [before, _] = Machine::both(&relays);
    let [host, client] = Machine::both(&relays);
    assert_eq!(before.enters(), None);
    assert_eq!(host.enters(), Some(Reply::Wait));

    // Nobody is there, and it may have been there before the start.
    client.knocks(Wish::Leave, &client.cookie());
    relays.state().pairs = Pairs::new(2, 125_000, Instant::now());
    assert_eq!(host.enters(), Some(Reply::Wait));

    has_run_for_long(&relays);
    assert_eq!(host.enters(), None);
    let [host, _] = Machine::both(&relays);
    assert_eq!(host.enters(), Some(Reply::Wait));
}

#[test]
fn two_that_are_introduced_again_are_told_that_what_they_had_is_over() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [host, client] = Machine::both(&relays);
    host.enters();
    client.enters();
    host.hears();

    let _anew = Machine::both(&relays);

    for end in [&host, &client] {
        assert_eq!(end.hears_of_the_relay(), Some(Reply::Closed));
    }
}

#[test]
fn two_of_whom_one_fell_silent_are_told_that_it_is_over() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [host, client] = Machine::both(&relays);
    host.enters();
    client.enters();
    host.hears();

    let later = Instant::now() + Duration::from_mins(1);
    relays.state().pairs.forget_the_silent(later);
    relays.look_after();

    for end in [&host, &client] {
        assert_eq!(end.hears_of_the_relay(), Some(Reply::Closed));
    }
}

#[test]
fn whoever_leaves_from_an_address_where_another_is_by_now_does_not_take_that_one_along() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [host, client] = Machine::both(&relays);
    let passes = relays.introduce(machine(0), machine(2)).unwrap();
    // Another client, whose router gives it the port that was the first one's.
    let another = Machine {
        relays: &relays,
        pass: passes[1].clone(),
        socket: client.socket.try_clone().unwrap(),
        knocks: Cell::new(0),
    };
    host.enters();
    client.enters();
    assert_eq!(another.enters(), Some(Reply::Wait));

    client.knocks(Wish::Leave, &client.cookie());

    assert_eq!(relays.doing().streams, 2);
    assert!(
        relays
            .state()
            .pairs
            .at(client.socket.local_addr().unwrap())
            .is_some()
    );
}

#[test]
fn traffic_that_could_not_be_written_down_is_written_the_next_time() {
    let home = tempfile::tempdir().unwrap();
    let relays = relays(&home, None);
    let [host, client] = Machine::both(&relays);
    host.enters();
    client.enters();
    let file = home.path().join("traffic");
    let written = || std::fs::read_to_string(&file).unwrap();
    relays.write_down();
    let before = written();

    client.says(&[7; 972]);
    // Where the file is to go there is a directory with something in it.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(file.join("in the way")).unwrap();
    relays.write_down();
    std::fs::remove_dir_all(&file).unwrap();
    relays.write_down();

    assert_ne!(written(), before);
    assert!(written().ends_with(" 1000\n"), "{}", written());
}
