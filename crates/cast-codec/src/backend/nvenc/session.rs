//! One session of NVENC: an encoder open on the card for pictures of one
//! size from one place, with the memory it reads them from and writes the
//! stream to.
//!
//! The session is set up as FFmpeg 9.0.3 set up its NVENC encoders for this
//! project (ADR 0013, 0016, 0021), but for the number of pictures it keeps
//! to refer back to, which recovery from a lost frame needs (ADR 0036), and
//! the room its rate control has to keep to the rate (ADR 0039).

#![allow(
    unsafe_code,
    reason = "every function in this module calls into NVENC's interface"
)]

use std::ffi::c_void;
use std::num::NonZeroU32;
use std::ptr::{self, NonNull};

use cast_frame::{Codec, CpuBuffer, Size};

use super::api::{self, Config, InitializeParams, Status};
use super::card::{self, Device};
use super::floor::FLOOR;
use super::library::Interface;
use super::references;

/// What the first pictures of a session are made with before the rate
/// control has seen any: what FFmpeg gave NVENC for a floor of 22 (ADR 0021).
const FIRST_QP: api::Qp = api::Qp {
    inter_p: 22,
    inter_b: 29,
    intra: 18,
};

/// Pictures on the card a session keeps registered with NVENC at once:
/// more than a capturer keeps in its pool.
const MOST_REGISTERED: usize = 16;

/// The frames' worth of bits a session may spend ahead of its rate.
///
/// The card keeps to its rate only with room for three or more. With the
/// room of one frame, which FFmpeg was given (ADR 0013), it spends up to
/// five times the rate on a picture that moves evenly, as the test pattern
/// does, from the session's start or after a change of rate alike; with two
/// and a half it still does at 1 to 1.5 Mbit/s. Four is one more than the
/// least that kept to every rate tried. It costs larger keyframes where the
/// rate is high, up to twice as large at 8 Mbit/s, which then take two
/// frames' time to send (ADR 0039).
const BUFFERED_FRAMES: u32 = 4;

/// What a session is opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shape {
    pub(super) size: Size,
    pub(super) input: Input,
}

/// Where the pictures of a session come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Input {
    /// Memory: blue, green, red and a byte that is not read, for each
    /// pixel, which NVENC calls ARGB.
    Memory,
    /// The session's own card.
    Card,
}

/// A picture on the card, as NVENC registers it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CardResource {
    /// `NV_ENC_INPUT_RESOURCE_TYPE`.
    pub(super) kind: u32,
    /// Where it is, as its type says.
    pub(super) resource: *mut c_void,
    /// Bytes from one row to the next.
    pub(super) pitch: u32,
    /// `NV_ENC_BUFFER_FORMAT`.
    pub(super) format: u32,
}

/// The pixels of a frame, where they are.
pub(super) enum Pixels<'a> {
    Memory(&'a CpuBuffer),
    Card(CardResource),
}

/// What a session made of one picture.
#[derive(Debug)]
pub(super) struct Encoded {
    pub(super) data: Vec<u8>,
    /// Whether it refers to no picture before it.
    pub(super) keyframe: bool,
    /// The average quantizer it was made with.
    pub(super) quantizer: u32,
    /// What the session calls it, to forget it by.
    pub(super) stamp: u64,
}

/// An encoder open on the card.
pub(super) struct Session {
    interface: &'static Interface,
    encoder: NonNull<c_void>,
    shape: Shape,
    /// How the session was set up, which a change of rate is told
    /// against. The parameters point at the configuration, so both stay
    /// where they are.
    initialized: Box<InitializeParams>,
    config: Box<Config>,
    /// Where NVENC leaves each frame.
    bitstream: *mut c_void,
    inputs: Inputs,
    /// The stamp of the next picture: how many came before it.
    next_stamp: u64,
    /// Whether the card leaves pictures out of what later ones refer to
    /// when it is asked.
    pub(super) forgets: bool,
    /// The frames a second it was opened for, which do not change while
    /// it runs.
    frame_rate: NonZeroU32,
    /// The bitrate it keeps to now, for `frame_rate`.
    bitrate: u32,
    /// The finest quantizer it uses now.
    pub(super) floor: u32,
    /// The pictures it keeps to refer back to. A frame the client lost can
    /// be left out of what later frames refer to while a picture made before
    /// it is among them.
    pub(super) references: u32,
    /// The card, kept for as long as the session is open on it.
    device: Device,
}

