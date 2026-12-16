//! The calls into FFmpeg, behind types that keep its rules.
//!
//! Everything FFmpeg hands out is owned by one of the types here and freed
//! when it is dropped. Nothing outside this file is unsafe.

#![allow(
    unsafe_code,
    reason = "every function in this file is a call into FFmpeg's C interface"
)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::fmt;
use std::ptr::{self, NonNull};

use ffmpeg_sys_next as av;

/// Bytes of a pixel in every [`Layout`].
const PIXEL_LEN: usize = 4;

/// Microseconds: the unit in which pictures are timed.
const TIME_BASE: av::AVRational = av::AVRational {
    num: 1,
    den: 1_000_000,
};

/// How the pixels of a [`Picture`] lie in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    /// Blue, green, red and a byte that means nothing.
    Bgrx,
    /// Blue, green, red and alpha.
    Bgra,
}

impl Layout {
    const fn format(self) -> av::AVPixelFormat {
        match self {
            Self::Bgrx => av::AVPixelFormat::AV_PIX_FMT_BGR0,
            Self::Bgra => av::AVPixelFormat::AV_PIX_FMT_BGRA,
        }
    }
}

/// What an [`Encoder`] is opened for.
#[derive(Debug, Clone, Copy)]
pub(super) struct Config<'a> {
    /// FFmpeg's name for the encoder.
    pub(super) name: &'a CStr,
    /// Width of the pictures, in pixels.
    pub(super) width: u32,
    /// Height of the pictures, in pixels.
    pub(super) height: u32,
    /// How their pixels lie in memory.
    pub(super) layout: Layout,
    /// Pictures per second the encoder should count on.
    pub(super) frame_rate: u32,
    /// Bits per second its output may take.
    pub(super) bitrate: u32,
    /// Bits it may spend ahead of that rate: the size of the buffer a
    /// decoder is assumed to have.
    pub(super) buffer: u32,
    /// The encoder's own options, by name.
    pub(super) options: &'a [(&'a CStr, &'a CStr)],
}

/// A call into FFmpeg that failed.
#[derive(Debug)]
pub(super) struct Error {
    /// What was being done.
    doing: &'static str,
    /// FFmpeg's code for what went wrong.
    code: c_int,
}

impl Error {
    /// What FFmpeg has to say about the code.
    fn reason(&self) -> String {
        let mut text: [c_char; av::AV_ERROR_MAX_STRING_SIZE] = [0; av::AV_ERROR_MAX_STRING_SIZE];
        // SAFETY: the buffer is writable for the length given with it, and
        // FFmpeg ends what it writes there with a zero.
        let described = unsafe { av::av_strerror(self.code, text.as_mut_ptr(), text.len()) };
        if described < 0 {
            return format!("error {}", self.code);
        }
        // SAFETY: `av_strerror` succeeded, so the buffer holds a string that
        // ends within it.
        let text = unsafe { CStr::from_ptr(text.as_ptr()) };
        text.to_string_lossy().into_owned()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed: {}", self.doing, self.reason())
    }
}

impl std::error::Error for Error {}

/// Turns a return value of FFmpeg's into a result.
fn check(doing: &'static str, code: c_int) -> Result<c_int, Error> {
    if code < 0 {
        Err(Error { doing, code })
    } else {
        Ok(code)
    }
}

/// What FFmpeg returns when it has no memory left for what it was asked.
fn out_of_memory<T>(doing: &'static str, made: *mut T) -> Result<NonNull<T>, Error> {
    NonNull::new(made).ok_or(Error {
        doing,
        code: av::AVERROR(av::ENOMEM),
    })
}

/// Converts a number to the type FFmpeg wants it in. One that does not fit
/// is one FFmpeg could not work with either.
fn fitting<T: TryFrom<u32>>(doing: &'static str, value: u32) -> Result<T, Error> {
    T::try_from(value).map_err(|_| Error {
        doing,
        code: av::AVERROR(av::EINVAL),
    })
}

/// An encoder of FFmpeg's, open and ready for pictures.
pub(super) struct Encoder {
    context: NonNull<av::AVCodecContext>,
}

// SAFETY: FFmpeg ties a codec context to no thread. It asks that one be
// used by one thread at a time, which `&mut self` on every call sees to.
unsafe impl Send for Encoder {}

