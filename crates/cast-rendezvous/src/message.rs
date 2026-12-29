//! What a machine and the server say to each other, as `docs/protocol.md`
//! lays it out.

use std::time::Duration;

use cast_identity::Fingerprint;

/// Application protocol both ends must name in the TLS handshake. The number
/// is the version of these messages.
pub(crate) const ALPN: &[u8] = b"niquincast-signal/1";

/// The most bytes of a pipe that one message carries.
pub(crate) const MOST_WORDS: usize = 1_024;

/// Bytes of the length that comes before each message.
pub(crate) const LENGTH_LEN: usize = 2;

/// The longest message: a kind, a visit and words.
pub(crate) const MOST_LEN: usize = 1 + 4 + MOST_WORDS;

/// The visit of a client, which has only one.
pub(crate) const ONLY_VISIT: u32 = 0;

/// How often a host says that it is there. A router forgets a connection of
/// TCP that is silent, some after a minute, and tells nobody.
pub(crate) const BEAT_INTERVAL: Duration = Duration::from_secs(10);

/// Silence after which a host and the server give each other up: three beats
/// that did not come.
pub(crate) const SILENCE: Duration = Duration::from_secs(30);

/// How long after it was asked the server says that a host is not there,
/// whether that is so or the host does not know who asks. The host may be
/// 300 ms away, on a link that loses a packet.
pub(crate) const ANSWER_TIME: Duration = Duration::from_secs(3);

const HERE: u8 = 0x01;
const BEAT: u8 = 0x02;
const ASK: u8 = 0x03;
const ASKED: u8 = 0x04;
const ANSWER: u8 = 0x05;
const WORDS: u8 = 0x06;
const OVER: u8 = 0x07;
const NOT_THERE: u8 = 0x08;

/// A message, either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Message {
    /// A host is there to be asked for.
    Here,
    /// A host is there still, and the server heard it.
    Beat,
    /// A client asks for this host.
    Ask(Fingerprint),
    /// This client asks for the host, which may answer the visit.
    Asked(u32, Fingerprint),
    /// The host knows the client: the pipe is open.
    Answer(u32),
    /// What one end of the pipe says to the other.
    Words(u32, Vec<u8>),
    /// The pipe is closed.
    Over(u32),
    /// The host is not there, or does not know who asks.
    NotThere,
}

/// Bytes that are no message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the other side said something that is no message")]
pub(crate) struct Malformed;

impl Message {
    /// The message with its length before it.
    pub(crate) fn written(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(LENGTH_LEN + MOST_LEN);
        body.extend([0; LENGTH_LEN]);
        match self {
            Self::Here => body.push(HERE),
            Self::Beat => body.push(BEAT),
            Self::Ask(host) => {
                body.push(ASK);
                body.extend(host.as_bytes());
            }
            Self::Asked(visit, client) => {
                body.push(ASKED);
                body.extend(visit.to_le_bytes());
                body.extend(client.as_bytes());
            }
            Self::Answer(visit) => {
                body.push(ANSWER);
                body.extend(visit.to_le_bytes());
            }
            Self::Words(visit, words) => {
                body.push(WORDS);
                body.extend(visit.to_le_bytes());
                body.extend(words);
            }
            Self::Over(visit) => {
                body.push(OVER);
                body.extend(visit.to_le_bytes());
            }
            Self::NotThere => body.push(NOT_THERE),
        }
        let len = u16::try_from(body.len() - LENGTH_LEN).expect("no message is that long");
        body[..LENGTH_LEN].copy_from_slice(&len.to_le_bytes());
        body
    }

    /// The message in `body`, which came after its length.
    pub(crate) fn read(body: &[u8]) -> Result<Self, Malformed> {
        let (kind, rest) = body.split_first().ok_or(Malformed)?;
        let of_a_visit = || {
            let (visit, rest) = rest.split_first_chunk().ok_or(Malformed)?;
            Ok((u32::from_le_bytes(*visit), rest))
        };
        let machine = |bytes: &[u8]| {
            let bytes: [u8; 32] = bytes.try_into().map_err(|_| Malformed)?;
            Ok(Fingerprint::from(bytes))
        };
        let nothing_after = |message, rest: &[u8]| {
            if rest.is_empty() {
                Ok(message)
            } else {
                Err(Malformed)
            }
        };
        match *kind {
            HERE => nothing_after(Self::Here, rest),
            BEAT => nothing_after(Self::Beat, rest),
            NOT_THERE => nothing_after(Self::NotThere, rest),
            ASK => Ok(Self::Ask(machine(rest)?)),
            ASKED => {
                let (visit, client) = of_a_visit()?;
                Ok(Self::Asked(visit, machine(client)?))
            }
            ANSWER => {
                let (visit, rest) = of_a_visit()?;
                nothing_after(Self::Answer(visit), rest)
            }
            WORDS => {
                let (visit, words) = of_a_visit()?;
                if words.is_empty() {
                    return Err(Malformed);
                }
                Ok(Self::Words(visit, words.to_vec()))
            }
            OVER => {
                let (visit, rest) = of_a_visit()?;
                nothing_after(Self::Over(visit), rest)
            }
            _ => Err(Malformed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine() -> Fingerprint {
        Fingerprint::from([0xAB; 32])
    }

    fn every_message() -> [Message; 8] {
        [
            Message::Here,
            Message::Beat,
            Message::Ask(machine()),
            Message::Asked(0x0403_0201, machine()),
            Message::Answer(7),
            Message::Words(7, vec![9; MOST_WORDS]),
            Message::Over(7),
            Message::NotThere,
        ]
    }

    #[test]
    fn a_message_reads_back_as_it_was_written() {
        for message in every_message() {
            let written = message.written();

            let (len, body) = written.split_first_chunk().unwrap();
            assert_eq!(usize::from(u16::from_le_bytes(*len)), body.len());
            assert!(body.len() <= MOST_LEN);
            assert_eq!(Message::read(body), Ok(message));
        }
    }

    #[test]
    fn a_message_is_laid_out_as_the_protocol_document_says() {
        let asked = Message::Asked(0x0403_0201, machine()).written();
        assert_eq!(asked[..7], [37, 0, 0x04, 1, 2, 3, 4]);
        assert_eq!(asked[7..], [0xAB; 32]);
        assert_eq!(Message::Here.written(), [1, 0, 0x01]);
        let words = Message::Words(1, vec![5, 6]).written();
        assert_eq!(words, [7, 0, 0x06, 1, 0, 0, 0, 5, 6]);
    }

    #[test]
    fn what_is_cut_short_or_goes_on_is_no_message() {
        for message in every_message() {
            let written = message.written();
            let body = &written[LENGTH_LEN..];
            // Words may end anywhere after the first.
            if matches!(message, Message::Words(..)) {
                assert_eq!(Message::read(&body[..5]), Err(Malformed));
                continue;
            }
            for len in 0..body.len() {
                assert_eq!(Message::read(&body[..len]), Err(Malformed), "{message:?}");
            }
            let longer = [body, &[0]].concat();
            assert_eq!(Message::read(&longer), Err(Malformed), "{message:?}");
        }
        assert_eq!(Message::read(&[0x09]), Err(Malformed));
    }
}
