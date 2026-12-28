//! The thread that listens to an output: it runs the loop of PipeWire,
//! which calls back with every block of samples.

use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use pipewire::context::ContextRc;
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::properties;
use pipewire::spa;
use pipewire::spa::buffer::ChunkFlags;
use pipewire::spa::param::ParamType;
use pipewire::spa::param::audio::{AudioFormat, AudioInfoRaw};
use pipewire::spa::pod::serialize::PodSerializer;
use pipewire::spa::pod::{Object, Pod, Value};
use pipewire::spa::utils::{Direction, SpaTypes};
use pipewire::stream::{Stream, StreamFlags, StreamListener, StreamRc, StreamState};

use super::cutter::Cutter;
use super::queue::Queue;
use crate::AudioError;
use crate::sound::{SAMPLE_RATE, Stereo};

/// How often this program would like to be called: every 256 samples, 5.3
/// ms. PipeWire runs all that is joined to an output at the pace of the one
/// that asks for the shortest, in powers of two, and asking for the 480 of
/// a frame gives the same.
const LATENCY: &str = "256/48000";

/// A thread that listens. Dropping it ends the thread.
pub(super) struct Following {
    stop: pipewire::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Following {
    /// Starts to listen to the default output, leaving what it plays in
    /// `queue`, stamped with the time from `epoch` to its capture.
    ///
    /// Returns once PipeWire was asked for the stream. What becomes of it
    /// later is reported through `queue`.
    ///
    /// # Errors
    ///
    /// Returns an [`AudioError`] when PipeWire cannot be reached or refuses
    /// the stream.
    pub(super) fn start(queue: Arc<Queue>, epoch: Instant) -> Result<Self, AudioError> {
        let (stop, stopped) = pipewire::channel::channel();
        let (started, starting) = mpsc::channel();

        let thread = thread::Builder::new()
            .name("cast-audio".to_owned())
            .spawn(move || follow(&queue, epoch, stopped, &started))
            .map_err(backend)?;
        let following = Self {
            stop,
            thread: Some(thread),
        };

        // The stream is made by the thread that runs it, which says here
        // how that went.
        match starting.recv() {
            Ok(Ok(())) => Ok(following),
            Ok(Err(refused)) => Err(refused),
            Err(_) => Err(AudioError::Backend(
                "the thread that listens ended before it began".into(),
            )),
        }
    }
}

impl std::fmt::Debug for Following {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Following")
            .field("thread", &self.thread)
            .finish_non_exhaustive()
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        // Nobody listens if the thread has already ended.
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            // A panic of that thread has been logged; there is nothing to
            // add to it here.
            let _ = thread.join();
        }
    }
}

/// Listens until it is told to stop, on the thread that calls it.
fn follow(
    queue: &Arc<Queue>,
    epoch: Instant,
    stopped: pipewire::channel::Receiver<()>,
    started: &mpsc::Sender<Result<(), AudioError>>,
) {
    let connected = match connect(queue, epoch) {
        Ok(connected) => connected,
        Err(refused) => {
            // Nobody waits if the capturer is already gone.
            let _ = started.send(Err(refused));
            return;
        }
    };

    let _stopped = stopped.attach(connected.main_loop.loop_(), {
        let main_loop = connected.main_loop.clone();
        move |()| main_loop.quit()
    });
    let _ = started.send(Ok(()));
    connected.main_loop.run();
}

/// What has to stay alive while a stream is followed.
///
/// Its fields are declared in the order they have to go. A listener takes
/// itself off the list its stream keeps, so it must go while the stream is
/// still there: afterwards it would write into memory that was freed. The
/// stream in turn needs the loop it runs on.
struct Connected {
    _listener: StreamListener<Listener>,
    _stream: StreamRc,
    main_loop: MainLoopRc,
}

