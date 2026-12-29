//! What a machine and the relay say to each other by UDP, in datagrams of
//! their own between those that are passed on.
//!
//! Each is signed with the key of the pass, which nobody else has. So the relay
//! says nothing to whoever has no pass, and what somebody else says in its
//! name counts for nothing.

use ring::hmac;

use super::pass::{KEY_LEN, SEALED_LEN};

/// What such a datagram begins with. Those of QUIC may begin with anything
/// once a connection stands, and one in 2^64 with this: it is lost.
const MARK: [u8; 8] = *b"\0nqrelay";

/// Bytes of what proves that somebody receives at the address they name.
pub(crate) const COOKIE_LEN: usize = 16;

/// What the relay gives to an address, to be shown from there.
pub(crate) type Cookie = [u8; COOKIE_LEN];

/// Bytes of a signature.
const SIGNATURE_LEN: usize = 32;

const ENTER: u8 = 0x01;
const LEAVE: u8 = 0x02;
const SHOW: u8 = 0x03;
const WAIT: u8 = 0x04;
const READY: u8 = 0x05;
const CLOSED: u8 = 0x06;

/// Bytes of the count of a knock.
const COUNT_LEN: usize = 8;

/// Bytes of a [`Knock`].
pub(crate) const KNOCK_LEN: usize =
    MARK.len() + 1 + COUNT_LEN + SEALED_LEN + COOKIE_LEN + SIGNATURE_LEN;

/// What a machine wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wish {
    /// To have its datagrams passed on, from the address this comes from.
    Enter,
    /// Not to any more.
    Leave,
}

/// What a machine says to the relay.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Knock<'a> {
    pub(crate) wish: Wish,
    /// Larger than that of any the machine said before with this pass. So what
    /// somebody records and says again counts for nothing.
    pub(crate) count: u64,
    pub(crate) sealed: &'a [u8; SEALED_LEN],
    /// What the relay last gave this address, or nothing but zeros.
    pub(crate) cookie: Cookie,
    /// All of it that is signed, and the signature.
    signed: &'a [u8],
    signature: &'a [u8],
}

/// What the relay says to a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    /// To come again with this, which shows that it receives where it says.
    Show(Cookie),
    /// The other machine is not there yet.
    Wait,
    /// Both are there.
    Ready,
    /// Nothing is passed on for these two any more.
    Closed,
}

/// Whether `datagram` is one of these, and not one to be passed on.
pub(crate) fn is_one(datagram: &[u8]) -> bool {
    datagram.starts_with(&MARK)
}

impl<'a> Knock<'a> {
    /// A datagram that says this, signed with `key`.
    pub(crate) fn write(
        wish: Wish,
        count: u64,
        sealed: &[u8; SEALED_LEN],
        cookie: &Cookie,
        key: &[u8; KEY_LEN],
    ) -> Vec<u8> {
        let kind = match wish {
            Wish::Enter => ENTER,
            Wish::Leave => LEAVE,
        };
        let count = count.to_le_bytes();
        signed([&MARK[..], &[kind], &count, sealed, cookie].concat(), key)
    }

    /// What `datagram` says, by whoever [signed](Self::is_signed_with) it.
    pub(crate) fn read(datagram: &'a [u8]) -> Option<Self> {
        if datagram.len() != KNOCK_LEN {
            return None;
        }
        let (signed, signature) = datagram.split_at(KNOCK_LEN - SIGNATURE_LEN);
        let (kind, rest) = signed.strip_prefix(&MARK)?.split_first()?;
        let wish = match *kind {
            ENTER => Wish::Enter,
            LEAVE => Wish::Leave,
            _ => return None,
        };
        let (count, rest) = rest.split_first_chunk()?;
        let (sealed, cookie) = rest.split_first_chunk()?;
        Some(Self {
            wish,
            count: u64::from_le_bytes(*count),
            sealed,
            cookie: cookie.try_into().ok()?,
            signed,
            signature,
        })
    }

    /// Whether it was signed with `key`.
    pub(crate) fn is_signed_with(&self, key: &[u8; KEY_LEN]) -> bool {
        is_signature(self.signature, self.signed, key)
    }
}

impl Reply {
    /// A datagram that says this, signed with `key`.
    pub(crate) fn write(self, key: &[u8; KEY_LEN]) -> Vec<u8> {
        let mut bytes = MARK.to_vec();
        match self {
            Self::Show(cookie) => {
                bytes.push(SHOW);
                bytes.extend(cookie);
            }
            Self::Wait => bytes.push(WAIT),
            Self::Ready => bytes.push(READY),
            Self::Closed => bytes.push(CLOSED),
        }
        signed(bytes, key)
    }

