//! How close pictures in heavy motion come back from an encoder, for the tests
//! of those of a card (ADR 0078).

mod clip;

use std::thread;
use std::time::{Duration, Instant};

use cast_frame::{Frame, FrameBuffer, PixelFormat, Size};

pub(super) use self::clip::Clip;
use super::testdata::luma_of;
use crate::{Decoder, Encoder};

/// How many frames of a clip are shown: two scenes of it.
const FRAMES: u32 = 120;

/// How many of them there are in a second.
const FRAME_RATE: u32 = 60;

/// The side of the blocks that likeness is measured over.
const BLOCK: usize = 8;

/// What became of the frames of a clip.
#[derive(Debug, Default)]
pub(super) struct Seen {
    /// How close the brightness of each came back, in decibels.
    closeness: Vec<f64>,
    /// How alike the shapes in it are, by SSIM: 1 where nothing is lost.
    likeness: Vec<f64>,
    /// How many thousands of bytes each took, but for the first.
    kilobytes: Vec<f64>,
    /// How many milliseconds each took to encode, but for the first.
    encoding: Vec<f64>,
}

impl Seen {
    /// The names of what [`row`](Self::row) says, between tabs.
    pub(super) const COLUMNS: &str = "Mbit/s\tdB\tdB of the worst\tSSIM\t\
         SSIM of the worst\tlargest kB\tms\tms of the slowest";

    /// All of it in a line, between tabs.
    pub(super) fn row(&self) -> String {
        format!(
            "{:.1}\t{:.2}\t{:.2}\t{:.4}\t{:.4}\t{:.0}\t{:.2}\t{:.2}",
            self.megabits(),
            self.closeness(),
            below(&self.closeness, 5),
            self.likeness(),
            below(&self.likeness, 5),
            below(&self.kilobytes, 100),
            below(&self.encoding, 50),
            below(&self.encoding, 95),
        )
    }

    pub(super) fn megabits(&self) -> f64 {
        mean(&self.kilobytes) * 8.0 * f64::from(FRAME_RATE) / 1e3
    }

    /// How close they came back on average.
    pub(super) fn closeness(&self) -> f64 {
        mean(&self.closeness)
    }

    /// How alike they are on average.
    pub(super) fn likeness(&self) -> f64 {
        mean(&self.likeness)
    }
}

/// The frames of `clip`, of `size`.
pub(super) fn frames_of(clip: Clip, size: Size) -> Vec<Frame> {
    (0..FRAMES)
        .map(|index| {
            let pixels = clip.pixels(size, index);
            let pts = Duration::from_secs(1) * index / FRAME_RATE;
            Frame::from_packed(size, PixelFormat::Bgrx8, pixels, pts).unwrap()
        })
        .collect()
}

/// Has `encoder` encode `frames`, each where `put` puts it if that is not in
/// memory, has `decoder` decode them, and compares.
pub(super) fn show(
    encoder: &mut dyn Encoder,
    decoder: &mut dyn Decoder,
    frames: &[Frame],
    put: impl Fn(&Frame) -> Option<Frame>,
) -> Seen {
    let mut seen = Seen::default();
    for (index, frame) in frames.iter().enumerate() {
        let elsewhere = put(frame);
        let began = Instant::now();
        let packet = encoder.encode(elsewhere.as_ref().unwrap_or(frame)).unwrap();
        if index > 0 {
            seen.encoding.push(began.elapsed().as_secs_f64() * 1e3);
            let bytes = u32::try_from(packet.data.len()).unwrap();
            seen.kilobytes.push(f64::from(bytes) / 1e3);
        }
        // A decoder gives a picture as soon as it has it.
        let picture = decoder.decode(packet).unwrap().unwrap();
        let (closeness, likeness) = compared(frame, &picture);
        seen.closeness.push(closeness);
        seen.likeness.push(likeness);
    }
    seen
}