impl Encoder {
    /// Opens the encoder that `config` names, for pictures as it describes.
    pub(super) fn open(config: &Config<'_>) -> Result<Self, Error> {
        // FFmpeg writes what it has to say on the terminal of the process,
        // past its log. What matters of it comes back as an error.
        // SAFETY: sets a number that FFmpeg reads, and nothing else.
        unsafe { av::av_log_set_level(av::AV_LOG_QUIET) };

        // SAFETY: the name is a string that ends with a zero.
        let codec = unsafe { av::avcodec_find_encoder_by_name(config.name.as_ptr()) };
        if codec.is_null() {
            return Err(Error {
                doing: "finding the encoder",
                code: av::AVERROR_ENCODER_NOT_FOUND,
            });
        }
        // SAFETY: `codec` is an encoder FFmpeg knows, checked above.
        let context = unsafe { av::avcodec_alloc_context3(codec) };
        // Owned from here on: whatever fails below, the context is freed.
        let mut encoder = Self {
            context: out_of_memory("allocating the encoder", context)?,
        };
        encoder.describe(config)?;
        for (name, value) in config.options {
            encoder.set(name, value)?;
        }
        // SAFETY: the context was allocated for this codec and is not open
        // yet. No dictionary of options is passed.
        let opened = unsafe { av::avcodec_open2(encoder.context.as_ptr(), codec, ptr::null_mut()) };
        check("opening the encoder", opened)?;
        Ok(encoder)
    }

    /// Tells the context what `config` says of the pictures and the rate.
    fn describe(&mut self, config: &Config<'_>) -> Result<(), Error> {
        let doing = "describing the stream";
        let frame_rate = av::AVRational {
            num: fitting(doing, config.frame_rate)?,
            den: 1,
        };
        // SAFETY: the context is allocated, not shared, and not open yet,
        // which is when its fields are the caller's to set.
        let context = unsafe { self.context.as_mut() };
        context.width = fitting(doing, config.width)?;
        context.height = fitting(doing, config.height)?;
        context.pix_fmt = config.layout.format();
        context.time_base = TIME_BASE;
        context.framerate = frame_rate;
        context.bit_rate = i64::from(config.bitrate);
        context.rc_max_rate = i64::from(config.bitrate);
        context.rc_buffer_size = fitting(doing, config.buffer)?;
        // No keyframe unless one is asked for, and no picture that needs a
        // later one to be decoded.
        context.gop_size = c_int::MAX;
        context.max_b_frames = 0;
        // What the pixels of a screen are. The stream says so, for whoever
        // turns it back into colours.
        context.color_primaries = av::AVColorPrimaries::AVCOL_PRI_BT709;
        context.color_trc = av::AVColorTransferCharacteristic::AVCOL_TRC_IEC61966_2_1;
        Ok(())
    }

    /// Sets the option `name` of the encoder to `value`.
    fn set(&mut self, name: &CStr, value: &CStr) -> Result<(), Error> {
        let context: *mut c_void = self.context.as_ptr().cast();
        // SAFETY: the context is allocated and both strings end with a
        // zero. The search goes on into the encoder's own options.
        let set = unsafe {
            av::av_opt_set(
                context,
                name.as_ptr(),
                value.as_ptr(),
                av::AV_OPT_SEARCH_CHILDREN,
            )
        };
        check("setting an option of the encoder", set).map(drop)
    }

    /// Gives `picture` to the encoder and takes what it makes of it into
    /// `packet`. Returns whether it made anything: an encoder may keep a
    /// picture back.
    pub(super) fn encode(&mut self, picture: &Picture, packet: &mut Packet) -> Result<bool, Error> {
        packet.clear();
        // SAFETY: the context is open and the frame is allocated with its
        // buffer. FFmpeg takes its own reference to the pixels.
        let sent = unsafe { av::avcodec_send_frame(self.context.as_ptr(), picture.frame.as_ptr()) };
        check("giving a picture to the encoder", sent)?;
        // SAFETY: the context is open and the packet is allocated and
        // empty, as it was just cleared.
        let received =
            unsafe { av::avcodec_receive_packet(self.context.as_ptr(), packet.packet.as_ptr()) };
        if received == av::AVERROR(av::EAGAIN) {
            return Ok(false);
        }
        check("taking a frame from the encoder", received)?;
        Ok(true)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let mut context = self.context.as_ptr();
        // SAFETY: the context was allocated by FFmpeg and nothing else
        // holds it. Freeing it closes the encoder.
        unsafe { av::avcodec_free_context(&raw mut context) };
    }
}

/// A picture for an [`Encoder`], with memory of its own for the pixels.
pub(super) struct Picture {
    frame: NonNull<av::AVFrame>,
    /// Bytes of a row that are pixels.
    row_len: usize,
    /// Number of rows.
    rows: usize,
}

