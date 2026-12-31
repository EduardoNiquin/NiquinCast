//! An encoder of Media Foundation (an `IMFTransform`), set up for a stream.

#![allow(
    unsafe_code,
    reason = "every function in this module calls into Media Foundation"
)]

use std::mem::ManuallyDrop;
use std::num::NonZeroU32;
use std::sync::mpsc::{self, Receiver};

use cast_frame::{Codec, Frame, GpuDevice, Size};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonMaxBitRate,
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQualityVsSpeed,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncH264CABACEnable,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVEncVideoLTRBufferControl,
    CODECAPI_AVEncVideoMarkLTRFrame, CODECAPI_AVEncVideoMaxNumRefFrame, CODECAPI_AVEncVideoMinQP,
    CODECAPI_AVEncVideoUseLTRFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate,
    IMFMediaType, IMFShutdown, IMFTransform, MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_AVG_BITRATE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_TRANSFORM_ASYNC,
    MF_TRANSFORM_ASYNC_UNLOCK, MFMediaType_Video, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_SET_TYPE_TEST_ONLY, MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, eAVEncCommonRateControlMode_CBR,
    eAVEncCommonRateControlMode_PeakConstrainedVBR, eAVEncH264VProfile_High,
    eAVEncH265VProfile_Main_420_8,
};
#[cfg(all(test, feature = "ffmpeg"))]
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_LowDelayVBR, eAVEncCommonRateControlMode_UnconstrainedVBR,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface};

use super::call::{CallError, called};
use super::events;
use super::library::Library;
use super::pictures::{self, Pictures};
use super::rate::{CAPPED, Rate};
use super::references::{Order, PLACES};
use super::session::Transform;
use super::settings::{Control, Settings};
use super::sizes;
use super::turns::Event;

/// Frames from one keyframe to the next that nobody asked for: the most
/// that every encoder can count to, 18 minutes at 60 frames a second.
const GROUP: u32 = 65_535;

/// The one way long-term references are kept that there is: they may be
/// referred to until the encoder is told otherwise. Beside the number of
/// places, and beside the places that may be referred to.
const TRUSTED: u32 = 1 << 16;

/// Units of a hundred nanoseconds, in which times are told, in a second.
const TICKS_A_SECOND: u32 = 10_000_000;

/// What an encoder is set up for.
#[derive(Debug, Clone, Copy)]
pub(super) struct Setup {
    pub(super) codec: Codec,
    /// That of the pictures it is given. They are made smaller for an encoder
    /// that takes none as large.
    pub(super) size: Size,
    pub(super) frame_rate: NonZeroU32,
    pub(super) rate: Rate,
    pub(super) settings: Settings,
    /// Whether to keep long-term references, where the encoder can.
    pub(super) long_term: bool,
}

/// An encoder set up for a stream.
pub(super) struct Mft {
    library: &'static Library,
    /// What made the encoder, and lets go of it.
    activation: IMFActivate,
    transform: IMFTransform,
    settings: ICodecAPI,
    pictures: Pictures,
    /// The time from one picture to the next.
    interval: i64,
    /// What it calls the stream of pictures and that of frames.
    streams: (u32, u32),
    /// Bytes of memory a frame may take, for an encoder that does not
    /// bring its own.
    room: Option<u32>,
    bitrate: u32,
    /// What it was asked for and does not do.
    refused: Vec<&'static str>,
}

// SAFETY: the objects are of the apartment that is shared by every thread
// that asks for none, which the library keeps alive, and this one is
// reached only through `&self` and `&mut self`.
unsafe impl Send for Mft {}

impl Mft {
    /// Makes the encoder of `activation` and sets it up for `setup`, on
    /// `device` if one is given: then it has to be one that works on its
    /// own, as those in hardware do. It takes no picture until it is
    /// [started](Self::start).
    pub(super) fn open(
        library: &'static Library,
        activation: IMFActivate,
        device: Option<GpuDevice>,
        setup: &Setup,
    ) -> Result<Self, MftError> {
        // SAFETY: a call on an object that is alive.
        let transform: IMFTransform = called("IMFActivate::ActivateObject", unsafe {
            activation.ActivateObject()
        })?;
        let settings = called("QueryInterface(ICodecAPI)", transform.cast())?;
        // Owned from here on: whatever fails below, it is let go of.
        let mut encoder = Self {
            library,
            activation,
            transform,
            settings,
            pictures: Pictures::new(library, device, setup.size),
            interval: i64::from(TICKS_A_SECOND / setup.frame_rate),
            streams: (0, 0),
            room: None,
            bitrate: setup.rate.bitrate,
            refused: Vec::new(),
        };
        encoder.take_on_device()?;
        encoder.number_streams();
        // Some of what follows is only heard before the types are set, and
        // the type of the frames has to be set before that of the pictures.
        encoder.configure(setup);
        // One that takes none of the sizes says why when it is told the first.
        let size = sizes::largest(setup.size, |size| encoder.takes(setup, size));
        encoder.pictures.make_fit(size.unwrap_or(setup.size));
        encoder.set_types(setup)?;
        Ok(encoder)
    }