// SAFETY: NVENC ties a session to no thread, and this one is reached only
// through `&self` and `&mut self`.
unsafe impl Send for Session {}

/// Where a session reads its pictures from.
enum Inputs {
    /// A buffer of NVENC's that each picture is copied into.
    Memory(*mut c_void),
    /// Pictures on the card that NVENC knows, the most recent last.
    Card(Vec<Registered>),
}

/// A picture on the card that NVENC knows.
struct Registered {
    resource: *mut c_void,
    pitch: u32,
    handle: *mut c_void,
}

impl Session {
    /// Opens a session of `codec` on `device` for pictures of `shape`, at
    /// `bitrate` for `frame_rate` frames a second.
    pub(super) fn open(
        device: &Device,
        codec: Codec,
        shape: Shape,
        frame_rate: NonZeroU32,
        bitrate: u32,
    ) -> Result<Self, SessionError> {
        let interface = Interface::get().map_err(SessionError::Load)?;
        let encode_guid = match codec {
            Codec::Hevc => api::CODEC_HEVC,
            Codec::H264 => api::CODEC_H264,
            Codec::Raw => return Err(SessionError::NotACodec),
        };
        let functions = interface.functions();
        let _current = device.current();
        let mut params: api::OpenSessionParams = api::zeroed();
        params.version = api::OPEN_SESSION_VER;
        params.device_type = card::DEVICE_TYPE;
        params.device = device.handle();
        params.api_version = api::API_VERSION;
        let mut encoder = ptr::null_mut();
        let open = function(functions.open_encode_session_ex)?;
        // SAFETY: the parameters are of the interface's layout and
        // version, name a device that lives, and the session is written
        // where it is asked.
        let status = unsafe { open(&raw mut params, &raw mut encoder) };
        let Some(encoder) = NonNull::new(encoder) else {
            return Err(SessionError::failed(
                "opening a session",
                status,
                String::new(),
            ));
        };
        // Owned from here on: whatever fails below, it is closed.
        let mut session = Self {
            interface,
            encoder,
            shape,
            initialized: Box::new(api::zeroed()),
            config: Box::new(api::zeroed()),
            bitstream: ptr::null_mut(),
            inputs: Inputs::Card(Vec::new()),
            next_stamp: 0,
            forgets: false,
            frame_rate,
            bitrate,
            floor: FLOOR,
            references: references::kept(codec, shape.size),
            device: device.clone(),
        };
        session.check("opening a session", status)?;
        if let Some(most) = session.most(encode_guid)
            && (shape.size.width > most.width || shape.size.height > most.height)
        {
            return Err(SessionError::TooLarge { most });
        }
        session.initialize(encode_guid, codec)?;
        session.forgets = session
            .ability(encode_guid, api::CAPS_REFERENCE_INVALIDATION)
            .is_some_and(|forgets| forgets != 0);
        session.make_buffers()?;
        Ok(session)
    }

    /// What the session is open for.
    pub(super) const fn shape(&self) -> Shape {
        self.shape
    }

    /// The frames a second it was opened for.
    pub(super) const fn frame_rate(&self) -> NonZeroU32 {
        self.frame_rate
    }

    /// Bits the session may spend ahead of `bitrate`: what
    /// [`BUFFERED_FRAMES`] frames take at it.
    fn buffer_for(&self, bitrate: u32) -> u32 {
        (bitrate / self.frame_rate).saturating_mul(BUFFERED_FRAMES)
    }

