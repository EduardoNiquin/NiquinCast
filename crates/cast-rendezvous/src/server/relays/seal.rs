//! The passes that the server gives, which it need not remember.
//!
//! Each holds what the server has to know of whoever comes with it, sealed so
//! that nobody else can read or make one. The key to that is worked out from
//! the identity of the server, so a server that was started anew still takes
//! the passes it gave before, and the streams it carried go on.

use std::net::{IpAddr, SocketAddr};
use std::time::{SystemTime, UNIX_EPOCH};

use cast_identity::{Fingerprint, Identity};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};
use ring::{hkdf, hmac};

use super::{Couple, Side};
use crate::relay::knock::{COOKIE_LEN, Cookie};
use crate::relay::{KEY_LEN, Pass, SEALED_LEN};

/// What the keys are worked out for. Another version of what is in a pass has
/// another name.
const PASSES: &[&[u8]] = &[b"niquincast relay passes 1"];
const COOKIES: &[&[u8]] = &[b"niquincast relay cookies 1"];

/// Seconds for which an address goes on with what it was given: that long at
/// the least, and twice that at the most.
const COOKIE_SECONDS: u64 = 60;

/// Bytes of what is sealed.
const OPEN_LEN: usize = SEALED_LEN - NONCE_LEN - 16;

/// What the server knows of whoever comes with a pass.
#[derive(Clone, PartialEq, Eq)]
pub(in super::super) struct Holder {
    pub(super) couple: Couple,
    /// Counts the times that the two were introduced: a later one is larger.
    pub(super) number: u64,
    pub(super) side: Side,
    pub(super) key: [u8; KEY_LEN],
}

/// Makes passes and reads them.
pub(super) struct Seal {
    passes: LessSafeKey,
    cookies: hmac::Key,
    random: SystemRandom,
}

impl Seal {
    /// That of the server which proves `identity`.
    pub(super) fn of(identity: &Identity) -> Option<Self> {
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, &[]);
        let secret = salt.extract(identity.private_key());
        let passes = secret.expand(PASSES, &CHACHA20_POLY1305).ok()?;
        let cookies = secret.expand(COOKIES, hmac::HMAC_SHA256).ok()?;
        Some(Self {
            passes: LessSafeKey::new(UnboundKey::from(passes)),
            cookies: hmac::Key::from(cookies),
            random: SystemRandom::new(),
        })
    }

    /// The pass of one `side` of `couple`, which was introduced for the
    /// `number`th time, to a relay that lets so many `kilobits` through.
    pub(super) fn pass(
        &self,
        couple: Couple,
        number: u64,
        side: Side,
        kilobits: u32,
    ) -> Option<Pass> {
        let mut key = [0; KEY_LEN];
        self.random.fill(&mut key).ok()?;
        let mut nonce = [0; NONCE_LEN];
        self.random.fill(&mut nonce).ok()?;
        let mut open = Vec::with_capacity(SEALED_LEN);
        open.extend(couple.host.as_bytes());
        open.extend(couple.client.as_bytes());
        open.extend(number.to_le_bytes());
        open.push(match side {
            Side::Host => 0,
            Side::Client => 1,
        });
        open.extend(key);
        let tag = self.passes.seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut open,
        );
        let sealed = [&nonce[..], &open, tag.ok()?.as_ref()].concat();
        Some(Pass {
            kilobits,
            key,
            sealed: sealed.try_into().ok()?,
        })
    }

    /// Whose pass `sealed` is, if this server made it.
    pub(super) fn open(&self, sealed: &[u8; SEALED_LEN]) -> Option<Holder> {
        let (nonce, rest) = sealed.split_first_chunk()?;
        let mut rest: [u8; SEALED_LEN - NONCE_LEN] = rest.try_into().ok()?;
        let nonce = Nonce::assume_unique_for_key(*nonce);
        let open = self.passes.open_in_place(nonce, Aad::empty(), &mut rest);
        let open: &[u8; OPEN_LEN] = (&*open.ok()?).try_into().ok()?;
        let (host, open) = open.split_first_chunk::<32>()?;
        let (client, open) = open.split_first_chunk::<32>()?;
        let (number, open) = open.split_first_chunk()?;
        let (side, key) = open.split_first()?;
        Some(Holder {
            couple: Couple {
                host: Fingerprint::from(*host),
                client: Fingerprint::from(*client),
            },
            number: u64::from_le_bytes(*number),
            side: if *side == 0 { Side::Host } else { Side::Client },
            key: key.try_into().ok()?,
        })
    }

    /// What somebody at `address` has to show to prove that they receive
    /// there.
    pub(super) fn cookie(&self, address: SocketAddr) -> Cookie {
        self.cookie_of(address, now_in_seconds() / COOKIE_SECONDS)
    }

    /// Whether `cookie` was given to `address` of late.
    pub(super) fn is_cookie_of(&self, cookie: Cookie, address: SocketAddr) -> bool {
        let now = now_in_seconds() / COOKIE_SECONDS;
        // Nothing is gained by who finds out by the time how much of a guess
        // was right: whoever may guess holds a pass.
        [now, now.saturating_sub(1)]
            .iter()
            .any(|minute| self.cookie_of(address, *minute) == cookie)
    }

    fn cookie_of(&self, address: SocketAddr, minute: u64) -> Cookie {
        let mut about = minute.to_le_bytes().to_vec();
        about.extend(address.port().to_le_bytes());
        match address.ip() {
            IpAddr::V4(ip) => about.extend(ip.octets()),
            IpAddr::V6(ip) => about.extend(ip.octets()),
        }
        let signature = hmac::sign(&self.cookies, &about);
        let mut cookie = [0; COOKIE_LEN];
        cookie.copy_from_slice(&signature.as_ref()[..COOKIE_LEN]);
        cookie
    }
}

