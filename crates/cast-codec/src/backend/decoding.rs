//! The decoders of this machine, chosen among those of the backends.

use cast_core::ability::{Ability, Way};
use cast_core::app;
use cast_frame::{Codec, GpuDevice};

use super::in_turn::InTurn;
use super::{name_of, trial};
use crate::Decoder;

/// The most pixels of a picture that a decoder of video makes: those of a
/// display of 8K, 7,680 by 4,320, in whole blocks of any codec and with a
/// little to spare.
///
/// A few bytes of a stream say how large its pictures are, and a decoder
/// keeps room for up to seventeen of them. Without a limit a host could have
/// its client ask for gigabytes with one small message.
#[cfg(any(feature = "ffmpeg", all(target_os = "linux", feature = "nvdec")))]
pub(super) const MOST_PIXELS: u32 = 8_192 * 4_352;

/// The video codecs a decoder is looked for, most wanted first.
const DECODED: [Codec; 2] = [Codec::Hevc, Codec::H264];

/// A decoder for every video codec this build decodes on this machine, most
/// wanted first. Which codecs those are depends on the system and on its
/// graphics card.
///
/// Given the graphics card a renderer draws with, a decoder decodes on it
/// where the card decodes the stream, and its pictures stay there for the
/// renderer to show. Elsewhere it decodes on the processor, which also goes
/// on with a stream that the card gives up on, where it decodes the codec.
///
/// Without a card given, every picture comes in memory. On Linux an NVIDIA
/// card that nobody shares decodes it all the same.
///
/// A build without a backend has none.
#[must_use]
pub fn decoders(device: Option<&GpuDevice>) -> Vec<Box<dyn Decoder>> {
    let backends = Backends::on(device);
    let decoder = |codec: Codec| -> Option<Box<dyn Decoder>> {
        let found = |Candidate { backend, decoder }| {
            decoder
                .inspect_err(|why| {
                    tracing::debug!(?codec, backend, why, "a backend does not decode a codec");
                })
                .ok()
        };
        let mut works: Vec<_> = backends.of(codec).into_iter().filter_map(found).collect();
        if works.len() > 1 {
            return Some(Box::new(InTurn::of(works)?));
        }
        works.pop()
    };
    DECODED.into_iter().filter_map(decoder).collect()
}

/// What this machine decodes, and by which backend: each decoder that
/// [`decoders`] would find is tried with a keyframe. That takes a moment.
#[must_use]
pub fn decoding_abilities(device: Option<&GpuDevice>) -> Vec<Ability> {
    let backends = Backends::on(device);
    let tried = |Candidate { backend, decoder }| Way {
        backend: backend.into(),
        outcome: decoder.and_then(|mut decoder| {
            trial::of(decoder.as_mut())
                .map(str::to_owned)
                .map_err(|failure| app::chain(&failure))
        }),
    };
    let ability = |codec| Ability {
        what: format!("decode {}", name_of(codec)),
        ways: backends.of(codec).into_iter().map(tried).collect(),
    };
    DECODED.into_iter().map(ability).collect()
}

/// A backend, and its decoder of a codec or why it has none.
struct Candidate {
    backend: &'static str,
    decoder: Result<Box<dyn Decoder>, String>,
}

/// The backends this build has for decoding, on the card of a renderer if it
/// shares one.
struct Backends<'a> {
    #[cfg(all(target_os = "linux", feature = "nvdec"))]
    nvdec: Result<super::nvdec::Card, String>,
    device: Option<&'a GpuDevice>,
}

impl<'a> Backends<'a> {
    fn on(device: Option<&'a GpuDevice>) -> Self {
        Self {
            #[cfg(all(target_os = "linux", feature = "nvdec"))]
            nvdec: super::nvdec::Card::open(device)
                .inspect_err(|failure| {
                    tracing::info!(%failure, "this machine has no graphics card that NVDEC decodes on");
                })
                .map_err(|failure| app::chain(&failure)),
            device,
        }
    }

