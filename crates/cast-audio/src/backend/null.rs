//! Player that takes samples at the pace of a sound card and plays none.
//!
//! It lets a client run without a sound card, as tests and CI need.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crate::sound::{FRAME_LEN, FRAME_TIME, SILENCE};
use crate::{AudioError, Player, SoundSource};

/// Takes a frame every 10 ms and counts the samples.
#[derive(Debug, Default)]
pub struct NullPlayer {
    counts: Arc<Counts>,
    taking: Option<Taking>,
}

/// What a [`NullPlayer`] was given so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Taken {
    /// Samples of each channel.
    pub samples: u64,
    /// Those of them that were not silence.
    pub sounding: u64,
}

#[derive(Debug, Default)]
struct Counts {
    samples: AtomicU64,
    sounding: AtomicU64,
}

impl NullPlayer {
    /// What it was given so far.
    #[must_use]
    pub fn taken(&self) -> Taken {
        Taken {
            samples: self.counts.samples.load(Ordering::Relaxed),
            sounding: self.counts.sounding.load(Ordering::Relaxed),
        }
    }
}

impl Player for NullPlayer {
    fn play(&mut self, source: Box<dyn SoundSource>) -> Result<(), AudioError> {
        // The one before ends first, so that no two take at once.
        self.taking = None;
        self.taking = Some(Taking::start(source, Arc::clone(&self.counts))?);
        Ok(())
    }
}

/// The thread that takes samples. Dropping it ends the thread.
#[derive(Debug)]
struct Taking {
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Taking {
    fn start(source: Box<dyn SoundSource>, counts: Arc<Counts>) -> Result<Self, AudioError> {
        let over = Arc::new(AtomicBool::new(false));
        let thread = thread::Builder::new()
            .name("cast-audio-null".to_owned())
            .spawn({
                let over = Arc::clone(&over);
                move || take(source, &counts, &over)
            })
            .map_err(|failure| AudioError::Backend(Box::new(failure)))?;
        Ok(Self {
            over,
            thread: Some(thread),
        })
    }
}

impl Drop for Taking {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // A panic of that thread has been logged; there is nothing to
            // add to it here.
            let _ = thread.join();
        }
    }
}

fn take(mut source: Box<dyn SoundSource>, counts: &Counts, over: &AtomicBool) {
    let mut due = Instant::now();
    let mut frame = [SILENCE; FRAME_LEN];
    while !over.load(Ordering::Relaxed) {
        source.fill(&mut frame, Instant::now());
        let sounding = frame.iter().filter(|sample| **sample != SILENCE).count();
        counts
            .samples
            .fetch_add(FRAME_LEN as u64, Ordering::Relaxed);
        counts
            .sounding
            .fetch_add(sounding as u64, Ordering::Relaxed);

        due += FRAME_TIME;
        thread::sleep(due.saturating_duration_since(Instant::now()));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::sound::Stereo;

    /// Gives one frame that sounds and silence after it.
    struct OneFrame(bool);

    impl SoundSource for OneFrame {
        fn fill(&mut self, out: &mut [Stereo], _now: Instant) {
            out.fill(if self.0 { SILENCE } else { [0.5; 2] });
            self.0 = true;
        }
    }

    #[test]
    fn samples_are_taken_at_the_pace_of_a_sound_card_and_counted() {
        const PATIENCE: Duration = Duration::from_secs(10);
        let mut player = NullPlayer::default();
        let started = Instant::now();

        player.play(Box::new(OneFrame(false))).unwrap();
        while player.taken().samples < 10 * 480 && started.elapsed() < PATIENCE {
            thread::sleep(Duration::from_millis(1));
        }

        // The tenth frame is due 90 ms after the first.
        assert!(started.elapsed() >= FRAME_TIME * 9);
        let taken = player.taken();
        assert!(taken.samples >= 10 * 480, "{taken:?}");
        assert_eq!(taken.sounding, 480);
    }

    #[test]
    fn a_second_source_takes_the_place_of_the_first() {
        struct Held(Arc<()>);
        impl SoundSource for Held {
            fn fill(&mut self, _out: &mut [Stereo], _now: Instant) {
                assert!(Arc::strong_count(&self.0) > 0);
            }
        }
        let first = Arc::new(());
        let mut player = NullPlayer::default();
        player.play(Box::new(Held(Arc::clone(&first)))).unwrap();
        assert_eq!(Arc::strong_count(&first), 2);

        player.play(Box::new(OneFrame(false))).unwrap();

        assert_eq!(Arc::strong_count(&first), 1);
    }
}
