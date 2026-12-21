//! The half of a client that talks to the host.

use std::time::{Duration, Instant};

use cast_codec::Decoder;
use cast_frame::{Codec, Frame};
use cast_proto::{Message, VideoPacket};
use cast_transport::Connection;

use super::Ready;
use super::continuity::{Continuity, Standing};
use super::journey::{Arrival, InDecoder, Journey, Way};
use super::report::Meter;
use crate::clock::ClockSync;
use crate::handshake::{self, Outcome};
use crate::latest::Latest;
use crate::messaging::{self, Incoming};
use crate::{SessionError, StopSignal};

/// How long a client waits for the keyframe it asked for before it asks
/// again. A request, like the keyframe that answers it, can be late.
const KEYFRAME_PATIENCE: Duration = Duration::from_millis(500);

/// Receives the stream of a host and decodes it.
pub(super) struct Reception {
    connection: Connection,
    decoders: Vec<Box<dyn Decoder>>,
}

/// How the stream of a client came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The host closed the connection: the stream is over.
    ClosedByHost,
    /// A stop was requested on this side.
    Stopped,
}

impl Reception {
    pub(super) fn new(connection: Connection, decoders: Vec<Box<dyn Decoder>>) -> Self {
        Self {
            connection,
            decoders,
        }
    }

    /// Greets the host and leaves every frame of its stream in `frames`,
    /// until the host closes the connection or `stop` is requested. What
    /// it sees of the stream it counts in `meter`. Returns how many frames
    /// were lost on the way.
    pub(super) fn run(
        mut self,
        frames: &Latest<Ready>,
        meter: &Meter,
        stop: &StopSignal,
    ) -> Result<u64, SessionError> {
        let shown: Vec<Codec> = self
            .decoders
            .iter()
            .map(|decoder| decoder.codec())
            .collect();
        let limits = handshake::PROTOCOL_LIMITS;
        let greeted = handshake::perform(&mut self.connection, &shown, limits, stop)?;
        let (ending, lost) = match greeted {
            Outcome::Greeted(offered) => {
                let mut decoder = self.decoder_for(&offered)?;
                tracing::info!(codec = ?decoder.codec(), "client stream started");
                self.receive(decoder.as_mut(), frames, meter, stop)?
            }
            Outcome::Stopped => (Ending::Stopped, 0),
        };
        if ending == Ending::Stopped {
            self.connection.sender.close()?;
        }
        Ok(lost)
    }

    /// Takes the decoder of the stream from a host that sends `offered`,
    /// most wanted first: the one for the first of those codecs that this
    /// client has a decoder of.
    fn decoder_for(&mut self, offered: &[Codec]) -> Result<Box<dyn Decoder>, SessionError> {
        let codecs = || self.decoders.iter().map(|decoder| decoder.codec());
        let place_of = |wanted: &Codec| codecs().position(|codec| codec == *wanted);
        let Some(place) = offered.iter().find_map(place_of) else {
            return Err(SessionError::NoCommonCodec {
                host: offered.to_vec(),
                client: codecs().collect(),
            });
        };
        let decoder = self.decoders.swap_remove(place);
        // The others would hold what they need to decode for nothing.
        self.decoders.clear();
        Ok(decoder)
    }

