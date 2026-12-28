//! Opus, through libopus.
//!
//! It runs in its low-delay mode, which looks 2.5 ms ahead and has no
//! speech codec to switch to. See ADR 0050 for the measurements behind that
//! and the rate.

use cast_frame::EncodedSound;
use opusic_c::{Application, Bitrate, Channels, ErrorCode, SampleRate};

use crate::sound::{FRAME_LEN, Frame, Sound};
use crate::{AudioError, Decoder, Encoder};

/// Bits per second of a stream.
const BITRATE: u32 = 128_000;

/// The most bytes that Opus makes of a frame, whatever its rate.
const LARGEST: usize = 1_276;

/// Encodes sound with Opus.
pub struct OpusEncoder {
    encoder: opusic_c::Encoder,
    encoded: u64,
}

impl OpusEncoder {
    /// Makes an encoder for one stream.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::Backend`] when libopus refuses.
    pub fn new() -> Result<Self, AudioError> {
        let mut encoder =
            opusic_c::Encoder::new(Channels::Stereo, SampleRate::Hz48000, Application::LowDelay)
                .map_err(backend)?;
        encoder
            .set_bitrate(Bitrate::Value(BITRATE))
            .map_err(backend)?;
        Ok(Self {
            encoder,
            encoded: 0,
        })
    }
}

impl Encoder for OpusEncoder {
    fn encode(&mut self, sound: &Sound) -> Result<EncodedSound, AudioError> {
        let mut data = Vec::with_capacity(LARGEST);
        self.encoder
            .encode_float_to_vec(sound.samples.as_flattened(), &mut data)
            .map_err(backend)?;
        let number = self.encoded;
        self.encoded += 1;
        Ok(EncodedSound {
            number,
            pts: sound.pts,
            data: data.into(),
        })
    }
}

impl std::fmt::Debug for OpusEncoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OpusEncoder")
            .field("encoded", &self.encoded)
            .finish_non_exhaustive()
    }
}

/// Decodes the sound of an [`OpusEncoder`].
pub struct OpusDecoder(opusic_c::Decoder);

impl OpusDecoder {
    /// Makes a decoder for one stream.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::Backend`] when libopus refuses.
    pub fn new() -> Result<Self, AudioError> {
        opusic_c::Decoder::new(Channels::Stereo, SampleRate::Hz48000)
            .map(Self)
            .map_err(backend)
    }

    /// Decodes `data` into the whole of `frame`, or makes up a frame if
    /// there is none.
    fn decode_all(&mut self, data: &[u8], frame: &mut Frame) -> Result<(), AudioError> {
        match self
            .0
            .decode_float_to_slice(data, frame.as_flattened_mut(), false)
        {
            Ok(FRAME_LEN) => Ok(()),
            // Sound that is shorter than a frame, longer or none at all is
            // what a peer sent, and nothing that failed here.
            Ok(_) | Err(ErrorCode::InvalidPacket | ErrorCode::BufferTooSmall) => {
                Err(AudioError::NotAFrame)
            }
            Err(failure) => Err(backend(failure)),
        }
    }
}

impl Decoder for OpusDecoder {
    fn decode(&mut self, data: &[u8], frame: &mut Frame) -> Result<(), AudioError> {
        // To libopus a packet without data is one that was lost.
        if data.is_empty() {
            return Err(AudioError::NotAFrame);
        }
        self.decode_all(data, frame)
    }

    fn conceal(&mut self, frame: &mut Frame) -> Result<(), AudioError> {
        self.decode_all(&[], frame)
    }
}

impl std::fmt::Debug for OpusDecoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OpusDecoder")
            .finish_non_exhaustive()
    }
}

