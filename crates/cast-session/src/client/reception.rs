//! The half of a client that talks to the host.

use std::thread;
use std::time::{Duration, Instant};

use cast_codec::Decoder;
use cast_frame::{Codec, Frame};
use cast_proto::{Message, VideoPacket, Window};
use cast_transport::{Connection, MessageReceiver};

use super::backlog::{Backlog, Waiting};
use super::continuity::{Continuity, Standing, Wanted};
use super::journey::{Arrival, InDecoder, Journey, Way};
use super::pointer::{HeardPointer, NeverSent};
use super::reorder::{Delivered, Reorder};
use super::report::Meter;
use super::sound::Hearing;
use super::speed::{Speed, Word};
use super::steering::Steering;
use super::verdict::Verdict;
use super::voice::Voice;
use super::{Ready, Shown};
use crate::clock::ClockSync;
use crate::handshake::{self, Greeting, Outcome};
use crate::latest::Latest;
use crate::measure;
use crate::messaging::{self, Incoming};
use crate::{SessionError, StopSignal};

/// How long a client waits for the frame it asked for, a keyframe or one
/// independent of those it lacks, before it asks again. A request, like the
/// frame that answers it, can be late.
const REQUEST_PATIENCE: Duration = Duration::from_millis(500);

/// Greets a host, receives its stream and decodes it.
pub(super) struct Reception<'a> {
    pub(super) connection: Connection,
    /// Those there are to choose from. They outlive the stream, which another
    /// may follow in another codec.
    pub(super) decoders: &'a mut [Box<dyn Decoder>],
    /// Where the sound of the stream is put, if it is played.
    pub(super) hearing: Option<&'a mut Hearing>,
    /// Which window of this machine the stream is for.
    pub(super) window: Window,
}

/// What became of the frames of a stream that never reached the renderer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Tally {
    /// Frames that never arrived, arrived after a newer one, or could not
    /// be decoded for want of an earlier one.
    pub(super) lost: u64,
    /// Frames the client left out to catch up, and those it could not
    /// decode for want of one it left out.
    pub(super) skipped: u64,
}

/// How the stream of a client came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The host closed the connection: the stream is over.
    ClosedByHost,
    /// A stop was requested on this side.
    Stopped,
}

impl Reception<'_> {
    /// Greets the host and leaves every frame of its `stream` in the slot,
    /// until the host closes the connection or `stop` is requested. What it
    /// sees of the stream it counts in the meter. Meanwhile the host is told
    /// what the user steers, and what it says of its pointer and when it
    /// greeted this client are noted in `stream` too. Adds to `tally` what
    /// became of the frames that never reached the slot, however the stream
    /// ends.
    pub(super) fn run(
        mut self,
        stream: Shown<'_>,
        tally: &mut Tally,
        stop: &StopSignal,
    ) -> Result<(), SessionError> {
        let Shown {
            frames,
            meter,
            steering,
            pointer,
            greeted,
            ..
        } = stream;
        let shown: Vec<Codec> = self.decoders.iter().map(|each| each.codec()).collect();
        let limits = handshake::PROTOCOL_LIMITS;
        let greeting = Greeting {
            codecs: shown.clone(),
            window: Some(self.window),
        };
        let outcome = handshake::perform(&mut self.connection, greeting, limits, stop)?;
        let Connection {
            sender,
            mut receiver,
            ..
        } = self.connection;
        let decoder = match outcome {
            Outcome::Greeted(Greeting {
                codecs: offered, ..
            }) => {
                let decoder = decoder_for(self.decoders, &offered, &shown)?;
                // It may hold a picture of the stream before.
                decoder.begin_anew();
                greeted.at(Instant::now(), decoder.codec(), offered);
                Some(decoder)
            }
            Outcome::Stopped => None,
        };
        let voice = Voice::new(sender);
        let ending = match decoder {
            Some(decoder) => {
                // The host opens its screen only now that it knows its client,
                // and may have to ask its user first.
                tracing::info!(
                    codec = ?decoder.codec(),
                    "the host greeted this client; the picture comes once the host has its screen"
                );
                let mut receiving = Receiving {
                    receiver: receiver.as_mut(),
                    voice: &voice,
                    verdict: Verdict::default(),
                    steering,
                    pointer,
                    hearing: self.hearing,
                };
                thread::scope(|threads| {
                    thread::Builder::new()
                        .name("cast-steer".to_owned())
                        .spawn_scoped(threads, || steering.tell(&voice))
                        .map_err(SessionError::Thread)?;
                    // The scope waits for that thread, however this ends.
                    let _finished = Finished(steering);
                    let mut stream = Continuity::starting();
                    let ending = receiving.receive(decoder, &mut stream, frames, meter, stop);
                    tally.lost += stream.lost;
                    tally.skipped += stream.skipped;
                    ending
                })
            }
            None => Ok(Ending::Stopped),
        };
        match &ending {
            Ok(Ending::Stopped) => voice.close()?,
            // There is nothing wrong with the connection, and its host hears
            // that this client left. What failed matters more than whether it
            // does.
            Err(SessionError::Codec(_)) => drop(voice.close()),
            Ok(Ending::ClosedByHost) | Err(_) => {}
        }
        ending.map(drop)
    }
}

