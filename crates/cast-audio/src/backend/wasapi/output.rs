//! The default output of Windows, and the loopback it is listened to
//! through.

use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient,
    IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{HSTRING, Owned};

use super::client::{client_of, kept, period_of};
use super::dating;
use super::downmix::Downmix;
use super::failed::{CallFailed, failed};
use super::follow::{Failure, Output, Outputs, Packet};
use super::format::{MixFormat, listened_to};
use super::silence::Silence;
use crate::sound::{SILENCE, Stereo};

/// The longest that this program waits for sound before it looks whether
/// the output is still there. While there is one, sound comes every 10 ms.
const PATIENCE_MS: u32 = 100;

const SILENT: u32 = AUDCLNT_BUFFERFLAGS_SILENT.0.cast_unsigned();
const UNDATED: u32 = AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0.cast_unsigned();

/// The output on which programs play unless they are told otherwise.
#[derive(Debug)]
pub(super) struct DefaultOutput {
    devices: IMMDeviceEnumerator,
}

impl DefaultOutput {
    /// Reaches the outputs of this machine, of which there may be none. The
    /// thread has entered COM.
    #[allow(unsafe_code, reason = "COM is reached through unsafe calls")]
    pub(super) fn new() -> Result<Self, CallFailed> {
        // SAFETY: makes an object of its own on a thread that has entered
        // COM, as the caller promises. If it has not, the call fails.
        let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(failed("CoCreateInstance(MMDeviceEnumerator)"))?;
        Ok(Self { devices })
    }

    #[allow(unsafe_code, reason = "WASAPI is reached through unsafe calls")]
    fn device(&self) -> Result<IMMDevice, CallFailed> {
        // SAFETY: a call on an object that is alive.
        unsafe { self.devices.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map_err(failed("IMMDeviceEnumerator::GetDefaultAudioEndpoint"))
    }
}

impl Outputs for DefaultOutput {
    type Output = Loopback;

    fn open(&mut self) -> Result<Loopback, Failure> {
        Ok(Loopback::of(&self.device()?)?)
    }

    fn is_default(&mut self, output: &Loopback) -> Result<bool, Failure> {
        Ok(name_of(&self.device()?)? == output.name)
    }
}

/// An output that is listened to.
#[derive(Debug)]
pub(super) struct Loopback {
    /// What Windows calls the output, which no other is called.
    name: HSTRING,
    silence: Silence,
    capture: IAudioCaptureClient,
    downmix: Downmix,
    /// The bytes of a sample of all its channels.
    sample_bytes: usize,
    /// Keeps the stream that `capture` is part of.
    _client: IAudioClient,
    /// Set by Windows when there is sound to be taken. It goes after the
    /// stream that sets it.
    ready: Owned<HANDLE>,
}

impl Loopback {
    /// Begins to listen to `device`.
    #[allow(unsafe_code, reason = "WASAPI is reached through unsafe calls")]
    fn of(device: &IMMDevice) -> Result<Self, CallFailed> {
        // Made first, so that it goes last, also when something fails here.
        // SAFETY: makes an event of its own, without a name, which resets
        // itself. Nobody else closes its handle.
        let ready =
            unsafe { CreateEventW(None, false, false, None).map(|event| Owned::new(event)) }
                .map_err(failed("CreateEventW"))?;

        let client = client_of(device)?;
        let mix = MixFormat::of(&client)?;
        let (channels, mask) = mix.speakers();
        let format = listened_to(channels, mask);
        // SAFETY: the format is one of the extensible kind, whose size it
        // tells, and outlives the call.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                kept(),
                0,
                (&raw const format).cast(),
                None,
            )
        }
        .map_err(failed("IAudioClient::Initialize(loopback)"))?;