    /// Sets the session up from the card's fastest preset for the
    /// shortest delay, as FFmpeg did with the options of this project.
    fn initialize(&mut self, encode_guid: api::Guid, codec: Codec) -> Result<(), SessionError> {
        let functions = self.interface.functions();
        let mut preset: Box<api::PresetConfig> = Box::new(api::zeroed());
        preset.version = api::PRESET_CONFIG_VER;
        preset.preset_cfg.version = api::CONFIG_VER;
        let get_preset = function(functions.get_encode_preset_config_ex)?;
        // SAFETY: the session is open and the configuration is of the
        // layout and version the interface fills.
        let status = unsafe {
            get_preset(
                self.encoder.as_ptr(),
                encode_guid,
                api::PRESET_P1,
                api::TUNING_ULTRA_LOW_LATENCY,
                &raw mut *preset,
            )
        };
        self.check("reading the preset", status)?;
        // The preset as the card fills it, field for field.
        // SAFETY: both are configurations of the same layout, and neither
        // owns what its pointers point at: the preset's are null.
        unsafe { ptr::copy_nonoverlapping(&raw const preset.preset_cfg, &raw mut *self.config, 1) };
        let rate = (self.bitrate, self.buffer_for(self.bitrate));
        configure(&mut self.config, codec, rate, self.references);

        let Size { width, height } = self.shape.size;
        let params = &mut *self.initialized;
        params.version = api::INITIALIZE_PARAMS_VER;
        params.encode_guid = encode_guid;
        params.preset_guid = api::PRESET_P1;
        params.tuning_info = api::TUNING_ULTRA_LOW_LATENCY;
        params.encode_width = width;
        params.encode_height = height;
        params.dar_width = width;
        params.dar_height = height;
        params.frame_rate_num = self.frame_rate.get();
        params.frame_rate_den = 1;
        // One picture in, one frame out, at once.
        params.enable_encode_async = 0;
        params.enable_ptd = 1;
        params.encode_config = &raw mut *self.config;
        let initialize = function(functions.initialize_encoder)?;
        // SAFETY: the session is open, and the parameters and the
        // configuration they point at are of the interface's layout.
        let status = unsafe { initialize(self.encoder.as_ptr(), &raw mut *self.initialized) };
        self.check("setting the session up", status)
    }

    /// The largest picture the card encodes in the codec `encode_guid`, if
    /// it says so.
    fn most(&self, encode_guid: api::Guid) -> Option<Size> {
        let side = |what| u32::try_from(self.ability(encode_guid, what)?).ok();
        let (width, height) = (side(api::CAPS_WIDTH_MAX)?, side(api::CAPS_HEIGHT_MAX)?);
        (width > 0 && height > 0).then_some(Size::new(width, height))
    }

    /// What the card says of `what` for the codec `encode_guid`.
    fn ability(&self, encode_guid: api::Guid, what: u32) -> Option<i32> {
        let get_caps = self.interface.functions().get_encode_caps?;
        let mut param: api::CapsParam = api::zeroed();
        param.version = api::CAPS_PARAM_VER;
        param.caps_to_query = what;
        let mut value = 0;
        // SAFETY: the session is open; the answer is written where it is
        // asked.
        let status = unsafe {
            get_caps(
                self.encoder.as_ptr(),
                encode_guid,
                &raw mut param,
                &raw mut value,
            )
        };
        (status == api::SUCCESS).then_some(value)
    }

    /// Makes the buffer the stream is written to, and the one pictures in
    /// memory are copied into.
    fn make_buffers(&mut self) -> Result<(), SessionError> {
        let functions = self.interface.functions();
        let mut output: api::CreateBitstreamBuffer = api::zeroed();
        output.version = api::CREATE_BITSTREAM_BUFFER_VER;
        let create = function(functions.create_bitstream_buffer)?;
        // SAFETY: the session is set up; the buffer is written where it is
        // asked.
        let status = unsafe { create(self.encoder.as_ptr(), &raw mut output) };
        self.check("making the buffer of the stream", status)?;
        self.bitstream = output.bitstream_buffer;

        if self.shape.input == Input::Memory {
            let mut input: api::CreateInputBuffer = api::zeroed();
            input.version = api::CREATE_INPUT_BUFFER_VER;
            input.width = self.shape.size.width;
            input.height = self.shape.size.height;
            input.buffer_fmt = api::BUFFER_FORMAT_ARGB;
            let create = function(functions.create_input_buffer)?;
            // SAFETY: as above.
            let status = unsafe { create(self.encoder.as_ptr(), &raw mut input) };
            self.check("making the buffer of the pictures", status)?;
            self.inputs = Inputs::Memory(input.input_buffer);
        }
        Ok(())
    }

