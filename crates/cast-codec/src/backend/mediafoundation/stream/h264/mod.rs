//! The parameter sets of a stream of H.264.

mod parameter_sets;
mod slice;

use self::parameter_sets::{Picture, Sequence};
use super::bits::Malformed;
use super::{Kind, Set, Sets, SetsKept};

/// Bytes at the start of a unit that say what it is.
const HEADER: usize = 1;

/// The kinds of units that matter here.
const SLICE: u8 = 1;
const KEYFRAME: u8 = slice::KEYFRAME;
const SEQUENCE_PARAMETER_SET: u8 = 7;
const PICTURE_PARAMETER_SET: u8 = 8;
const DELIMITER: u8 = 9;

/// The parameter sets a stream has so far.
#[derive(Debug, Default)]
pub(super) struct H264Sets {
    sequences: SetsKept<Sequence>,
    pictures: SetsKept<Picture>,
}

impl Sets for H264Sets {
    fn kind_of(&self, unit: &[u8]) -> Kind {
        match unit.first().map_or(0, |header| header & 0x1F) {
            SLICE => Kind::Slice,
            KEYFRAME => Kind::Keyframe,
            kind @ (SEQUENCE_PARAMETER_SET | PICTURE_PARAMETER_SET) => Kind::Set(kind),
            DELIMITER => Kind::Delimiter,
            _ => Kind::Other,
        }
    }

    fn needed(&self) -> &'static [u8] {
        &[SEQUENCE_PARAMETER_SET, PICTURE_PARAMETER_SET]
    }

    fn keep(&mut self, kind: u8, unit: &[u8]) -> Result<&[u8], Malformed> {
        if kind == SEQUENCE_PARAMETER_SET {
            let (read, unit) = Sequence::read_and_marked(unit)?;
            Ok(self.sequences.keep(read.id, read, unit))
        } else {
            let read = Picture::read(unit)?;
            Ok(self.pictures.keep(read.id, read, unit.to_vec()))
        }
    }

    fn all(&self) -> Option<Vec<&[u8]>> {
        let kept = [self.sequences.units(), self.pictures.units()];
        let is_whole = kept.iter().all(|units| !units.is_empty());
        is_whole.then(|| kept.concat())
    }

    fn quantizer_of(&self, slice: &[u8]) -> Option<u32> {
        let id = slice::picture_set_of(slice).ok()?;
        let Set { read: picture, .. } = self.pictures.get(id)?;
        let Set { read: sequence, .. } = self.sequences.get(picture.sequence)?;
        slice::quantizer_of(slice, sequence, picture).ok()
    }
}