    /// Whether it keeps long-term references.
    pub(super) fn keeps_references(&self, setup: &Setup) -> bool {
        setup.long_term && !self.refused.contains(&LONG_TERM)
    }

    /// What it was asked for and does not do.
    pub(super) fn refused(&self) -> &[&'static str] {
        &self.refused
    }

    /// Unlocks an encoder that works on its own, which refuses every call
    /// until its caller says it knows of such, and hands it its card.
    fn take_on_device(&self) -> Result<(), MftError> {
        let Some(device) = self.pictures.device() else {
            return Ok(());
        };
        // SAFETY: a call on an object that is alive.
        let attributes = called("IMFTransform::GetAttributes", unsafe {
            self.transform.GetAttributes()
        })?;
        // SAFETY: as above. One that does not say is none.
        let on_its_own = unsafe { attributes.GetUINT32(&MF_TRANSFORM_ASYNC) };
        if on_its_own.unwrap_or(0) == 0 {
            return Err(MftError::NotOnItsOwn);
        }
        // SAFETY: as above.
        called("SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK)", unsafe {
            attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
        })?;
        let manager = self.library.manager_of(device.device())?;
        // SAFETY: with this message goes the address of a device manager,
        // which is alive, and to which the encoder takes a reference.
        called("ProcessMessage(SET_D3D_MANAGER)", unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw().addr())
        })?;
        Ok(())
    }

    /// Asks what the streams are called. Encoders whose streams are called
    /// zero, as most, need not answer.
    fn number_streams(&mut self) {
        let (mut input, mut output) = ([0], [0]);
        // SAFETY: a call on an object that is alive, which writes one
        // number for each stream; an encoder has one each way.
        if unsafe { self.transform.GetStreamIDs(&mut input, &mut output) }.is_ok() {
            self.streams = (input[0], output[0]);
        }
    }

    /// Asks for the shortest delay, the rate and the rest of what this
    /// project asks of every encoder, and notes what it refuses. It can do
    /// without each: the bitrate is told with the type of the frames too,
    /// and whether it holds pictures back shows with the first one.
    fn configure(&mut self, setup: &Setup) {
        let Rate { bitrate, buffer } = setup.rate;
        let Settings {
            control,
            floor,
            effort,
        } = setup.settings;
        // Not constant: at a constant rate an encoder may fill a picture that
        // does not change with padding up to the rate.
        if !self.wish_control(control) {
            self.wish_control(Control::Constant);
        }
        self.wish("a bitrate", &CODECAPI_AVEncCommonMeanBitRate, bitrate);
        // It stays when the bitrate changes, so it is above any that comes.
        let cap = setup.rate.highest();
        self.wish("a cap", &CODECAPI_AVEncCommonMaxBitRate, cap);
        self.wish("a buffer", &CODECAPI_AVEncCommonBufferSize, buffer);
        self.wish("low latency", &CODECAPI_AVLowLatencyMode, true);
        self.wish(
            "no reordering",
            &CODECAPI_AVEncMPVDefaultBPictureCount,
            0_u32,
        );
        self.wish("few keyframes", &CODECAPI_AVEncMPVGOPSize, GROUP);
        self.wish("speed", &CODECAPI_AVEncCommonQualityVsSpeed, effort);
        self.wish("a floor on quality", &CODECAPI_AVEncVideoMinQP, floor);
        // HEVC has no other way.
        if setup.codec == Codec::H264 {
            self.wish("CABAC", &CODECAPI_AVEncH264CABACEnable, true);
        }
        if setup.long_term {
            self.wish(
                LONG_TERM,
                &CODECAPI_AVEncVideoLTRBufferControl,
                TRUSTED | PLACES,
            );
            // Those, and the frame before.
            self.wish(
                "enough references",
                &CODECAPI_AVEncVideoMaxNumRefFrame,
                PLACES + 1,
            );
        }
    }

    /// Asks for a rate that is kept to as `control` says, and returns whether
    /// it is.
    fn wish_control(&mut self, control: Control) -> bool {
        let (what, mode) = match control {
            Control::Capped => (CAPPED, eAVEncCommonRateControlMode_PeakConstrainedVBR),
            Control::Constant => ("a constant rate", eAVEncCommonRateControlMode_CBR),
            #[cfg(all(test, feature = "ffmpeg"))]
            Control::Mean => (
                "a rate with a mean alone",
                eAVEncCommonRateControlMode_UnconstrainedVBR,
            ),
            #[cfg(all(test, feature = "ffmpeg"))]
            Control::ShortDelay => (
                "a rate for a short delay",
                eAVEncCommonRateControlMode_LowDelayVBR,
            ),
        };
        let mode = mode.0.cast_unsigned();
        self.wish(what, &CODECAPI_AVEncCommonRateControlMode, mode)
    }

    /// Whether it takes pictures of `size` in a stream of `setup`. Nothing is
    /// set by asking.
    fn takes(&self, setup: &Setup, size: Size) -> bool {
        let test = MFT_SET_TYPE_TEST_ONLY.0.cast_unsigned();
        let asked = self.type_of_frames(setup, size).and_then(|frames| {
            // SAFETY: a call on objects that are alive.
            called("IMFTransform::SetOutputType(to test)", unsafe {
                self.transform.SetOutputType(self.streams.1, &frames, test)
            })
        });
        if let Err(failure) = &asked {
            tracing::debug!(%failure, ?size, "an encoder takes no pictures of a size");
        }
        asked.is_ok()
    }

    /// Says what the frames and the pictures are.
    fn set_types(&mut self, setup: &Setup) -> Result<(), MftError> {
        let (input, output) = self.streams;
        let size = self.pictures.size();
        let frames = self.type_of_frames(setup, size)?;
        // SAFETY: calls on objects that are alive; the encoder takes
        // references to the types.
        unsafe {
            called(
                "IMFTransform::SetOutputType",
                self.transform.SetOutputType(output, &frames, 0),
            )?;
            let pictures = self.type_of(MFVideoFormat_NV12, setup, size)?;
            called(
                "IMFTransform::SetInputType",
                self.transform.SetInputType(input, &pictures, 0),
            )?;
        }
        self.make_room()
    }

    /// What the frames of pictures of `size` are in a stream of `setup`.
    fn type_of_frames(&self, setup: &Setup, size: Size) -> Result<IMFMediaType, CallError> {
        let frames = self.type_of(format_of(setup.codec), setup, size)?;
        let profile = match setup.codec {
            Codec::Hevc => eAVEncH265VProfile_Main_420_8.0,
            Codec::H264 | Codec::Raw => eAVEncH264VProfile_High.0,
        };
        // SAFETY: calls on an object that is alive.
        unsafe {
            called(
                "SetUINT32(MF_MT_AVG_BITRATE)",
                frames.SetUINT32(&MF_MT_AVG_BITRATE, setup.rate.bitrate),
            )?;
            called(
                "SetUINT32(MF_MT_MPEG2_PROFILE)",
                frames.SetUINT32(&MF_MT_MPEG2_PROFILE, profile.cast_unsigned()),
            )?;
        }
        Ok(frames)
    }

    /// What a stream of `setup` with pictures of `size` is, of the format
    /// `subtype`.
    fn type_of(&self, subtype: GUID, setup: &Setup, size: Size) -> Result<IMFMediaType, CallError> {
        let two = |high: u32, low: u32| (u64::from(high) << 32) | u64::from(low);
        let progressive = MFVideoInterlace_Progressive.0.cast_unsigned();
        let made = self.library.media_type()?;
        // SAFETY: calls on an object that is alive.
        unsafe {
            called(
                "SetGUID(MF_MT_MAJOR_TYPE)",
                made.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video),
            )?;
            called(
                "SetGUID(MF_MT_SUBTYPE)",
                made.SetGUID(&MF_MT_SUBTYPE, &raw const subtype),
            )?;
            called(
                "SetUINT64(MF_MT_FRAME_SIZE)",
                made.SetUINT64(&MF_MT_FRAME_SIZE, two(size.width, size.height)),
            )?;
            called(
                "SetUINT64(MF_MT_FRAME_RATE)",
                made.SetUINT64(&MF_MT_FRAME_RATE, two(setup.frame_rate.get(), 1)),
            )?;
            called(
                "SetUINT32(MF_MT_INTERLACE_MODE)",
                made.SetUINT32(&MF_MT_INTERLACE_MODE, progressive),
            )?;
        }
        Ok(made)
    }

    /// Finds out who brings the memory of the frames, and how much.
    fn make_room(&mut self) -> Result<(), MftError> {
        // SAFETY: a call on an object that is alive.
        let stream = called("IMFTransform::GetOutputStreamInfo", unsafe {
            self.transform.GetOutputStreamInfo(self.streams.1)
        })?;
        let brings = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        let brings_its_own = stream.dwFlags & brings.cast_unsigned() != 0;
        self.room = (!brings_its_own).then_some(stream.cbSize);
        Ok(())
    }

    /// The parameter sets of the stream, if the encoder says them before
    /// its first frame.
    pub(super) fn header(&self) -> Vec<u8> {
        // SAFETY: a call on an object that is alive.
        let Ok(frames) = (unsafe { self.transform.GetOutputCurrentType(self.streams.1) }) else {
            return Vec::new();
        };
        let key = &MF_MT_MPEG_SEQUENCE_HEADER;
        // SAFETY: as above.
        let Ok(len) = (unsafe { frames.GetBlobSize(key) }) else {
            return Vec::new();
        };
        let mut header = vec![0; usize::try_from(len).unwrap_or(0)];
        // SAFETY: as above, with as much memory as was asked for.
        let read = unsafe { frames.GetBlob(key, &mut header, None) };
        read.map_or_default(|()| header)
    }

    /// Tells the encoder that pictures come, and returns what it says from
    /// then on, if it is one that works on its own.
    pub(super) fn start(&self) -> Result<Receiver<Event>, MftError> {
        let events = if self.pictures.device().is_some() {
            events::of(&self.transform)?
        } else {
            mpsc::channel().1
        };
        for (name, message) in [
            (
                "ProcessMessage(BEGIN_STREAMING)",
                MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
            ),
            (
                "ProcessMessage(START_OF_STREAM)",
                MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            ),
        ] {
            // SAFETY: a call on an object that is alive, with messages that
            // carry nothing.
            called(name, unsafe { self.transform.ProcessMessage(message, 0) })?;
        }
        Ok(events)
    }

    /// Sets the property `id`, by the name `name` for the failure.
    fn set(
        &self,
        name: &'static str,
        id: &GUID,
        value: impl Into<VARIANT>,
    ) -> Result<(), CallError> {
        let value = value.into();
        // SAFETY: a call on an object that is alive; the property and its
        // value live through it.
        called(name, unsafe {
            self.settings.SetValue(id, &raw const value)
        })
    }

    /// Asks for `what`, by the property `id`, and notes it when the encoder
    /// does not do it. Returns whether it does.
    fn wish(&mut self, what: &'static str, id: &GUID, value: impl Into<VARIANT>) -> bool {
        let answer = self.set(what, id, value);
        if let Err(failure) = &answer {
            tracing::debug!(%failure, "an encoder does not do what it is asked for");
            self.refused.push(what);
        }
        answer.is_ok()
    }

    /// Takes on the type the encoder now gives its frames, which it may
    /// change by itself.
    fn follow_type(&mut self) -> Result<(), MftError> {
        let output = self.streams.1;
        // SAFETY: calls on objects that are alive.
        unsafe {
            let offered = called(
                "IMFTransform::GetOutputAvailableType",
                self.transform.GetOutputAvailableType(output, 0),
            )?;
            called(
                "IMFTransform::SetOutputType(as offered)",
                self.transform.SetOutputType(output, &offered, 0),
            )?;
        }
        self.make_room()
    }
}