    /// Encodes `pixels`, as a keyframe if `keyframe` says so, and returns
    /// the frame.
    pub(super) fn encode(
        &mut self,
        pixels: &Pixels<'_>,
        keyframe: bool,
    ) -> Result<Encoded, SessionError> {
        let _current = self.device.current();
        let Size { width, height } = self.shape.size;
        let mut params: api::PicParams = api::zeroed();
        params.version = api::PIC_PARAMS_VER;
        params.input_width = width;
        params.input_height = height;
        params.picture_struct = api::PIC_STRUCT_FRAME;
        params.output_bitstream = self.bitstream;
        let stamp = self.next_stamp;
        params.input_time_stamp = stamp;
        // NVENC asks for a count that goes up by one; past four billion
        // frames it starts again, which it only reads with options that
        // are not used.
        params.frame_idx = u32::try_from(stamp & u64::from(u32::MAX)).unwrap_or(0);
        if keyframe {
            params.encode_pic_flags = api::PIC_FLAG_FORCE_IDR;
        }
        let mapped = match (pixels, &self.inputs) {
            (Pixels::Memory(pixels), Inputs::Memory(buffer)) => {
                let buffer = *buffer;
                params.input_pitch = self.copy_in(buffer, pixels)?;
                params.input_buffer = buffer;
                params.buffer_fmt = api::BUFFER_FORMAT_ARGB;
                None
            }
            (Pixels::Card(resource), Inputs::Card(_)) => {
                let (mapped, format) = self.map(*resource)?;
                params.input_pitch = resource.pitch;
                params.input_buffer = mapped;
                params.buffer_fmt = format;
                Some(mapped)
            }
            // A session is opened for where its pictures are.
            (Pixels::Memory(_), Inputs::Card(_)) | (Pixels::Card(_), Inputs::Memory(_)) => {
                return Err(SessionError::Elsewhere);
            }
        };
        let encoded = self.encode_picture(&mut params, stamp);
        if let Some(mapped) = mapped {
            self.unmap(mapped);
        }
        self.next_stamp = stamp.saturating_add(1);
        encoded
    }

    /// Encodes the picture `params` describe, and takes its frame out of
    /// the buffer of the stream.
    fn encode_picture(
        &self,
        params: &mut api::PicParams,
        stamp: u64,
    ) -> Result<Encoded, SessionError> {
        let functions = self.interface.functions();
        let encode = function(functions.encode_picture)?;
        // SAFETY: the session is set up, and the parameters name buffers of
        // it that hold a picture and have room for its frame.
        let status = unsafe { encode(self.encoder.as_ptr(), params) };
        self.check("encoding a picture", status)?;

        let mut lock: api::LockBitstream = api::zeroed();
        lock.version = api::LOCK_BITSTREAM_VER;
        lock.output_bitstream = self.bitstream;
        let lock_bitstream = function(functions.lock_bitstream)?;
        // SAFETY: the buffer was just written to; the call waits until it
        // has been, and says where the frame is.
        let status = unsafe { lock_bitstream(self.encoder.as_ptr(), &raw mut lock) };
        self.check("taking the frame", status)?;
        let len = usize::try_from(lock.bitstream_size_in_bytes).unwrap_or(0);
        let data = if lock.bitstream_buffer_ptr.is_null() || len == 0 {
            Vec::new()
        } else {
            // SAFETY: NVENC says the frame is `len` bytes at that place,
            // which stay until the buffer is let go of below.
            unsafe { std::slice::from_raw_parts(lock.bitstream_buffer_ptr.cast::<u8>(), len) }
                .to_vec()
        };
        let unlock = function(functions.unlock_bitstream)?;
        // SAFETY: the buffer was taken above.
        let status = unsafe { unlock(self.encoder.as_ptr(), self.bitstream) };
        self.check("letting go of the frame", status)?;
        if data.is_empty() {
            return Err(SessionError::Empty);
        }
        Ok(Encoded {
            data,
            keyframe: matches!(lock.picture_type, api::PIC_TYPE_IDR | api::PIC_TYPE_I),
            quantizer: lock.frame_avg_qp,
            stamp,
        })
    }

