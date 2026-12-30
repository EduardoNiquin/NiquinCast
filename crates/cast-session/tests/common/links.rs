//! Two links between a client and its host: a long one, by which the client
//! connects, and a short one between where the STUN servers of the test say
//! that the two are, which is where they find a direct path.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::num::NonZeroU32;
use std::thread;
use std::time::Duration;

use cast_identity::{Fingerprint, Identity};
use cast_impair::{Conditions, Relay, Way, port_of_its_own};
use cast_session::{ClientPipeline, HostPipeline};
use cast_transport::backend::quic::{Direct, QuicListener, connect_directly};
use cast_transport::{Connection, TransportError};

const LOCALHOST: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// A link that takes `delay` each way.
fn link(delay: Duration) -> Conditions {
    Conditions {
        bytes_per_second: NonZeroU32::new(12_500_000).unwrap(),
        delay,
        queue_bytes: 1024 * 1024,
        loss: None,
    }
}

/// Where nobody answers: the port that throws away what it is sent, which
/// nothing listens on here.
const NOBODY: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), 9);

/// A STUN server that tells whoever asks that the internet sees them at what
/// `says` makes of their address.
pub(crate) fn stun_server(says: impl Fn(SocketAddr) -> SocketAddr + Send + 'static) -> String {
    const MAGIC: u32 = 0x2112_A442;
    let socket = UdpSocket::bind(LOCALHOST).unwrap();
    let server = socket.local_addr().unwrap();
    // It ends with the tests: nothing waits for it.
    thread::spawn(move || {
        let mut request = [0; 512];
        loop {
            // On Windows an error says that an answer found nobody.
            let Ok((_, from)) = socket.recv_from(&mut request) else {
                continue;
            };
            let SocketAddr::V4(seen_at) = says(from) else {
                unreachable!("every address here is of IPv4");
            };
            let port = seen_at.port() ^ u16::try_from(MAGIC >> 16).unwrap();
            let address = u32::from(*seen_at.ip()) ^ MAGIC;
            // A success, 12 bytes long, to the request with this cookie and
            // number: XOR-MAPPED-ADDRESS, 8 bytes long, of IPv4.
            let mut answer = vec![0x01, 0x01, 0, 12];
            answer.extend(&request[4..20]);
            answer.extend([0x00, 0x20, 0, 8, 0, 0x01]);
            answer.extend(port.to_be_bytes());
            answer.extend(address.to_be_bytes());
            let _ = socket.send_to(&answer, from);
        }
    });
    server.to_string()
}

/// The two links to a host.
pub(crate) struct Links {
    path: Relay,
    first: Relay,
    of_the_client: Direct,
    host: Fingerprint,
}

impl Links {
    /// A host that proves `identity` and helps those to a direct path that
    /// `is_known` says yes to, and the links to it.
    pub(crate) fn to_a_host(
        identity: &Identity,
        is_known: impl Fn(Fingerprint) -> bool + Send + Sync + 'static,
    ) -> (QuicListener, Self) {
        // The port of the end that the host keeps. The short
        // link leads to that one, and to no other.
        let kept = port_of_its_own().unwrap();
        let path = Relay::start(LOCALHOST, kept, link(Duration::from_millis(3))).unwrap();
        let (to_host, to_client) = (path.address(), path.address_of_the_client().unwrap());
        let of_the_host = stun_server(move |end| {
            if end.port() == kept.port() {
                to_host
            } else {
                NOBODY
            }
        });
        let of_the_host = Direct::within_this_machine(vec![of_the_host], kept.port());
        let of_the_client = Direct::within_this_machine(vec![stun_server(move |_| to_client)], 0);

        let limits = HostPipeline::RECEIVE_LIMITS;
        let listener = QuicListener::bind_with_direct_paths(
            LOCALHOST,
            identity,
            limits,
            of_the_host,
            is_known,
        )
        .unwrap();
        let conditions = link(Duration::from_millis(30));
        let first = Relay::start(LOCALHOST, listener.local_address(), conditions).unwrap();
        let links = Self {
            path,
            first,
            of_the_client,
            host: identity.fingerprint(),
        };
        (listener, links)
    }

    /// Connects `client` to the host by the long link, and by the short one
    /// if the host helps.
    pub(crate) fn connect(&self, client: &Identity) -> Connection {
        self.try_to_connect(client).unwrap()
    }

    /// The same, over links that may carry nothing.
    pub(crate) fn try_to_connect(&self, client: &Identity) -> Result<Connection, TransportError> {
        let addresses = [self.first.address()];
        let limits = ClientPipeline::RECEIVE_LIMITS;
        connect_directly(addresses, self.host, client, limits, &self.of_the_client)
    }

    /// Has the short link carry nothing.
    pub(crate) fn cut_the_path(&self) {
        self.path.cut(Way::ToHost);
        self.path.cut(Way::ToClient);
    }

    /// Has the short link carry again.
    pub(crate) fn mend_the_path(&self) {
        self.path.mend(Way::ToHost);
        self.path.mend(Way::ToClient);
    }

    /// Has neither link carry anything.
    pub(crate) fn cut(&self) {
        self.cut_the_path();
        self.first.cut(Way::ToHost);
        self.first.cut(Way::ToClient);
    }

    /// Has both carry again.
    pub(crate) fn mend(&self) {
        self.mend_the_path();
        self.first.mend(Way::ToHost);
        self.first.mend(Way::ToClient);
    }

    /// How many bytes the short link has carried to the client.
    pub(crate) fn carried_by_the_path(&self) -> u64 {
        self.path.totals().to_client.forwarded_bytes
    }

    /// How many bytes the long link has carried to the client.
    pub(crate) fn carried_by_the_first_way(&self) -> u64 {
        self.first.totals().to_client.forwarded_bytes
    }
}
