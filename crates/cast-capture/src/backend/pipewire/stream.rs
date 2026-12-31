//! The thread that follows a screen: it runs the loop of PipeWire, which
//! calls back with every picture the desktop sends.
//!
//! Given the card of an encoder, it asks the desktop for pictures on the
//! card first and copies each there; it falls back to memory, for good,
//! when the desktop lends none, when a picture cannot be copied, or when
//! it is told that the encoder takes none (ADR 0031).
//!
//! Where the pointer comes beside the picture, every buffer tells of it, and
//! one that comes because it has moved tells of nothing else (ADR 0053).

use std::cell::Cell;
use std::num::NonZeroU32;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use cast_frame::{Frame, GpuDevice};

use pipewire::buffer::Buffer;
use pipewire::context::ContextRc;
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::properties;
use pipewire::spa::buffer::DataType;
use pipewire::spa::param::ParamType;
use pipewire::spa::pod::Pod;
use pipewire::spa::utils::{Direction, Fraction};
use pipewire::stream::{Stream, StreamFlags, StreamListener, StreamRc, StreamState};

use super::card::{Copier, DmaBuf};
use super::cursor::{self, Cursor, Said};
use super::frames::Frames;
use super::picture::{self, Chunk, Layout, Place, Readable, Unusable};
use crate::CaptureError;
use crate::backend::SCREEN_FRAME_RATE;

/// A stream of PipeWire that shows a screen.
#[derive(Debug)]
pub(super) struct Source {
    /// The connection to PipeWire through which the screen is offered, or
    /// `None` for the one every program of the session can use.
    pub(super) remote: Option<OwnedFd>,
    /// Which of the things on offer there is the screen.
    pub(super) node: u32,
    /// Whether the pointer is no part of the pictures, and comes beside them.
    pub(super) pointer_beside: bool,
}