/// How close the brightness of `decoded` is to that of `source`, in decibels,
/// and how alike the shapes in the two are.
fn compared(source: &Frame, decoded: &Frame) -> (f64, f64) {
    let (FrameBuffer::Cpu(pixels), FrameBuffer::Yuv420(planes)) =
        (source.buffer(), decoded.buffer())
    else {
        panic!("a picture is somewhere else than in memory");
    };
    let width = columns(source.size().width);
    let rows = 32 * BLOCK;
    let parts: Vec<(u64, f64)> = thread::scope(|threads| {
        let parts: Vec<_> = pixels
            .data()
            .chunks(pixels.stride() * rows)
            .zip(planes.luma().chunks(width * rows))
            .map(|(pixels, luma)| threads.spawn(move || compared_part(pixels, luma, width)))
            .collect();
        parts.into_iter().map(|part| part.join().unwrap()).collect()
    });

    let squared: u64 = parts.iter().map(|(squared, _)| squared).sum();
    let samples = u64::try_from(planes.luma().len()).unwrap();
    // Counted in hundredths, which is as fine as this needs to tell.
    let hundredths = u32::try_from(squared * 100 / samples).unwrap();
    let noise = f64::from(hundredths.max(1)) / 100.0;
    let blocks = (width / BLOCK) * (columns(source.size().height) / BLOCK);
    let alike: f64 = parts.iter().map(|(_, alike)| alike).sum();
    (
        10.0 * (255.0_f64.powi(2) / noise).log10(),
        alike / f64::from(u32::try_from(blocks).unwrap()),
    )
}

/// The squares of what the brightness of some rows of `pixels` is off by in
/// `luma`, and the sum of how alike their blocks are.
fn compared_part(pixels: &[u8], luma: &[u8], width: usize) -> (u64, f64) {
    let source: Vec<u8> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&pixel| luma_of(pixel))
        .collect();
    let squared = source
        .iter()
        .zip(luma)
        .map(|(source, luma)| u64::from(source.abs_diff(*luma)).pow(2))
        .sum();
    let mut alike = 0.0;
    for (source, luma) in source
        .chunks_exact(width * BLOCK)
        .zip(luma.chunks_exact(width * BLOCK))
    {
        for column in 0..width / BLOCK {
            let block = |plane| rows_of(plane, width, column * BLOCK);
            alike += likeness(block(source), block(luma));
        }
    }
    (squared, alike)
}

/// The samples of the block of `rows` that begins at `column`.
fn rows_of(rows: &[u8], width: usize, column: usize) -> impl Iterator<Item = u32> {
    rows.chunks_exact(width)
        .flat_map(move |row| &row[column..column + BLOCK])
        .map(|&sample| u32::from(sample))
}

/// SSIM of two blocks, with its usual constants for 8 bits.
fn likeness(ours: impl Iterator<Item = u32>, theirs: impl Iterator<Item = u32>) -> f64 {
    const OF_MEANS: f64 = (0.01 * 255.0) * (0.01 * 255.0);
    const OF_VARIANCES: f64 = (0.03 * 255.0) * (0.03 * 255.0);
    let mut sums = [0_u32; 5];
    let mut samples = 0;
    for (our, their) in ours.zip(theirs) {
        let terms = [our, their, our * our, their * their, our * their];
        for (sum, term) in sums.iter_mut().zip(terms) {
            *sum += term;
        }
        samples += 1;
    }
    let [our, their, our_square, their_square, product] =
        sums.map(|sum| f64::from(sum) / f64::from(samples));
    let variances = our_square - our * our + their_square - their * their;
    let together = product - our * their;
    (2.0 * our * their + OF_MEANS) * (2.0 * together + OF_VARIANCES)
        / ((our * our + their * their + OF_MEANS) * (variances + OF_VARIANCES))
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / f64::from(u32::try_from(values.len()).unwrap())
}

/// What `share` of every hundred of `values` are below.
fn below(values: &[f64], share: usize) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[(sorted.len() - 1) * share / 100]
}

fn columns(side: u32) -> usize {
    usize::try_from(side).unwrap()
}

#[test]
fn what_is_compared_with_itself_is_alike_and_what_is_blurred_is_less() {
    let fine: Vec<u8> = (0..64)
        .map(|place| if place % 2 == 0 { 40 } else { 200 })
        .collect();
    let flat = vec![120; 64];
    let block = |plane| rows_of(plane, BLOCK, 0);

    assert!((likeness(block(&fine), block(&fine)) - 1.0).abs() < 1e-9);
    assert!(likeness(block(&fine), block(&flat)) < 0.1);
}