// SAFETY: FFmpeg ties a frame to no thread, and this one is reached only
// through `&self` and `&mut self`.
unsafe impl Send for Picture {}

impl Picture {
    /// Makes a picture of `width` by `height` pixels.
    pub(super) fn new(layout: Layout, width: u32, height: u32) -> Result<Self, Error> {
        let doing = "allocating a picture";
        // SAFETY: allocates, and returns null when it cannot.
        let frame = unsafe { av::av_frame_alloc() };
        // Owned from here on: whatever fails below, the frame is freed.
        let mut picture = Self {
            frame: out_of_memory(doing, frame)?,
            row_len: fitting::<usize>(doing, width)?.saturating_mul(PIXEL_LEN),
            rows: fitting(doing, height)?,
        };
        // SAFETY: the frame is allocated and not shared.
        let raw = unsafe { picture.frame.as_mut() };
        raw.width = fitting(doing, width)?;
        raw.height = fitting(doing, height)?;
        raw.format = layout.format() as c_int;
        // SAFETY: the frame says what it is to hold and has no buffer yet.
        // Zero lets FFmpeg choose the alignment.
        let allocated = unsafe { av::av_frame_get_buffer(picture.frame.as_ptr(), 0) };
        check(doing, allocated)?;
        Ok(picture)
    }

    /// Copies `rows` into the picture, the top one first, and marks it as
    /// shown `pts_micros` into the stream and as a keyframe or not.
    ///
    /// Rows beyond the picture's, and bytes beyond a row's, are left out.
    pub(super) fn fill<'a>(
        &mut self,
        rows: impl Iterator<Item = &'a [u8]>,
        pts_micros: i64,
        keyframe: bool,
    ) -> Result<(), Error> {
        // An encoder may still hold the pixels of the last picture. Then
        // this gives the frame memory of its own again.
        // SAFETY: the frame is allocated and has a buffer.
        let writable = unsafe { av::av_frame_make_writable(self.frame.as_ptr()) };
        check("preparing a picture", writable)?;

        // SAFETY: the frame is allocated and not shared.
        let raw = unsafe { self.frame.as_mut() };
        raw.pts = pts_micros;
        raw.pict_type = if keyframe {
            av::AVPictureType::AV_PICTURE_TYPE_I
        } else {
            av::AVPictureType::AV_PICTURE_TYPE_NONE
        };
        let top = raw.data[0];
        // What FFmpeg allocates has rows at least as long as their pixels,
        // one after the other. Anything else is not written to.
        let stride = usize::try_from(raw.linesize[0]).unwrap_or(0);
        if top.is_null() || stride < self.row_len {
            return Err(Error {
                doing: "preparing a picture",
                code: av::AVERROR(av::EINVAL),
            });
        }
        // SAFETY: FFmpeg allocated the plane for `self.rows` rows that are
        // `stride` bytes apart, so it holds that many bytes. The frame was
        // just made writable, and `&mut self` keeps it to this call.
        let plane = unsafe { std::slice::from_raw_parts_mut(top, stride * self.rows) };

        // From here on the bounds are checked: a row too many has no place
        // to go, and a byte too many none either.
        for (place, row) in plane.chunks_exact_mut(stride).zip(rows) {
            let len = row.len().min(self.row_len);
            place[..len].copy_from_slice(&row[..len]);
        }
        Ok(())
    }

    /// The memory of row `index`: its pixels, and what lies between them
    /// and the next row.
    #[cfg(test)]
    fn row(&self, index: usize) -> (&[u8], &[u8]) {
        // SAFETY: the frame is allocated and not shared.
        let raw = unsafe { self.frame.as_ref() };
        let stride = usize::try_from(raw.linesize[0]).unwrap();
        // SAFETY: as in `fill`, read instead of written.
        let plane = unsafe { std::slice::from_raw_parts(raw.data[0], stride * self.rows) };
        let row = plane.chunks_exact(stride).nth(index).unwrap();
        row.split_at(self.row_len)
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        let mut frame = self.frame.as_ptr();
        // SAFETY: the frame was allocated by FFmpeg. Freeing it gives up
        // this reference to its pixels, and the pixels with the last one.
        unsafe { av::av_frame_free(&raw mut frame) };
    }
}

/// What an [`Encoder`] made of one picture.
pub(super) struct Packet {
    packet: NonNull<av::AVPacket>,
}

// SAFETY: FFmpeg ties a packet to no thread, and this one is reached only
// through `&self` and `&mut self`.
unsafe impl Send for Packet {}