    /// Copies the rows of `pixels` into `buffer`, and returns the pitch the
    /// buffer has.
    fn copy_in(&self, buffer: *mut c_void, pixels: &CpuBuffer) -> Result<u32, SessionError> {
        let functions = self.interface.functions();
        let mut lock: api::LockInputBuffer = api::zeroed();
        lock.version = api::LOCK_INPUT_BUFFER_VER;
        lock.input_buffer = buffer;
        let lock_input = function(functions.lock_input_buffer)?;
        // SAFETY: the buffer is the session's; the call says where its
        // memory is and how far apart its rows are.
        let status = unsafe { lock_input(self.encoder.as_ptr(), &raw mut lock) };
        self.check("reaching the buffer of the pictures", status)?;
        let Size { width, height } = self.shape.size;
        let row_len = usize::try_from(width)
            .unwrap_or(usize::MAX)
            .saturating_mul(4);
        let pitch = usize::try_from(lock.pitch).unwrap_or(0);
        let rows = usize::try_from(height).unwrap_or(0);
        let copied = if lock.buffer_data_ptr.is_null() || pitch < row_len {
            Err(SessionError::Buffer)
        } else {
            // SAFETY: NVENC made the buffer for `height` rows of `width`
            // pixels of four bytes, `pitch` bytes apart, and it is this
            // session's alone until it is let go of below.
            let memory = unsafe {
                std::slice::from_raw_parts_mut(lock.buffer_data_ptr.cast::<u8>(), pitch * rows)
            };
            // The bounds are checked from here on: a row too many has no
            // place to go, and a byte too many none either.
            for (place, row) in memory.chunks_exact_mut(pitch).zip(pixels.rows()) {
                let len = row.len().min(row_len);
                place[..len].copy_from_slice(&row[..len]);
            }
            Ok(lock.pitch)
        };
        let unlock = function(functions.unlock_input_buffer)?;
        // SAFETY: the buffer was reached above.
        let status = unsafe { unlock(self.encoder.as_ptr(), buffer) };
        self.check("letting go of the buffer of the pictures", status)?;
        copied
    }

    /// Hands the picture at `resource` to NVENC to read, registered first if
    /// it is not yet, and returns it as NVENC takes it, with its format.
    fn map(&mut self, resource: CardResource) -> Result<(*mut c_void, u32), SessionError> {
        let handle = self.registered(resource)?;
        let functions = self.interface.functions();
        let mut map: api::MapInputResource = api::zeroed();
        map.version = api::MAP_INPUT_RESOURCE_VER;
        map.registered_resource = handle;
        let map_input = function(functions.map_input_resource)?;
        // SAFETY: the picture is registered with this session, and stays
        // where it is while the frame that holds it is borrowed.
        let status = unsafe { map_input(self.encoder.as_ptr(), &raw mut map) };
        self.check("handing a picture to the card", status)?;
        Ok((map.mapped_resource, map.mapped_buffer_fmt))
    }

    /// Takes back a picture handed to NVENC.
    fn unmap(&self, mapped: *mut c_void) {
        let Some(unmap) = self.interface.functions().unmap_input_resource else {
            return;
        };
        // SAFETY: the picture was handed over by `map`, and is taken back
        // once.
        let status = unsafe { unmap(self.encoder.as_ptr(), mapped) };
        if let Err(failure) = self.check("taking a picture back", status) {
            tracing::warn!(%failure, "a picture on the card was not taken back");
        }
    }