/// What Media Foundation calls the format of `codec`, which is one of video.
pub(super) const fn format_of(codec: Codec) -> GUID {
    match codec {
        Codec::Hevc => MFVideoFormat_HEVC,
        Codec::H264 | Codec::Raw => MFVideoFormat_H264,
    }
}

/// Said of an encoder that keeps no long-term references.
const LONG_TERM: &str = "long-term references";

impl Transform for Mft {
    type Error = MftError;

    fn request_keyframe(&mut self) -> Result<(), MftError> {
        self.set(
            "AVEncVideoForceKeyFrame",
            &CODECAPI_AVEncVideoForceKeyFrame,
            1_u32,
        )?;
        Ok(())
    }

    fn order(&mut self, order: Order) -> Result<(), MftError> {
        match order {
            Order::Keep(place) => self.set(
                "AVEncVideoMarkLTRFrame",
                &CODECAPI_AVEncVideoMarkLTRFrame,
                place,
            )?,
            Order::ReferOnlyTo(places) => self.set(
                "AVEncVideoUseLTRFrame",
                &CODECAPI_AVEncVideoUseLTRFrame,
                TRUSTED | places,
            )?,
        }
        Ok(())
    }

    /// The mean alone. Intel's encoder starts its stream anew, with a
    /// keyframe, when it is told another cap with it or another buffer.
    fn set_bitrate(&mut self, bitrate: u32) -> Result<(), MftError> {
        if bitrate == self.bitrate {
            return Ok(());
        }
        self.set(
            "AVEncCommonMeanBitRate",
            &CODECAPI_AVEncCommonMeanBitRate,
            bitrate,
        )?;
        self.bitrate = bitrate;
        Ok(())
    }

