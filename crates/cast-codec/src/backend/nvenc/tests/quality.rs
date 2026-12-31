//! How close a picture in heavy motion comes back, at the rates a stream has
//! (ADR 0078).

use std::fmt::Write as _;
use std::fs;
use std::thread;
use std::time::Instant;

use super::motion::Clip;
use super::*;
use crate::Decoder;
use crate::backend::nvdec;

/// How many frames of a clip are shown: two scenes of it.
const FRAMES: u32 = 120;

/// The side of the blocks that likeness is measured over.
const BLOCK: usize = 8;

/// What became of the frames of a clip.
#[derive(Debug, Default)]
struct Seen {
    /// How close the brightness of each came back, in decibels.
    closeness: Vec<f64>,
    /// How alike the shapes in it are, by SSIM: 1 where nothing is lost.
    likeness: Vec<f64>,
    /// How many thousands of bytes each took, but for the first.
    kilobytes: Vec<f64>,
    /// How many milliseconds each took to encode, from memory, but for the
    /// first.
    encoding: Vec<f64>,
}

impl Seen {
    fn megabits(&self) -> f64 {
        mean(&self.kilobytes) * 8.0 * f64::from(FRAME_RATE) / 1e3
    }
}

/// The frames of `clip`, of `size`.
fn frames_of(clip: Clip, size: Size) -> Vec<Frame> {
    (0..FRAMES)
        .map(|index| {
            let pixels = clip.pixels(size, index, FRAME_RATE);
            Frame::from_packed(size, cast_frame::PixelFormat::Bgrx8, pixels, pts_of(index)).unwrap()
        })
        .collect()
}