fn now_in_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn couple() -> Couple {
        Couple {
            host: Fingerprint::from([1; 32]),
            client: Fingerprint::from([2; 32]),
        }
    }

    #[test]
    fn a_pass_says_whose_it_is_to_the_server_that_made_it_also_once_it_was_started_anew() {
        let identity = Identity::generate().unwrap();
        let pass = Seal::of(&identity)
            .unwrap()
            .pass(couple(), 9, Side::Client, 20_000);
        let pass = pass.unwrap();

        let anew = Seal::of(&identity).unwrap();
        let holder = anew.open(&pass.sealed).unwrap();

        assert!(holder.couple == couple() && holder.side == Side::Client);
        assert_eq!((holder.number, holder.key), (9, pass.key));
        let another = Seal::of(&Identity::generate().unwrap()).unwrap();
        assert!(another.open(&pass.sealed).is_none());
    }

    #[test]
    fn a_pass_says_nothing_to_whoever_sees_it_and_cannot_be_changed() {
        let seal = Seal::of(&Identity::generate().unwrap()).unwrap();
        let passes = [Side::Host, Side::Host].map(|side| seal.pass(couple(), 9, side, 1).unwrap());

        assert_ne!(passes[0].sealed, passes[1].sealed);
        let shows = |secret: &[u8]| passes[0].sealed.windows(8).any(|part| part == secret);
        assert!(!shows(&[1; 8]) && !shows(&[2; 8]) && !shows(&passes[0].key[..8]));
        for at in 0..SEALED_LEN {
            let mut changed = passes[0].sealed;
            changed[at] ^= 1;
            assert!(seal.open(&changed).is_none(), "{at}");
        }
    }

    #[test]
    fn a_cookie_is_good_for_one_address_and_not_for_ever() {
        let seal = Seal::of(&Identity::generate().unwrap()).unwrap();
        let address: SocketAddr = "192.0.2.1:5000".parse().unwrap();
        let cookie = seal.cookie(address);

        assert!(seal.is_cookie_of(cookie, address));
        for other in ["192.0.2.1:5001", "192.0.2.2:5000", "[2001:db8::1]:5000"] {
            assert!(!seal.is_cookie_of(cookie, other.parse().unwrap()));
        }
        let old = now_in_seconds() / COOKIE_SECONDS - 2;
        assert!(!seal.is_cookie_of(seal.cookie_of(address, old), address));
    }
}
