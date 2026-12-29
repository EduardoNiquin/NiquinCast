//! Silence, played so that an output does not stand still.

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_NOPERSIST,
    IAudioClient, IAudioRenderClient, IMMDevice,
};

use super::client::{client_of, kept};
use super::failed::{CallFailed, failed};
use super::format::MixFormat;

const SILENT: u32 = AUDCLNT_BUFFERFLAGS_SILENT.0.cast_unsigned();

/// A stream that plays silence.
///
/// An output on which nothing plays stands still, and its loopback gives
/// nothing. Sound would then end without the silence that tells whoever
/// hears it that it ended, and begin on an output that has to wake up. With
/// this it runs all the time, as one that is listened to does on Linux.
#[derive(Debug)]
pub(super) struct Silence {
    client: IAudioClient,
    render: IAudioRenderClient,
    /// Samples that the stream holds.
    size: u32,
}

impl Silence {
    /// Plays silence on `device`, until it is dropped.
    #[allow(unsafe_code, reason = "WASAPI is reached through unsafe calls")]
    pub(super) fn on(device: &IMMDevice) -> Result<Self, CallFailed> {
        let client = client_of(device)?;
        let mix = MixFormat::of(&client)?;
        // Its volume is not to be remembered: there is nothing to hear.
        // SAFETY: the format is the one that Windows gave, and is there
        // until the end of this function.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_NOPERSIST,
                kept(),
                0,
                mix.as_ptr(),
                None,
            )
        }
        .map_err(failed("IAudioClient::Initialize(silence)"))?;
        // SAFETY: calls on a stream that is initialized.
        let render = unsafe { client.GetService() }
            .map_err(failed("IAudioClient::GetService(IAudioRenderClient)"))?;
        // SAFETY: as above.
        let size =
            unsafe { client.GetBufferSize() }.map_err(failed("IAudioClient::GetBufferSize"))?;

        let silence = Self {
            client,
            render,
            size,
        };
        silence.go_on()?;
        // SAFETY: as above.
        unsafe { silence.client.Start() }.map_err(failed("IAudioClient::Start(silence)"))?;
        Ok(silence)
    }

    /// Fills the stream up with silence.
    #[allow(unsafe_code, reason = "WASAPI is reached through unsafe calls")]
    pub(super) fn go_on(&self) -> Result<(), CallFailed> {
        // SAFETY: a call on a stream that is initialized.
        let waiting = unsafe { self.client.GetCurrentPadding() }
            .map_err(failed("IAudioClient::GetCurrentPadding"))?;
        let free = self.size.saturating_sub(waiting);
        if free == 0 {
            return Ok(());
        }
        // SAFETY: asks for no more than is free. What is lent is given back
        // at once and not written to: the flag says that it is silence,
        // whatever it holds.
        unsafe {
            self.render
                .GetBuffer(free)
                .map_err(failed("IAudioRenderClient::GetBuffer"))?;
            self.render.ReleaseBuffer(free, SILENT)
        }
        .map_err(failed("IAudioRenderClient::ReleaseBuffer"))
    }
}