        // SAFETY: the event is there for as long as the stream, by the
        // order of the fields.
        unsafe { client.SetEventHandle(*ready) }.map_err(failed("IAudioClient::SetEventHandle"))?;
        // SAFETY: a call on a stream that is initialized.
        let capture = unsafe { client.GetService() }
            .map_err(failed("IAudioClient::GetService(IAudioCaptureClient)"))?;

        let silence = Silence::on(device)?;
        // SAFETY: as above, and it has its event.
        unsafe { client.Start() }.map_err(failed("IAudioClient::Start(loopback)"))?;

        tracing::info!(
            rate = mix.rate(),
            channels,
            period_ms = period_of(&client),
            "listening to the default output"
        );
        Ok(Self {
            name: name_of(device)?,
            silence,
            capture,
            downmix: Downmix::of(channels, mask),
            sample_bytes: usize::from(format.Format.nBlockAlign),
            _client: client,
            ready,
        })
    }
}

impl Output for Loopback {
    #[allow(unsafe_code, reason = "events are waited for through unsafe calls")]
    fn wait(&mut self) -> Result<(), Failure> {
        // SAFETY: the event is alive. Whether it was set or time ran out
        // makes no difference: what waits is taken either way.
        unsafe { WaitForSingleObject(*self.ready, PATIENCE_MS) };
        Ok(self.silence.go_on()?)
    }

    #[allow(unsafe_code, reason = "WASAPI is reached through unsafe calls")]
    fn next(&mut self, block: &mut Vec<Stereo>) -> Result<Option<Packet>, Failure> {
        let mut data = std::ptr::null_mut();
        let (mut samples, mut flags, mut first) = (0, 0, 0);
        // SAFETY: a call on a stream that is alive, with places to write to
        // that outlive it. What was taken before was given back.
        unsafe {
            self.capture.GetBuffer(
                &raw mut data,
                &raw mut samples,
                &raw mut flags,
                None,
                Some(&raw mut first),
            )
        }
        .map_err(failed("IAudioCaptureClient::GetBuffer"))?;
        if samples == 0 {
            return Ok(None);
        }

        let since = if flags & UNDATED == 0 {
            since(first)
        } else {
            None
        };
        let len = usize::try_from(samples)?;
        if flags & SILENT != 0 || data.is_null() {
            // What the memory holds then means nothing.
            block.resize(block.len() + len, SILENCE);
        } else {
            // SAFETY: WASAPI lends that many samples in the format that was
            // asked for, until they are given back below.
            let bytes = unsafe { std::slice::from_raw_parts(data, len * self.sample_bytes) };
            self.downmix.fold(bytes, block);
        }
        // SAFETY: gives back all that was lent, which nothing refers to any
        // more.
        unsafe { self.capture.ReleaseBuffer(samples) }
            .map_err(failed("IAudioCaptureClient::ReleaseBuffer"))?;
        Ok(Some(Packet { since }))
    }
}

#[allow(unsafe_code, reason = "WASAPI is reached through unsafe calls")]
fn name_of(device: &IMMDevice) -> Result<HSTRING, CallFailed> {
    // SAFETY: the name is a string that ends in a zero, in memory of COM's
    // that this program owns, and is copied before it is freed, once.
    unsafe {
        let name = device.GetId().map_err(failed("IMMDevice::GetId"))?;
        let copy = name.to_hstring();
        CoTaskMemFree(Some(name.as_ptr().cast()));
        Ok(copy)
    }
}

/// How long ago the performance counter read `first`, in WASAPI's steps.
#[allow(unsafe_code, reason = "the counter is read through unsafe calls")]
fn since(first: u64) -> Option<Duration> {
    let (mut ticks, mut per_second) = (0, 0);
    // SAFETY: both places outlive the calls, which cannot fail on any
    // Windows this program runs on.
    unsafe {
        QueryPerformanceCounter(&raw mut ticks).ok()?;
        QueryPerformanceFrequency(&raw mut per_second).ok()?;
    }
    dating::since(first, ticks, per_second)
}
