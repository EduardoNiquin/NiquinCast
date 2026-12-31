//! How close a picture in heavy motion comes back from a card that Media
//! Foundation encodes on, with the settings of now and with others (ADR 0082).

use std::fmt::Write as _;
use std::fs;

use super::super::settings::Control;
use super::*;
use crate::backend::moving::{Clip, Seen, frames_of, show};

/// The settings of a stream of `codec`, by a name, and others that differ from
/// them in one thing.
fn settings_to_try(codec: Codec) -> Vec<(&'static str, Settings)> {
    let now = Settings::of(codec);
    let floor = |floor| Settings { floor, ..now };
    let effort = |effort| Settings { effort, ..now };
    let control = |control| Settings { control, ..now };
    vec![
        ("now", now),
        ("a floor of 20", floor(20)),
        ("a floor of 18", floor(18)),
        ("half the effort", effort(50)),
        ("all the effort", effort(100)),
        ("a constant rate", control(Control::Constant)),
        ("a mean alone", control(Control::Mean)),
        ("a short delay", control(Control::ShortDelay)),
    ]
}

/// Writes a table like that of ADR 0078, for the settings there are now and,
/// at 1080p, for each of the others. From the card, as a screen comes:
///
/// ```text
/// $env:CAST_QUALITY_TABLE = "table.tsv"; cargo xtask hardware quality
/// ```
///
/// What an encoder does not do of what it is asked for is written beside it:
/// the row then says nothing of that setting.
#[test]
#[ignore = "needs a graphics card that Media Foundation encodes on and minutes, and CAST_QUALITY_TABLE to name the file to write"]
fn the_quality_of_a_picture_in_heavy_motion_is_written_down() {
    let path = std::env::var_os("CAST_QUALITY_TABLE").expect("CAST_QUALITY_TABLE is not set");
    let mut table = format!(
        "rows\tclip\tcodec\tsettings\trefused\tasked\t{}\n",
        Seen::COLUMNS
    );
    for size in [Size::new(1920, 1080), Size::new(2560, 1440)] {
        for clip in Clip::ALL {
            let frames = frames_of(clip, size);
            for codec in codecs() {
                for (name, settings) in settings_to_try(codec) {
                    let asked: &[u32] = match name {
                        "now" => &[5, 10, 20, 40],
                        _ if size.height > 1080 => &[],
                        _ => &[10, 40],
                    };
                    for megabits in asked {
                        let target = target(megabits * 1_000_000);
                        let refused = device().refused_of(&Setup {
                            codec,
                            size,
                            frame_rate: target.frame_rate,
                            rate: Rate::of(target, target.frame_rate),
                            settings,
                            long_term: false,
                        });
                        let refused = refused.unwrap().join(", ");
                        let mut encoder =
                            MediaFoundationEncoder::new(device(), codec, target, false)
                                .with(settings);
                        let seen = show(&mut encoder, decoder(codec).as_mut(), &frames, |frame| {
                            Some(put_on_the_card(frame))
                        });
                        let row = seen.row();
                        writeln!(
                            table,
                            "{}\t{clip:?}\t{codec:?}\t{name}\t{refused}\t{megabits}\t{row}",
                            size.height
                        )
                        .unwrap();
                    }
                }
            }
        }
    }
    fs::write(path, table).unwrap();
}
