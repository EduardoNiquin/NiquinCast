//! How close a picture in heavy motion comes back from an NVIDIA card, at the
//! rates a stream has (ADR 0078).

use std::fmt::Write as _;
use std::fs;

use super::*;
use crate::backend::moving::{Clip, Seen, frames_of, show};
use crate::backend::nvdec;

/// Encodes `frames` at `bitrate`, decodes them on the card, and compares.
fn shown(card: &nvdec::Card, codec: Codec, bitrate: u32, frames: &[Frame]) -> Seen {
    let mut decoder = card.decoder(codec).unwrap();
    show(&mut encoder(codec, bitrate), &mut decoder, frames, |_| None)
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
            let seen = shown(&card, codec, 40_000_000, &frames);
            let (closeness, likeness) = (seen.closeness(), seen.likeness());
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
    let mut table = format!("rows\tclip\tcodec\tasked\t{}\n", Seen::COLUMNS);
    for size in [Size::new(1920, 1080), Size::new(2560, 1440)] {
        for clip in Clip::ALL {
            let frames = frames_of(clip, size);
            for codec in CODECS {
                for asked in [5, 10, 20, 40] {
                    let seen = shown(&card, codec, asked * 1_000_000, &frames);
                    let row = seen.row();
                    writeln!(
                        table,
                        "{}\t{clip:?}\t{codec:?}\t{asked}\t{row}",
                        size.height
                    )
                    .unwrap();
                }
            }
        }
    }
    fs::write(path, table).unwrap();
}