    /// NVENC's handle of the picture at `resource`, registered now if it is
    /// not among those the session knows. The oldest goes when the session
    /// knows as many as it may.
    fn registered(&mut self, resource: CardResource) -> Result<*mut c_void, SessionError> {
        let Inputs::Card(known) = &mut self.inputs else {
            return Err(SessionError::Elsewhere);
        };
        if let Some(found) = known
            .iter()
            .find(|known| known.resource == resource.resource && known.pitch == resource.pitch)
        {
            return Ok(found.handle);
        }
        if known.len() >= MOST_REGISTERED {
            let oldest = known.remove(0);
            unregister(self.interface, self.encoder, oldest.handle);
        }
        let Size { width, height } = self.shape.size;
        let mut register: api::RegisterResource = api::zeroed();
        register.version = api::REGISTER_RESOURCE_VER;
        register.resource_type = resource.kind;
        register.width = width;
        register.height = height;
        register.pitch = resource.pitch;
        register.resource_to_register = resource.resource;
        register.buffer_format = resource.format;
        register.buffer_usage = api::BUFFER_USAGE_INPUT_IMAGE;
        let register_resource = function(self.interface.functions().register_resource)?;
        // SAFETY: the resource is memory of the session's card that holds a
        // picture of its size; NVENC writes its handle where it is asked.
        let status = unsafe { register_resource(self.encoder.as_ptr(), &raw mut register) };
        self.check("registering a picture on the card", status)?;
        if let Inputs::Card(known) = &mut self.inputs {
            known.push(Registered {
                resource: resource.resource,
                pitch: resource.pitch,
                handle: register.registered_resource,
            });
        }
        Ok(register.registered_resource)
    }

    /// Keeps to `bitrate` from the next picture on, in the stream that
    /// runs: the card goes on as it was, without a keyframe. The same
    /// bitrate again changes nothing.
    pub(super) fn retarget(&mut self, bitrate: u32) -> Result<(), SessionError> {
        if bitrate == self.bitrate {
            return Ok(());
        }
        let buffer = self.buffer_for(bitrate);
        let rate_control = &mut self.config.rc_params;
        rate_control.average_bit_rate = bitrate;
        rate_control.max_bit_rate = bitrate;
        rate_control.vbv_buffer_size = buffer;
        self.reconfigure("changing the rate")?;
        self.bitrate = bitrate;
        Ok(())
    }

    /// Makes no picture finer than `quantizer` from the next one on, in the
    /// stream that runs, as a change of the rate does.
    pub(super) fn keep_above(&mut self, quantizer: u32) -> Result<(), SessionError> {
        if quantizer == self.floor {
            return Ok(());
        }
        self.config.rc_params.min_qp = floor_of(quantizer);
        self.reconfigure("changing the floor on quality")?;
        self.floor = quantizer;
        Ok(())
    }

    /// Has the card go on with the configuration as it is now.
    fn reconfigure(&mut self, doing: &'static str) -> Result<(), SessionError> {
        let _current = self.device.current();
        let reconfigure = function(self.interface.functions().reconfigure_encoder)?;
        let mut params: Box<api::ReconfigureParams> = Box::new(api::zeroed());
        params.version = api::RECONFIGURE_PARAMS_VER;
        // SAFETY: both are parameters of the same layout; the copy points
        // at the session's own configuration, which outlives the call.
        unsafe {
            ptr::copy_nonoverlapping(
                &raw const *self.initialized,
                &raw mut params.re_init_encode_params,
                1,
            );
        }
        // SAFETY: the session is set up, and the parameters, with neither
        // a reset nor a keyframe asked for, point at its configuration.
        let status = unsafe { reconfigure(self.encoder.as_ptr(), &raw mut *params) };
        self.check(doing, status)
    }

