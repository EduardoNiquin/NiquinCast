//! What two that look for a direct path tell each other, and the stream that
//! carries it: one of the connection they have already, or, where they have
//! none, one that somebody else passes on between them.

use std::net::{Ipv4Addr, SocketAddrV4};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::ends::Addresses;

/// What the two sides tell each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Word {
    /// There is no direct path: the first connection is the one, if there is
    /// one.
    Stay,
    /// There is none and will be none: the user of this side wants none.
    Off,
    /// The internet sees the two ends of this side at these addresses.
    At(Addresses),
}

/// Bytes of an IPv4 address and a port.
const ADDRESS_LEN: usize = 4 + 2;
/// Bytes of a [`Word`]: which one, and two addresses.
const WORD_LEN: usize = 1 + 2 * ADDRESS_LEN;
const STAY: u8 = 0x00;
const AT: u8 = 0x01;
const OFF: u8 = 0x02;

impl Word {
    fn write(self) -> [u8; WORD_LEN] {
        let mut bytes = [0; WORD_LEN];
        match self {
            Self::Stay => bytes[0] = STAY,
            Self::Off => bytes[0] = OFF,
            Self::At(Addresses { kept, new }) => {
                bytes[0] = AT;
                let written = |address: SocketAddrV4| {
                    let ([a, b, c, d], [p0, p1]) =
                        (address.ip().octets(), address.port().to_le_bytes());
                    [a, b, c, d, p0, p1]
                };
                let (first, second) = bytes[1..].split_at_mut(ADDRESS_LEN);
                first.copy_from_slice(&written(kept));
                second.copy_from_slice(&written(new));
            }
        }
        bytes
    }

    fn read(bytes: [u8; WORD_LEN]) -> Option<Self> {
        let address = |place: &[u8; ADDRESS_LEN]| {
            let [a, b, c, d, p0, p1] = *place;
            SocketAddrV4::new(Ipv4Addr::new(a, b, c, d), u16::from_le_bytes([p0, p1]))
        };
        let (kind, addresses) = bytes.split_first()?;
        match *kind {
            STAY => Some(Self::Stay),
            OFF => Some(Self::Off),
            AT => {
                let (kept, rest) = addresses.split_first_chunk()?;
                Some(Self::At(Addresses {
                    kept: address(kept),
                    new: address(rest.first_chunk()?),
                }))
            }
            _ => None,
        }
    }
}

/// The stream the two sides talk on.
pub(in super::super) struct Talk {
    send: Box<dyn AsyncWrite + Send + Unpin>,
    receive: Box<dyn AsyncRead + Send + Unpin>,
    /// What has arrived of the next word.
    heard: [u8; WORD_LEN],
    len: usize,
}

impl Talk {
    pub(in super::super) fn over(
        send: impl AsyncWrite + Send + Unpin + 'static,
        receive: impl AsyncRead + Send + Unpin + 'static,
    ) -> Self {
        Self {
            send: Box::new(send),
            receive: Box::new(receive),
            heard: [0; WORD_LEN],
            len: 0,
        }
    }

    pub(super) async fn say(&mut self, word: Word) -> Option<()> {
        self.send.write_all(&word.write()).await.ok()?;
        self.send.flush().await.ok()
    }

    /// The next word, or `None` if the peer has no more to say or says
    /// what is none. May be dropped and called again: what had arrived is
    /// kept.
    pub(super) async fn hear(&mut self) -> Option<Word> {
        while self.len < WORD_LEN {
            let read = self.receive.read(&mut self.heard[self.len..]).await.ok()?;
            if read == 0 {
                return None;
            }
            self.len += read;
        }
        self.len = 0;
        Word::read(self.heard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_reads_back_as_it_was_written() {
        let addresses = Addresses {
            kept: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9),
            new: SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 47_810),
        };
        for word in [Word::Stay, Word::Off, Word::At(addresses)] {
            assert_eq!(Word::read(word.write()), Some(word));
        }
        assert_eq!(Word::read([3; WORD_LEN]), None);
    }

    #[test]
    fn whatever_is_said_is_a_word_or_none() {
        // A client that the host knows may say anything.
        for kind in 0..=u8::MAX {
            for at in 1..WORD_LEN {
                for byte in 0..=u8::MAX {
                    let mut bytes = [0xFF; WORD_LEN];
                    (bytes[0], bytes[at]) = (kind, byte);
                    let word = Word::read(bytes);
                    assert_eq!(word.is_some(), kind <= OFF);
                    if let Some(word) = word {
                        assert_eq!(Word::read(word.write()), Some(word));
                    }
                }
            }
        }
    }

    #[test]
    fn a_word_is_heard_however_it_is_cut_and_one_that_ends_early_is_none() {
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        runtime.unwrap().block_on(async {
            for len in 0..=2 * WORD_LEN {
                for piece in 1..=WORD_LEN {
                    let (mut from, to) = tokio::io::duplex(64);
                    for sent in vec![AT; len].chunks(piece) {
                        from.write_all(sent).await.unwrap();
                    }
                    drop(from);
                    let mut talk = Talk::over(tokio::io::sink(), to);

                    let mut heard = 0;
                    while heard <= len && talk.hear().await.is_some() {
                        heard += 1;
                    }
                    assert_eq!(heard, len / WORD_LEN, "{len} bytes by {piece}");
                }
            }
        });
    }
}
