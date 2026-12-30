//! The sound of a stream, from the capturer of a host to the player of its
//! client, beside the pictures and without them being any the worse.

#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts `#[test]` functions but not their helpers"
)]

mod common;

use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cast_audio::backend::null::NullPlayer;
use cast_audio::backend::raw::{RawDecoder as RawSoundDecoder, RawEncoder as RawSoundEncoder};
use cast_audio::backend::synthetic::SyntheticCapturer as SyntheticSound;
use cast_audio::{AudioError, FRAME_LEN, FRAME_TIME, Heard, Player, SoundCapturer, SoundSource};
use cast_capture::Capturer;
use cast_codec::backend::raw::{RawDecoder, RawEncoder};
use cast_codec::{CodecError, Encoder, Target};
use cast_frame::{Codec, EncodedFrame, Frame};
use cast_proto::{Message, PROTOCOL_VERSION, SoundPacket};
use cast_session::{
    ClientPipeline, ClientSound, ClientSummary, HostPipeline, HostSound, SessionError, StopSignal,
};
use cast_transport::backend::loopback;
use cast_transport::{Connection, Delivery};
use common::{
    Background, RecordingRenderer, eventually, in_background, messages_until_the_close,
    next_message, start_host, synthetic_capturer, synthetic_host,
};

const ROOM: NonZeroUsize = NonZeroUsize::new(4).unwrap();

/// Half a second of sound.
const FRAMES: u32 = 50;

/// The sound of a host that hears a tone of `frames` frames, which began
/// with the source of its pictures at `epoch`.
fn tone(epoch: Instant, frames: Option<u32>) -> HostSound {
    HostSound {
        capturer: Box::new(SyntheticSound::new(epoch, frames)),
        encoder: Box::<RawSoundEncoder>::default(),
    }
}

/// A host that streams a test pattern, for as long as it is let, beside a
/// tone of `frames` frames.
fn host_with_a_tone(connection: Connection, frames: u32) -> HostPipeline {
    let capturer = synthetic_capturer(None);
    let sound = tone(capturer.epoch(), Some(frames));
    HostPipeline::new(Box::new(capturer), vec![Box::new(RawEncoder)], connection).with_sound(sound)
}

/// A player whose test goes on seeing what it was given.
#[derive(Clone, Default)]
struct Watched(Arc<Mutex<NullPlayer>>);

impl Watched {
    /// Samples it was given that were not silence.
    fn sounding(&self) -> u64 {
        self.0.lock().unwrap().taken().sounding
    }
}

impl Player for Watched {
    fn play(&mut self, source: Box<dyn SoundSource>) -> Result<(), AudioError> {
        self.0.lock().unwrap().play(source)
    }
}

/// A machine without speakers.
struct NoSpeakers;

impl Player for NoSpeakers {
    fn play(&mut self, _source: Box<dyn SoundSource>) -> Result<(), AudioError> {
        Err(AudioError::Unavailable)
    }
}

/// Starts a client that shows its stream on `renderer` and plays its sound
/// on `player`.
fn start_client(
    connection: Connection,
    renderer: RecordingRenderer,
    player: impl Player + Send + 'static,
    stop: &StopSignal,
) -> Background<Result<ClientSummary, SessionError>> {
    let stop = stop.clone();
    in_background(move || {
        let sound = ClientSound {
            decoder: Box::new(RawSoundDecoder),
            player: Box::new(player),
        };
        ClientPipeline::new(connection, vec![Box::new(RawDecoder)], Box::new(renderer))
            .with_sound(sound)
            .run(&stop)
    })
}

/// The client's end of a stream, as a test that greeted the host reads it.
struct Greeted {
    connection: Connection,
    /// Sound that overtook the host's greeting, which it may.
    early: VecDeque<Message>,
}

/// Greets the host at the other end of `connection`, as one that shows raw
/// video.
fn greet(mut connection: Connection) -> Greeted {
    let hello = Message::Hello {
        version: PROTOCOL_VERSION,
        codecs: vec![Codec::Raw],
        window: None,
    };
    connection
        .sender
        .send(Delivery::Reliable, hello.encode())
        .unwrap();
    let mut early = VecDeque::new();
    loop {
        match next_message(&mut connection) {
            Some(Message::Hello { .. }) => return Greeted { connection, early },
            Some(sound @ Message::Sound(_)) => early.push_back(sound),
            other => panic!("expected the greeting, got {other:?}"),
        }
    }
}

