//! The thread that follows a screen: it runs the loop of PipeWire, which
//! calls back with every picture the desktop sends.

use std::os::fd::OwnedFd;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use pipewire::context::ContextRc;
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::properties;
use pipewire::spa::buffer::ChunkFlags;
use pipewire::spa::param::ParamType;
use pipewire::spa::pod::Pod;
use pipewire::spa::utils::{Direction, Fraction};
use pipewire::stream::{Stream, StreamFlags, StreamListener, StreamRc, StreamState};

use super::frames::Frames;
use super::picture::{self, Chunk, Layout, Unusable};
use crate::CaptureError;

/// A stream of PipeWire that shows a screen.
#[derive(Debug)]
pub(super) struct Source {
    /// The connection to PipeWire through which the screen is offered, or
    /// `None` for the one every program of the session can use.
    pub(super) remote: Option<OwnedFd>,
    /// Which of the things on offer there is the screen.
    pub(super) node: u32,
}

/// A thread that follows a screen. Dropping it ends the thread.
pub(super) struct Following {
    stop: pipewire::channel::Sender<Stop>,
    thread: Option<JoinHandle<()>>,
}

/// Tells the loop of PipeWire to end.
struct Stop;

impl Following {
    /// Starts to follow `source`, leaving each of its pictures in `frames`.
    ///
    /// Returns once the stream is being set up by the desktop. What happens
    /// to it later is reported through `frames`, where each frame is
    /// stamped with the time from `epoch` to its capture.
    ///
    /// # Errors
    ///
    /// Returns a [`CaptureError`] when PipeWire cannot be reached or refuses
    /// the stream.
    pub(super) fn start(
        source: Source,
        frames: Arc<Frames>,
        epoch: Instant,
    ) -> Result<Self, CaptureError> {
        let (stop, stops) = pipewire::channel::channel();
        let (started, starting) = mpsc::channel();

        let thread = thread::Builder::new()
            .name("cast-capture".to_owned())
            .spawn(move || follow(source, &frames, epoch, stops, &started))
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
            Err(_) => Err(CaptureError::Backend(
                "the thread that follows the screen ended before it began".into(),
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
        let _ = self.stop.send(Stop);
        if let Some(thread) = self.thread.take() {
            // A panic of that thread has been logged; there is nothing to
            // add to it here.
            let _ = thread.join();
        }
    }
}

/// Follows `source` until it is told to stop, on the thread that calls it.
fn follow(
    source: Source,
    frames: &Arc<Frames>,
    epoch: Instant,
    stops: pipewire::channel::Receiver<Stop>,
    started: &mpsc::Sender<Result<(), CaptureError>>,
) {
    let connected = match connect(source, frames, epoch) {
        Ok(connected) => connected,
        Err(refused) => {
            // Nobody waits if the capturer is already gone.
            let _ = started.send(Err(refused));
            return;
        }
    };

    let _stops = stops.attach(connected.main_loop.loop_(), {
        let main_loop = connected.main_loop.clone();
        move |Stop| main_loop.quit()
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
    _listener: StreamListener<Watcher>,
    _stream: StreamRc,
    main_loop: MainLoopRc,
}

fn connect(
    source: Source,
    frames: &Arc<Frames>,
    epoch: Instant,
) -> Result<Connected, CaptureError> {
    let main_loop = MainLoopRc::new(None).map_err(backend)?;
    let context = ContextRc::new(&main_loop, None).map_err(backend)?;
    let core = match source.remote {
        Some(remote) => context.connect_fd_rc(remote, None),
        None => context.connect_rc(None),
    }
    .map_err(backend)?;

    let stream = StreamRc::new(
        core,
        "niquincast-screen",
        properties! {
            *pipewire::keys::MEDIA_TYPE => "Video",
            *pipewire::keys::MEDIA_CATEGORY => "Capture",
            *pipewire::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(backend)?;
    let listener = stream
        .add_local_listener_with_user_data(Watcher::leaving_frames_in(frames, epoch))
        .state_changed(|_, watcher, _, state| watcher.state_changed(state))
        .param_changed(|stream, watcher, id, param| watcher.param_changed(stream, id, param))
        .process(|stream, watcher| watcher.process(stream))
        .register()
        .map_err(backend)?;

    let offer = picture::offer().map_err(backend)?;
    stream
        .connect(
            Direction::Input,
            Some(source.node),
            // PipeWire maps the memory of each buffer, so its pictures can
            // be read as they are.
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut [description(&offer)?],
        )
        .map_err(backend)?;

    Ok(Connected {
        _listener: listener,
        _stream: stream,
        main_loop,
    })
}

/// The description that PipeWire reads from `bytes`.
fn description(bytes: &[u8]) -> Result<&Pod, CaptureError> {
    Pod::from_bytes(bytes).ok_or_else(|| {
        backend(Unusable::Unwritable(
            "it came out shorter than it says".to_owned(),
        ))
    })
}

/// What the callbacks of a stream know from one call to the next.
struct Watcher {
    frames: Arc<Frames>,
    /// What the pictures look like, once the desktop has said.
    layout: Option<Layout>,
    /// What the timestamps of the pictures count from.
    epoch: Instant,
    /// Set once the stream has been joined to the screen.
    connected: bool,
}

impl Watcher {
    fn leaving_frames_in(frames: &Arc<Frames>, epoch: Instant) -> Self {
        Self {
            frames: Arc::clone(frames),
            layout: None,
            epoch,
            connected: false,
        }
    }

    fn state_changed(&mut self, state: StreamState) {
        tracing::debug!(?state, "the screen stream changed state");
        match state {
            StreamState::Error(reason) => self.frames.fail(reason),
            StreamState::Paused | StreamState::Streaming => self.connected = true,
            // What the stream was joined to is gone: the screen is no
            // longer shared, or the connection to PipeWire broke.
            StreamState::Unconnected if self.connected => self.frames.end(),
            StreamState::Unconnected | StreamState::Connecting => {}
        }
    }

    fn param_changed(&mut self, stream: &Stream, id: u32, param: Option<&Pod>) {
        let Some(format) = param.filter(|_| id == ParamType::Format.as_raw()) else {
            return;
        };

        match settle(stream, format) {
            Ok((layout, at_most)) => {
                tracing::info!(
                    width = layout.size.width,
                    height = layout.size.height,
                    format = ?layout.format,
                    at_most = %format_args!("{}/{} a second", at_most.num, at_most.denom),
                    "the desktop shares a screen"
                );
                self.layout = Some(layout);
            }
            Err(unusable) => self.frames.fail(unusable),
        }
    }

    fn process(&mut self, stream: &Stream) {
        // Only the newest picture is worth copying. Dropping a buffer hands
        // it back to PipeWire unread.
        let mut newest = None;
        while let Some(buffer) = stream.dequeue_buffer() {
            newest = Some(buffer);
        }
        // Nothing follows the end of a stream, so nothing is copied for it.
        if self.frames.is_over() {
            return;
        }
        let (Some(mut buffer), Some(layout)) = (newest, self.layout) else {
            return;
        };
        let Some(data) = buffer.datas_mut().first_mut() else {
            return;
        };

        let chunk = Chunk {
            offset: data.chunk().offset(),
            size: data.chunk().size(),
            stride: data.chunk().stride(),
        };
        // A buffer without a picture only carries news about the pointer,
        // and one the desktop marks as spoiled holds no picture worth
        // showing.
        if chunk.size == 0 || data.chunk().flags().contains(ChunkFlags::CORRUPTED) {
            return;
        }
        // Only memory that can be read was asked for.
        let Some(memory) = data.data() else {
            self.frames.fail(Unusable::NotMapped);
            return;
        };

        let pts = self.epoch.elapsed();
        match picture::frame(layout, chunk, memory, pts) {
            Ok(frame) => self.frames.put(frame),
            Err(unusable) => self.frames.fail(unusable),
        }
    }
}

/// Reads the `format` the desktop settled on, and answers with the kinds of
/// buffer this side can read.
fn settle(stream: &Stream, format: &Pod) -> Result<(Layout, Fraction), CaptureError> {
    let announced = picture::announced(format).map_err(backend)?;
    let readable = picture::readable_buffers().map_err(backend)?;
    stream
        .update_params(&mut [description(&readable)?])
        .map_err(backend)?;
    Ok(announced)
}

fn backend(error: impl std::error::Error + Send + Sync + 'static) -> CaptureError {
    CaptureError::Backend(Box::new(error))
}