/// The decoder of the stream among `decoders`, which decode `shown`, of a host
/// that sends `offered`, most wanted first: the one for the first of those
/// codecs that this client has a decoder of.
fn decoder_for<'a>(
    decoders: &'a mut [Box<dyn Decoder>],
    offered: &[Codec],
    shown: &[Codec],
) -> Result<&'a mut dyn Decoder, SessionError> {
    let codec = handshake::agree(offered, shown)?;
    let mut decoders = decoders.iter_mut();
    let decoder = decoders.find(|decoder| decoder.codec() == codec);
    Ok(decoder
        .expect("a codec both have is one of this client's")
        .as_mut())
}

/// Says that the host is to be told nothing more, once it is dropped.
struct Finished<'a>(&'a Steering);

impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0.finish();
    }
}

/// A client that was greeted, and receives.
struct Receiving<'a> {
    receiver: &'a mut dyn MessageReceiver,
    voice: &'a Voice,
    /// How the connection ended, once the host can be told nothing more.
    verdict: Verdict,
    steering: &'a Steering,
    pointer: &'a HeardPointer,
    hearing: Option<&'a mut Hearing>,
}

impl Receiving<'_> {
    /// Leaves the frames that arrive in `frames`, decoded by `decoder`,
    /// until the stream ends. Meanwhile it asks the host what its clock
    /// reads, so that the frames can be told how old they are. Says how the
    /// stream ended; what became of its frames is in `stream`, which has only
    /// begun.
    ///
    /// Everything that has arrived is taken before a frame is decoded, so
    /// that frames wait in a backlog of this side's, where it is known how
    /// long they have waited, and not in the transport, where it is not.
    /// A client that falls behind leaves frames of it out, and when its
    /// decoder is why, tells its host how many frames it decodes. A frame
    /// that arrives before one it depends on waits for it before it joins
    /// the backlog: a little, and then, once the host has been asked for a
    /// frame independent of it, until either comes.
    fn receive(
        &mut self,
        decoder: &mut dyn Decoder,
        stream: &mut Continuity,
        frames: &Latest<Ready>,
        meter: &Meter,
        stop: &StopSignal,
    ) -> Result<Ending, SessionError> {
        let mut clocks = ClockSync::starting_at(Instant::now());
        let mut in_decoder = InDecoder::default();
        let mut reorder = Reorder::new();
        let mut backlog = Backlog::new();
        let mut speed = Speed::new();
        // When the host was last asked for a frame that has not come.
        let mut asked = None;
        // Whether the host has closed the connection. What arrived before
        // it did is still shown.
        let mut ended = false;
        // The frame that frames waited their time for, once that was noted.
        let mut overdue = None;

        loop {
            // Looked at before every wait: a host whose frames never stop
            // waiting to be taken must not keep the pings from leaving. A
            // host that has closed the connection answers nothing, and one
            // that cannot be told anything is not asked.
            if !ended
                && !self.verdict.is_awaited()
                && clocks.due().is_some_and(|due| due <= Instant::now())
            {
                let ping = clocks.ask(Instant::now());
                self.say(&ping)?;
            }
            if !ended && !backlog.is_full() {
                let deadline = self.wait_until(&backlog, &reorder, &clocks);
                match messaging::recv(self.receiver, deadline, stop)? {
                    Incoming::Message(message, len, arrived_at) => {
                        self.verdict.may_wait();
                        let heard = Heard { len, arrived_at };
                        if let Some(frame) = heard.take(message, &mut clocks, self, meter)? {
                            let now = Instant::now();
                            note_a_mended_stream(&reorder, &frame, now, clocks.round_trip());
                            let in_order = reorder.arrive(frame, now);
                            join(&mut backlog, &mut speed, in_order, &clocks);
                        }
                        continue;
                    }
                    Incoming::Ended => {
                        ended = true;
                        // No frame will come that they could wait for.
                        let given_up = reorder.give_up(Instant::now());
                        join(&mut backlog, &mut speed, given_up, &clocks);
                    }
                    Incoming::Stopped => return Ok(Ending::Stopped),
                    // What arrived before the end is shown first.
                    Incoming::TimedOut if backlog.is_empty() => {
                        self.verdict.given_up(Instant::now())?;
                    }
                    Incoming::TimedOut => {}
                }
            } else if stop.is_requested() {
                return Ok(Ending::Stopped);
            }

            // A frame independent of the one awaited would let the stream go
            // on as soon as that one would, by now. Those that wait wait on
            // all the same, for the one that comes first.
            let waited_their_time = reorder
                .deadline(clocks.round_trip())
                .is_some_and(|deadline| deadline <= Instant::now());
            if waited_their_time && overdue != reorder.awaited() {
                overdue = reorder.awaited();
                tracing::debug!(
                    awaited = overdue,
                    "frames waited their time for one before them: one independent of it is asked for"
                );
            }
            // A host that has closed the connection, or that cannot be told
            // anything, sends nothing it is asked for.
            let hears = !ended && !self.verdict.is_awaited();
            if hears {
                self.tell_what_it_decodes(&mut speed, &mut backlog)?;
            }
            let (lost_before, skipped_before) = (stream.lost, stream.skipped);
            let next = backlog.next(Instant::now(), clocks.round_trip());
            for frame in &next.left_out {
                let independent_from = if frame.keyframe { 0 } else { frame.sequence };
                stream.left_out(frame.sequence, independent_from);
            }
            let mut stuck = next.needs_keyframe || waited_their_time;
            if !next.left_out.is_empty() {
                tracing::debug!(
                    frames = next.left_out.len(),
                    stuck,
                    "frames left out to catch up"
                );
            }

            let finished = ended && next.frame.is_none() && backlog.is_empty();
            let mut turn = Turn::default();
            if let Some(frame) = next.frame {
                turn = take_turn(frame, stream, &mut in_decoder, decoder)?;
                stuck |= turn.stuck;
                if let Some(took) = turn.decoding {
                    speed.decoded(took);
                }
            }
            meter.lost(stream.lost - lost_before);
            meter.skipped(stream.skipped - skipped_before);
            if finished {
                return Ok(Ending::ClosedByHost);
            }
            if stuck && hears {
                self.ask(&mut asked, wanted(stream, &reorder))?;
            }

            let Some((ready, answers)) = turn.ready else {
                continue;
            };
            if answers {
                asked = None;
            }
            frames.put(ready);
        }
    }

    /// Until when to wait for what the host sends next.
    ///
    /// A frame that waits in `backlog` is decoded once nothing more has
    /// arrived. With none, the deadlines are that of the next ping, that of
    /// the frames that wait for one before them, and that of a connection
    /// that has yet to say how it ended.
    fn wait_until(
        &mut self,
        backlog: &Backlog,
        reorder: &Reorder,
        clocks: &ClockSync,
    ) -> Option<Instant> {
        let now = Instant::now();
        if !backlog.is_empty() {
            self.verdict.may_wait();
            return Some(now);
        }
        // Frames that have waited their time wait on for what arrives, and
        // no longer wake the client.
        let reordered = reorder
            .deadline(clocks.round_trip())
            .filter(|deadline| *deadline > now);
        let verdict = self.verdict.deadline(now);
        // A host that cannot be told anything is not asked either.
        let next_ping = clocks.due().filter(|_| verdict.is_none());
        [next_ping, reordered, verdict].into_iter().flatten().min()
    }

    /// Tells the host how many frames a second its decoder decodes, if
    /// `speed` says it is time to, by how late `backlog` is. Asking for
    /// fewer, the client catches up at the next chance: the frames that wait
    /// were sent before the host knew.
    fn tell_what_it_decodes(
        &mut self,
        speed: &mut Speed,
        backlog: &mut Backlog,
    ) -> Result<(), SessionError> {
        let now = Instant::now();
        let Some(word) = speed.word(now, backlog.is_behind(now)) else {
            return Ok(());
        };
        tracing::debug!(
            ?word,
            "the host is told how many frames the decoder decodes"
        );
        self.say(&word.message())?;
        if matches!(word, Word::Fewer(_)) {
            backlog.catch_up_anew();
        }
        Ok(())
    }

    /// Asks the host for what is `wanted`, unless it was asked less than
    /// [`REQUEST_PATIENCE`] ago and may still be about to answer.
    fn ask(&mut self, asked: &mut Option<Instant>, wanted: Wanted) -> Result<(), SessionError> {
        let now = Instant::now();
        let waiting = |at: Instant| now.saturating_duration_since(at) < REQUEST_PATIENCE;
        if asked.is_some_and(waiting) {
            return Ok(());
        }
        let request = match wanted {
            Wanted::IndependentFrom(since) => Message::Missing { since },
            Wanted::Keyframe => Message::KeyframeRequest,
        };
        tracing::debug!(?wanted, "the host is asked for a frame to go on from");
        self.say(&request)?;
        *asked = Some(now);
        Ok(())
    }

    /// Says `message` to the host. One that has ended the connection does
    /// not hear it, which is no failure of the stream: how that ended is
    /// for the receiving half to say.
    fn say(&mut self, message: &Message) -> Result<(), SessionError> {
        let outcome = self.voice.say(message);
        self.verdict.sent(outcome)?;
        Ok(())
    }
}

