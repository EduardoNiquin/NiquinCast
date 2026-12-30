//! Decoding: encoded frames in, pictures out.

use std::ffi::{c_int, c_void};
use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};

use cast_frame::{GpuDevice, GpuPicture};
use ffmpeg_sys_next as av;

use super::{Error, OwnedContext, OwnedFrame, OwnedPacket, check, gpu, silence};
use crate::BITSTREAM_PADDING;

/// Pictures that a decoder on the graphics card lets out at a time,
/// beyond those it keeps to decode the next ones: one on its way to the
/// renderer, one waiting for it, and one being shown. FFmpeg makes room
/// for them when it opens, and fails a frame that finds no room.
const PICTURES_LENT: c_int = 3;

/// The kind of stream a [`Decoder`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stream {
    /// H.264, also called AVC.
    H264,
    /// H.265, also called HEVC.
    Hevc,
}

impl Stream {
    const fn id(self) -> av::AVCodecID {
        match self {
            Self::H264 => av::AVCodecID::AV_CODEC_ID_H264,
            Self::Hevc => av::AVCodecID::AV_CODEC_ID_HEVC,
        }
    }
}

/// A decoder of FFmpeg's, open and ready for encoded frames.
pub(crate) struct Decoder {
    context: OwnedContext,
    /// Where each encoded frame is laid out for the decoder.
    packet: OwnedPacket,
    /// Where the decoder leaves each picture.
    frame: OwnedFrame,
}

// SAFETY: FFmpeg ties a codec context, a packet and a frame to no thread.
// It asks that they be used by one thread at a time, which `&mut self` on
// every call sees to.
unsafe impl Send for Decoder {}

impl Decoder {
    /// Opens the decoder FFmpeg has for `stream`, set up to hand out every
    /// picture as soon as its frame is in.
    ///
    /// Given a `device`, it decodes on that graphics card where the card
    /// decodes the stream, which FFmpeg finds out from the first frame,
    /// and in memory where it does not.
    ///
    /// It refuses a stream whose pictures have more than `most_pixels`,
    /// before it makes room for any.
    pub(crate) fn open(
        stream: Stream,
        device: Option<&GpuDevice>,
        most_pixels: u32,
    ) -> Result<Self, Error> {
        silence();

        // SAFETY: looks the codec up in a table, and returns null when it
        // is not there.
        let codec = unsafe { av::avcodec_find_decoder(stream.id()) };
        if codec.is_null() {
            return Err(Error {
                doing: "finding the decoder",
                code: av::AVERROR_DECODER_NOT_FOUND,
            });
        }
        let mut decoder = Self {
            context: OwnedContext::for_codec("allocating the decoder", codec)?,
            packet: OwnedPacket::new("allocating a packet")?,
            frame: OwnedFrame::new("allocating a picture")?,
        };

        // SAFETY: the context is allocated, not shared, and not open yet,
        // which is when its fields are the caller's to set.
        let context = unsafe { decoder.context.0.as_mut() };
        // No picture is held back for the sake of speed: threads that work
        // on whole frames give each one a frame late.
        context.flags |= av::AV_CODEC_FLAG_LOW_DELAY.cast_signed();
        context.thread_type = av::FF_THREAD_SLICE;
        context.max_pixels = i64::from(most_pixels);
        if let Some(device) = device {
            // The context owns the device context from here on, and frees
            // it with itself.
            context.hw_device_ctx = gpu::device_context(device)?.as_ptr();
            context.extra_hw_frames = PICTURES_LENT;
        }
        // SAFETY: the context was allocated for this codec and is not open
        // yet. No dictionary of options is passed.
        let opened =
            unsafe { av::avcodec_open2(decoder.context.0.as_ptr(), codec, ptr::null_mut()) };
        check("opening the decoder", opened)?;
        Ok(decoder)
    }

    /// Lets go of what the decoder holds of its stream: the pictures that
    /// later ones refer to, and any that it has yet to give out.
    pub(crate) fn forget_the_stream(&mut self) {
        // SAFETY: the context is open. The picture that was lent last is no
        // longer borrowed.
        unsafe { av::avcodec_flush_buffers(self.context.0.as_ptr()) };
    }

