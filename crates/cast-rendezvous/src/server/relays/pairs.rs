//! Which machines there are at the relay, who of them belongs with whom, and
//! where each is.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use cast_core::allowance::Allowance;
use tokio::sync::mpsc;

use super::seal::Holder;
use super::{Couple, Side};
use crate::relay::KEY_LEN;

/// How long a machine may be silent, or not have come yet, before the two lose
/// their place. A connection between them that nothing came by for a third of
/// it is over.
const SILENCE: Duration = Duration::from_secs(15);

/// For how long after its start the server takes in two that it has not
/// introduced since. They were at the relay before it, and look for it again
/// for some seconds. After that whoever has an old pass has nothing to come
/// back to.
const COMING_BACK: Duration = Duration::from_mins(1);

/// How far ahead of its rate a machine may run. Each keeps to the rate by
/// itself with less room, so that only one that does not is held to it here.
const ROOM: Duration = Duration::from_millis(500);

/// Those at the relay.
#[derive(Debug)]
pub(super) struct Pairs {
    /// How many there may be.
    most: usize,
    /// Bytes a second that each machine may send.
    rate: u64,
    started: Instant,
    by_couple: HashMap<Couple, Pair>,
    /// Whoever is at an address.
    by_address: HashMap<SocketAddr, Entry>,
    /// Numbers the entries.
    next_entry: u64,
}

/// Two that were introduced.
#[derive(Debug)]
struct Pair {
    number: u64,
    sides: [AtTheRelay; 2],
}

/// What is known of one machine of a pair.
#[derive(Debug)]
struct AtTheRelay {
    /// Where it is, and since which entry, once it has come.
    end: Option<(u64, End)>,
    /// When it last said something, or was given its pass.
    heard_at: Instant,
    allowance: Allowance,
}

/// Where a machine is reached.
#[derive(Debug, Clone)]
pub(super) enum End {
    /// By UDP, at an address where it has shown that it receives.
    Udp(SocketAddr, [u8; KEY_LEN]),
    /// By TCP, over a connection whose task empties this.
    Tcp(mpsc::Sender<ToEnd>),
}

/// What the task of a connection is given for the machine at its end.
#[derive(Debug)]
pub(super) enum ToEnd {
    /// The other machine is there too.
    Ready,
    /// A datagram of it, which came then.
    Datagram(Instant, Bytes),
    /// Nothing more is passed on.
    Closed,
}

/// A machine that has come, as long as no newer one took its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Entry {
    couple: Couple,
    side: Side,
    number: u64,
}

/// What came of a machine that shows its pass.
#[derive(Debug)]
pub(super) struct Entered {
    pub(super) entry: Entry,
    /// The other machine, if it is there.
    pub(super) other: Option<End>,
    /// Whether it was here already, where it is.
    pub(super) again: bool,
}

impl Pairs {
    pub(super) fn new(most: usize, rate: u64, now: Instant) -> Self {
        Self {
            most,
            rate,
            started: now,
            by_couple: HashMap::new(),
            by_address: HashMap::new(),
            next_entry: 0,
        }
    }

    /// How many there are.
    pub(super) fn len(&self) -> usize {
        self.by_couple.len()
    }

    /// Keeps a place for `couple`, which was introduced at `now`, if there is
    /// one. If they have one already it is for them as they come now, and no
    /// longer as they were. Returns by which number their passes are known.
    pub(super) fn introduce(&mut self, couple: Couple, now: Instant) -> Option<u64> {
        let before = self.by_couple.get(&couple).map(|pair| pair.number);
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let number = u64::try_from(since.as_millis()).unwrap_or(u64::MAX);
        let number = before.map_or(number, |before| number.max(before + 1));
        self.place(couple, number, now).then_some(number)
    }

    /// Gives a place to `couple` by `number`, if there is one or they have it.
    fn place(&mut self, couple: Couple, number: u64, now: Instant) -> bool {
        self.remove(couple);
        self.forget_the_silent(now);
        if self.by_couple.len() >= self.most {
            return false;
        }
        let sides = [(); 2].map(|()| AtTheRelay {
            end: None,
            heard_at: now,
            allowance: Allowance::new(self.rate, ROOM, now),
        });
        self.by_couple.insert(couple, Pair { number, sides });
        true
    }

