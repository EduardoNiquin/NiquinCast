//! The H.264 stream a card makes, read for what the encoder does not say of
//! it, and put right where it is not what `docs/protocol.md` promises.
//!
//! Every card's encoder writes its own parameter sets. Some leave out the
//! colours, some do not say that no picture is held back, none allows gaps
//! in the numbers of frames, and some give the sets apart from the
//! keyframes. A client sees the same stream from all of them.

mod bits;
mod parameter_sets;
mod slice;

pub(super) use self::bits::Malformed;
use self::parameter_sets::{Picture, Sequence};
use self::slice::KEYFRAME;

/// The kinds of units that matter here.
const SLICE: u8 = 1;
const SEQUENCE_PARAMETER_SET: u8 = 7;
const PICTURE_PARAMETER_SET: u8 = 8;
/// Says that a frame begins: only first in one.
const DELIMITER: u8 = 9;

/// A stream of H.264 on its way from the encoder to the client.
#[derive(Debug, Default)]
pub(super) struct Stream {
    sequences: Vec<Set<Sequence>>,
    pictures: Vec<Set<Picture>>,
}

/// A parameter set: what was read of it, and the unit as the client gets
/// it, without a start code.
#[derive(Debug)]
struct Set<T> {
    read: T,
    unit: Vec<u8>,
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

impl Stream {
    /// Takes the parameter sets out of `header`, which an encoder may give
    /// apart from its frames.
    pub(super) fn read_header(&mut self, header: &[u8]) -> Result<(), Malformed> {
        for unit in units(header) {
            self.keep(unit.bytes)?;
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
        let units: Vec<Unit<'_>> = units(frame).collect();
        let has = |kind| units.iter().any(|unit| kind_of(unit.bytes) == kind);
        let keyframe = has(KEYFRAME);
        let has_sets = has(SEQUENCE_PARAMETER_SET) && has(PICTURE_PARAMETER_SET);
        let mut lacks_sets = keyframe && !has_sets;

        let mut data = Vec::with_capacity(frame.len() + 128);
        let mut quantizer = None;
        for unit in units {
            let kind = kind_of(unit.bytes);
            if lacks_sets && kind != DELIMITER {
                self.write_sets(&mut data)?;
                lacks_sets = false;
            }
            self.keep(unit.bytes)?;
            match self.sequences.last() {
                // The one just kept.
                Some(set) if kind == SEQUENCE_PARAMETER_SET => write_unit(&mut data, &set.unit),
                _ => {
                    data.extend_from_slice(unit.start_code);
                    data.extend_from_slice(unit.bytes);
                }
            }
            if quantizer.is_none() && matches!(kind, SLICE | KEYFRAME) {
                quantizer = self.quantizer_of(unit.bytes);
            }
        }
        Ok(Finished {
            data,
            keyframe,
            quantizer,
        })
    }

    /// Keeps `unit` if it is a parameter set, in place of the one of the
    /// same number.
    fn keep(&mut self, unit: &[u8]) -> Result<(), Malformed> {
        match kind_of(unit) {
            SEQUENCE_PARAMETER_SET => {
                let (read, unit) = Sequence::read_and_marked(unit)?;
                self.sequences.retain(|set| set.read.id != read.id);
                self.sequences.push(Set { read, unit });
            }
            PICTURE_PARAMETER_SET => {
                let read = Picture::read(unit)?;
                self.pictures.retain(|set| set.read.id != read.id);
                self.pictures.push(Set {
                    read,
                    unit: unit.to_vec(),
                });
            }
            _ => {}
        }
        Ok(())
    }

    /// Writes the parameter sets of the stream, which has to have some.
    fn write_sets(&self, data: &mut Vec<u8>) -> Result<(), Malformed> {
        if self.sequences.is_empty() || self.pictures.is_empty() {
            return Err(Malformed);
        }
        let sequences = self.sequences.iter().map(|set| &set.unit);
        let pictures = self.pictures.iter().map(|set| &set.unit);
        sequences
            .chain(pictures)
            .for_each(|unit| write_unit(data, unit));
        Ok(())
    }

    fn quantizer_of(&self, unit: &[u8]) -> Option<u32> {
        let id = slice::picture_set_of(unit).ok()?;
        let picture = self.pictures.iter().find(|set| set.read.id == id)?.read;
        let sequence = self
            .sequences
            .iter()
            .find(|set| set.read.id == picture.sequence)?;
        slice::quantizer_of(unit, &sequence.read, &picture).ok()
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

/// The kind of `unit`, or zero, which is none, when it is empty.
fn kind_of(unit: &[u8]) -> u8 {
    unit.first().map_or(0, |header| header & 0x1F)
}

fn write_unit(data: &mut Vec<u8>, unit: &[u8]) {
    data.extend_from_slice(&[0, 0, 0, 1]);
    data.extend_from_slice(unit);
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use self::tests::bytes;