    /// Gives the decoder the encoded frame that `memory` holds from `start`
    /// to its end, shown `pts_micros` into the stream, and lends the
    /// picture that is ready. A decoder may be a frame late: then there is
    /// none at first, and later the picture of an earlier frame.
    ///
    /// FFmpeg takes the memory, and frees it when it is done with the
    /// frame. Memory that has room for [`BITSTREAM_PADDING`] bytes after
    /// the frame is not copied.
    pub(crate) fn decode(
        &mut self,
        memory: Vec<u8>,
        start: usize,
        pts_micros: i64,
    ) -> Result<Option<Decoded<'_>>, Error> {
        let doing = "giving a frame to the decoder";
        let len = memory
            .len()
            .checked_sub(start)
            .and_then(|len| c_int::try_from(len).ok())
            .ok_or(Error {
                doing,
                code: av::AVERROR(av::EINVAL),
            })?;
        let buffer = shared(memory)?;
        // SAFETY: the packet is allocated and holds nothing, as it is left
        // after every frame. It takes over the reference to the buffer, in
        // which the frame lies from `start` on, `len` bytes and the padding
        // after them.
        unsafe {
            let packet = self.packet.0.as_mut();
            packet.buf = buffer.as_ptr();
            packet.data = buffer.as_ref().data.add(start);
            packet.size = len;
            // The decoder gives the time back with the picture of this
            // frame, whenever that comes.
            packet.pts = pts_micros;
        }
        // SAFETY: the context is open and the packet is filled. FFmpeg
        // takes its own reference to the buffer, and does not copy it.
        let sent =
            unsafe { av::avcodec_send_packet(self.context.0.as_ptr(), self.packet.0.as_ptr()) };
        // SAFETY: the packet is allocated. Whether or not it was taken,
        // this side is done with it: its reference to the buffer goes.
        unsafe { av::av_packet_unref(self.packet.0.as_ptr()) };
        check(doing, sent)?;

        // SAFETY: the context is open and the frame is allocated. FFmpeg
        // gives up whatever the frame held before.
        let received =
            unsafe { av::avcodec_receive_frame(self.context.0.as_ptr(), self.frame.0.as_ptr()) };
        if received == av::AVERROR(av::EAGAIN) {
            return Ok(None);
        }
        check("taking a picture from the decoder", received)?;
        // SAFETY: the frame was just filled, and is not shared.
        let frame = unsafe { self.frame.0.as_ref() };
        Ok(Some(Decoded { frame }))
    }
}

/// `memory` as a buffer of FFmpeg's, which frees it when FFmpeg lets the
/// last reference to it go.
///
/// FFmpeg's readers read a little past the end of what they are given, and
/// need zeros there: the buffer holds [`BITSTREAM_PADDING`] of them after
/// the bytes of `memory`, in the room the memory has, or in memory with
/// room that the bytes are moved to.
fn shared(mut memory: Vec<u8>) -> Result<NonNull<av::AVBufferRef>, Error> {
    // Nothing is moved when the room is there.
    memory.reserve_exact(BITSTREAM_PADDING);
    let room = memory.spare_capacity_mut().iter_mut();
    room.take(BITSTREAM_PADDING)
        .for_each(|byte| *byte = MaybeUninit::new(0));
    let size = memory.len() + BITSTREAM_PADDING;
    let data = memory.as_mut_ptr();
    let owner = Box::into_raw(Box::new(memory));

    // SAFETY: `data` is the start of `size` bytes that the vector in
    // `owner` holds and that are written: its own, and the zeros after
    // them. Nothing else uses them, and the vector is not touched, so they
    // stay where they are, until `free_memory` drops it.
    let buffer = unsafe { av::av_buffer_create(data, size, Some(free_memory), owner.cast(), 0) };
    NonNull::new(buffer).ok_or_else(|| {
        // SAFETY: FFmpeg did not take the vector, which is still this
        // side's alone.
        drop(unsafe { Box::from_raw(owner) });
        Error {
            doing: "lending a frame to the decoder",
            code: av::AVERROR(av::ENOMEM),
        }
    })
}

/// Frees the memory of a buffer made by [`shared`], when FFmpeg is done
/// with it.
///
/// # Safety
///
/// `opaque` is the vector that `shared` gave the buffer, which FFmpeg hands
/// back once: when the last reference to the buffer goes.
unsafe extern "C" fn free_memory(opaque: *mut c_void, _data: *mut u8) {
    // SAFETY: as the caller promises, the box is given back once, and
    // nothing has used it since it was made.
    drop(unsafe { Box::from_raw(opaque.cast::<Vec<u8>>()) });
}

/// A picture a [`Decoder`] made, lent until the decoder is used again.
pub(crate) struct Decoded<'a> {
    frame: &'a av::AVFrame,
}

