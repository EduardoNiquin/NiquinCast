//! Codec that sends samples as they are.
//!
//! It stands in for a real codec in tests and CI, and needs no library.
//! What does not come it plays as silence.

use cast_frame::EncodedSound;

use crate::sound::{FRAME_LEN, Frame, SILENCE, Sound};
use crate::{AudioError, Decoder, Encoder};

const BYTES_PER_SAMPLE: usize = size_of::<f32>();
const BYTES_PER_FRAME: usize = FRAME_LEN * 2 * BYTES_PER_SAMPLE;

/// Writes the samples of a frame one after the other.
#[derive(Debug, Default)]
pub struct RawEncoder {
    encoded: u64,
}

impl Encoder for RawEncoder {
    fn encode(&mut self, sound: &Sound) -> Result<EncodedSound, AudioError> {
        let samples = sound.samples.as_flattened();
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let number = self.encoded;
        self.encoded += 1;
        Ok(EncodedSound {
            number,
            pts: sound.pts,
            data: data.into(),
        })
    }
}

/// Reads what a [`RawEncoder`] wrote.
#[derive(Debug)]
pub struct RawDecoder;

impl Decoder for RawDecoder {
    fn decode(&mut self, data: &[u8], frame: &mut Frame) -> Result<(), AudioError> {
        let (samples, rest) = data.as_chunks::<BYTES_PER_SAMPLE>();
        if data.len() != BYTES_PER_FRAME || !rest.is_empty() {
            return Err(AudioError::NotAFrame);
        }
        for (sample, bytes) in frame.as_flattened_mut().iter_mut().zip(samples) {
            *sample = f32::from_le_bytes(*bytes);
            // A sound card is never given what is not a number.
            if !sample.is_finite() {
                return Err(AudioError::NotAFrame);
            }
        }
        Ok(())
    }

    fn conceal(&mut self, frame: &mut Frame) -> Result<(), AudioError> {
        frame.fill(SILENCE);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn sound() -> Sound {
        let mut samples = Box::new([SILENCE; FRAME_LEN]);
        samples[1] = [0.25, -1.0];
        Sound {
            pts: Duration::from_millis(30),
            samples,
        }
    }

    #[test]
    fn a_frame_comes_back_as_it_was() {
        let mut encoder = RawEncoder::default();
        let sound = sound();

        let first = encoder.encode(&sound).unwrap();
        let second = encoder.encode(&sound).unwrap();

        assert_eq!((first.number, second.number), (0, 1));
        assert_eq!(first.pts, sound.pts);
        let mut frame = [SILENCE; FRAME_LEN];
        RawDecoder.decode(&first.data, &mut frame).unwrap();
        assert_eq!(frame, *sound.samples);
    }

    #[test]
    fn what_is_not_a_frame_is_refused() {
        let mut frame = [SILENCE; FRAME_LEN];
        let mut data = RawEncoder::default()
            .encode(&sound())
            .unwrap()
            .data
            .to_vec();

        for len in [0, 1, data.len() - 1, data.len() - 8] {
            let refused = RawDecoder.decode(&data[..len], &mut frame);
            assert!(matches!(refused, Err(AudioError::NotAFrame)), "{len} bytes");
        }
        data[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        let refused = RawDecoder.decode(&data, &mut frame);
        assert!(matches!(refused, Err(AudioError::NotAFrame)));
    }
}
