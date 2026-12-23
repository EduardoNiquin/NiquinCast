//! How an unreliable message is cut into the datagrams it travels in, and
//! put together again from enough of them.
//!
//! A message is cut into fragments of equal size, the data, and an erasure
//! code adds parity fragments of the same size: any of them, as many as
//! there are data fragments, rebuild the message. Nothing lost is sent
//! again, so the parity is how a message that lost some of its datagrams
//! still arrives, at once. How much parity a message gets follows from the
//! share of its packets the connection is seen to lose (ADR 0030), and from
//! how many of them it loses in a row (ADR 0040).
//!
//! The code is Reed-Solomon over GF(2^16) as Leopard-RS computes it, in
//! the implementation of `reed-solomon-simd`: one code covers every
//! fragment of a message, up to tens of thousands of them, so that a burst
//! of losses anywhere in a message costs no more than the same number of
//! losses spread over it.

use bytes::Bytes;
use reed_solomon_simd::{ReedSolomonDecoder, ReedSolomonEncoder};

use super::fragment::{HEADER_LEN, Header};
use super::loss::Losses;

/// The share of messages the parity is sized to leave short, on a path that
/// loses as it was seen to: one in a hundred. Those its receiver asks for
/// again, which costs them a round trip; one in ten thousand cost about
/// half as much again on the wire at 1 to 2% of losses that fell apart and
/// kept no frame sooner (ADR 0030).
const TARGET_FAILURE: f64 = 1e-2;

/// The most of its packets a connection is taken to lose, whatever it
/// measures. Beyond it the congestion controller has long backed off, and
/// parity would take most of what is left.
const LOSS_CEILING: f64 = 0.25;

/// The most parity fragments a message gets for each of its data
/// fragments. A message of one datagram survives the loss of three of its
/// four copies; a receiver refuses more, which would cost it memory and
/// work for nothing.
const MOST_PARITY_PER_DATA: usize = 1;

/// The most fragments a message may be cut into, data and parity: the
/// numbers in the header of a fragment are 16 bits wide.
const MOST_FRAGMENTS: usize = u16::MAX as usize;

/// The longest run of losses parity is sized for, in packets: longer ones
/// get the most parity there is all the same.
const MOST_RUN: f64 = 1_024.0;

/// How a message is cut: into `data` fragments of `shard` bytes, the last
/// one filled with zeros past the end of the message, and `parity` more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shape {
    /// The length of the message.
    pub(super) len: usize,
    /// Fragments that carry the message.
    pub(super) data: usize,
    /// Fragments that carry parity.
    pub(super) parity: usize,
    /// Bytes of each fragment, data or parity, after its header.
    pub(super) shard: usize,
}

impl Shape {
    /// How a message of `len` bytes is cut into fragments that carry at
    /// most `room` bytes each after their header, with the parity that
    /// `parity` asks for a number of data fragments, or as much of it as
    /// the code allows.
    ///
    /// None if the message needs more fragments than a header can number.
    pub(super) fn cut(
        len: usize,
        room: usize,
        parity: impl FnOnce(usize) -> usize,
    ) -> Option<Self> {
        // The code works on shards of an even number of bytes.
        let room = room & !1;
        if room < 2 {
            return None;
        }
        let data = len.div_ceil(room).max(1);
        if data > MOST_FRAGMENTS {
            return None;
        }
        // As equal as they can be: the last fragment is not a sliver.
        let shard = even(len.div_ceil(data).max(2));
        let mut parity = parity(data)
            .min(MOST_PARITY_PER_DATA.saturating_mul(data))
            .min(MOST_FRAGMENTS - data);
        while parity > 0 && !ReedSolomonEncoder::supports(data, parity) {
            parity /= 2;
        }
        Some(Self {
            len,
            data,
            parity,
            shard,
        })
    }

    /// The shape a fragment with `header` and a payload of `shard` bytes
    /// says its message has, if it is one a sender of this mapping makes.
    pub(super) fn of(header: Header, shard: usize) -> Option<Self> {
        let shape = Self {
            len: usize::try_from(header.len).ok()?,
            data: usize::from(header.data),
            parity: usize::from(header.parity),
            shard,
        };
        let total = shape.data.checked_add(shape.parity)?;
        let padded = shape.data.checked_mul(shape.shard)?;
        let sound = shape.data >= 1
            && shape.shard >= 2
            && shape.shard.is_multiple_of(2)
            && total <= MOST_FRAGMENTS
            && usize::from(header.index) < total
            // The fragments hold the message and no more than a little
            // padding each: a sender cannot make a receiver hold and
            // decode more than the length it announces.
            && shape.len <= padded
            && padded <= shape.len.saturating_add(2 * shape.data)
            && shape.parity <= MOST_PARITY_PER_DATA * shape.data
            && (shape.parity == 0 || ReedSolomonDecoder::supports(shape.data, shape.parity));
        sound.then_some(shape)
    }