fn connect(queue: &Arc<Queue>, epoch: Instant) -> Result<Connected, AudioError> {
    let main_loop = MainLoopRc::new(None).map_err(backend)?;
    let context = ContextRc::new(&main_loop, None).map_err(backend)?;
    let core = context.connect_rc(None).map_err(backend)?;

    let stream = StreamRc::new(
        core,
        "niquincast-sound",
        properties! {
            *pipewire::keys::MEDIA_TYPE => "Audio",
            *pipewire::keys::MEDIA_CATEGORY => "Capture",
            *pipewire::keys::MEDIA_ROLE => "Music",
            // What goes to an output, instead of what comes from an input.
            *pipewire::keys::STREAM_CAPTURE_SINK => "true",
            *pipewire::keys::NODE_LATENCY => LATENCY,
        },
    )
    .map_err(backend)?;
    let listener = stream
        .add_local_listener_with_user_data(Listener {
            queue: Arc::clone(queue),
            epoch,
            cutter: Cutter::default(),
            block: Vec::new(),
            connected: false,
        })
        .state_changed(|_, listener, _, state| listener.state_changed(state))
        .process(|stream, listener| listener.process(stream))
        .register()
        .map_err(backend)?;

    let offer = offer()?;
    let offer = Pod::from_bytes(&offer)
        .ok_or_else(|| AudioError::Backend("the format of the sound cannot be written".into()))?;
    stream
        .connect(
            Direction::Input,
            // The session manager joins it to the default output, and to
            // the next one when that changes.
            None,
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut [offer],
        )
        .map_err(backend)?;

    Ok(Connected {
        _listener: listener,
        _stream: stream,
        main_loop,
    })
}

/// The one format that is asked for. PipeWire converts whatever an output
/// takes to it.
fn offer() -> Result<Vec<u8>, AudioError> {
    let mut position = [0; spa::sys::SPA_AUDIO_MAX_CHANNELS as usize];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
    position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    let mut format = AudioInfoRaw::new();
    format.set_format(AudioFormat::F32LE);
    format.set_rate(SAMPLE_RATE);
    format.set_channels(2);
    format.set_position(position);

    let description = Value::Object(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: format.into(),
    });
    let written = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &description);
    written
        .map(|(cursor, _)| cursor.into_inner())
        .map_err(|failure| AudioError::Backend(failure.to_string().into()))
}

/// What the callbacks of a stream know from one call to the next.
struct Listener {
    queue: Arc<Queue>,
    /// What the timestamps of the sound count from.
    epoch: Instant,
    cutter: Cutter,
    /// The samples of one call, kept for its memory.
    block: Vec<Stereo>,
    /// Set once the stream was made.
    connected: bool,
}

impl Listener {
    fn state_changed(&mut self, state: StreamState) {
        tracing::debug!(?state, "the sound stream changed state");
        match state {
            StreamState::Error(reason) => self.queue.fail(reason),
            // Without an output to listen to it stays paused.
            StreamState::Paused | StreamState::Streaming => self.connected = true,
            StreamState::Unconnected if self.connected => self.queue.end(),
            StreamState::Unconnected | StreamState::Connecting => {}
        }
    }

    fn process(&mut self, stream: &Stream) {
        self.block.clear();
        // More than one waits when this thread was late.
        while let Some(mut buffer) = stream.dequeue_buffer() {
            let Some(data) = buffer.datas_mut().first_mut() else {
                continue;
            };
            let chunk = data.chunk();
            if chunk.flags().contains(ChunkFlags::CORRUPTED) {
                continue;
            }
            let start = chunk.offset() as usize;
            let len = chunk.size() as usize;
            let bytes = data
                .data()
                .and_then(|bytes| bytes.get(start..)?.get(..len))
                .unwrap_or_default();
            self.block.extend(samples(bytes));
        }
        // The last sample was captured when PipeWire called, a moment ago.
        let end = self.epoch.elapsed();
        self.cutter
            .cut(&self.block, end, |sound| self.queue.put(sound));
    }
}

/// The samples in `bytes`, which PipeWire writes one channel after the
/// other.
fn samples(bytes: &[u8]) -> impl Iterator<Item = Stereo> + '_ {
    let (values, _) = bytes.as_chunks::<4>();
    let (pairs, _) = values.as_chunks::<2>();
    pairs.iter().map(|pair| pair.map(f32::from_le_bytes))
}

fn backend(error: impl std::error::Error + Send + Sync + 'static) -> AudioError {
    AudioError::Backend(Box::new(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_read_in_pairs_and_a_rest_is_left() {
        let mut bytes: Vec<u8> = [0.5_f32, -1.0, 0.25, 0.75, 9.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        bytes.push(1);

        let read: Vec<Stereo> = samples(&bytes).collect();

        assert_eq!(read, [[0.5, -1.0], [0.25, 0.75]]);
    }

    #[test]
    fn the_format_asked_for_can_be_read_back() {
        let offer = offer().unwrap();

        let mut format = AudioInfoRaw::new();
        format.parse(Pod::from_bytes(&offer).unwrap()).unwrap();

        assert_eq!(format.format(), AudioFormat::F32LE);
        assert_eq!((format.rate(), format.channels()), (48_000, 2));
    }
}