impl Decoded<'_> {
    /// Columns of the picture. None for a number no picture has.
    pub(crate) fn width(&self) -> u32 {
        u32::try_from(self.frame.width).unwrap_or(0)
    }

    /// Rows of the picture. None for a number no picture has.
    pub(crate) fn height(&self) -> u32 {
        u32::try_from(self.frame.height).unwrap_or(0)
    }

    /// Microseconds into the stream at which the picture is shown: the
    /// time its frame was given to the decoder with. None when the decoder
    /// did not keep it.
    pub(crate) fn pts_micros(&self) -> Option<u64> {
        // What FFmpeg has for "no time" is below zero.
        u64::try_from(self.frame.pts).ok()
    }

    /// The three planes of the picture: brightness, then the blue and the
    /// red difference of chroma, each at half the size of the picture,
    /// rounded up. None unless that is how the picture is laid out, with 8
    /// bits a sample.
    pub(crate) fn yuv420(&self) -> Option<[Plane<'_>; 3]> {
        if self.frame.format != av::AVPixelFormat::AV_PIX_FMT_YUV420P as c_int {
            return None;
        }
        let columns = usize::try_from(self.frame.width).ok()?;
        let rows = usize::try_from(self.frame.height).ok()?;
        let (chroma_columns, chroma_rows) = (columns.div_ceil(2), rows.div_ceil(2));
        Some([
            self.plane(0, columns, rows)?,
            self.plane(1, chroma_columns, chroma_rows)?,
            self.plane(2, chroma_columns, chroma_rows)?,
        ])
    }

    /// The picture, if the decoder left it on the graphics card. It is held
    /// there until the picture that is returned is dropped.
    pub(crate) fn on_card(&self) -> Result<Option<GpuPicture>, Error> {
        gpu::picture(self.frame)
    }

    /// Plane `index` of the picture, of `rows` rows that each hold
    /// `row_len` samples, which has to be what the layout of the picture
    /// gives that plane. None when the plane is not there, or not laid out
    /// row after row from the top.
    fn plane(&self, index: usize, row_len: usize, rows: usize) -> Option<Plane<'_>> {
        let top: *const u8 = *self.frame.data.get(index)?;
        // A stride below zero is a picture held upside down, which no
        // decoder here makes.
        let stride = usize::try_from(*self.frame.linesize.get(index)?).ok()?;
        if top.is_null() || row_len == 0 || rows == 0 || stride < row_len {
            return None;
        }
        // Every row but the last is followed by the next one, `stride`
        // bytes on. The last is followed by nothing this side may read.
        let len = stride.checked_mul(rows - 1)?.checked_add(row_len)?;
        // SAFETY: FFmpeg holds the plane as rows `stride` bytes apart, and
        // `yuv420` asks for as many rows and samples as that layout gives
        // this plane of a picture of this size. The memory stays as it is
        // while the decoder is borrowed.
        let memory = unsafe { std::slice::from_raw_parts(top, len) };
        Some(Plane {
            memory,
            stride,
            row_len,
        })
    }
}

/// One plane of a [`Decoded`] picture.
pub(crate) struct Plane<'a> {
    memory: &'a [u8],
    stride: usize,
    row_len: usize,
}

impl<'a> Plane<'a> {
    /// The samples of each row, top to bottom, without what lies between
    /// rows.
    pub(crate) fn rows(&self) -> impl Iterator<Item = &'a [u8]> {
        let row_len = self.row_len;
        self.memory
            .chunks(self.stride)
            .map(move |row| &row[..row_len])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the buffer that `shared` makes of `memory` lies, and its
    /// bytes. The buffer is then given up.
    fn shared_as_it_lies(memory: Vec<u8>) -> (*const u8, Vec<u8>) {
        let buffer = shared(memory).unwrap();
        // SAFETY: the buffer was just made, and holds `size` written bytes
        // at `data` until its reference is given up, after the copy.
        let seen = unsafe {
            let whole = buffer.as_ref();
            let bytes = std::slice::from_raw_parts(whole.data, whole.size).to_vec();
            (whole.data.cast_const(), bytes)
        };
        let mut reference = buffer.as_ptr();
        // SAFETY: the reference is this test's, and nothing else holds it.
        unsafe { av::av_buffer_unref(&raw mut reference) };
        seen
    }

    /// `bytes` as FFmpeg is to read them: followed by zeros.
    fn padded(bytes: &[u8]) -> Vec<u8> {
        [bytes, &[0; BITSTREAM_PADDING]].concat()
    }

    #[test]
    fn the_padding_is_at_least_what_ffmpeg_reads_past_a_bitstream() {
        let ffmpeg = usize::try_from(av::AV_INPUT_BUFFER_PADDING_SIZE).unwrap();

        assert!(BITSTREAM_PADDING >= ffmpeg);
    }

    #[test]
    fn memory_with_room_for_the_padding_is_handed_over_where_it_lies() {
        // Room after the bitstream that holds something else than zeros,
        // as memory that was used before does.
        let mut memory = vec![0xFF; 3 + BITSTREAM_PADDING];
        memory.truncate(3);
        let lies_at = memory.as_ptr();

        let (data, bytes) = shared_as_it_lies(memory);

        assert_eq!(data, lies_at, "the bitstream was moved");
        assert_eq!(bytes, padded(&[0xFF; 3]));
    }

    #[test]
    fn memory_without_room_for_the_padding_is_given_it() {
        let (_, bytes) = shared_as_it_lies(vec![0xFF; 3]);

        assert_eq!(bytes, padded(&[0xFF; 3]));
    }
}