    /// Every fragment there is of a message of this shape.
    pub(super) fn total(self) -> usize {
        self.data + self.parity
    }

    /// The bytes of datagrams the message takes, headers included.
    pub(super) fn wire_len(self) -> usize {
        self.total() * (HEADER_LEN + self.shard)
    }
}

/// The parity fragments a message of `data` fragments gets on a path that
/// loses `losses`: the fewest with which it is left short no more often
/// than [`TARGET_FAILURE`], were losses runs of the length the path is seen
/// to lose in, at independent places (ADR 0040).
///
/// Where losses come in runs, parity covers a number of whole runs: a run
/// costs a message as many of its fragments as are in the run, and fewer
/// in a row than that save nothing, nor do a few more of parity. Where they
/// fall apart, a run is one packet. A message whose parity cannot cover a
/// whole run gets the parity of losses that fall apart: as much parity as
/// data would double it on the wire, and over a link it fills, the parity
/// of its small frames took frames from the stream (ADR 0040).
pub(super) fn parity_for(data: usize, losses: Losses) -> usize {
    let Losses { share, run } = losses;
    // Also no parity for a loss that is not a number.
    if share.is_nan() || share <= 0.0 || data == 0 {
        return 0;
    }
    let loss = share.min(LOSS_CEILING);
    let most = MOST_PARITY_PER_DATA.saturating_mul(data);
    let run = match packets_in_a_run(run) {
        run if run > most => 1,
        run => run,
    };
    let covered = |runs: usize| failure(data + runs * run, runs, run, loss) <= TARGET_FAILURE;
    let most_runs = most / run;
    if !covered(most_runs) {
        return most;
    }
    // The chance of failure falls as runs are covered: the fewest that are
    // enough, by halving the range in which it lies.
    let (mut short, mut enough) = (0, most_runs);
    while short < enough {
        let middle = short + (enough - short) / 2;
        if covered(middle) {
            enough = middle;
        } else {
            short = middle + 1;
        }
    }
    enough * run
}

/// The chance that a message of `fragments`, on a path that loses `loss`
/// of its packets in runs of `run` that begin at independent places, meets
/// more than `runs` of them.
///
/// A run begins at a packet with the chance `loss / run`, and one that
/// begins up to `run - 1` packets before the message reaches into it. Each
/// is taken to cost the message `run` fragments, as one that falls within
/// it does. In runs of one, this is the chance that more than `runs` of
/// the fragments are lost, each with the chance `loss`.
fn failure(fragments: usize, runs: usize, run: usize, loss: f64) -> f64 {
    let count = |n: usize| f64::from(u32::try_from(n).unwrap_or(u32::MAX));
    more_than(fragments + run - 1, runs, loss / count(run))
}

/// The chance that more than `most` of `trials` happen, each with the
/// chance `chance` and independently of the others.
fn more_than(trials: usize, most: usize, chance: f64) -> f64 {
    let total = trials;
    let first = most + 1;
    if first > total {
        return 0.0;
    }
    let count = |n: usize| f64::from(u32::try_from(n).unwrap_or(u32::MAX));
    // From the expected number on, the chance of one more is smaller each
    // time; below it, more than `most` is all but certain.
    if count(first) <= count(total) * chance {
        return 1.0;
    }
    let ratio = chance / (1.0 - chance);
    // The chance of exactly `first`, through logarithms: the factors on
    // their own overflow or vanish.
    let ln_choose: f64 = (0..first)
        .map(|taken| (count(total - taken) / count(taken + 1)).ln())
        .sum();
    let mut term =
        (ln_choose + count(first) * chance.ln() + count(total - first) * (-chance).ln_1p()).exp();
    let mut sum = 0.0;
    let mut happened = first;
    while term > 0.0 && term > sum * 1e-12 {
        sum += term;
        if happened == total {
            break;
        }
        term *= count(total - happened) / count(happened + 1) * ratio;
        happened += 1;
    }
    sum
}

/// Cuts messages into the datagrams they travel in.
#[derive(Default)]
pub(super) struct Encoder {
    /// Kept from one message to the next: it keeps the memory it works in.
    parity: Option<ReedSolomonEncoder>,
}