    /// What each has for `codec`, the most wanted first.
    fn of(&self, codec: Codec) -> Vec<Candidate> {
        let _ = (codec, self.device);
        #[allow(unused_mut, reason = "a build without FFmpeg adds nothing")]
        let mut candidates = vec![
            #[cfg(all(target_os = "linux", feature = "nvdec"))]
            Candidate {
                backend: "NVDEC",
                decoder: self.nvdec.as_ref().map_err(Clone::clone).and_then(|card| {
                    let decoder = card.decoder(codec);
                    boxed(decoder)
                }),
            },
        ];
        // What a card is on Linux, FFmpeg cannot share: it is for NVDEC
        // there.
        #[cfg(feature = "ffmpeg")]
        candidates.extend(
            on_the_card_and_off(self.device.filter(|_| cfg!(not(target_os = "linux")))).map(
                |device| Candidate {
                    backend: "FFmpeg",
                    decoder: boxed(super::ffmpeg::FfmpegDecoder::of(codec, device)),
                },
            ),
        );
        candidates
    }
}

/// Where decoders of one backend decode that may share the card `device`, most
/// wanted first: on the card, and without it. A card that was reset takes
/// nothing any more from whoever had it before, not even a stream begun anew.
#[cfg(feature = "ffmpeg")]
fn on_the_card_and_off<T>(device: Option<T>) -> impl Iterator<Item = Option<T>> {
    device.map(Some).into_iter().chain([None])
}

/// `decoder` as any other, or why there is none.
#[cfg(any(feature = "ffmpeg", all(target_os = "linux", feature = "nvdec")))]
fn boxed<D: Decoder + 'static, E: std::error::Error + 'static>(
    decoder: Result<D, E>,
) -> Result<Box<dyn Decoder>, String> {
    match decoder {
        Ok(decoder) => Ok(Box::new(decoder)),
        Err(failure) => Err(app::chain(&failure)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codecs_found() -> Vec<Codec> {
        decoders(None)
            .iter()
            .map(|decoder| decoder.codec())
            .collect()
    }

    #[cfg(feature = "ffmpeg")]
    #[test]
    fn a_build_with_ffmpeg_has_a_decoder_of_h264_and_none_of_raw_pixels() {
        let codecs = codecs_found();

        // Every system this is built for decodes H.264. Raw pixels have a
        // decoder of their own, which is not found here.
        assert!(codecs.contains(&Codec::H264), "found {codecs:?}");
        assert!(!codecs.contains(&Codec::Raw), "found {codecs:?}");
        // One of each, whatever decodes it, for a host to choose from.
        let known: Vec<Codec> = DECODED
            .into_iter()
            .filter(|codec| codecs.contains(codec))
            .collect();
        assert_eq!(codecs, known);
    }

    /// On Windows FFmpeg is built for this program, so what it decodes is
    /// this project's to keep: both codecs a host may want.
    #[cfg(all(target_os = "windows", feature = "ffmpeg"))]
    #[test]
    fn the_ffmpeg_built_for_windows_decodes_hevc_and_h264() {
        assert_eq!(codecs_found(), [Codec::Hevc, Codec::H264]);
    }

    #[cfg(feature = "ffmpeg")]
    #[test]
    fn a_decoder_on_the_card_has_one_without_it_behind_it() {
        let places = |device| on_the_card_and_off(device).collect::<Vec<_>>();

        assert_eq!(places(Some("card")), [Some("card"), None]);
        assert_eq!(places(None), [None]);
    }

    #[test]
    fn what_a_machine_says_it_decodes_is_what_it_has_a_decoder_of() {
        let abilities = decoding_abilities(None);

        let said: Vec<&str> = abilities
            .iter()
            .filter(|ability| ability.ways.iter().any(|way| way.outcome.is_ok()))
            .map(|ability| ability.what.as_str())
            .collect();
        let found: Vec<String> = codecs_found()
            .into_iter()
            .map(|codec| format!("decode {}", name_of(codec)))
            .collect();
        assert_eq!(said, found, "{abilities:?}");
        // Also of what it does not decode, it says why.
        assert_eq!(abilities.len(), DECODED.len());
    }
}
