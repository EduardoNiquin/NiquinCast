//! The stream a card makes, read for what the encoder does not say of it,
//! and put right where it is not what `docs/protocol.md` promises.
//!
//! Every card's encoder writes its own parameter sets. Some leave out the
//! colours, some do not say that no picture is held back, in H.264 none
//! allows gaps in the numbers of frames, and some give the sets apart from
//! the keyframes. A client sees the same stream from all of them.
//!
//! What a stream is made of is the same in H.264 and in HEVC. What is in its
//! units is not, and is in a module for each.

mod bits;
mod colours;
mod h264;
mod hevc;

use std::fmt;

use cast_frame::Codec;

pub(super) use self::bits::Malformed;
use self::h264::H264Sets;
use self::hevc::HevcSets;

/// A stream on its way from the encoder to the client.
#[derive(Debug)]
pub(super) struct Stream {
    sets: Box<dyn Sets>,
}

/// A frame as the client gets it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Finished {
    pub(super) data: Vec<u8>,
    /// Whether it refers to no frame before it, and none after it does.
    pub(super) keyframe: bool,
    /// The quantizer its picture starts with. None if its slice says so in
    /// a way that is not read here.
    pub(super) quantizer: Option<u32>,
}

/// What a unit of a stream is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A part of a picture that may refer to others.
    Slice,
    /// A part of a picture that refers to no other, after which nothing
    /// refers to one before it.
    Keyframe,
    /// A parameter set, of which there are several kinds, by the number that
    /// the codec gives this one.
    Set(u8),
    /// Says that a frame begins: only first in one.
    Delimiter,
    Other,
}

/// The parameter sets a stream has so far, as its codec writes them.
trait Sets: fmt::Debug + Send {
    fn kind_of(&self, unit: &[u8]) -> Kind;

    /// The kinds of sets without which nothing is decoded.
    fn needed(&self) -> &'static [u8];

    /// Keeps `unit`, a set of `kind`, in place of the one of the same number,
    /// and returns it as the client gets it: a sequence parameter set says
    /// what this project's streams say.
    fn keep(&mut self, kind: u8, unit: &[u8]) -> Result<&[u8], Malformed>;

    /// All of them as the client gets them, in the order they are sent in.
    /// None while there is none of a kind that is needed.
    fn all(&self) -> Option<Vec<&[u8]>>;

    /// The quantizer that `slice`, the first of a picture, starts with: the
    /// lower, the finer. None if it says so in a way that is not read here.
    fn quantizer_of(&self, slice: &[u8]) -> Option<u32>;
}

/// The parameter sets of one kind, each with a number.
#[derive(Debug)]
struct SetsKept<T>(Vec<Set<T>>);

/// A parameter set: what was read of it, and the unit as the client gets
/// it, without a start code.
#[derive(Debug)]
struct Set<T> {
    id: u32,
    read: T,
    unit: Vec<u8>,
}

impl<T> Default for SetsKept<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> SetsKept<T> {
    /// Keeps the set with the number `id`, of which `read` was read, as the
    /// client gets it, in place of the one of the same number.
    fn keep(&mut self, id: u32, read: T, unit: Vec<u8>) -> &[u8] {
        self.0.retain(|set| set.id != id);
        &self.0.push_mut(Set { id, read, unit }).unit
    }

    fn get(&self, id: u32) -> Option<&Set<T>> {
        self.0.iter().find(|set| set.id == id)
    }

    fn units(&self) -> Vec<&[u8]> {
        self.0.iter().map(|set| &*set.unit).collect()
    }
}

impl Stream {
    /// A stream of `codec`, which is one of video.
    pub(super) fn of(codec: Codec) -> Self {
        let sets: Box<dyn Sets> = match codec {
            Codec::Hevc => Box::new(HevcSets::default()),
            Codec::H264 | Codec::Raw => Box::new(H264Sets::default()),
        };
        Self { sets }
    }

    /// Takes the parameter sets out of `header`, which an encoder may give
    /// apart from its frames.
    pub(super) fn read_header(&mut self, header: &[u8]) -> Result<(), Malformed> {
        for unit in units(header) {
            if let Kind::Set(kind) = self.sets.kind_of(unit.bytes) {
                self.sets.keep(kind, unit.bytes)?;
            }
        }
        Ok(())
    }

    /// Makes `frame`, one picture as the encoder made it with a start code
    /// before each unit, what a client is sent.
    ///
    /// Its sequence parameter sets say what this project's streams say. A
    /// keyframe that came without parameter sets gets those of the stream,
    /// so that it can be decoded without any frame before it.
    pub(super) fn finish(&mut self, frame: &[u8]) -> Result<Finished, Malformed> {
        let units: Vec<(Kind, Unit<'_>)> = units(frame)
            .map(|unit| (self.sets.kind_of(unit.bytes), unit))
            .collect();
        let has = |wanted| units.iter().any(|(kind, _)| *kind == wanted);
        let keyframe = has(Kind::Keyframe);
        let has_sets = self.sets.needed().iter().all(|&kind| has(Kind::Set(kind)));
        let mut lacks_sets = keyframe && !has_sets;

        let mut data = Vec::with_capacity(frame.len() + 128);
        let mut quantizer = None;
        for (kind, unit) in units {
            if lacks_sets && kind != Kind::Delimiter {
                for set in self.sets.all().ok_or(Malformed)? {
                    write_unit(&mut data, set);
                }
                lacks_sets = false;
            }
            if let Kind::Set(kind) = kind {
                write_unit(&mut data, self.sets.keep(kind, unit.bytes)?);
                continue;
            }
            data.extend_from_slice(unit.start_code);
            data.extend_from_slice(unit.bytes);
            if quantizer.is_none() && matches!(kind, Kind::Slice | Kind::Keyframe) {
                quantizer = self.sets.quantizer_of(unit.bytes);
            }
        }
        Ok(Finished {
            data,
            keyframe,
            quantizer,
        })
    }
}

/// A unit of a stream, and the start code before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Unit<'a> {
    start_code: &'a [u8],
    bytes: &'a [u8],
}

/// The units of `stream`, in their order. Each begins after a start code:
/// two zeros and a one, with or without a third zero before them.
fn units(stream: &[u8]) -> impl Iterator<Item = Unit<'_>> {
    let mut rest = start_code_in(stream).map_or(&[][..], |(at, _)| &stream[at..]);
    std::iter::from_fn(move || {
        let (_, len) = start_code_in(rest)?;
        let (start_code, after) = rest.split_at(len);
        let end = start_code_in(after).map_or(after.len(), |(at, _)| at);
        let (bytes, next) = after.split_at(end);
        rest = next;
        Some(Unit { start_code, bytes })
    })
}

/// Where the first start code in `bytes` is, and how long.
fn start_code_in(bytes: &[u8]) -> Option<(usize, usize)> {
    let at = bytes.windows(3).position(|window| window == [0, 0, 1])?;
    Some(if at > 0 && bytes[at - 1] == 0 {
        (at - 1, 4)
    } else {
        (at, 3)
    })
}

fn write_unit(data: &mut Vec<u8>, unit: &[u8]) {
    data.extend_from_slice(&[0, 0, 0, 1]);
    data.extend_from_slice(unit);
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use self::tests::bytes;