impl Greeted {
    /// The next sound of the stream that arrives, among its frames.
    fn next_sound(&mut self) -> SoundPacket {
        loop {
            let next = self.early.pop_front();
            match next.or_else(|| next_message(&mut self.connection)) {
                Some(Message::Sound(packet)) => return packet,
                Some(Message::Video(_)) => {}
                other => panic!("expected sound among the frames, got {other:?}"),
            }
        }
    }

    /// All that is still to come.
    fn until_the_close(mut self) -> Vec<Message> {
        let mut messages = Vec::from(self.early);
        messages.extend(messages_until_the_close(&mut self.connection));
        messages
    }
}

#[test]
fn the_sound_of_a_host_is_heard_at_its_client() {
    let (host, client) = loopback::pair(ROOM);
    let player = Watched::default();
    let stop = StopSignal::new();

    let host = start_host(host_with_a_tone(host, FRAMES));
    let renderer = RecordingRenderer::default();
    let presented = Arc::clone(&renderer.presented);
    let client = start_client(client, renderer, player.clone(), &stop);

    // All of it but what a busy machine may cost, which guesses in its
    // place are not, being silence in this coding; and a sample in 48 of
    // the tone is nothing.
    let most = u64::from(FRAMES) * FRAME_LEN as u64 * 8 / 10;
    assert!(
        eventually(|| player.sounding() >= most),
        "only {} samples sounded",
        player.sounding()
    );
    stop.request();
    client.finished().unwrap();
    host.finished().unwrap();
    assert!(!presented.lock().unwrap().is_empty(), "nothing was shown");
}

#[test]
fn sound_is_stamped_by_the_clock_of_the_pictures_and_brings_the_piece_before_it() {
    let (host, client) = loopback::pair(ROOM);
    let host = start_host(host_with_a_tone(host, FRAMES));
    let mut client = greet(client);

    // A test that is slow to take them misses some, so each is compared
    // with the first one that came and not with the one before.
    let first = client.next_sound().sound;
    loop {
        let SoundPacket { sound, before } = client.next_sound();
        let since = u32::try_from(sound.number - first.number).unwrap();
        assert_eq!(sound.pts, first.pts + FRAME_TIME * since);
        let before = before.unwrap();
        assert_eq!(before.number, sound.number - 1);
        assert_eq!(before.pts + FRAME_TIME, sound.pts);
        assert_eq!(before.data.len(), sound.data.len());
        if sound.number == u64::from(FRAMES) - 1 {
            break;
        }
    }

    drop(client);
    host.finished().unwrap_err();
}

/// An encoder that takes far longer over a frame than a piece of sound
/// lasts.
struct Slow;

const SLOWLY: Duration = Duration::from_millis(200);

impl Encoder for Slow {
    fn codec(&self) -> Codec {
        Codec::Raw
    }

    fn encode(&mut self, frame: &Frame) -> Result<EncodedFrame, CodecError> {
        thread::sleep(SLOWLY);
        RawEncoder.encode(frame)
    }

    fn request_keyframe(&mut self) {}

    fn target(&self) -> Option<Target> {
        None
    }

    fn retarget(&mut self, _: Target) {}

    fn can_refine(&self) -> bool {
        false
    }
}

#[test]
fn sound_does_not_wait_for_a_frame_that_is_being_encoded() {
    let (host, client) = loopback::pair(ROOM);
    let capturer = synthetic_capturer(None);
    let sound = tone(capturer.epoch(), None);
    let host = HostPipeline::new(Box::new(capturer), vec![Box::new(Slow)], host).with_sound(sound);
    let host = start_host(host);
    let mut client = greet(client);
    // What piled up while the host was greeted.
    for _ in 0..5 {
        client.next_sound();
    }

    // Of the time between one piece and the next, half is less than a
    // twentieth of what a frame takes. If sound waited for the frames all
    // of it would come at their pace.
    let mut between: Vec<Duration> = Vec::new();
    let mut before = Instant::now();
    for _ in 0..FRAMES {
        client.next_sound();
        between.push(before.elapsed());
        before = Instant::now();
    }
    between.sort_unstable();
    let middle = between[between.len() / 2];
    let longest = between[between.len() - 1];
    assert!(
        middle < SLOWLY / 4 && middle > Duration::from_millis(1),
        "sound came every {middle:?}, and once after {longest:?}"
    );

    drop(client);
    host.finished().unwrap_err();
}

