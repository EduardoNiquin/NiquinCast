//! The thread that follows a screen: it runs the loop of PipeWire, which
//! calls back with every picture the desktop sends.

use std::os::fd::OwnedFd;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use pipewire::context::ContextRc;
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::properties;
use pipewire::spa::param::ParamType;
use pipewire::spa::pod::Pod;
use pipewire::spa::utils::Direction;
use pipewire::stream::{Stream, StreamFlags, StreamListener, StreamRc, StreamState};

use super::frames::Frames;
use super::picture::{self, Chunk, Layout};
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
    /// to it later is reported through `frames`.
    ///
    /// # Errors
    ///
    /// Returns a [`CaptureError`] when PipeWire cannot be reached or refuses
    /// the stream.
    pub(super) fn start(source: Source, frames: Arc<Frames>) -> Result<Self, CaptureError> {
        let (stop, stops) = pipewire::channel::channel();
        let (started, starting) = mpsc::channel();

        let thread = thread::Builder::new()
            .name("cast-capture".to_owned())
            .spawn(move || follow(source, &frames, stops, &started))
            .map_err(backend)?;
        let following = Self {
            stop,
            thread: Some(thread),
        };

        // The stream is made by the thread that runs it, which says here
        // how that went.
        match starting.recv() {
            Ok(Ok(())) => Ok(following),
            Ok(Err(refused)) => Err(backend(refused)),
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
    stops: pipewire::channel::Receiver<Stop>,
    started: &mpsc::Sender<Result<(), pipewire::Error>>,
) {
    let connected = match connect(source, frames) {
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
struct Connected {
    main_loop: MainLoopRc,
    _stream: StreamRc,
    _listener: StreamListener<Watcher>,
}

fn connect(source: Source, frames: &Arc<Frames>) -> Result<Connected, pipewire::Error> {
    let main_loop = MainLoopRc::new(None)?;
    let context = ContextRc::new(&main_loop, None)?;
    let core = match source.remote {
        Some(remote) => context.connect_fd_rc(remote, None)?,
        None => context.connect_rc(None)?,
    };

    let stream = StreamRc::new(
        core,
        "niquincast-screen",
        properties! {
            *pipewire::keys::MEDIA_TYPE => "Video",
            *pipewire::keys::MEDIA_CATEGORY => "Capture",
            *pipewire::keys::MEDIA_ROLE => "Screen",
        },
    )?;
    let listener = stream
        .add_local_listener_with_user_data(Watcher::leaving_frames_in(frames))
        .state_changed(|_, watcher, _, state| watcher.state_changed(state))
        .param_changed(|_, watcher, id, param| watcher.param_changed(id, param))
        .process(|stream, watcher| watcher.process(stream))
        .register()?;

    let offer = picture::offer().map_err(|_| pipewire::Error::CreationFailed)?;
    let offer = Pod::from_bytes(&offer).ok_or(pipewire::Error::CreationFailed)?;
    stream.connect(
        Direction::Input,
        Some(source.node),
        // PipeWire maps the memory of each buffer, so its pictures can be
        // read as they are.
        StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
        &mut [offer],
    )?;

    Ok(Connected {
        main_loop,
        _stream: stream,
        _listener: listener,
    })
}

/// What the callbacks of a stream know from one call to the next.
struct Watcher {
    frames: Arc<Frames>,
    /// What the pictures look like, once the desktop has said.
    layout: Option<Layout>,
    /// When the first picture arrived: the start of the stream's time.
    first_picture: Option<Instant>,
}

impl Watcher {
    fn leaving_frames_in(frames: &Arc<Frames>) -> Self {
        Self {
            frames: Arc::clone(frames),
            layout: None,
            first_picture: None,
        }
    }

    fn state_changed(&mut self, state: StreamState) {
        tracing::debug!(?state, "the screen stream changed state");
        if let StreamState::Error(reason) = state {
            self.frames.fail(reason);
        }
    }

    fn param_changed(&mut self, id: u32, param: Option<&Pod>) {
        let Some(format) = param.filter(|_| id == ParamType::Format.as_raw()) else {
            return;
        };

        match picture::layout_of(format) {
            Ok(layout) => {
                tracing::info!(
                    width = layout.size.width,
                    height = layout.size.height,
                    format = ?layout.format,
                    "the desktop shares a screen"
                );
                self.layout = Some(layout);
            }
            Err(reason) => self.frames.fail(reason),
        }
    }

    fn process(&mut self, stream: &Stream) {
        // Only the newest picture is worth copying. Dropping a buffer hands
        // it back to PipeWire unread.
        let mut newest = None;
        while let Some(buffer) = stream.dequeue_buffer() {
            newest = Some(buffer);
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
        // A buffer without a picture only carries news about the pointer.
        // One that is not mapped is of a kind that was not asked for.
        let Some(memory) = data.data().filter(|_| chunk.size > 0) else {
            return;
        };

        let now = Instant::now();
        let pts = now.duration_since(*self.first_picture.get_or_insert(now));
        match picture::frame(layout, chunk, memory, pts) {
            Ok(frame) => self.frames.put(frame),
            Err(unusable) => self.frames.fail(unusable.to_string()),
        }
    }
}

fn backend(error: impl std::error::Error + Send + Sync + 'static) -> CaptureError {
    CaptureError::Backend(Box::new(error))
}
