//! What an H.264 stream tells its decoder about frames that never come.
//!
//! A frame of H.264 carries a number, `frame_num`, one more than the frame
//! it follows. A frame that was left out of what later ones refer to
//! (ADR 0036) leaves a gap in those numbers at a client that never got it,
//! and a stream whose sequence parameter set does not allow gaps tells the
//! decoder that a gap is a loss: `OpenH264` then decodes nothing more until a
//! keyframe. NVENC never allows them, so the encoder sets the flag that
//! does, `gaps_in_frame_num_value_allowed_flag`, in every sequence
//! parameter set it makes. A decoder then counts the frames that did not
//! come as there and never referred to, which they are not.

/// The type of a sequence parameter set among the units of a stream.
const SEQUENCE_PARAMETER_SET: u8 = 7;

/// The profiles whose sequence parameter set says how its colour is
/// sampled, before the numbers of its frames.
const PROFILES_WITH_CHROMA_FORMAT: [u32; 13] =
    [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135];

/// `access_unit`, an Annex B byte stream, with every sequence parameter set
/// in it allowing gaps in the numbers of frames. Every other byte stays as
/// it is.
pub(super) fn allow_gaps(access_unit: &[u8]) -> Result<Vec<u8>, MalformedSet> {
    let mut out = Vec::with_capacity(access_unit.len() + 8);
    let mut rest = access_unit;
    // What comes before the first start code, if anything, is kept.
    let Some(first) = start_code(rest) else {
        return Ok(access_unit.to_vec());
    };
    out.extend_from_slice(&rest[..first.at]);
    rest = &rest[first.at..];
    while let Some(here) = start_code(rest) {
        let unit_start = here.at + here.len;
        let next = start_code(&rest[unit_start..]).map_or(rest.len(), |next| unit_start + next.at);
        out.extend_from_slice(&rest[..unit_start]);
        let unit = &rest[unit_start..next];
        match unit.first() {
            Some(header) if header & 0x1F == SEQUENCE_PARAMETER_SET => {
                out.extend(with_gaps_allowed(unit)?);
            }
            _ => out.extend_from_slice(unit),
        }
        rest = &rest[next..];
    }
    out.extend_from_slice(rest);
    Ok(out)
}

/// A start code: where it is, and how long.
struct StartCode {
    at: usize,
    len: usize,
}

/// The first start code in `bytes`: two zeros and a one, after which a
/// unit begins; with a zero before them, four bytes long.
fn start_code(bytes: &[u8]) -> Option<StartCode> {
    let at = bytes.windows(3).position(|window| window == [0, 0, 1])?;
    if at > 0 && bytes[at - 1] == 0 {
        Some(StartCode { at: at - 1, len: 4 })
    } else {
        Some(StartCode { at, len: 3 })
    }
}

/// The sequence parameter set `unit`, header byte first, with its flag set.
fn with_gaps_allowed(unit: &[u8]) -> Result<Vec<u8>, MalformedSet> {
    let mut payload = unescaped(unit);
    let at = gaps_flag_at(&payload)?;
    payload[at / 8] |= 0x80 >> (at % 8);
    Ok(escaped(&payload))
}

