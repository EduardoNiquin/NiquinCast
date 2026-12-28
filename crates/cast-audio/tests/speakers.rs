//! The player of SDL on an output that plays nothing.
//!
//! In a program of its own, with a single test: SDL belongs to the first
//! thread that uses it.

#![cfg(feature = "sdl3")]
#![allow(
    clippy::unwrap_used,
    reason = "Clippy exempts test functions only, and not their helpers"
)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cast_audio::backend::sdl3::Sdl3Player;
use cast_audio::{Player, SAMPLE_RATE, SoundSource, Stereo};

const PATIENCE: Duration = Duration::from_secs(10);

/// Counts the samples it is asked for.
struct Counting {
    samples: Arc<AtomicU64>,
    /// When it was asked first.
    began: Arc<Mutex<Option<Instant>>>,
}

impl SoundSource for Counting {
    fn fill(&mut self, out: &mut [Stereo], now: Instant) {
        self.began.lock().unwrap().get_or_insert(now);
        out.fill([0.5; 2]);
        self.samples.fetch_add(out.len() as u64, Ordering::Relaxed);
    }
}

#[test]
fn a_source_is_played_at_the_pace_of_the_output_until_another_or_the_end() {
    // The driver of SDL that takes samples as a sound card would, and
    // drops them.
    sdl3::hint::set("SDL_AUDIO_DRIVER", "dummy");
    let samples = Arc::new(AtomicU64::new(0));
    let began = Arc::new(Mutex::new(None));
    let source = || {
        Box::new(Counting {
            samples: Arc::clone(&samples),
            began: Arc::clone(&began),
        })
    };
    let mut speakers = Sdl3Player::open().unwrap();

    speakers.play(source()).unwrap();
    let started = Instant::now();
    while samples.load(Ordering::Relaxed) < 9_600 && started.elapsed() < PATIENCE {
        thread::sleep(Duration::from_millis(1));
    }

    let played = samples.load(Ordering::Relaxed);
    assert!(played >= 9_600, "{played} samples in {PATIENCE:?}");
    // 200 ms of sound, of which up to two periods are asked for ahead.
    let taken = began.lock().unwrap().unwrap().elapsed();
    let lasting = Duration::from_secs(1) * 9_600 / SAMPLE_RATE;
    assert!(taken + Duration::from_millis(50) > lasting, "in {taken:?}");

    // The one before is let go of when another is played, and that one
    // with the player.
    assert_eq!(Arc::strong_count(&samples), 2);
    speakers.play(source()).unwrap();
    assert_eq!(Arc::strong_count(&samples), 2);
    drop(speakers);
    assert_eq!(Arc::strong_count(&samples), 1);
}
