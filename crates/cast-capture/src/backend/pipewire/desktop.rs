//! A desktop played by a test: a node of the session's own PipeWire that
//! offers a screen as `KWin` does, with its pointer beside the picture. It
//! asks the user nothing and draws nothing.

use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use pipewire::context::ContextRc;
use pipewire::main_loop::MainLoopRc;
use pipewire::properties::properties;
use pipewire::spa;
use pipewire::spa::buffer::{Chunk, ChunkFlags};
use pipewire::spa::param::ParamType;
use pipewire::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pipewire::spa::param::video::VideoFormat;
use pipewire::spa::pod::{self, Object, Pod, Property, Value};
use pipewire::spa::utils::{Direction, Fraction, Id, Rectangle, SpaTypes};
use pipewire::stream::{Stream, StreamFlags, StreamRc, StreamState};

use super::picture::written;

/// How long the session may take to join the desktop and who follows it.
const PATIENCE: Duration = Duration::from_secs(5);

/// The sides of its screen.
const SIDE: u32 = 64;

/// How often its screen refreshes, as `KWin` says it.
const REFRESHES: Fraction = Fraction {
    num: 164_997,
    denom: 1000,
};

/// The room `KWin` lends for its pointer, by its source.
const ROOM: usize = 28 + 20 + 256 * 256 * 4;

/// What it sends in one buffer.
pub(super) struct Sent {
    /// The shade of all of the picture, or none when only the pointer has
    /// moved.
    pub(super) picture: Option<u8>,
    /// Where the pointer is.
    pub(super) pointer: (i32, i32),
    /// The sides of the pointer, white, if its looks are new.
    pub(super) looks: Option<u32>,
}

enum Command {
    Send(Sent),
    Stop,
}

/// The desktop, which is gone when this is dropped.
pub(super) struct Desktop {
    commands: pipewire::channel::Sender<Command>,
    states: mpsc::Receiver<(StreamState, u32)>,
    thread: Option<JoinHandle<()>>,
}

impl Desktop {
    /// Starts one, and returns the id of its node.
    pub(super) fn start() -> (Self, u32) {
        let (commands, commanded) = pipewire::channel::channel();
        let (says, states) = mpsc::channel();
        let thread = thread::spawn(move || run(commanded, says));
        let desktop = Self {
            commands,
            states,
            thread: Some(thread),
        };
        let node = desktop.reaches(&StreamState::Paused);
        (desktop, node)
    }

    /// Waits until somebody follows it.
    pub(super) fn is_followed(&self) {
        self.reaches(&StreamState::Streaming);
    }

    pub(super) fn sends(&self, sent: Sent) {
        assert!(self.commands.send(Command::Send(sent)).is_ok());
    }

    fn reaches(&self, wanted: &StreamState) -> u32 {
        loop {
            let (state, node) = self
                .states
                .recv_timeout(PATIENCE)
                .unwrap_or_else(|_| panic!("the desktop never was {wanted:?}"));
            if state == *wanted {
                return node;
            }
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(commanded: pipewire::channel::Receiver<Command>, says: mpsc::Sender<(StreamState, u32)>) {
    let main_loop = MainLoopRc::new(None).unwrap();
    let context = ContextRc::new(&main_loop, None).unwrap();
    let core = context.connect_rc(None).unwrap();
    let properties = properties! {
        *pipewire::keys::MEDIA_CLASS => "Stream/Output/Video",
        *pipewire::keys::MEDIA_ROLE => "Screen",
    };
    let stream = StreamRc::new(core, "niquincast-played-desktop", properties).unwrap();
    let _listener = stream
        .add_local_listener::<()>()
        .state_changed(move |stream, (), _, state| {
            let _ = says.send((state, stream.node_id()));
        })
        .param_changed(|stream, (), id, param| {
            if id == ParamType::Format.as_raw() && param.is_some() {
                let settled = [memory(), pointer_beside()];
                let mut settled = settled.each_ref().map(|pod| Pod::from_bytes(pod).unwrap());
                stream.update_params(&mut settled).unwrap();
            }
        })
        .register()
        .unwrap();
    let offer = screen();
    stream
        .connect(
            Direction::Output,
            None,
            StreamFlags::DRIVER | StreamFlags::MAP_BUFFERS,
            &mut [Pod::from_bytes(&offer).unwrap()],
        )
        .unwrap();
    let _commanded = commanded.attach(main_loop.loop_(), {
        let (main_loop, stream) = (main_loop.clone(), stream.clone());
        move |command| match command {
            Command::Send(sent) => send(&stream, &sent),
            Command::Stop => main_loop.quit(),
        }
    });
    main_loop.run();
}

/// The one kind of picture it offers, whenever its screen changes.
fn screen() -> Vec<u8> {
    let size = Rectangle {
        width: SIDE,
        height: SIDE,
    };
    written(pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        pod::property!(FormatProperties::VideoFormat, Id, VideoFormat::BGRx),
        pod::property!(FormatProperties::VideoSize, Rectangle, size),
        pod::property!(
            FormatProperties::VideoFramerate,
            Fraction,
            Fraction { num: 0, denom: 1 }
        ),
        pod::property!(
            FormatProperties::VideoMaxFramerate,
            Choice,
            Range,
            Fraction,
            REFRESHES,
            Fraction { num: 0, denom: 1 },
            REFRESHES
        ),
    ))
    .unwrap()
}

/// That each buffer has room for a picture, in memory.
fn memory() -> Vec<u8> {
    let number = |key, value: u32| Property::new(key, Value::Int(value.cast_signed()));
    written(Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: ParamType::Buffers.as_raw(),
        properties: vec![
            number(spa::sys::SPA_PARAM_BUFFERS_buffers, 4),
            number(spa::sys::SPA_PARAM_BUFFERS_blocks, 1),
            number(spa::sys::SPA_PARAM_BUFFERS_size, SIDE * SIDE * 4),
            number(spa::sys::SPA_PARAM_BUFFERS_stride, SIDE * 4),
        ],
    })
    .unwrap()
}

/// That each buffer has room for the pointer: exactly this much.
fn pointer_beside() -> Vec<u8> {
    written(Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(
                spa::sys::SPA_PARAM_META_type,
                Value::Id(Id(spa::sys::SPA_META_Cursor)),
            ),
            Property::new(
                spa::sys::SPA_PARAM_META_size,
                Value::Int(i32::try_from(ROOM).unwrap()),
            ),
        ],
    })
    .unwrap()
}