impl Encoder {
    /// The datagrams of `message`, the message numbered `number`, cut to
    /// `shape`: its data fragments in order, then its parity.
    pub(super) fn fragments(&mut self, number: u32, message: &[u8], shape: Shape) -> Vec<Bytes> {
        let header = |index: usize| Header {
            message: number,
            len: u32::try_from(shape.len).expect("a message is no longer than 64 MiB"),
            data: u16::try_from(shape.data).expect("a shape numbers its fragments in 16 bits"),
            parity: u16::try_from(shape.parity).expect("a shape numbers its fragments in 16 bits"),
            index: u16::try_from(index).expect("a shape numbers its fragments in 16 bits"),
        };
        let mut datagrams: Vec<Vec<u8>> = Vec::with_capacity(shape.total());
        for index in 0..shape.data {
            let start = (index * shape.shard).min(message.len());
            let end = (start + shape.shard).min(message.len());
            let mut datagram = Vec::with_capacity(HEADER_LEN + shape.shard);
            header(index).write(&mut datagram);
            datagram.extend_from_slice(&message[start..end]);
            datagram.resize(HEADER_LEN + shape.shard, 0);
            datagrams.push(datagram);
        }
        if shape.parity > 0 {
            let encoder = match &mut self.parity {
                Some(encoder) => {
                    encoder
                        .reset(shape.data, shape.parity, shape.shard)
                        .expect("a shape is one the code supports");
                    encoder
                }
                None => self.parity.insert(
                    ReedSolomonEncoder::new(shape.data, shape.parity, shape.shard)
                        .expect("a shape is one the code supports"),
                ),
            };
            for datagram in &datagrams {
                encoder
                    .add_original_shard(&datagram[HEADER_LEN..])
                    .expect("as many shards of the size the shape says");
            }
            let parity = encoder.encode().expect("every data shard was added");
            for (index, recovery) in (shape.data..).zip(parity.recovery_iter()) {
                let mut datagram = Vec::with_capacity(HEADER_LEN + shape.shard);
                header(index).write(&mut datagram);
                datagram.extend_from_slice(recovery);
                datagrams.push(datagram);
            }
        }
        datagrams.into_iter().map(Bytes::from).collect()
    }
}

/// Computes the tables the code works with, which takes a few
/// milliseconds once in the life of a process, so that the first message
/// that needs them does not wait for them.
pub(super) fn warm_up() {
    let shape = Shape::cut(2, 2, |_| 1).expect("two bytes fit in a fragment");
    let _ = Encoder::default().fragments(0, &[0, 0], shape);
}

/// The message of `shape` that `fragments` carry, as many as it has data
/// fragments and each a different one: the payloads after their headers,
/// with their places. In memory with `tailroom` bytes to spare after it.
///
/// None if the code cannot rebuild it from them, which a sender of this
/// mapping never makes happen.
pub(super) fn rebuild(
    shape: Shape,
    fragments: &[(usize, Bytes)],
    tailroom: usize,
) -> Option<Vec<u8>> {
    let mut data: Vec<Option<&[u8]>> = vec![None; shape.data];
    for (index, payload) in fragments {
        if let Some(place) = data.get_mut(*index) {
            *place = Some(payload);
        }
    }

    let missing = data.iter().any(Option::is_none);
    let mut decoder = None;
    if missing {
        let mut code = ReedSolomonDecoder::new(shape.data, shape.parity, shape.shard).ok()?;
        for (index, payload) in fragments {
            match index.checked_sub(shape.data) {
                None => code.add_original_shard(*index, payload).ok()?,
                Some(parity) => code.add_recovery_shard(parity, payload).ok()?,
            }
        }
        decoder = Some(code);
    }
    let restored = match &mut decoder {
        Some(code) => Some(code.decode().ok()?),
        None => None,
    };

    let mut message = Vec::with_capacity(shape.len.saturating_add(tailroom));
    for (index, piece) in data.iter().enumerate() {
        let piece = match piece {
            Some(piece) => *piece,
            None => restored.as_ref()?.restored_original(index)?,
        };
        let left = shape.len - message.len();
        message.extend_from_slice(&piece[..left.min(shape.shard)]);
    }
    Some(message)
}

/// The whole number of packets nearest to a run of `run`, from one to
/// [`MOST_RUN`]; one for a run that is not a number.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the run is rounded and kept between 1 and MOST_RUN first"
)]
fn packets_in_a_run(run: f64) -> usize {
    if run >= 1.5 {
        run.round().min(MOST_RUN) as usize
    } else {
        1
    }
}

/// `bytes` rounded up to an even number.
const fn even(bytes: usize) -> usize {
    bytes + bytes % 2
}

#[cfg(test)]
mod tests;