/// Where, in bits from the start of `set` and its header, the flag lies.
fn gaps_flag_at(set: &[u8]) -> Result<usize, MalformedSet> {
    let mut bits = Bits { bytes: set, at: 8 };
    let profile = bits.read(8)?;
    // The flags of constraints and the level.
    bits.read(16)?;
    bits.exp_golomb()?;
    if PROFILES_WITH_CHROMA_FORMAT.contains(&profile) {
        let chroma_format = bits.exp_golomb()?;
        if chroma_format == 3 {
            bits.read(1)?;
        }
        // The depths of samples, and whether a transform is bypassed.
        bits.exp_golomb()?;
        bits.exp_golomb()?;
        bits.read(1)?;
        if bits.read(1)? == 1 {
            let lists = if chroma_format == 3 { 12 } else { 8 };
            for list in 0..lists {
                if bits.read(1)? == 1 {
                    bits.skip_scaling_list(if list < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    // The size of the numbers of frames, and how pictures are ordered.
    bits.exp_golomb()?;
    match bits.exp_golomb()? {
        0 => {
            bits.exp_golomb()?;
        }
        1 => {
            bits.read(1)?;
            bits.signed_exp_golomb()?;
            bits.signed_exp_golomb()?;
            for _ in 0..bits.exp_golomb()? {
                bits.signed_exp_golomb()?;
            }
        }
        _ => {}
    }
    // The most frames referred to, after which the flag comes.
    bits.exp_golomb()?;
    if bits.at >= set.len() * 8 {
        return Err(MalformedSet);
    }
    Ok(bits.at)
}

/// `unit` without the bytes that keep it from holding a start code: a
/// three after two zeros.
fn unescaped(unit: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(unit.len());
    let mut zeros = 0;
    for &byte in unit {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

/// `payload` with a three put after every two zeros that a byte of three
/// or less follows, so that it holds no start code.
fn escaped(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 4);
    let mut zeros = 0;
    for &byte in payload {
        if zeros >= 2 && byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

/// Reads bits, the highest of each byte first.
struct Bits<'a> {
    bytes: &'a [u8],
    /// The next bit to read.
    at: usize,
}

impl Bits<'_> {
    /// The next `count` bits, at most 32, as a number.
    fn read(&mut self, count: u32) -> Result<u32, MalformedSet> {
        let mut value = 0_u32;
        for _ in 0..count {
            let byte = self.bytes.get(self.at / 8).ok_or(MalformedSet)?;
            let bit = (byte >> (7 - self.at % 8)) & 1;
            value = (value << 1) | u32::from(bit);
            self.at += 1;
        }
        Ok(value)
    }

    /// A number in the code of Exp-Golomb, as H.264 writes most of them.
    fn exp_golomb(&mut self) -> Result<u32, MalformedSet> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return Err(MalformedSet);
            }
        }
        let rest = self.read(zeros)?;
        ((1_u64 << zeros) - 1 + u64::from(rest))
            .try_into()
            .map_err(|_| MalformedSet)
    }

    /// A signed number in the same code.
    fn signed_exp_golomb(&mut self) -> Result<i64, MalformedSet> {
        let code = i64::from(self.exp_golomb()?);
        Ok(if code % 2 == 1 {
            (code + 1) / 2
        } else {
            -(code / 2)
        })
    }

    /// Passes over a scaling list of `size` entries.
    fn skip_scaling_list(&mut self, size: usize) -> Result<(), MalformedSet> {
        let (mut last, mut next) = (8_i64, 8_i64);
        for _ in 0..size {
            if next != 0 {
                let delta = self.signed_exp_golomb()?;
                next = (last + delta + 256).rem_euclid(256);
            }
            if next != 0 {
                last = next;
            }
        }
        Ok(())
    }
}

/// A sequence parameter set that ends before the flag, or does not follow
/// H.264's syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a sequence parameter set of H.264 could not be read")]
pub(super) struct MalformedSet;

#[cfg(test)]
mod tests {
    use super::*;

    /// The sequence parameter set NVENC made for 1920×1080 in the High
    /// profile with 16 pictures to refer to, and its picture parameter
    /// set, as the stream carries them.
    const SPS: &str =
        "67640033ac2b0880f0044fcb80b5010d05400000fa000075303800001e84800411aef2e0f8e1508c";
    const PPS: &str = "68eb8f2c";

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect()
    }

    fn annex_b(units: &[&[u8]]) -> Vec<u8> {
        units
            .iter()
            .flat_map(|unit| [&[0, 0, 0, 1][..], unit].concat())
            .collect()
    }

    #[test]
    fn the_flag_is_set_in_a_set_nvenc_made_and_nothing_else_changes() {
        let slice = [0x65, 0x88, 0x84, 0x00, 0x10];
        let stream = annex_b(&[&bytes(SPS), &bytes(PPS), &slice]);

        let allowed = allow_gaps(&stream).unwrap();

        // One bit, in the byte after the number of frames referred to.
        let expected = SPS.replacen("2b0880", "2b08c0", 1);
        assert_eq!(allowed, annex_b(&[&bytes(&expected), &bytes(PPS), &slice]));
    }

    #[test]
    fn the_flag_is_found_where_the_syntax_puts_it() {
        let set = unescaped(&bytes(SPS));

        let at = gaps_flag_at(&set).unwrap();

        // Header, profile, constraints and level: 32 bits. The identifier,
        // 1 bit; the colour sampling, 3; two depths, 2; the bypass and the
        // scaling matrices, 2; the size of frame numbers, 5; the order of
        // pictures, 3; and the 16 pictures referred to, 9.
        assert_eq!(at, 57);
    }

    #[test]
    fn a_stream_without_a_sequence_parameter_set_is_left_as_it_is() {
        let stream = annex_b(&[&[0x41, 0x9A, 0x00, 0x00, 0x03, 0x01]]);

        assert_eq!(allow_gaps(&stream).unwrap(), stream);
    }

    #[test]
    fn three_byte_start_codes_and_bytes_before_the_first_one_are_kept() {
        let mut stream = vec![0xAB];
        stream.extend([0, 0, 1]);
        stream.extend(bytes(SPS));
        stream.extend([0, 0, 1, 0x68, 0xEE]);

        let allowed = allow_gaps(&stream).unwrap();

        assert_eq!(allowed[..4], [0xAB, 0, 0, 1]);
        assert_eq!(allowed.len(), stream.len());
        assert_eq!(allowed[allowed.len() - 5..], [0, 0, 1, 0x68, 0xEE]);
    }

    #[test]
    fn what_keeps_a_unit_from_holding_a_start_code_is_taken_out_and_put_back() {
        let unit = [
            0x67, 0x00, 0x00, 0x03, 0x01, 0x00, 0x00, 0x03, 0x00, 0x05, 0x00, 0x00, 0x03, 0x03,
        ];

        let payload = unescaped(&unit);

        assert_eq!(payload, [0x67, 0, 0, 1, 0, 0, 0, 5, 0, 0, 3]);
        assert_eq!(escaped(&payload), unit);
    }

    #[test]
    fn a_set_cut_short_is_an_error() {
        let set = bytes(SPS);

        assert_eq!(gaps_flag_at(&set[..5]), Err(MalformedSet));
        assert_eq!(allow_gaps(&annex_b(&[&set[..5]])), Err(MalformedSet));
    }

    #[test]
    fn exp_golomb_numbers_are_read_as_h264_writes_them() {
        // 1, 010, 011, 00100, 00101: 0, 1, 2, 3, 4.
        let bytes = [0b1010_0110, 0b0100_0010, 0b1000_0000];
        let mut bits = Bits {
            bytes: &bytes,
            at: 0,
        };

        let read: Vec<u32> = (0..5).map(|_| bits.exp_golomb().unwrap()).collect();

        assert_eq!(read, [0, 1, 2, 3, 4]);
        let mut signed = Bits {
            bytes: &[0b0100_1100],
            at: 0,
        };
        assert_eq!(signed.signed_exp_golomb().unwrap(), 1);
        assert_eq!(signed.signed_exp_golomb().unwrap(), -1);
    }
}