/// Sends one buffer. Like `KWin`, it marks one without a picture as spoiled
/// and leaves its size as if there were one.
fn send(stream: &Stream, sent: &Sent) {
    let mut buffer = stream.dequeue_buffer().expect("no buffer is free");
    let said = buffer.find_meta::<Room>().expect("no room for the pointer");
    said.write(sent);

    let data = &mut buffer.datas_mut()[0];
    if let Some(shade) = sent.picture {
        data.data().unwrap().fill(shade);
    }
    let chunk = data.chunk_mut();
    *chunk.offset_mut() = 0;
    *chunk.size_mut() = SIDE * SIDE * 4;
    *chunk.stride_mut() = i32::try_from(SIDE * 4).unwrap();
    mark(chunk, sent.picture.is_none());
    // It goes when it is dropped: this is the node that sets the pace.
}

/// Says whether what `chunk` holds is spoiled.
#[allow(
    unsafe_code,
    reason = "the bindings read these flags and cannot set them"
)]
fn mark(chunk: &mut Chunk, is_spoiled: bool) {
    let flags = if is_spoiled {
        ChunkFlags::CORRUPTED
    } else {
        ChunkFlags::empty()
    };
    let raw = std::ptr::from_mut(chunk).cast::<spa::sys::spa_chunk>();
    // SAFETY: a `Chunk` is a `spa_chunk` and nothing else, and it is
    // borrowed for writing here.
    unsafe { (*raw).flags = flags.bits() };
}

/// The room a buffer has for the pointer. It is lent to be written to, which
/// cells allow through the reference the bindings give.
#[repr(transparent)]
struct Room([std::cell::Cell<u8>; ROOM]);

impl spa::buffer::meta::Metadata for Room {
    const META_TYPE: u32 = spa::sys::SPA_META_Cursor;
}

impl Room {
    fn write(&self, sent: &Sent) {
        let ((x, y), side) = (sent.pointer, sent.looks.unwrap_or(0));
        let bitmap = if side == 0 { 0 } else { 28 };
        let fields = [
            // `spa_meta_cursor`: id, flags, place, hotspot, bitmap.
            1,
            0,
            x.cast_unsigned(),
            y.cast_unsigned(),
            0,
            0,
            bitmap,
            // `spa_meta_bitmap`: format, size, stride, offset.
            VideoFormat::RGBA.as_raw(),
            side,
            side,
            side * 4,
            20,
        ];
        let pixels = usize::try_from(side * side * 4).unwrap();
        let bytes = fields.into_iter().flat_map(u32::to_ne_bytes);
        let bytes = bytes.chain(std::iter::repeat_n(0xFF, pixels));
        for (cell, byte) in self.0.iter().zip(bytes) {
            cell.set(byte);
        }
    }
}