/// What a client that is stuck asks its host for: a frame independent of
/// the first it lacks, by what `stream` knows, or of the one the frames in
/// `reorder` wait for, which have not reached the stream yet and leave it
/// whole up to them; a keyframe where nothing less will do.
fn wanted(stream: &Continuity, reorder: &Reorder) -> Wanted {
    let awaited = || reorder.awaited().map(Wanted::IndependentFrom);
    stream.wanted().or_else(awaited).unwrap_or(Wanted::Keyframe)
}

/// What came of the frame whose turn it was.
#[derive(Default)]
struct Turn {
    /// The picture the decoder has ready, and whether the frame it was
    /// given answers what a client asks for: a keyframe, or a frame
    /// independent of some before it.
    ready: Option<(Ready, bool)>,
    /// Whether nothing can be decoded until the host sends a frame that
    /// does not depend on the missing ones.
    stuck: bool,
    /// How long the decoder took over the frame, if it was given one that
    /// was no keyframe. A keyframe is larger than the frames a decoder is
    /// mostly given, and comes when it was asked for: it says little of
    /// how many frames a second the decoder decodes.
    decoding: Option<Duration>,
}

/// Gives `frame` to `decoder` if every frame it depends on was decoded, as
/// `stream` knows. `in_decoder` keeps the arrivals of the frames the
/// decoder holds.
fn take_turn(
    frame: Waiting,
    stream: &mut Continuity,
    in_decoder: &mut InDecoder,
    decoder: &mut dyn Decoder,
) -> Result<Turn, SessionError> {
    let Waiting {
        packet, arrival, ..
    } = frame;
    let keyframe = packet.frame.keyframe;
    let independent_from = if keyframe {
        0
    } else {
        packet.independent_from.min(packet.sequence)
    };
    let answers = independent_from < packet.sequence;
    let mut turn = Turn::default();
    match stream.arrival(packet.sequence, independent_from) {
        // A frame older than one already decoded would move the picture
        // backwards. It was counted as lost when it was found missing.
        Standing::Late => {}
        Standing::Undecodable => turn.stuck = true,
        Standing::Decodable => {
            in_decoder.took(packet.frame.pts, arrival);
            let given = Instant::now();
            let outcome = decode(decoder, packet);
            turn.decoding = (!keyframe).then(|| given.elapsed());
            match outcome {
                // A decoder that is a frame late has nothing yet. Nothing
                // is wrong with the stream.
                Ok(None) => {}
                Ok(Some(frame)) => {
                    let decoded_at = Instant::now();
                    let journey = in_decoder.gave(frame.pts()).map(|arrival| Journey {
                        arrival,
                        decoded: decoded_at,
                    });
                    turn.ready = Some((Ready { frame, journey }, answers));
                }
                Err(Undecodable::ForGood(failure)) => return Err(failure),
                Err(Undecodable::UntilAKeyframe(failure)) => {
                    let failure = cast_core::app::chain(&failure);
                    tracing::debug!(failure, "a frame could not be decoded");
                    stream.broke();
                    turn.stuck = true;
                }
            }
        }
    }
    Ok(turn)
}