/// Encodes `frames` at `bitrate`, decodes them on the card, and compares.
fn show(card: &nvdec::Card, codec: Codec, bitrate: u32, frames: &[Frame]) -> Seen {
    let mut encoder = encoder(codec, bitrate);
    let mut decoder = card.decoder(codec).unwrap();
    let mut seen = Seen::default();
    for (index, frame) in frames.iter().enumerate() {
        let began = Instant::now();
        let packet = encoder.encode(frame).unwrap();
        if index > 0 {
            seen.encoding.push(began.elapsed().as_secs_f64() * 1e3);
            let bytes = u32::try_from(packet.data.len()).unwrap();
            seen.kilobytes.push(f64::from(bytes) / 1e3);
        }
        // The card decodes a picture as soon as it has it.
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

/// Each at least as close as halfway from what the settings before ADR 0078
/// gave to what those of now do, in the worse codec.
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_picture_in_heavy_motion_comes_back_close() {
    let _alone = alone();
    let card = nvdec::Card::open(None).expect("needs an NVIDIA card");
    for clip in Clip::ALL {
        let frames = frames_of(clip, Size::new(1920, 1080));
        for codec in CODECS {
            let seen = show(&card, codec, 40_000_000, &frames);
            let (closeness, likeness) = (mean(&seen.closeness), mean(&seen.likeness));
            let least = match clip {
                Clip::Film => (37.55, 0.916),
                Clip::Game => (36.3, 0.940),
                Clip::Text => (35.5, 0.986),
            };
            assert!(
                closeness >= least.0 && likeness >= least.1,
                "{clip:?} in {codec:?}: {closeness:.2} dB, {likeness:.4} alike"
            );
            let megabits = seen.megabits();
            assert!(
                megabits < 42.0,
                "{clip:?} in {codec:?}: {megabits:.1} Mbit/s"
            );
        }
    }
}

/// Writes the table of ADR 0078 for the settings there are now:
///
/// ```text
/// CAST_QUALITY_TABLE=/tmp/table.tsv cargo xtask hardware quality
/// ```
#[test]
#[ignore = "needs an NVIDIA card and minutes, and CAST_QUALITY_TABLE to name the file to write"]
fn the_quality_of_a_picture_in_heavy_motion_is_written_down() {
    let _alone = alone();
    let path = std::env::var_os("CAST_QUALITY_TABLE").expect("CAST_QUALITY_TABLE is not set");
    let card = nvdec::Card::open(None).expect("needs an NVIDIA card");
    let mut table = "rows\tclip\tcodec\tasked\tMbit/s\tdB\tdB of the worst\tSSIM\t\
         SSIM of the worst\tlargest kB\tms\tms of the slowest\n"
        .to_owned();
    for size in [Size::new(1920, 1080), Size::new(2560, 1440)] {
        for clip in Clip::ALL {
            let frames = frames_of(clip, size);
            for codec in CODECS {
                for asked in [5, 10, 20, 40] {
                    let seen = show(&card, codec, asked * 1_000_000, &frames);
                    writeln!(
                        table,
                        "{}\t{clip:?}\t{codec:?}\t{asked}\t{:.1}\t{:.2}\t{:.2}\t{:.4}\t{:.4}\t{:.0}\t{:.2}\t{:.2}",
                        size.height,
                        seen.megabits(),
                        mean(&seen.closeness),
                        below(&seen.closeness, 5),
                        mean(&seen.likeness),
                        below(&seen.likeness, 5),
                        below(&seen.kilobytes, 100),
                        below(&seen.encoding, 50),
                        below(&seen.encoding, 95),
                    )
                    .unwrap();
                }
            }
        }
    }
    fs::write(path, table).unwrap();
}

/// What the frames of a higher rate lose at the same bitrate, for the table of
/// ADR 0087: the same second of motion, at each rate.
///
/// ```text
/// CAST_QUALITY_TABLE=/tmp/table.tsv cargo test -p cast-codec --all-features -- \\
///     --ignored at_higher_rates
/// ```
#[test]
#[ignore = "needs an NVIDIA card and minutes, and CAST_QUALITY_TABLE to name the file to write"]
fn the_quality_at_higher_rates_is_written_down() {
    let _alone = alone();
    let path = std::env::var_os("CAST_QUALITY_TABLE").expect("CAST_QUALITY_TABLE is not set");
    let card = nvdec::Card::open(None).expect("needs an NVIDIA card");
    let mut table = "rows\tclip\tasked\trate\tbits a pixel\tMbit/s\tdB\tSSIM\n".to_owned();
    for size in [Size::new(1920, 1080), Size::new(2560, 1440)] {
        for clip in [Clip::Game, Clip::Text] {
            for asked in [2, 4, 8, 16, 32] {
                for rate in [60, 120, 165] {
                    let bitrate = asked * 1_000_000;
                    let target = Target {
                        frame_rate: NonZeroU32::new(rate).unwrap(),
                        ..target(bitrate)
                    };
                    let mut encoder = NvencEncoder::of(Codec::Hevc, target, device()).unwrap();
                    let mut decoder = card.decoder(Codec::Hevc).unwrap();
                    let (mut closeness, mut alike, mut bits) = (vec![], vec![], 0.0);
                    for index in 0..rate {
                        let pixels = clip.pixels(size, index, rate);
                        let pts = Duration::from_secs(1) * index / rate;
                        let format = cast_frame::PixelFormat::Bgrx8;
                        let frame = Frame::from_packed(size, format, pixels, pts).unwrap();
                        let packet = encoder.encode(&frame).unwrap();
                        // Once the first frame is paid for.
                        let is_counted = index >= rate / 4;
                        if is_counted {
                            bits += f64::from(u32::try_from(packet.data.len()).unwrap()) * 8.0;
                        }
                        let picture = decoder.decode(packet).unwrap().unwrap();
                        if is_counted {
                            let (close, like) = compared(&frame, &picture);
                            closeness.push(close);
                            alike.push(like);
                        }
                    }
                    let pixels = f64::from(size.width * size.height);
                    writeln!(
                        table,
                        "{}\t{clip:?}\t{asked}\t{rate}\t1/{:.0}\t{:.1}\t{:.2}\t{:.4}",
                        size.height,
                        pixels * f64::from(rate) / f64::from(bitrate),
                        bits / 0.75 / 1e6,
                        mean(&closeness),
                        mean(&alike),
                    )
                    .unwrap();
                }
            }
        }
    }
    fs::write(path, table).unwrap();
}