impl Packet {
    /// Makes a packet that holds nothing yet.
    pub(super) fn new() -> Result<Self, Error> {
        // SAFETY: allocates, and returns null when it cannot.
        let packet = unsafe { av::av_packet_alloc() };
        Ok(Self {
            packet: out_of_memory("allocating a packet", packet)?,
        })
    }

    /// The bytes of the encoded frame. None before an encoder has filled
    /// the packet.
    pub(super) fn data(&self) -> &[u8] {
        // SAFETY: the packet is allocated and not shared.
        let raw = unsafe { self.packet.as_ref() };
        let data: *const u8 = raw.data;
        let Ok(len) = usize::try_from(raw.size) else {
            return &[];
        };
        if data.is_null() || len == 0 {
            return &[];
        }
        // SAFETY: FFmpeg says the packet holds `len` bytes at `data`. They
        // stay until the packet is cleared, which takes `&mut self`.
        unsafe { std::slice::from_raw_parts(data, len) }
    }

    /// Whether the frame can be decoded without any frame before it.
    pub(super) fn is_keyframe(&self) -> bool {
        // SAFETY: the packet is allocated and not shared.
        let raw = unsafe { self.packet.as_ref() };
        raw.flags & av::AV_PKT_FLAG_KEY != 0
    }

    /// Gives up what the packet holds.
    fn clear(&mut self) {
        // SAFETY: the packet is allocated, and `&mut self` shows that
        // nobody is reading its bytes.
        unsafe { av::av_packet_unref(self.packet.as_ptr()) };
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        let mut packet = self.packet.as_ptr();
        // SAFETY: the packet was allocated by FFmpeg and nothing else
        // holds it.
        unsafe { av::av_packet_free(&raw mut packet) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_encoder_that_ffmpeg_does_not_have_is_an_error_that_says_so() {
        let config = Config {
            name: c"no-such-encoder",
            width: 64,
            height: 64,
            layout: Layout::Bgrx,
            frame_rate: 60,
            bitrate: 1_000_000,
            buffer: 100_000,
            options: &[],
        };

        let Err(error) = Encoder::open(&config) else {
            panic!("an encoder that does not exist was opened");
        };

        assert_eq!(
            error.to_string(),
            "finding the encoder failed: Encoder not found"
        );
    }

    /// What a row is padded with in these tests, and no pixel is.
    const PADDING: u8 = 0xEE;

    #[test]
    fn a_picture_takes_the_pixels_of_its_rows_and_leaves_their_padding_out() {
        let mut picture = Picture::new(Layout::Bgrx, 2, 2).unwrap();
        let padded = [
            [1, 2, 3, 4, 5, 6, 7, 8, PADDING, PADDING],
            [9, 10, 11, 12, 13, 14, 15, 16, PADDING, PADDING],
        ];

        picture
            .fill(padded.iter().map(|row| &row[..]), 0, false)
            .unwrap();

        let (first, after_first) = picture.row(0);
        let (second, after_second) = picture.row(1);
        assert_eq!(first, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(second, [9, 10, 11, 12, 13, 14, 15, 16]);
        // The check means something only where FFmpeg leaves room between
        // rows, which it does for a picture this narrow.
        assert!(
            !after_first.is_empty(),
            "the rows have nothing between them"
        );
        assert!(!after_first.contains(&PADDING) && !after_second.contains(&PADDING));
    }

    #[test]
    fn rows_that_a_picture_has_no_place_for_are_left_out() {
        let mut picture = Picture::new(Layout::Bgra, 1, 2).unwrap();
        let rows = [[1, 2, 3, 4], [5, 6, 7, 8], [PADDING; 4], [PADDING; 4]];

        picture
            .fill(rows.iter().map(|row| &row[..]), 0, true)
            .unwrap();

        assert_eq!(picture.row(0).0, [1, 2, 3, 4]);
        assert_eq!(picture.row(1).0, [5, 6, 7, 8]);
    }

    #[test]
    fn a_picture_is_filled_again_and_again() {
        let mut picture = Picture::new(Layout::Bgrx, 1, 1).unwrap();
        for value in [7, 9] {
            let row = [value; 4];

            picture.fill([&row[..]].into_iter(), 0, false).unwrap();

            assert_eq!(picture.row(0).0, row);
        }
    }

    #[test]
    fn a_packet_holds_nothing_until_an_encoder_fills_it() {
        let packet = Packet::new().unwrap();

        assert_eq!(packet.data(), [0_u8; 0]);
        assert!(!packet.is_keyframe());
    }
}
