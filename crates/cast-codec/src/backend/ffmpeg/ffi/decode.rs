//! Decoding: encoded frames in, pictures out.

use std::ffi::c_int;
use std::ptr;

use cast_frame::{GpuDevice, GpuPicture};
use ffmpeg_sys_next as av;

use super::{Error, OwnedContext, OwnedFrame, OwnedPacket, check, gpu, silence};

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
    pub(crate) fn open(stream: Stream, device: Option<&GpuDevice>) -> Result<Self, Error> {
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

    /// Gives the decoder one encoded frame, shown `pts_micros` into the
    /// stream, and lends the picture that is ready. A decoder may be a
    /// frame late: then there is none at first, and later the picture of
    /// an earlier frame.
    pub(crate) fn decode(
        &mut self,
        encoded: &[u8],
        pts_micros: i64,
    ) -> Result<Option<Decoded<'_>>, Error> {
        let doing = "giving a frame to the decoder";
        let len = c_int::try_from(encoded.len()).map_err(|_| Error {
            doing,
            code: av::AVERROR(av::EINVAL),
        })?;
        // SAFETY: the packet is allocated and holds nothing. FFmpeg gives
        // it memory for `len` bytes, and for the padding its readers need
        // after them.
        check(doing, unsafe {
            av::av_new_packet(self.packet.0.as_ptr(), len)
        })?;
        // SAFETY: the packet now owns `len` writable bytes at `data`, and
        // `encoded` is a slice of that length which FFmpeg's memory cannot
        // overlap. The packet is not shared.
        unsafe {
            let packet = self.packet.0.as_mut();
            ptr::copy_nonoverlapping(encoded.as_ptr(), packet.data, encoded.len());
            // The decoder gives the time back with the picture of this
            // frame, whenever that comes.
            packet.pts = pts_micros;
        }
        // SAFETY: the context is open and the packet is filled. FFmpeg
        // takes its own reference to the bytes.
        let sent =
            unsafe { av::avcodec_send_packet(self.context.0.as_ptr(), self.packet.0.as_ptr()) };
        // SAFETY: the packet is allocated. Whether or not it was taken,
        // this side is done with it.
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