    fn give(&mut self, frame: &Frame, number: u64) -> Result<(), MftError> {
        let sample = self.library.sample(&self.pictures.buffer_of(frame)?)?;
        let time = i64::try_from(number)
            .unwrap_or(i64::MAX)
            .saturating_mul(self.interval);
        // The pace is the one it was set up for, whatever that of the
        // frames is: its rate is told by the frame.
        // SAFETY: calls on objects that are alive; the encoder takes a
        // reference to the sample.
        unsafe {
            called("IMFSample::SetSampleTime", sample.SetSampleTime(time))?;
            called(
                "IMFSample::SetSampleDuration",
                sample.SetSampleDuration(self.interval),
            )?;
            called(
                "IMFTransform::ProcessInput",
                self.transform.ProcessInput(self.streams.0, &sample, 0),
            )?;
        }
        Ok(())
    }

    fn take(&mut self) -> Result<Option<(Vec<u8>, u64)>, MftError> {
        let own = match self.room {
            Some(room) => Some(self.library.sample(&self.library.memory(room)?)?),
            None => None,
        };
        let mut output = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: self.streams.1,
            pSample: ManuallyDrop::new(own),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0;
        // SAFETY: a call on an object that is alive, with one buffer for
        // its one stream, which holds a sample if the encoder brings none.
        let taken = unsafe {
            self.transform
                .ProcessOutput(0, &mut output, &raw mut status)
        };
        let [output] = output;
        // Both are this side's to let go of, whatever became of the call.
        let sample = ManuallyDrop::into_inner(output.pSample);
        drop(ManuallyDrop::into_inner(output.pEvents));
        if let Err(failure) = &taken
            && failure.code() == MF_E_TRANSFORM_STREAM_CHANGE
        {
            self.follow_type()?;
            return Ok(None);
        }
        called("IMFTransform::ProcessOutput", taken)?;
        let sample = sample.ok_or(MftError::Empty)?;
        // SAFETY: a call on an object that is alive.
        let time = called("IMFSample::GetSampleTime", unsafe {
            sample.GetSampleTime()
        })?;
        // Encoders that count time in other units give it back rounded.
        let number = (time + self.interval / 2) / self.interval;
        let number = u64::try_from(number).map_err(|_| MftError::Empty)?;
        Ok(Some((pictures::bytes_of(&sample)?, number)))
    }
}

