//! The bits of a unit of H.264 or HEVC, read and written.

/// Reads bits, the highest of each byte first.
#[derive(Debug, Clone)]
pub(super) struct BitReader<'a> {
    bytes: &'a [u8],
    /// The next bit to read.
    at: usize,
}

impl<'a> BitReader<'a> {
    /// Reads `payload`, a unit as [`unescaped`] leaves it, from after the
    /// `header` bytes that it begins with.
    pub(super) const fn after(header: usize, payload: &'a [u8]) -> Self {
        Self {
            bytes: payload,
            at: header * 8,
        }
    }

    /// How many bits were passed, those of the header included.
    pub(super) const fn position(&self) -> usize {
        self.at
    }

    /// The next bit.
    pub(super) fn flag(&mut self) -> Result<bool, Malformed> {
        let byte = self.bytes.get(self.at / 8).ok_or(Malformed)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Ok(bit == 1)
    }

    /// The next `count` bits, at most 32, as a number.
    pub(super) fn number(&mut self, count: u32) -> Result<u32, Malformed> {
        let mut value = 0;
        for _ in 0..count {
            value = (value << 1) | u32::from(self.flag()?);
        }
        Ok(value)
    }

    /// A number in the code of Exp-Golomb, as both write most of them.
    pub(super) fn exp_golomb(&mut self) -> Result<u32, Malformed> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return Err(Malformed);
            }
        }
        let rest = self.number(zeros)?;
        ((1_u64 << zeros) - 1 + u64::from(rest))
            .try_into()
            .map_err(|_| Malformed)
    }

    /// A signed number in the same code.
    pub(super) fn signed_exp_golomb(&mut self) -> Result<i64, Malformed> {
        let code = i64::from(self.exp_golomb()?);
        Ok(if code % 2 == 1 {
            (code + 1) / 2
        } else {
            -(code / 2)
        })
    }
}

/// Writes bits, the highest of each byte first.
#[derive(Debug, Default)]
pub(super) struct BitWriter {
    bytes: Vec<u8>,
    /// How many bits were written.
    len: usize,
}

impl BitWriter {
    pub(super) fn flag(&mut self, value: bool) {
        if self.len.is_multiple_of(8) {
            self.bytes.push(0);
        }
        if let Some(last) = self.bytes.last_mut() {
            *last |= u8::from(value) << (7 - self.len % 8);
        }
        self.len += 1;
    }

    /// The lowest `count` bits of `value`, at most 32.
    pub(super) fn number(&mut self, value: u32, count: u32) {
        for place in (0..count).rev() {
            self.flag((value >> place) & 1 == 1);
        }
    }

    /// `value` in the code of Exp-Golomb.
    pub(super) fn exp_golomb(&mut self, value: u32) {
        let code = u64::from(value) + 1;
        let zeros = code.ilog2();
        self.number(0, zeros);
        for place in (0..=zeros).rev() {
            self.flag((code >> place) & 1 == 1);
        }
    }

    /// Copies the bits of `bytes` from bit `from` up to bit `to`.
    pub(super) fn copy(&mut self, bytes: &[u8], from: usize, to: usize) -> Result<(), Malformed> {
        let mut bits = BitReader { bytes, at: from };
        while bits.at < to {
            let bit = bits.flag()?;
            self.flag(bit);
        }
        Ok(())
    }

    /// Ends the unit as both do, with a one and zeros up to a whole
    /// byte, and returns its bytes.
    pub(super) fn finish(mut self) -> Vec<u8> {
        self.flag(true);
        self.bytes
    }
}

/// `unit` without the bytes that keep it from holding a start code: a
/// three after two zeros.
pub(super) fn unescaped(unit: &[u8]) -> Vec<u8> {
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
pub(super) fn escaped(payload: &[u8]) -> Vec<u8> {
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

/// A unit that ends too soon, or does not follow the syntax of its codec as
/// far as an encoder of this project uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a unit of the stream could not be read")]
pub(crate) struct Malformed;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_as_they_were_written() {
        let numbers = [0, 1, 2, 3, 4, 255, 65_535, u32::MAX - 1];
        let mut writer = BitWriter::default();
        writer.number(0x67, 8);
        for value in numbers {
            writer.exp_golomb(value);
        }
        writer.number(0b101, 3);
        let bytes = writer.finish();

        let mut reader = BitReader::after(1, &bytes);

        for value in numbers {
            assert_eq!(reader.exp_golomb(), Ok(value));
        }
        assert_eq!(reader.number(3), Ok(0b101));
        // What ends the unit.
        assert_eq!(reader.flag(), Ok(true));
    }

    #[test]
    fn exp_golomb_numbers_are_written_as_h264_writes_them() {
        let mut writer = BitWriter::default();
        // 1, 010, 011, 00100, 00101, and the one that ends the unit.
        (0..5).for_each(|value| writer.exp_golomb(value));

        assert_eq!(writer.finish(), [0b1010_0110, 0b0100_0010, 0b1100_0000]);
    }

    #[test]
    fn signed_numbers_take_turns_around_zero() {
        // The codes 1, 2, 3 and 4 after a header.
        let mut writer = BitWriter::default();
        writer.number(0, 8);
        (1..5).for_each(|value| writer.exp_golomb(value));
        let bytes = writer.finish();
        let mut reader = BitReader::after(1, &bytes);

        let read: Vec<i64> = (0..4)
            .map(|_| reader.signed_exp_golomb().unwrap())
            .collect();

        assert_eq!(read, [1, -1, 2, -2]);
    }

    #[test]
    fn a_unit_cut_short_is_an_error() {
        let mut reader = BitReader::after(1, &[0x67, 0x00]);

        assert_eq!(reader.exp_golomb(), Err(Malformed));
        assert_eq!(BitReader::after(1, &[]).flag(), Err(Malformed));
    }

    #[test]
    fn a_number_longer_than_any_is_an_error() {
        // 72 zeros and enough after them.
        let unit = [&[0x67][..], &[0; 9], &[0xFF; 12]].concat();

        assert_eq!(BitReader::after(1, &unit).exp_golomb(), Err(Malformed));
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
}