/// Says when `frame`, which arrives at `now`, is the one that frames in
/// `reorder` have waited for beyond their time: the stream goes on from it,
/// without the frame they asked for.
fn note_a_mended_stream(
    reorder: &Reorder,
    frame: &Delivered,
    now: Instant,
    round_trip: Option<Duration>,
) {
    let awaited = reorder.awaited() == Some(frame.packet.sequence);
    let deadline = reorder.deadline(round_trip);
    if let Some(deadline) = deadline.filter(|deadline| awaited && *deadline <= now) {
        tracing::debug!(
            late_ms = measure::millis(now.saturating_duration_since(deadline)),
            "a frame came after those that waited for it had asked for another"
        );
    }
}

/// Lets `frames`, in order now, wait in `backlog` for the decoder, and
/// counts them in `speed` as frames of the stream.
fn join(backlog: &mut Backlog, speed: &mut Speed, frames: Vec<Delivered>, clocks: &ClockSync) {
    for frame in frames {
        speed.arrived(frame.packet.frame.pts);
        backlog.push(waiting(frame, clocks));
    }
}

/// A message from the host, as it came off the transport.
struct Heard {
    /// The bytes it took there.
    len: usize,
    /// When it had arrived whole.
    arrived_at: Instant,
}

impl Heard {
    /// Takes in `message`: an answer to a ping is noted in `clocks`, whether
    /// this client controls its host, and what its gamepads are to do, where
    /// `receiving` steers, what became of the pointer of the host in its
    /// pointer, sound is put where it hears, and a frame is returned. A
    /// refusal ends the session. What arrives is counted in `meter`.
    fn take(
        self,
        message: Message,
        clocks: &mut ClockSync,
        receiving: &mut Receiving<'_>,
        meter: &Meter,
    ) -> Result<Option<Delivered>, SessionError> {
        let kind = message.kind();
        let packet = match message {
            Message::Video(packet) => packet,
            Message::Sound(packet) => {
                if let Some(hearing) = receiving.hearing.as_deref_mut() {
                    hearing.take(packet, Instant::now(), clocks, meter);
                }
                return Ok(None);
            }
            Message::Pong {
                asked,
                heard,
                answered,
            } => {
                let host = (heard, answered);
                if clocks.answered(asked, host, self.arrived_at).is_err() {
                    return Err(SessionError::UnexpectedMessage(kind));
                }
                if let Some(round_trip) = clocks.round_trip() {
                    meter.round_trip(round_trip);
                }
                return Ok(None);
            }
            Message::Control { allowed } => {
                tracing::info!(allowed, "whether this client controls its host");
                receiving.steering.allow(allowed);
                return Ok(None);
            }
            Message::Rumble(slot, rumble) => {
                receiving.steering.rumbles.say(slot, rumble);
                return Ok(None);
            }
            Message::HostPointer(said) => {
                let heard = receiving.pointer.heard(said);
                return heard
                    .map(|()| None)
                    .map_err(|NeverSent| SessionError::UnexpectedMessage(kind));
            }
            Message::Refused(refusal) => return Err(SessionError::Refused(refusal)),
            Message::Hello { .. }
            | Message::KeyframeRequest
            | Message::Missing { .. }
            | Message::Ping { .. }
            | Message::DecodeRate { .. }
            | Message::DisplayRate { .. }
            | Message::Input(_)
            | Message::Pairing(_) => {
                return Err(SessionError::UnexpectedMessage(kind));
            }
        };
        meter.arrived(self.len);
        let way = arrival_of(&packet, self.arrived_at, clocks).way;
        Ok(Some(Delivered {
            packet,
            received: self.arrived_at,
            bytes: self.len,
            queue: way.map(|way| way.queue),
        }))
    }
}

