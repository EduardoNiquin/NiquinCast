//! One stream on one encoder: a picture in, its frame out.
//!
//! What an encoder is asked, and in which order, is here; how a system asks
//! it is a [`Transform`]'s to know. So the order can be tested without one.

use std::error::Error;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use cast_frame::{Codec, Frame};

use super::references::{Order, References};
use super::stream::{Finished, Malformed, Stream};
use super::turns::{Event, TurnError, Turns};

/// An encoder, as the system reaches it, set up for one stream.
///
/// It is given a picture when it asks for one, and a frame is taken when
/// it says it has one.
pub(super) trait Transform {
    /// Why it did not do what it was asked.
    type Error: Error + Send + Sync + 'static;

    /// Makes the frame of the next picture a keyframe.
    fn request_keyframe(&mut self) -> Result<(), Self::Error>;

    /// Has the frame of the next picture kept, or refer only to frames
    /// that were.
    fn order(&mut self, order: Order) -> Result<(), Self::Error>;

    /// Keeps to `bitrate` from the next picture on. It is no higher than
    /// [the highest](super::rate::Rate::highest) of the rate it was set up
    /// for.
    fn set_bitrate(&mut self, bitrate: u32) -> Result<(), Self::Error>;

    /// Gives it `frame`, the picture `number` of the stream.
    fn give(&mut self, frame: &Frame, number: u64) -> Result<(), Self::Error>;

    /// Takes the frame it has, and the number of the picture it is of.
    /// None when it only changed how it describes its frames: it then says
    /// anew that it has one.
    fn take(&mut self) -> Result<Option<(Vec<u8>, u64)>, Self::Error>;
}

/// A stream on an encoder.
#[derive(Debug)]
pub(super) struct Session<T> {
    transform: T,
    turns: Turns,
    stream: Stream,
    /// None for an encoder that keeps no frames to refer back to.
    references: Option<References>,
    /// The number of the next picture: how many came before it.
    next: u64,
}

impl<T: Transform> Session<T> {
    /// The stream of `codec` of `transform`, which says whose turn it is with
    /// `events`, and gave `header` with its parameter sets, or nothing.
    /// `keeps_references` says whether it was set up to keep long-term
    /// references.
    pub(super) fn new(
        codec: Codec,
        transform: T,
        events: Receiver<Event>,
        header: &[u8],
        keeps_references: bool,
    ) -> Result<Self, SessionError<T::Error>> {
        let mut stream = Stream::of(codec);
        stream.read_header(header)?;
        Ok(Self {
            transform,
            turns: Turns::new(events),
            stream,
            references: keeps_references.then(References::default),
            next: 0,
        })
    }

    /// Encodes `frame`, as a keyframe if `keyframe` says so.
    pub(super) fn encode(
        &mut self,
        frame: &Frame,
        keyframe: bool,
    ) -> Result<Finished, SessionError<T::Error>> {
        let number = self.next;
        self.turns.wait_to_give()?;
        let order = if keyframe {
            self.transform
                .request_keyframe()
                .map_err(SessionError::Transform)?;
            None
        } else {
            self.references
                .as_ref()
                .and_then(|references| references.order_for(number))
        };
        if let Some(order) = order {
            self.transform
                .order(order)
                .map_err(SessionError::Transform)?;
        }
        self.transform
            .give(frame, number)
            .map_err(SessionError::Transform)?;
        let (data, of) = loop {
            self.turns.wait_to_take()?;
            if let Some(taken) = self.transform.take().map_err(SessionError::Transform)? {
                break taken;
            }
        };
        if of != number {
            return Err(SessionError::AnotherPicture { given: number, of });
        }
        self.next += 1;
        let finished = self.stream.finish(&data)?;
        if let Some(references) = &mut self.references {
            references.made(number, frame.pts(), finished.keyframe, order);
        }
        Ok(finished)
    }

    /// Keeps to `bitrate` from the next frame on.
    pub(super) fn set_bitrate(&mut self, bitrate: u32) -> Result<(), T::Error> {
        self.transform.set_bitrate(bitrate)
    }

