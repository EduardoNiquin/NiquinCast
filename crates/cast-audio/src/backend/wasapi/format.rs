//! Formats of sound, as WASAPI writes them.

use windows::Win32::Media::Audio::{
    IAudioClient, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::CoTaskMemFree;

use super::failed::{CallFailed, failed};
use crate::sound::SAMPLE_RATE;

/// The bytes of a sample of one channel, a 32-bit float.
const SAMPLE_BYTES: u16 = 4;

/// The tag of a format that says which speakers its channels are for.
#[allow(
    clippy::cast_possible_truncation,
    reason = "the tag is 0xfffe, and is written in 16 bits"
)]
const EXTENSIBLE: u16 = WAVE_FORMAT_EXTENSIBLE as u16;

/// The bytes by which such a format is longer than one that does not.
#[allow(
    clippy::cast_possible_truncation,
    reason = "a format is some tens of bytes long"
)]
const MORE_BYTES: u16 = (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16;

/// The format in which Windows mixes what plays on an output, in memory of
/// COM's.
pub(super) struct MixFormat(*mut WAVEFORMATEX);

impl MixFormat {
    #[allow(unsafe_code, reason = "WASAPI is reached through unsafe calls")]
    pub(super) fn of(client: &IAudioClient) -> Result<Self, CallFailed> {
        // SAFETY: a call on an object that is alive. What it gives is owned
        // by this program, and freed once, when `MixFormat` is dropped.
        unsafe { client.GetMixFormat() }
            .map(Self)
            .map_err(failed("IAudioClient::GetMixFormat"))
    }

    /// Where it lies, for as long as this value is there.
    pub(super) const fn as_ptr(&self) -> *const WAVEFORMATEX {
        self.0
    }

    #[allow(unsafe_code, reason = "reads memory that Windows filled")]
    fn read(&self) -> WAVEFORMATEX {
        // SAFETY: a call that succeeded left a format there, and it is
        // read wherever it lies.
        unsafe { self.0.read_unaligned() }
    }

    pub(super) fn rate(&self) -> u32 {
        self.read().nSamplesPerSec
    }

    /// How many channels there are, and the mask of the speakers they are
    /// for, or none if it does not say.
    #[allow(unsafe_code, reason = "reads memory that Windows filled")]
    pub(super) fn speakers(&self) -> (u16, u32) {
        let format = self.read();
        let mask = if format.wFormatTag == EXTENSIBLE {
            // SAFETY: the tag says that the format is of the longer kind.
            unsafe { self.0.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() }.dwChannelMask
        } else {
            0
        };
        (format.nChannels, mask)
    }
}

impl Drop for MixFormat {
    #[allow(unsafe_code, reason = "frees memory of COM's")]
    fn drop(&mut self) {
        // SAFETY: the memory came from COM and is freed once.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

/// The format that Windows is asked for: the speakers of the output, at the
/// rate of the stream. Windows converts the rate if the output has another.
pub(super) fn listened_to(channels: u16, mask: u32) -> WAVEFORMATEXTENSIBLE {
    let sample_bytes = channels * SAMPLE_BYTES;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: EXTENSIBLE,
            nChannels: channels,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * u32::from(sample_bytes),
            nBlockAlign: sample_bytes,
            wBitsPerSample: 8 * SAMPLE_BYTES,
            cbSize: MORE_BYTES,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 8 * SAMPLE_BYTES,
        },
        dwChannelMask: mask,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_format_asked_for_is_float_at_the_rate_of_the_stream() {
        let format = listened_to(6, 0x3f);

        // Copied, because its fields lie anywhere.
        let WAVEFORMATEX {
            nSamplesPerSec: rate,
            nAvgBytesPerSec: bytes,
            nBlockAlign: sample_bytes,
            cbSize: more,
            ..
        } = format.Format;
        assert_eq!((rate, sample_bytes, bytes), (48_000, 24, 1_152_000));
        // What the documentation says of this kind of format.
        assert_eq!(more, 22);
    }
}
