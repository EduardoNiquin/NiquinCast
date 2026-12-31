//! The parameter sets of a stream of HEVC.

mod parameter_sets;
mod reference_set;
mod slice;

use self::parameter_sets::{Picture, Sequence};
use super::bits::Malformed;
use super::{Kind, Set, Sets, SetsKept};

/// Bytes at the start of a unit that say what it is.
const HEADER: usize = 2;

/// The kinds of units that matter here. Those below are slices of pictures
/// that may refer to others.
const FIRST_KEYFRAME: u8 = 16;
const LAST_KEYFRAME: u8 = 21;
/// From here on units are no slices.
const FIRST_OTHER: u8 = 32;
const VIDEO_PARAMETER_SET: u8 = 32;
const SEQUENCE_PARAMETER_SET: u8 = 33;
const PICTURE_PARAMETER_SET: u8 = 34;
const DELIMITER: u8 = 35;

/// The parameter sets a stream has so far.
#[derive(Debug, Default)]
pub(super) struct HevcSets {
    /// What several layers of a stream have in common. Nothing is read of
    /// it, and there is one.
    videos: SetsKept<()>,
    sequences: SetsKept<Sequence>,
    pictures: SetsKept<Picture>,
}

impl Sets for HevcSets {
    fn kind_of(&self, unit: &[u8]) -> Kind {
        match unit
            .first()
            .map_or(FIRST_OTHER + 31, |&header| kind_of(header))
        {
            kind @ (VIDEO_PARAMETER_SET | SEQUENCE_PARAMETER_SET | PICTURE_PARAMETER_SET) => {
                Kind::Set(kind)
            }
            DELIMITER => Kind::Delimiter,
            FIRST_KEYFRAME..=LAST_KEYFRAME => Kind::Keyframe,
            0..FIRST_OTHER => Kind::Slice,
            _ => Kind::Other,
        }
    }

    fn needed(&self) -> &'static [u8] {
        &[
            VIDEO_PARAMETER_SET,
            SEQUENCE_PARAMETER_SET,
            PICTURE_PARAMETER_SET,
        ]
    }

    fn keep(&mut self, kind: u8, unit: &[u8]) -> Result<&[u8], Malformed> {
        match kind {
            VIDEO_PARAMETER_SET => Ok(self.videos.keep(0, (), unit.to_vec())),
            SEQUENCE_PARAMETER_SET => {
                let (read, unit) = Sequence::read_and_marked(unit)?;
                Ok(self.sequences.keep(read.id, read, unit))
            }
            _ => {
                let read = Picture::read(unit)?;
                Ok(self.pictures.keep(read.id, read, unit.to_vec()))
            }
        }
    }

    fn all(&self) -> Option<Vec<&[u8]>> {
        let kept = [
            self.videos.units(),
            self.sequences.units(),
            self.pictures.units(),
        ];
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

/// The kind of a unit that begins with the byte `header`.
const fn kind_of(header: u8) -> u8 {
    header >> 1 & 0x3F
}