    /// Leaves the frame shown at `lost` and those after it out of what the
    /// next one refers to, and returns whether it can.
    pub(super) fn forget(&mut self, lost: Duration) -> bool {
        self.references
            .as_mut()
            .is_some_and(|references| references.forget(lost))
    }
}

/// Why a stream did not go on.
#[derive(Debug, thiserror::Error)]
pub(super) enum SessionError<E: Error + 'static> {
    /// A call to the encoder failed.
    #[error("a call to the encoder failed")]
    Transform(#[source] E),
    /// The encoder did not say what it had to.
    #[error(transparent)]
    Turn(#[from] TurnError),
    /// The encoder gave the frame of another picture than the last one: it
    /// holds pictures back, or changes their order.
    #[error("the encoder was given picture {given} and gave the frame of picture {of}")]
    AnotherPicture {
        /// The number of the picture it was given.
        given: u64,
        /// The number of the picture its frame is of.
        of: u64,
    },
    /// What it made is not a stream of its codec that can be read.
    #[error("the encoder made a stream that cannot be read")]
    Stream(#[from] Malformed),
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{self, Sender};

    use cast_frame::{PixelFormat, Size};

    use super::*;

    /// The parameter sets of a stream, a keyframe and a frame that depends
    /// on another, as far as this side reads them.
    const SETS: &str = "0000000167640033ac2b0880f0044fcb80\
                        0000000168eb8f2c";
    const KEYFRAME: [u8; 7] = [0, 0, 0, 1, 0x65, 0x88, 0x84];
    const DEPENDENT: [u8; 7] = [0, 0, 0, 1, 0x41, 0x9A, 0x24];

    #[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
    #[error("refused")]
    struct Refused;

    /// What an encoder was asked, in order.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Asked {
        Keyframe,
        Order(Order),
        Bitrate(u32),
        Give(u64),
    }

    /// An encoder that makes frames of nothing and remembers what it was
    /// asked.
    struct Double {
        says: Sender<Event>,
        asked: Vec<Asked>,
        /// The picture it was given last, and whether its frame is a
        /// keyframe.
        holds: Option<(u64, bool)>,
        keyframe_next: bool,
        /// How many pictures late its frames are.
        late_by: u64,
        /// Whether it describes its frames anew before the next one.
        redescribes: bool,
        refuses: bool,
    }

    impl Transform for Double {
        type Error = Refused;

        fn request_keyframe(&mut self) -> Result<(), Refused> {
            self.asked.push(Asked::Keyframe);
            self.keyframe_next = true;
            Ok(())
        }

        fn order(&mut self, order: Order) -> Result<(), Refused> {
            self.asked.push(Asked::Order(order));
            Ok(())
        }

        fn set_bitrate(&mut self, bitrate: u32) -> Result<(), Refused> {
            self.asked.push(Asked::Bitrate(bitrate));
            Ok(())
        }

        fn give(&mut self, _frame: &Frame, number: u64) -> Result<(), Refused> {
            if self.refuses {
                return Err(Refused);
            }
            self.asked.push(Asked::Give(number));
            let keyframe = std::mem::take(&mut self.keyframe_next) || number == 0;
            self.holds = Some((number, keyframe));
            // It wants the next picture before it has the frame of this one.
            self.says.send(Event::WantsPicture).unwrap();
            self.says.send(Event::HasFrame).unwrap();
            Ok(())
        }

        fn take(&mut self) -> Result<Option<(Vec<u8>, u64)>, Refused> {
            if std::mem::take(&mut self.redescribes) {
                self.says.send(Event::HasFrame).unwrap();
                return Ok(None);
            }
            let (number, keyframe) = self.holds.take().ok_or(Refused)?;
            let data = if keyframe { KEYFRAME } else { DEPENDENT };
            Ok(Some((data.to_vec(), number.saturating_sub(self.late_by))))
        }
    }

    fn session(keeps_references: bool) -> Session<Double> {
        let (says, events) = mpsc::channel();
        says.send(Event::WantsPicture).unwrap();
        let double = Double {
            says,
            asked: Vec::new(),
            holds: None,
            keyframe_next: false,
            late_by: 0,
            redescribes: false,
            refuses: false,
        };
        let header = super::super::stream::bytes(SETS);
        Session::new(Codec::H264, double, events, &header, keeps_references).unwrap()
    }

    fn pts_of(number: u64) -> Duration {
        Duration::from_millis(16 * number)
    }

    fn frame(number: u64) -> Frame {
        let pixels = vec![0; 16];
        Frame::from_packed(Size::new(2, 2), PixelFormat::Bgrx8, pixels, pts_of(number)).unwrap()
    }

    /// Encodes the frames `numbers`, and returns those that are keyframes.
    fn encode(session: &mut Session<Double>, numbers: std::ops::Range<u64>) -> Vec<u64> {
        numbers
            .filter(|&number| session.encode(&frame(number), false).unwrap().keyframe)
            .collect()
    }

    #[test]
    fn every_picture_gives_its_frame_and_only_what_is_asked_for_is_a_keyframe() {
        let mut session = session(false);

        let before = encode(&mut session, 0..3);
        let asked_for = session.encode(&frame(3), true).unwrap();
        let after = encode(&mut session, 4..6);

        assert_eq!((before, after), (vec![0], vec![]));
        assert!(asked_for.keyframe);
        // The keyframe is asked for just before its picture is given.
        let given = |number| Asked::Give(number);
        assert_eq!(
            session.transform.asked,
            [
                given(0),
                given(1),
                given(2),
                Asked::Keyframe,
                given(3),
                given(4),
                given(5)
            ]
        );
    }

    #[test]
    fn an_encoder_that_describes_its_frames_anew_is_asked_again() {
        let mut session = session(false);
        session.transform.redescribes = true;

        assert_eq!(encode(&mut session, 0..3), [0]);
    }

    #[test]
    fn an_encoder_whose_frames_come_late_is_an_error() {
        let mut session = session(false);
        encode(&mut session, 0..2);

        session.transform.late_by = 1;
        let failure = session.encode(&frame(2), false).unwrap_err();

        assert!(
            matches!(failure, SessionError::AnotherPicture { given: 2, of: 1 }),
            "got {failure:?}"
        );
    }

    #[test]
    fn what_the_encoder_refuses_is_an_error_with_its_reason() {
        let mut session = session(false);
        session.transform.refuses = true;

        let failure = session.encode(&frame(0), false).unwrap_err();

        assert!(matches!(failure, SessionError::Transform(Refused)));
    }

    #[test]
    fn after_a_loss_the_encoder_is_told_what_to_refer_to_before_the_next_picture() {
        let mut session = session(true);
        encode(&mut session, 0..10);
        session.transform.asked.clear();

        assert!(session.forget(pts_of(6)));
        let keyframes = encode(&mut session, 10..11);

        assert_eq!(keyframes, Vec::<u64>::new());
        assert_eq!(
            session.transform.asked,
            [Asked::Order(Order::ReferOnlyTo(0b11)), Asked::Give(10)]
        );
    }

    #[test]
    fn a_keyframe_answers_a_loss_too_and_starts_what_is_kept_anew() {
        let mut session = session(true);
        encode(&mut session, 0..10);
        assert!(session.forget(pts_of(6)));
        session.transform.asked.clear();

        session.encode(&frame(10), true).unwrap();
        encode(&mut session, 11..13);

        assert_eq!(
            session.transform.asked,
            [
                Asked::Keyframe,
                Asked::Give(10),
                Asked::Give(11),
                Asked::Give(12)
            ]
        );
        assert!(!session.forget(pts_of(6)));
    }

    #[test]
    fn an_encoder_that_keeps_no_references_is_told_nothing_of_them() {
        let mut session = session(false);

        encode(&mut session, 0..100);

        assert!(!session.forget(pts_of(98)));
        let is_order = |asked: &Asked| matches!(asked, Asked::Order(_));
        assert!(!session.transform.asked.iter().any(is_order));
    }

    #[test]
    fn a_new_rate_is_told_at_once_and_costs_no_keyframe() {
        let mut session = session(false);
        encode(&mut session, 0..2);

        session.set_bitrate(2_000_000).unwrap();

        assert_eq!(encode(&mut session, 2..4), Vec::<u64>::new());
        assert_eq!(session.transform.asked[2], Asked::Bitrate(2_000_000));
    }
}