    /// Takes in the `holder` of a pass, who is at `end`. Returns nothing if the
    /// pass is good no longer.
    pub(super) fn enter(&mut self, holder: &Holder, end: End, now: Instant) -> Option<Entered> {
        let Holder { couple, side, .. } = *holder;
        let known = self.by_couple.get(&couple).map(|pair| pair.number);
        let comes_back = now.saturating_duration_since(self.started) < COMING_BACK;
        match known {
            Some(number) if number == holder.number => {}
            Some(number) if number > holder.number => return None,
            _ if !comes_back || !self.place(couple, holder.number, now) => return None,
            _ => {}
        }
        let number = self.next_entry;
        let pair = self.by_couple.get_mut(&couple)?;
        let other = pair.sides[side.other().index()].end.as_ref();
        let other = other.map(|(_, end)| end.clone());
        let own = &mut pair.sides[side.index()];
        own.heard_at = now;
        if let (Some((number, End::Udp(before, _))), End::Udp(address, _)) = (&own.end, &end)
            && before == address
        {
            let entry = Entry {
                couple,
                side,
                number: *number,
            };
            return Some(Entered {
                entry,
                other,
                again: true,
            });
        }

        self.next_entry += 1;
        let entry = Entry {
            couple,
            side,
            number,
        };
        if let End::Udp(address, _) = end {
            self.by_address.insert(address, entry);
        }
        if let Some((_, End::Udp(before, _))) = own.end.replace((number, end)) {
            self.by_address.remove(&before);
        }
        Some(Entered {
            entry,
            other,
            again: false,
        })
    }

    /// Whoever is at `address`.
    pub(super) fn at(&self, address: SocketAddr) -> Option<Entry> {
        self.by_address.get(&address).copied()
    }

    /// Where a datagram of `len` bytes goes that `entry` sent, if it may, and
    /// anybody is there.
    pub(super) fn way_from(&mut self, entry: Entry, len: usize, now: Instant) -> Option<&End> {
        let pair = self.by_couple.get_mut(&entry.couple)?;
        let own = &mut pair.sides[entry.side.index()];
        if own.end.as_ref()?.0 != entry.number {
            return None;
        }
        own.heard_at = now;
        own.allowance.take(len, now).ok()?;
        let other = pair.sides[entry.side.other().index()].end.as_ref();
        other.map(|(_, end)| end)
    }

    /// Takes note that `entry` has left, and with it both. Returns where the
    /// other one is, which has nobody to talk to any more.
    pub(super) fn leave(&mut self, entry: Entry) -> Option<End> {
        if !self.is_there(entry) {
            return None;
        }
        let mut sides = self.remove(entry.couple)?.sides;
        let (_, end) = sides[entry.side.other().index()].end.take()?;
        Some(end)
    }

    /// Takes note that the connection of `entry` broke. It may come back.
    pub(super) fn broke(&mut self, entry: Entry) {
        if self.is_there(entry)
            && let Some(pair) = self.by_couple.get_mut(&entry.couple)
        {
            pair.sides[entry.side.index()].end = None;
        }
    }

    fn is_there(&self, entry: Entry) -> bool {
        self.by_couple.get(&entry.couple).is_some_and(|pair| {
            let end = pair.sides[entry.side.index()].end.as_ref();
            end.is_some_and(|(number, _)| *number == entry.number)
        })
    }

    /// Gives back the places of those of whom one has said nothing for long.
    pub(super) fn forget_the_silent(&mut self, now: Instant) {
        let is_silent = |side: &AtTheRelay| now.saturating_duration_since(side.heard_at) >= SILENCE;
        let silent: Vec<Couple> = self
            .by_couple
            .iter()
            .filter(|(_, pair)| pair.sides.iter().any(is_silent))
            .map(|(couple, _)| *couple)
            .collect();
        for couple in silent {
            self.remove(couple);
        }
    }

    /// Sends everybody away. Returns where they were.
    pub(super) fn close(&mut self) -> Vec<End> {
        self.by_address.clear();
        let sides = self.by_couple.drain().flat_map(|(_, pair)| pair.sides);
        sides.filter_map(|side| Some(side.end?.1)).collect()
    }

    fn remove(&mut self, couple: Couple) -> Option<Pair> {
        let pair = self.by_couple.remove(&couple)?;
        for side in &pair.sides {
            if let Some((_, End::Udp(address, _))) = &side.end {
                self.by_address.remove(address);
            }
        }
        Some(pair)
    }
}

#[cfg(test)]
mod tests;