/// What libopus says went wrong.
#[derive(Debug, thiserror::Error)]
#[error("libopus: {0}")]
struct Failure(&'static str);

fn backend(code: ErrorCode) -> AudioError {
    AudioError::Backend(Box::new(Failure(code.message())))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::backend::synthetic::tone;
    use crate::sound::{FRAME_TIME, SILENCE, peak};

    /// How far the sound that comes out is behind what went in: what the
    /// encoder looks ahead, in samples.
    const BEHIND: usize = 120;

    /// Frames `numbers` of a stream that is the tone in each of them.
    fn encoded(encoder: &mut OpusEncoder, numbers: std::ops::Range<u32>) -> Vec<EncodedSound> {
        encode(encoder, numbers, &tone())
    }

    fn encode(
        encoder: &mut OpusEncoder,
        numbers: std::ops::Range<u32>,
        frame: &Frame,
    ) -> Vec<EncodedSound> {
        numbers
            .map(|number| {
                let sound = Sound {
                    pts: FRAME_TIME * number,
                    samples: Box::new(*frame),
                };
                encoder.encode(&sound).unwrap()
            })
            .collect()
    }

    /// The largest difference between a frame of the tone and `frame`.
    fn off(frame: &Frame) -> f32 {
        let tone = tone();
        let wanted = tone.iter().cycle().skip(FRAME_LEN - BEHIND);
        frame
            .iter()
            .zip(wanted)
            .map(|(sample, wanted)| {
                (sample[0] - wanted[0])
                    .abs()
                    .max((sample[1] - wanted[1]).abs())
            })
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_tone_comes_back_a_look_ahead_later_at_the_rate_asked_for() {
        let mut encoder = OpusEncoder::new().unwrap();
        let mut decoder = OpusDecoder::new().unwrap();
        let look_ahead = encoder.encoder.get_look_ahead().unwrap();
        assert_eq!(usize::try_from(look_ahead).unwrap(), BEHIND);

        let packets = encoded(&mut encoder, 0..100);

        let mut frame = [SILENCE; FRAME_LEN];
        for packet in &packets {
            decoder.decode(&packet.data, &mut frame).unwrap();
        }
        assert!(off(&frame) < 0.02, "{} off", off(&frame));
        let numbers: Vec<u64> = packets.iter().map(|packet| packet.number).collect();
        assert_eq!(numbers, (0..100).collect::<Vec<u64>>());
        assert_eq!(packets[7].pts, Duration::from_millis(70));
        let bytes: usize = packets.iter().map(|packet| packet.data.len()).sum();
        // A second of 128,000 bits, or somewhat more: a tone is hard.
        assert!((15_000..19_200).contains(&bytes), "{bytes} bytes");
    }

    #[test]
    fn a_frame_that_did_not_come_is_guessed_from_those_before_it() {
        let mut encoder = OpusEncoder::new().unwrap();
        let mut decoder = OpusDecoder::new().unwrap();
        let mut frame = [SILENCE; FRAME_LEN];
        for packet in encoded(&mut encoder, 0..50) {
            decoder.decode(&packet.data, &mut frame).unwrap();
        }

        decoder.conceal(&mut frame).unwrap();
        // A steady tone goes on, so the guess is close to it.
        assert!(off(&frame) < 0.1, "{} off", off(&frame));

        // As many more as the buffer asks for are never louder than the
        // sound was.
        for _ in 0..9 {
            decoder.conceal(&mut frame).unwrap();
            assert!(peak(&frame) < 0.3, "{}", peak(&frame));
        }
    }

    /// The buffer tells a pause by the sound before it having fallen quiet,
    /// so the 300 ms of silence that a capturer gives have to be enough.
    #[test]
    fn silence_is_quiet_long_before_a_capturer_pauses() {
        let mut encoder = OpusEncoder::new().unwrap();
        let mut decoder = OpusDecoder::new().unwrap();
        let mut frame = [SILENCE; FRAME_LEN];
        for packet in encoded(&mut encoder, 0..50) {
            decoder.decode(&packet.data, &mut frame).unwrap();
        }

        for packet in encode(&mut encoder, 50..70, &[SILENCE; FRAME_LEN]) {
            decoder.decode(&packet.data, &mut frame).unwrap();
        }

        assert!(peak(&frame) < 1e-4, "{}", peak(&frame));
    }

    #[test]
    fn what_is_not_a_frame_is_refused_and_harms_nothing() {
        let mut encoder = OpusEncoder::new().unwrap();
        let mut decoder = OpusDecoder::new().unwrap();
        let mut frame = [SILENCE; FRAME_LEN];
        let good = encoded(&mut encoder, 0..1).remove(0).data.to_vec();
        // The same frame twice in a packet: 20 ms. The lowest two bits of
        // the first byte say how many there are.
        let twice = [&[good[0] | 1][..], &good[1..], &good[1..]].concat();
        // 2.5 ms, by the number of the configuration in the highest five.
        let short = [28 << 3, 0, 0];

        for bad in [&[][..], &twice, &short, &[0xff; 3], &[0xff; 2_000]] {
            let refused = decoder.decode(bad, &mut frame);
            assert!(
                matches!(refused, Err(AudioError::NotAFrame)),
                "{refused:?} for {} bytes",
                bad.len()
            );
        }
        decoder.decode(&good, &mut frame).unwrap();
    }
}
