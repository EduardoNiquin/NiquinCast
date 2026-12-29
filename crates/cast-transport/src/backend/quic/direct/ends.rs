//! The two ends that a side has while it looks for a path.
//!
//! A network may send the first session to an address and port the long way,
//! and only those after it the short one, from what it has learned
//! meanwhile. Such a network has to see one and the same address and port
//! again, on the other side, in a session that is new, from a port of its
//! own side that is new. So each side keeps one end for the whole search,
//! for a network in front of the other, and opens another end for each
//! attempt, for one in front of itself. The kept end of each side goes with
//! the new one of the other (ADR 0065).

use std::io;
use std::net::SocketAddrV4;

use super::path::Path;

/// Where the internet sees the two ends of a side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Addresses {
    pub(super) kept: SocketAddrV4,
    pub(super) new: SocketAddrV4,
}

/// Which of the two ends one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    Kept,
    New,
}

/// The two ends of this side.
#[derive(Debug)]
pub(super) struct Ends {
    kept: Path,
    kept_at: Option<SocketAddrV4>,
    new: Path,
}

impl Ends {
    /// Opens the end that is kept on `port`, or on any if that one is taken
    /// or 0, and another for the first attempt. Has to be called inside a
    /// runtime.
    pub(super) fn from_port(port: u16) -> io::Result<Self> {
        Ok(Self {
            kept: Path::from_port(port)?,
            kept_at: None,
            new: Path::from_port(0)?,
        })
    }

    /// Opens another end in place of the one of the last attempt.
    pub(super) fn renew(&mut self) -> io::Result<()> {
        self.new = Path::from_port(0)?;
        Ok(())
    }

    /// Where the internet sees both, as `servers` say. That of the kept end
    /// is asked for once.
    pub(super) async fn addresses(&mut self, servers: &[String]) -> Option<Addresses> {
        let Self { kept, kept_at, new } = self;
        let kept_address = async {
            match *kept_at {
                Some(address) => Some(address),
                None => kept.public_address(servers).await,
            }
        };
        let (kept, new) = tokio::join!(kept_address, new.public_address(servers));
        *kept_at = kept;
        Some(Addresses {
            kept: kept?,
            new: new?,
        })
    }

    /// The end `end`, and the one of the two at `peer` that it goes with.
    pub(super) fn towards(&mut self, peer: Addresses) -> [(End, &mut Path, SocketAddrV4); 2] {
        [
            (End::Kept, &mut self.kept, peer.new),
            (End::New, &mut self.new, peer.kept),
        ]
    }

    /// The end `end`, for QUIC to go on with. The other is closed.
    pub(super) fn into_path(self, end: End) -> Path {
        match end {
            End::Kept => self.kept,
            End::New => self.new,
        }
    }
}