impl Drop for Mft {
    fn drop(&mut self) {
        // One that works on its own is told to end, which ends the thread
        // that listens to it. One in software has nothing to be told.
        if let Ok(ending) = self.transform.cast::<IMFShutdown>() {
            // SAFETY: a call on an object that is alive, after which
            // nothing but letting go of it is done with the encoder.
            let ended = called("IMFShutdown::Shutdown", unsafe { ending.Shutdown() });
            if let Err(failure) = ended {
                tracing::warn!(%failure, "an encoder did not end as it should");
            }
        }
        // SAFETY: as above. It lets go of what the activation holds of the
        // encoder; some hold nothing, and say that they cannot.
        let _ = unsafe { self.activation.ShutdownObject() };
    }
}

/// Why an encoder of Media Foundation did not do what it was asked.
#[derive(Debug, thiserror::Error)]
pub(super) enum MftError {
    /// A call failed.
    #[error(transparent)]
    Call(#[from] CallError),
    /// It says it is hardware but does not work as all hardware does.
    #[error("the encoder does not say when it takes a picture")]
    NotOnItsOwn,
    /// It said it had a frame and gave none.
    #[error("the encoder gave no frame, or an empty one")]
    Empty,
    /// The picture is not one it takes.
    #[error("the encoder does not take {0}")]
    Unsupported(&'static str),
    /// Nobody could be set to listen to it.
    #[error("no thread could be started to listen to the encoder")]
    Thread(#[source] std::io::Error),
}