/// A thread that follows a screen. Dropping it ends the thread.
pub(super) struct Following {
    commands: pipewire::channel::Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

/// What the loop of PipeWire is told.
enum Command {
    /// Take pictures in memory alone from now on.
    KeepToMemory,
    /// Take no more than this many pictures a second from now on.
    KeepToRate(NonZeroU32),
    /// End.
    Stop,
}

impl Following {
    /// Starts to follow `source`, leaving each of its pictures in `frames`:
    /// on `device` where the desktop lends it on the card and a device is
    /// given, in memory otherwise.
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
        device: Option<GpuDevice>,
    ) -> Result<Self, CaptureError> {
        let (commands, commanded) = pipewire::channel::channel();
        let (started, starting) = mpsc::channel();

        let thread = thread::Builder::new()
            .name("cast-capture".to_owned())
            .spawn(move || follow(source, &frames, epoch, device, commanded, &started))
            .map_err(backend)?;
        let following = Self {
            commands,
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

impl Following {
    /// Takes pictures in memory alone from now on, and none on the card.
    pub(super) fn keep_to_memory(&self) {
        // Nobody listens if the thread has already ended.
        let _ = self.commands.send(Command::KeepToMemory);
    }
}

impl Following {
    /// Takes no more than `most` pictures a second from now on, or than at
    /// first.
    pub(super) fn keep_to_rate(&self, most: Option<NonZeroU32>) {
        let most = most.unwrap_or(SCREEN_FRAME_RATE);
        // Nobody listens if the thread has already ended.
        let _ = self.commands.send(Command::KeepToRate(most));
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
        let _ = self.commands.send(Command::Stop);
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
    device: Option<GpuDevice>,
    commanded: pipewire::channel::Receiver<Command>,
    started: &mpsc::Sender<Result<(), CaptureError>>,
) {
    let connected = match connect(source, frames, epoch, device) {
        Ok(connected) => connected,
        Err(refused) => {
            // Nobody waits if the capturer is already gone.
            let _ = started.send(Err(refused));
            return;
        }
    };

    let _commanded = commanded.attach(connected.main_loop.loop_(), {
        let main_loop = connected.main_loop.clone();
        let stream = connected.stream.clone();
        let asked = Rc::clone(&connected.asked);
        let frames = Arc::clone(frames);
        move |command| match command {
            Command::Stop => main_loop.quit(),
            Command::KeepToMemory => asked.keep_to_memory(&stream, &frames),
            Command::KeepToRate(most) => asked.keep_to_rate(most, &stream, &frames),
        }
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
    stream: StreamRc,
    main_loop: MainLoopRc,
    asked: Rc<Asked>,
}

/// What the desktop is asked for.
struct Asked {
    /// The modifiers that are read on the graphics card, of a stream whose
    /// pictures may be there.
    readable: Option<Readable>,
    /// Set once pictures are taken in memory alone.
    in_memory: Cell<bool>,
    /// The most pictures a second.
    at_most: Cell<NonZeroU32>,
}

impl Asked {
    /// All of it, the most wanted first, as the desktop reads it.
    fn offers(&self) -> Result<Vec<Vec<u8>>, CaptureError> {
        let at_most = self.at_most.get();
        match &self.readable {
            Some(readable) if !self.in_memory.get() => picture::offers(readable, at_most),
            _ => picture::offer(at_most).map(|offer| vec![offer]),
        }
        .map_err(backend)
    }

    /// Takes pictures in memory alone from now on: tells the desktop so,
    /// which starts the stream anew, and leaves out every picture on the card
    /// meanwhile.
    fn keep_to_memory(&self, stream: &Stream, frames: &Frames) {
        frames.drop_any_on_the_card();
        if !self.in_memory.replace(true) {
            self.ask_anew(stream, frames);
        }
    }

    /// Takes no more than `at_most` pictures a second from now on: tells the
    /// desktop so, if that is something new, which starts the stream anew.
    fn keep_to_rate(&self, at_most: NonZeroU32, stream: &Stream, frames: &Frames) {
        if self.at_most.replace(at_most) != at_most {
            self.ask_anew(stream, frames);
        }
    }

    /// Asks for all of it once more, in a stream that runs.
    fn ask_anew(&self, stream: &Stream, frames: &Frames) {
        let asked = self.offers().and_then(|offers| {
            let mut offers = descriptions(&offers)?;
            stream.update_params(&mut offers).map_err(backend)
        });
        if let Err(failure) = asked {
            frames.fail(failure);
        }
    }
}

fn connect(
    source: Source,
    frames: &Arc<Frames>,
    epoch: Instant,
    device: Option<GpuDevice>,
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
    // Made on this thread, which its context of OpenGL is current on.
    let copier = device.and_then(|device| match Copier::onto(&device) {
        Ok(copier) => Some(copier),
        Err(failure) => {
            tracing::warn!(%failure, "the screen cannot be copied on the graphics card: it is captured in memory");
            None
        }
    });
    let readable = copier
        .as_ref()
        .map(readable_by)
        .filter(|readable| readable.iter().any(|modifiers| !modifiers.is_empty()));
    let copier = copier.filter(|_| readable.is_some());
    let asked = Rc::new(Asked {
        in_memory: Cell::new(copier.is_none()),
        readable,
        at_most: Cell::new(SCREEN_FRAME_RATE),
    });
    let watcher = Watcher {
        frames: Arc::clone(frames),
        layout: None,
        epoch,
        connected: false,
        cursor: source.pointer_beside.then(Cursor::default),
        copier,
        asked: Rc::clone(&asked),
    };
    let listener = stream
        .add_local_listener_with_user_data(watcher)
        .state_changed(|_, watcher, _, state| watcher.state_changed(state))
        .param_changed(|stream, watcher, id, param| watcher.param_changed(stream, id, param))
        .process(|stream, watcher| watcher.process(stream))
        .register()
        .map_err(backend)?;

    let offers = asked.offers()?;
    let mut offers = descriptions(&offers)?;
    stream
        .connect(
            Direction::Input,
            Some(source.node),
            // PipeWire maps the memory of each buffer, so its pictures can
            // be read as they are. A buffer on the card is not mapped.
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
            &mut offers,
        )
        .map_err(backend)?;

    Ok(Connected {
        _listener: listener,
        stream,
        main_loop,
        asked,
    })
}

/// The modifiers `copier` reads, of each layout a desktop is asked for. A
/// layout whose modifiers cannot be listed has none.
fn readable_by(copier: &Copier) -> Readable {
    picture::FORMATS.map(|format| {
        copier
            .modifiers(picture::fourcc_of(format))
            .unwrap_or_else(|failure| {
                tracing::warn!(?format, %failure, "the modifiers of a layout cannot be listed");
                Vec::new()
            })
    })
}

/// The descriptions that PipeWire reads from each of `all`.
fn descriptions(all: &[Vec<u8>]) -> Result<Vec<&Pod>, CaptureError> {
    all.iter().map(|bytes| description(bytes)).collect()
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
    /// The pointer, where it comes beside the pictures.
    cursor: Option<Cursor>,
    /// What copies a picture on the card, while pictures may be there.
    copier: Option<Copier>,
    asked: Rc<Asked>,
}

impl Watcher {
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

        match settle(stream, format, self.cursor.is_some()) {
            Ok((layout, at_most)) => {
                tracing::info!(
                    width = layout.size.width,
                    height = layout.size.height,
                    format = ?layout.format,
                    place = ?layout.place,
                    at_most = %format_args!("{}/{} a second", at_most.num, at_most.denom),
                    "the desktop shares a screen"
                );
                self.layout = Some(layout);
                self.frames.come_at_most(whole(at_most));
            }
            Err(unusable) => self.frames.fail(unusable),
        }
    }

    fn process(&mut self, stream: &Stream) {
        // Only the newest picture is worth copying. Dropping a buffer hands
        // it back to PipeWire unread. A newer one that only tells of the
        // pointer does not take the place of a picture, and each is asked
        // for the pointer: how it looks is told once.
        let mut pictures = 0_u64;
        let newest = std::iter::from_fn(|| stream.dequeue_buffer())
            .inspect(|buffer| self.follow_the_pointer(buffer))
            .filter_map(|mut buffer| holds_a_picture(&mut buffer).then_some(buffer))
            .inspect(|_| pictures += 1)
            .last();
        self.frames.passed_over(pictures.saturating_sub(1));
        // Nothing follows the end of a stream, so nothing is copied for it.
        if self.frames.is_over() {
            return;
        }
        if self.asked.in_memory.get() {
            // Its resources go with it, on the thread they belong to.
            self.copier = None;
        }
        let (Some(mut buffer), Some(layout)) = (newest, self.layout) else {
            return;
        };
        let datas = buffer.datas_mut();
        let planes = datas.len();
        let Some(data) = datas.first_mut() else {
            return;
        };
        if data.type_() == DataType::DmaBuf {
            if let Some(frame) = self.on_the_card(stream, layout, data, planes) {
                self.frames.put(frame);
            }
            return;
        }

        let chunk = Chunk {
            offset: data.chunk().offset(),
            size: data.chunk().size(),
            stride: data.chunk().stride(),
        };
        // Only memory that can be read was asked for.
        let Some(memory) = data.data() else {
            self.frames.leave_out(Unusable::NotMapped);
            return;
        };

        let pts = self.epoch.elapsed();
        match picture::frame(layout, chunk, memory, pts) {
            Ok(frame) => self.frames.put(frame),
            Err(unusable) => self.frames.leave_out(unusable),
        }
    }

    /// Tells what `buffer` says of the pointer, where it comes beside the
    /// pictures.
    fn follow_the_pointer(&mut self, buffer: &Buffer<'_>) {
        let (Some(cursor), Some(layout)) = (&mut self.cursor, self.layout) else {
            return;
        };
        let Some(said) = buffer.find_meta::<Said>() else {
            // Every buffer is like this one: what each has beside its
            // picture is settled before the first.
            tracing::warn!("the desktop does not say where its pointer is: clients will see none");
            self.cursor = None;
            return;
        };
        for news in cursor.learn(said, layout.size) {
            tracing::trace!(?news, "the pointer changed");
            self.frames.say(news);
        }
    }

    /// The picture of a buffer on the card, copied there for the encoder;
    /// none for a buffer that is not to be read, and none, from now on, when
    /// it cannot be copied.
    fn on_the_card(
        &mut self,
        stream: &Stream,
        layout: Layout,
        data: &pipewire::spa::buffer::Data,
        planes: usize,
    ) -> Option<Frame> {
        // Before the desktop has settled on a modifier, and once pictures
        // are taken in memory alone, there is nothing to read.
        let Place::Card {
            modifier: Some(modifier),
        } = layout.place
        else {
            return None;
        };
        let copier = self.copier.as_mut()?;
        let chunk = data.chunk();
        let buffer = DmaBuf {
            fd: data.fd(),
            offset: chunk.offset(),
            // A negative stride would mean rows stored from the bottom up.
            stride: u32::try_from(chunk.stride()).ok()?,
            fourcc: picture::fourcc_of(layout.format),
            modifier,
            width: layout.size.width,
            height: layout.size.height,
        };
        // Stamped before it is copied, as a picture in memory is: the copy
        // counts in the time it takes to capture.
        let pts = self.epoch.elapsed();
        let on_card = if planes == 1 {
            copier.copy(&buffer).map_err(|failure| failure.to_string())
        } else {
            Err(Unusable::Planes(planes).to_string())
        };
        let frame = on_card.and_then(|picture| {
            Frame::from_gpu(layout.size, picture, pts).map_err(|failure| failure.to_string())
        });
        match frame {
            Ok(frame) => Some(frame),
            Err(failure) => {
                tracing::warn!(
                    %failure,
                    "a picture on the graphics card cannot be copied: the screen is captured in memory from now on"
                );
                self.asked.keep_to_memory(stream, &self.frames);
                None
            }
        }
    }
}

/// Whether `buffer` holds a picture, and not only news of the pointer.
fn holds_a_picture(buffer: &mut Buffer<'_>) -> bool {
    buffer.datas_mut().first().is_some_and(|data| {
        let chunk = data.chunk();
        picture::is_there(chunk.size(), chunk.flags())
    })
}

/// Reads the `format` the desktop settled on, and answers with the kinds of
/// buffer this side can read, and that they are to tell of the pointer if it
/// is `beside` the picture.
fn settle(stream: &Stream, format: &Pod, beside: bool) -> Result<(Layout, Fraction), CaptureError> {
    let announced = picture::announced(format).map_err(backend)?;
    let mut answer = vec![picture::buffers_for(announced.0.place).map_err(backend)?];
    if beside {
        answer.push(cursor::asked_for().map_err(backend)?);
    }
    let mut answer = descriptions(&answer)?;
    stream.update_params(&mut answer).map_err(backend)?;
    Ok(announced)
}

/// `rate` as a whole number of times a second, the nearest. None for a desktop
/// that names no limit.
fn whole(rate: Fraction) -> Option<NonZeroU32> {
    let whole = rate
        .num
        .saturating_add(rate.denom / 2)
        .checked_div(rate.denom)?;
    NonZeroU32::new(whole)
}

fn backend(error: impl std::error::Error + Send + Sync + 'static) -> CaptureError {
    CaptureError::Backend(Box::new(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_of_the_desktop_is_told_as_the_nearest_whole_number() {
        let whole = |num, denom| whole(Fraction { num, denom }).map(NonZeroU32::get);

        assert_eq!(whole(164_997, 1000), Some(165));
        assert_eq!(whole(59_940, 1000), Some(60));
        assert_eq!(whole(60, 1), Some(60));
        // No limit, and no number.
        assert_eq!(whole(0, 1), None);
        assert_eq!(whole(60, 0), None);
    }
}