    /// Leaves the frames that arrive in `frames`, decoded by `decoder`,
    /// until the stream ends. Meanwhile it asks the host what its clock
    /// reads, so that the frames can be told how old they are. Says how the
    /// stream ended and how many frames were lost on the way.
    fn receive(
        &mut self,
        decoder: &mut dyn Decoder,
        frames: &Latest<Ready>,
        meter: &Meter,
        stop: &StopSignal,
    ) -> Result<(Ending, u64), SessionError> {
        let mut stream = Continuity::starting();
        let mut clocks = ClockSync::starting_at(Instant::now());
        let mut in_decoder = InDecoder::default();
        // When the host was last asked for a keyframe that has not come.
        let mut asked = None;

        loop {
            // Looked at before every wait: a host whose frames never stop
            // waiting to be taken must not keep the pings from leaving.
            if clocks.due().is_some_and(|due| due <= Instant::now()) {
                let ping = clocks.ask(Instant::now());
                messaging::send(self.connection.sender.as_mut(), &ping)?;
            }
            let receiver = self.connection.receiver.as_mut();
            let incoming = messaging::recv(receiver, clocks.due(), stop)?;
            let (message, len, arrived_at) = match incoming {
                Incoming::Message(message, len, arrived_at) => (message, len, arrived_at),
                Incoming::Ended => return Ok((Ending::ClosedByHost, stream.lost)),
                Incoming::Stopped => return Ok((Ending::Stopped, stream.lost)),
                // The only deadline is that of the next ping.
                Incoming::TimedOut => continue,
            };
            let packet = match message {
                Message::Video(packet) => packet,
                Message::Pong {
                    asked,
                    heard,
                    answered,
                } => {
                    let host = (heard, answered);
                    if clocks.answered(asked, host, arrived_at).is_err() {
                        return Err(SessionError::UnexpectedMessage(message.kind()));
                    }
                    if let Some(round_trip) = clocks.round_trip() {
                        meter.round_trip(round_trip);
                    }
                    continue;
                }
                Message::Hello { .. } | Message::KeyframeRequest | Message::Ping { .. } => {
                    return Err(SessionError::UnexpectedMessage(message.kind()));
                }
            };
            meter.arrived(len);

            let keyframe = packet.frame.keyframe;
            let lost_before = stream.lost;
            let standing = stream.arrival(packet.sequence, keyframe);
            meter.lost(stream.lost - lost_before);
            let frame = match standing {
                // A frame older than one already decoded would move the
                // picture backwards. It was counted as lost when it was
                // found missing.
                Standing::Late => continue,
                Standing::Undecodable => None,
                Standing::Decodable => {
                    in_decoder.took(packet.frame.pts, arrival_of(&packet, arrived_at, &clocks));
                    match decode(decoder, packet) {
                        // A decoder that is a frame late has nothing yet.
                        // Nothing is wrong with the stream.
                        Ok(None) => continue,
                        Ok(Some(frame)) => Some(frame),
                        Err(Undecodable::ForGood(failure)) => return Err(failure),
                        Err(Undecodable::UntilAKeyframe(failure)) => {
                            let failure = cast_core::app::chain(&failure);
                            tracing::debug!(failure, "a frame could not be decoded");
                            stream.broke();
                            meter.lost(1);
                            None
                        }
                    }
                }
            };
            let Some(frame) = frame else {
                self.ask_for_a_keyframe(&mut asked)?;
                continue;
            };
            if keyframe {
                asked = None;
            }
            let decoded_at = Instant::now();
            let journey = in_decoder.gave(frame.pts()).map(|arrival| Journey {
                arrival,
                decoded: decoded_at,
            });
            frames.put(Ready { frame, journey });
        }
    }

    /// Asks the host for a keyframe, unless it was asked less than
    /// [`KEYFRAME_PATIENCE`] ago and may still be about to answer.
    fn ask_for_a_keyframe(&mut self, asked: &mut Option<Instant>) -> Result<(), SessionError> {
        let now = Instant::now();
        let waiting = |at: Instant| now.saturating_duration_since(at) < KEYFRAME_PATIENCE;
        if asked.is_some_and(waiting) {
            return Ok(());
        }
        messaging::send(self.connection.sender.as_mut(), &Message::KeyframeRequest)?;
        *asked = Some(now);
        Ok(())
    }
}

/// What is known of the way of `packet`, which arrived at `received`.
fn arrival_of(packet: &VideoPacket, received: Instant, clocks: &ClockSync) -> Arrival {
    Arrival {
        // Both are readings of the host's clock: its client does not have
        // to know that clock to tell them apart.
        host: packet.sent.saturating_sub(packet.frame.pts),
        way: clocks
            .age_at(packet.sent, received)
            .zip(clocks.round_trip())
            .map(|(network, round_trip)| Way::split(network, round_trip)),
        received,
    }
}

/// Why a frame was not decoded.
enum Undecodable {
    /// The stream cannot go on: the host does not keep to the protocol, or
    /// sent a keyframe that cannot be decoded. A keyframe depends on
    /// nothing, so another one would not put that right.
    ForGood(SessionError),
    /// The frame depends on one that is not there. The stream goes on from
    /// the next keyframe.
    UntilAKeyframe(SessionError),
}

/// Decodes the frame of `packet`, which has to be of the decoder's codec,
/// and returns the picture the decoder has ready. The decoder takes the
/// frame, in the memory it arrived in.
fn decode(decoder: &mut dyn Decoder, packet: VideoPacket) -> Result<Option<Frame>, Undecodable> {
    let agreed = decoder.codec();
    let sent = packet.frame.codec;
    if sent != agreed {
        return Err(Undecodable::ForGood(SessionError::AnotherCodec {
            agreed,
            sent,
        }));
    }
    let keyframe = packet.frame.keyframe;
    decoder.decode(packet.frame).map_err(|failure| {
        if keyframe {
            Undecodable::ForGood(failure.into())
        } else {
            Undecodable::UntilAKeyframe(failure.into())
        }
    })
}