/// `frame`, in order now, as it waits for the decoder. A frame that waited
/// for one before it arrived, as far as the decoder is concerned, when its
/// wait ended: what it waited is part of its way here.
fn waiting(frame: Delivered, clocks: &ClockSync) -> Waiting {
    Waiting {
        arrival: arrival_of(&frame.packet, frame.received, clocks),
        packet: frame.packet,
        bytes: frame.bytes,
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

#[cfg(test)]
mod tests {
    use cast_frame::EncodedFrame;

    use super::*;
    use crate::testing::ScriptedPeer;

    const MS: Duration = Duration::from_millis(1);

    /// A frame that the host handed to the transport when its clock read
    /// `sent`.
    fn video(sent: Duration) -> Message {
        Message::Video(VideoPacket {
            sequence: 1,
            independent_from: 1,
            sent,
            frame: EncodedFrame {
                codec: Codec::H264,
                keyframe: false,
                pts: sent,
                data: vec![0; 10].into(),
            },
        })
    }

    #[test]
    fn a_frame_says_what_queue_it_found_on_its_way_once_the_clocks_are_related() {
        let start = Instant::now();
        let meter = Meter::starting_at(start);
        let mut clocks = ClockSync::starting_at(start);
        let steering = Steering::default();
        let pointer = HeardPointer::default();
        let mut connection = ScriptedPeer::silent().connection();
        let voice = Voice::new(connection.sender);
        let mut receiving = Receiving {
            receiver: connection.receiver.as_mut(),
            voice: &voice,
            verdict: Verdict::default(),
            steering: &steering,
            pointer: &pointer,
            hearing: None,
        };
        let heard = |arrived_at| Heard {
            len: 10,
            arrived_at,
        };

        // Before an answer to a ping, nothing is known of the way.
        let frame = heard(start)
            .take(video(MS), &mut clocks, &mut receiving, &meter)
            .unwrap();
        assert_eq!(frame.unwrap().queue, None);

        // The host's clock reads what the client's does, and a round trip
        // takes 20 ms at the fastest.
        let Message::Ping { asked } = clocks.ask(start) else {
            panic!("a client asks with a ping");
        };
        let pong = Message::Pong {
            asked,
            heard: 10 * MS,
            answered: 10 * MS,
        };
        let answer = heard(start + 20 * MS).take(pong, &mut clocks, &mut receiving, &meter);
        assert!(answer.unwrap().is_none());

        // Sent at 100 ms, arrived 40 ms later: 10 ms of way and 30 of queue.
        let frame =
            heard(start + 140 * MS).take(video(100 * MS), &mut clocks, &mut receiving, &meter);
        assert_eq!(frame.unwrap().unwrap().queue, Some(30 * MS));
    }
}