    /// Leaves the picture the session stamped `stamp` out of what later
    /// pictures refer to, and every picture made from it.
    pub(super) fn forget(&mut self, stamp: u64) -> Result<(), SessionError> {
        let invalidate = function(self.interface.functions().invalidate_ref_frames)?;
        let _current = self.device.current();
        // SAFETY: the session is set up; a stamp it does not know is
        // nothing to it.
        let status = unsafe { invalidate(self.encoder.as_ptr(), stamp) };
        self.check("leaving a picture out", status)
    }

    /// `status` as a result, with what NVENC says of a failure.
    fn check(&self, doing: &'static str, status: Status) -> Result<(), SessionError> {
        if status == api::SUCCESS {
            return Ok(());
        }
        let said = self.interface.last_error(self.encoder.as_ptr());
        Err(SessionError::failed(doing, status, said))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _current = self.device.current();
        let functions = self.interface.functions();
        let encoder = self.encoder.as_ptr();
        match &mut self.inputs {
            Inputs::Memory(buffer) => {
                if let Some(destroy) = functions.destroy_input_buffer {
                    // SAFETY: the buffer is this session's, and goes once.
                    unsafe { destroy(encoder, *buffer) };
                }
            }
            Inputs::Card(known) => {
                for registered in known.drain(..) {
                    unregister(self.interface, self.encoder, registered.handle);
                }
            }
        }
        if !self.bitstream.is_null()
            && let Some(destroy) = functions.destroy_bitstream_buffer
        {
            // SAFETY: as above.
            unsafe { destroy(encoder, self.bitstream) };
        }
        if let Some(destroy) = functions.destroy_encoder {
            // SAFETY: the session was opened by this interface and is
            // closed once, after everything it made.
            unsafe { destroy(encoder) };
        }
    }
}

/// Lets NVENC forget a picture on the card that `encoder` knew.
fn unregister(interface: &Interface, encoder: NonNull<c_void>, handle: *mut c_void) {
    if let Some(unregister) = interface.functions().unregister_resource {
        // SAFETY: the handle was registered with this session and is not
        // handed to the card: pictures are taken back after each frame.
        unsafe { unregister(encoder.as_ptr(), handle) };
    }
}

/// `function`, which the interface may have left out.
fn function<F>(function: Option<F>) -> Result<F, SessionError> {
    function.ok_or(SessionError::NoFunction)
}

/// No picture finer than `quantizer`, of whatever kind.
const fn floor_of(quantizer: u32) -> api::Qp {
    api::Qp {
        inter_p: quantizer,
        inter_b: quantizer,
        intra: quantizer,
    }
}