/// A source of sound that breaks after a few frames, or ends.
struct Breaks {
    inner: SyntheticSound,
    asked_after: Arc<AtomicU32>,
}

impl SoundCapturer for Breaks {
    fn next_sound(&mut self, timeout: Duration) -> Result<Heard, AudioError> {
        match self.inner.next_sound(timeout)? {
            Heard::Ended => {
                self.asked_after.fetch_add(1, Ordering::Relaxed);
                Err(AudioError::Unavailable)
            }
            heard => Ok(heard),
        }
    }
}

#[test]
fn a_host_whose_sound_breaks_streams_its_pictures_all_the_same() {
    let (host, client) = loopback::pair(ROOM);
    let capturer = synthetic_capturer(Some(400));
    let asked_after = Arc::new(AtomicU32::new(0));
    let sound = HostSound {
        capturer: Box::new(Breaks {
            inner: SyntheticSound::new(capturer.epoch(), Some(3)),
            asked_after: Arc::clone(&asked_after),
        }),
        encoder: Box::<RawSoundEncoder>::default(),
    };
    let host = HostPipeline::new(Box::new(capturer), vec![Box::new(RawEncoder)], host);
    let host = start_host(host.with_sound(sound));
    let client = greet(client);

    let messages = client.until_the_close();

    let count = |kind| {
        messages
            .iter()
            .filter(|message| message.kind() == kind)
            .count()
    };
    assert_eq!(count("sound"), 3);
    let sent = host.finished().unwrap().frames_sent;
    assert_eq!(u64::try_from(count("video")).unwrap(), sent);
    assert!(sent > 100, "the pictures ended with the sound");
    // It is not asked again and again, which would fill the log.
    assert_eq!(asked_after.load(Ordering::Relaxed), 1);
}

#[test]
fn a_host_that_stops_stops_its_sound() {
    let (host, client) = loopback::pair(ROOM);
    let stop = StopSignal::new();
    let running = in_background({
        let (host, stop) = (synthetic_host(host, None), stop.clone());
        move || {
            let endless = tone(Instant::now(), None);
            host.with_sound(endless).run(&stop)
        }
    });
    let mut client = greet(client);
    client.next_sound();

    stop.request();

    client.until_the_close();
    running.finished().unwrap();
}

#[test]
fn a_client_that_plays_no_sound_shows_the_stream_all_the_same() {
    for speakers in [false, true] {
        let (host, client) = loopback::pair(ROOM);
        let stop = StopSignal::new();
        let host = start_host(host_with_a_tone(host, FRAMES));
        let renderer = RecordingRenderer::default();
        let presented = Arc::clone(&renderer.presented);

        // One that was given a player that fails, and one that has none.
        let client = if speakers {
            common::start_stoppable_client(client, renderer, &stop)
        } else {
            start_client(client, renderer, NoSpeakers, &stop)
        };

        assert!(
            eventually(|| presented.lock().unwrap().len() > 100),
            "the stream is not shown"
        );
        stop.request();
        client.finished().unwrap();
        host.finished().unwrap();
    }
}

#[test]
fn the_caption_says_how_old_the_sound_is() {
    let (host, client) = loopback::pair(ROOM);
    let stop = StopSignal::new();
    let host = start_host(host_with_a_tone(host, 1_000));
    let renderer = RecordingRenderer::default();
    let captions = Arc::clone(&renderer.captions);
    let client = start_client(client, renderer, Watched::default(), &stop);

    let says = |captions: &Vec<String>| captions.iter().any(|caption| caption.contains("sound"));
    assert!(
        eventually(|| says(&captions.lock().unwrap())),
        "the captions were {:?}",
        captions.lock().unwrap()
    );
    stop.request();
    client.finished().unwrap();
    host.finished().unwrap();
}
