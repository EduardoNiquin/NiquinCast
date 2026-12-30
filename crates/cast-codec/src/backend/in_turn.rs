//! Several decoders of one codec, of which the next goes on where one gives
//! up.
//!
//! A card says which codecs it decodes, and may still not take a stream: for
//! its size, or for want of memory. A frame that fails says little, as it may
//! depend on one that was lost, and the client asks for a keyframe. A
//! keyframe depends on nothing: one that fails would end the stream
//! (ADR 0066).

use cast_frame::{Codec, EncodedFrame, Frame};

use crate::{CodecError, Decoder};

/// Decodes with one decoder until it fails on a keyframe, and with the next
/// from that keyframe on.
pub(super) struct InTurn {
    decoding: Box<dyn Decoder>,
    /// Those that wait their turn, the next one last.
    waiting: Vec<Box<dyn Decoder>>,
}

impl InTurn {
    /// Decodes with the first of `decoders`, which are all of one codec,
    /// most wanted first. None if there are none.
    pub(super) fn of(mut decoders: Vec<Box<dyn Decoder>>) -> Option<Self> {
        decoders.reverse();
        Some(Self {
            decoding: decoders.pop()?,
            waiting: decoders,
        })
    }
}

impl Decoder for InTurn {
    fn codec(&self) -> Codec {
        self.decoding.codec()
    }

    /// Those that wait have nothing to let go of.
    fn begin_anew(&mut self) {
        self.decoding.begin_anew();
    }

    /// A keyframe is copied while another decoder could still need it, which
    /// costs little: there are few.
    fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
        while frame.keyframe
            && let Some(next) = self.waiting.pop()
        {
            match self.decoding.decode(frame.clone()) {
                Ok(picture) => {
                    self.waiting.push(next);
                    return Ok(picture);
                }
                Err(failure) => {
                    let failure = cast_core::app::chain(&failure);
                    tracing::warn!(
                        codec = ?frame.codec,
                        failure,
                        "a decoder does not take the stream: another goes on with it"
                    );
                    self.decoding = next;
                }
            }
        }
        self.decoding.decode(frame)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use cast_frame::Size;

    use super::*;

    /// What was given to which decoder, and whether it was a keyframe.
    type Given = Arc<Mutex<Vec<(&'static str, bool)>>>;

    /// A decoder that fails on whatever `fails` says.
    struct Double {
        name: &'static str,
        given: Given,
        fails: fn(&EncodedFrame) -> bool,
    }

    impl Decoder for Double {
        fn codec(&self) -> Codec {
            Codec::H264
        }

        fn begin_anew(&mut self) {
            self.given.lock().unwrap().clear();
        }

        fn decode(&mut self, frame: EncodedFrame) -> Result<Option<Frame>, CodecError> {
            let mut given = self.given.lock().unwrap();
            given.push((self.name, frame.keyframe));
            if (self.fails)(&frame) {
                return Err(CodecError::MalformedBitstream(self.name));
            }
            Ok(Some(
                Frame::from_yuv420(Size::new(2, 2), vec![0; 6], frame.pts).unwrap(),
            ))
        }
    }

    /// Two decoders in turn, a card's and the processor's, each failing on
    /// what it is told to.
    fn two(
        card_fails: fn(&EncodedFrame) -> bool,
        processor_fails: fn(&EncodedFrame) -> bool,
    ) -> (InTurn, Given) {
        let given = Given::default();
        let double = |name, fails| -> Box<dyn Decoder> {
            Box::new(Double {
                name,
                given: Arc::clone(&given),
                fails,
            })
        };
        let decoders = vec![
            double("card", card_fails),
            double("processor", processor_fails),
        ];
        (InTurn::of(decoders).unwrap(), given)
    }

    fn frame(keyframe: bool) -> EncodedFrame {
        EncodedFrame {
            codec: Codec::H264,
            keyframe,
            pts: Duration::from_millis(16),
            data: vec![1, 2, 3].into(),
        }
    }

    #[test]
    fn a_keyframe_that_the_first_fails_on_is_decoded_by_the_next_which_goes_on() {
        let (mut decoder, given) = two(|_| true, |_| false);

        let picture = decoder.decode(frame(true)).unwrap().unwrap();
        decoder.decode(frame(false)).unwrap();
        decoder.decode(frame(true)).unwrap();

        assert_eq!(picture.pts(), Duration::from_millis(16));
        assert_eq!(
            *given.lock().unwrap(),
            [
                ("card", true),
                ("processor", true),
                ("processor", false),
                ("processor", true)
            ]
        );
    }

    #[test]
    fn a_decoder_that_fails_on_another_frame_keeps_the_stream() {
        let (mut decoder, given) = two(|frame| !frame.keyframe, |_| false);

        decoder.decode(frame(true)).unwrap();
        decoder.decode(frame(false)).unwrap_err();
        decoder.decode(frame(true)).unwrap();

        let given = given.lock().unwrap();
        assert!(given.iter().all(|(name, _)| *name == "card"), "{given:?}");
    }

    #[test]
    fn the_one_that_decodes_hears_of_another_stream() {
        let (mut decoder, given) = two(|_| false, |_| false);
        decoder.decode(frame(true)).unwrap();

        decoder.begin_anew();

        assert_eq!(*given.lock().unwrap(), []);
    }

    #[test]
    fn a_keyframe_that_none_decodes_is_the_failure_of_the_last() {
        let (mut decoder, _) = two(|_| true, |_| true);

        let failure = decoder.decode(frame(true)).unwrap_err();

        assert!(
            matches!(failure, CodecError::MalformedBitstream("processor")),
            "got {failure:?}"
        );
    }

    #[test]
    fn no_decoders_are_none_in_turn() {
        assert!(InTurn::of(Vec::new()).is_none());
    }
}