    /// What `datagram` says, if it was signed with `key`.
    pub(crate) fn read(datagram: &[u8], key: &[u8; KEY_LEN]) -> Option<Self> {
        let (signed, signature) = datagram.split_last_chunk::<SIGNATURE_LEN>()?;
        let (kind, rest) = signed.strip_prefix(&MARK)?.split_first()?;
        let reply = match (*kind, rest) {
            (SHOW, cookie) => Self::Show(cookie.try_into().ok()?),
            (WAIT, []) => Self::Wait,
            (READY, []) => Self::Ready,
            (CLOSED, []) => Self::Closed,
            _ => return None,
        };
        is_signature(signature, signed, key).then_some(reply)
    }
}

fn signed(mut bytes: Vec<u8>, key: &[u8; KEY_LEN]) -> Vec<u8> {
    let signature = hmac::sign(&hmac_key(key), &bytes);
    bytes.extend(signature.as_ref());
    bytes
}

fn is_signature(signature: &[u8], bytes: &[u8], key: &[u8; KEY_LEN]) -> bool {
    hmac::verify(&hmac_key(key), bytes, signature).is_ok()
}

fn hmac_key(key: &[u8; KEY_LEN]) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, key)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; KEY_LEN] = [7; KEY_LEN];
    const SEALED: [u8; SEALED_LEN] = [9; SEALED_LEN];
    const COOKIE: Cookie = [3; COOKIE_LEN];

    #[test]
    fn a_knock_reads_back_as_it_was_written_and_says_who_signed_it() {
        for wish in [Wish::Enter, Wish::Leave] {
            let written = Knock::write(wish, 5, &SEALED, &COOKIE, &KEY);

            assert!(is_one(&written));
            let knock = Knock::read(&written).unwrap();
            assert_eq!((knock.wish, knock.count), (wish, 5));
            assert_eq!(knock.cookie, COOKIE);
            assert_eq!(knock.sealed, &SEALED);
            assert!(knock.is_signed_with(&KEY));
            assert!(!knock.is_signed_with(&[8; KEY_LEN]));
        }
    }

    #[test]
    fn what_was_changed_or_cut_is_not_signed() {
        let written = Knock::write(Wish::Enter, 5, &SEALED, &COOKIE, &KEY);
        for at in 0..written.len() {
            let mut changed = written.clone();
            changed[at] ^= 1;
            assert!(!Knock::read(&changed).is_some_and(|knock| knock.is_signed_with(&KEY)));
            assert!(Knock::read(&written[..at]).is_none());
        }

        let written = Reply::Show(COOKIE).write(&KEY);
        for at in 0..written.len() {
            let mut changed = written.clone();
            changed[at] ^= 1;
            assert_eq!(Reply::read(&changed, &KEY), None);
            assert_eq!(Reply::read(&written[..at], &KEY), None);
        }
    }

    #[test]
    fn a_reply_reads_back_as_it_was_written_and_is_shorter_than_what_it_answers() {
        for reply in [
            Reply::Show(COOKIE),
            Reply::Wait,
            Reply::Ready,
            Reply::Closed,
        ] {
            let written = reply.write(&KEY);
            assert!(is_one(&written) && written.len() < KNOCK_LEN / 3);
            assert_eq!(Reply::read(&written, &KEY), Some(reply));
            assert_eq!(Reply::read(&written, &[8; KEY_LEN]), None);
        }
    }

    #[test]
    fn it_is_laid_out_as_the_protocol_document_says() {
        let written = Knock::write(Wish::Enter, 0x0102, &SEALED, &COOKIE, &KEY);
        assert_eq!(written.len(), 198);
        assert_eq!(written[..9], *b"\0nqrelay\x01");
        assert_eq!(written[9..17], [2, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(written[17..150], SEALED);
        assert_eq!(written[150..166], COOKIE);
        let signature = hmac::sign(&hmac_key(&KEY), &written[..166]);
        assert_eq!(written[166..], *signature.as_ref());
        assert_eq!(Reply::Ready.write(&KEY)[..9], *b"\0nqrelay\x05");
        assert_eq!(Reply::Ready.write(&KEY).len(), 41);
    }
}