/// Changes the card's preset into what this project asks of a stream of
/// `codec`, at `bitrate` with `buffer` bits to run ahead of it, that refers
/// back to as many as `references` pictures: what FFmpeg made of the same
/// options, but for the pictures kept and the buffer.
fn configure(config: &mut Config, codec: Codec, (bitrate, buffer): (u32, u32), references: u32) {
    config.version = api::CONFIG_VER;
    // No keyframe unless one is asked for, and no picture that needs a
    // later one.
    config.gop_length = api::INFINITE_GOP;
    config.frame_interval_p = 1;
    config.frame_field_mode = api::FRAME_FIELD_MODE_FRAME;

    let rate_control = &mut config.rc_params;
    // Capped, not constant: at a constant rate the card fills a picture
    // that does not change with padding up to the target.
    rate_control.rate_control_mode = api::RC_VBR;
    rate_control.average_bit_rate = bitrate;
    rate_control.max_bit_rate = bitrate;
    rate_control.vbv_buffer_size = buffer;
    // In H.264 a look at the whole picture first is worth the half a
    // millisecond it takes; in HEVC the card then leaves text coarser than
    // its rate lets it be (ADR 0078).
    rate_control.multi_pass = match codec {
        Codec::H264 => api::MULTI_PASS_QUARTER,
        Codec::Hevc | Codec::Raw => api::MULTI_PASS_DISABLED,
    };
    rate_control.min_qp = floor_of(FLOOR);
    rate_control.initial_rc_qp = FIRST_QP;
    rate_control.lookahead_depth = 0;
    rate_control.flags = (rate_control.flags & !api::RC_ENABLE_LOOKAHEAD)
        | api::RC_ENABLE_MIN_QP
        | api::RC_ENABLE_INITIAL_QP
        | api::RC_ZERO_REORDER_DELAY;

    // What the pixels of a screen are, which NVENC turns into YUV with the
    // matrix of BT.601. The stream says so, for whoever turns it back.
    let mut vui: api::Vui = api::zeroed();
    vui.video_signal_type_present_flag = 1;
    vui.video_format = api::VIDEO_FORMAT_UNSPECIFIED;
    vui.colour_description_present_flag = 1;
    vui.colour_primaries = api::PRIMARIES_BT709;
    vui.transfer_characteristics = api::TRANSFER_SRGB;
    vui.colour_matrix = api::MATRIX_BT601;
    match codec {
        Codec::H264 => {
            // SAFETY: the configuration is of a session of H.264, whose
            // part of the union this is.
            let h264 = unsafe { &mut config.codec.h264 };
            h264.flags = (h264.flags & !api::H264_DISABLE_SPS_PPS)
                | api::H264_REPEAT_SPS_PPS
                | api::H264_OUTPUT_PICTURE_TIMING_SEI;
            h264.idr_period = api::INFINITE_GOP;
            h264.slice_mode = 3;
            h264.slice_mode_data = 1;
            h264.max_num_ref_frames = references;
            h264.vui = vui;
            // No picture is shown later than it is decoded: a decoder that
            // is not told so may hold pictures back.
            h264.vui.bitstream_restriction_flag = 1;
        }
        Codec::Hevc => {
            // SAFETY: as above, for HEVC.
            let hevc = unsafe { &mut config.codec.hevc };
            hevc.flags = (hevc.flags & !api::HEVC_DISABLE_SPS_PPS)
                | api::HEVC_REPEAT_SPS_PPS
                | api::HEVC_OUTPUT_PICTURE_TIMING_SEI;
            hevc.idr_period = api::INFINITE_GOP;
            hevc.slice_mode = 3;
            hevc.slice_mode_data = 1;
            hevc.max_num_ref_frames_in_dpb = references;
            hevc.vui = vui;
        }
        Codec::Raw => {}
    }
}

/// Why a session did not do what it was asked.
#[derive(Debug, thiserror::Error)]
pub(in crate::backend) enum SessionError {
    /// NVENC's library could not be loaded.
    #[error("NVENC could not be loaded")]
    Load(#[source] super::library::LoadError),
    /// Raw pixels are no codec of NVENC's.
    #[error("NVENC encodes no raw pixels")]
    NotACodec,
    /// The interface lacks a function that is called.
    #[error("the NVENC library lacks a function it is asked for")]
    NoFunction,
    /// A call failed.
    #[error("{doing} failed with status {status}{}", if said.is_empty() { String::new() } else { format!(": {said}") })]
    Failed {
        /// What was being done.
        doing: &'static str,
        /// What NVENC returned.
        status: Status,
        /// What NVENC said of it.
        said: String,
    },
    /// The card encodes no picture this large in this codec.
    #[error("the card encodes no picture larger than {}x{} in this codec", most.width, most.height)]
    TooLarge {
        /// The largest it encodes.
        most: Size,
    },
    /// NVENC made a buffer that a picture does not fit in.
    #[error("the buffer NVENC made for pictures is too small")]
    Buffer,
    /// NVENC made nothing of a picture.
    #[error("NVENC made an empty frame")]
    Empty,
    /// A picture from another place than the session is open for.
    #[error("a picture from another place than the session was opened for")]
    Elsewhere,
}

impl SessionError {
    fn failed(doing: &'static str, status: Status, said: String) -> Self {
        Self::Failed {
            doing,
            status,
            said,
        }
    }
}
