//! Listens to the default output of a machine through what happens to it.
//!
//! An output can go away at any time: it is unplugged, its format is
//! changed, a program takes the whole of it, or the sound service of the
//! system starts anew. And the user may choose another. Whatever it was,
//! the default output is asked for again, until there is one that can be
//! listened to: to whoever captures, a machine without one is silent.

use std::convert::Infallible;
use std::error::Error;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use super::dating;
use crate::backend::capture::{Cutter, Queue, lasting};
use crate::sound::Stereo;

/// How long after asking for the default output it is asked for again: to
/// open it, or to see whether it is still the one that is open.
const ASK_AFTER: Duration = Duration::from_millis(250);

/// Why an output cannot be listened to. Whatever it is, it may pass.
pub(super) type Failure = Box<dyn Error + Send + Sync>;

/// The outputs of a machine.
pub(super) trait Outputs {
    type Output: Output;

    /// Begins to listen to the default output. The one that was listened to
    /// before is let go of by then.
    fn open(&mut self) -> Result<Self::Output, Failure>;

    /// Whether `output` is still the default one.
    fn is_default(&mut self, output: &Self::Output) -> Result<bool, Failure>;
}

/// An output that is listened to.
pub(super) trait Output {
    /// Waits until there may be more to hear, but not for long.
    fn wait(&mut self) -> Result<(), Failure>;

    /// Writes the samples of the next packet that waits to `block`, after
    /// what it holds. None when no more wait.
    fn next(&mut self, block: &mut Vec<Stereo>) -> Result<Option<Packet>, Failure>;
}

/// What an output says of a packet of samples.
#[derive(Debug)]
pub(super) struct Packet {
    /// How long ago the first of them was played, if it says.
    pub(super) since: Option<Duration>,
}

/// Listens to the default output, whichever it is.
#[derive(Debug)]
pub(super) struct Listener<O: Outputs, C> {
    outputs: O,
    /// The output that is listened to, if there is one.
    output: Option<O::Output>,
    /// Reads the clock of the stream.
    clock: C,
    /// When the default output may be opened next.
    open_at: Duration,
    /// When the one that is open is next compared with the default one.
    compare_at: Duration,
    /// Whether it was said that none can be listened to.
    unheard: bool,
    cutter: Cutter,
    /// The samples of one packet, kept for its memory.
    block: Vec<Stereo>,
}

impl<O: Outputs, C: Fn() -> Duration> Listener<O, C> {
    /// Listens to the default one of `outputs`, and stamps what it hears by
    /// `clock`.
    pub(super) fn new(outputs: O, clock: C) -> Self {
        Self {
            outputs,
            output: None,
            clock,
            open_at: Duration::ZERO,
            compare_at: Duration::ZERO,
            unheard: false,
            cutter: Cutter::default(),
            block: Vec::new(),
        }
    }

    /// Leaves what it hears in `queue` until the other end of `stopped` is
    /// gone.
    pub(super) fn listen(mut self, queue: &Queue, stopped: &Receiver<Infallible>) {
        loop {
            let pause = self.turn(queue);
            if stopped.recv_timeout(pause) != Err(RecvTimeoutError::Timeout) {
                return;
            }
        }
    }

    /// Listens for a moment, and says how long there is no use in going on.
    fn turn(&mut self, queue: &Queue) -> Duration {
        let Some(mut output) = self.output.take() else {
            return self.open();
        };
        let stays = self
            .hear(&mut output, queue)
            .and_then(|()| self.is_default(&output));
        match stays {
            Ok(true) => self.output = Some(output),
            Ok(false) => tracing::info!("another output is the default one now"),
            Err(cause) => tracing::info!(%cause, "the output that was listened to is gone"),
        }
        Duration::ZERO
    }

    /// Leaves in `queue` what `output` played since it was last asked, or
    /// plays next.
    fn hear(&mut self, output: &mut O::Output, queue: &Queue) -> Result<(), Failure> {
        output.wait()?;
        loop {
            self.block.clear();
            let Some(packet) = output.next(&mut self.block)? else {
                return Ok(());
            };
            let lasting = lasting(self.block.len());
            let end = dating::end((self.clock)(), packet.since, lasting);
            self.cutter.cut(&self.block, end, |sound| queue.put(sound));
        }
    }

    /// Whether `output` is still the default one, as far as is known: it is
    /// looked into now and then.
    fn is_default(&mut self, output: &O::Output) -> Result<bool, Failure> {
        let now = (self.clock)();
        if now < self.compare_at {
            return Ok(true);
        }
        self.compare_at = now + ASK_AFTER;
        self.outputs.is_default(output)
    }

    /// Begins to listen to the default output, unless one was opened only
    /// just now: one that goes away each time it comes must not keep a
    /// processor busy.
    fn open(&mut self) -> Duration {
        let now = (self.clock)();
        let early = self.open_at.saturating_sub(now);
        if !early.is_zero() {
            return early;
        }
        self.open_at = now + ASK_AFTER;
        self.compare_at = self.open_at;
        match self.outputs.open() {
            Ok(output) => {
                self.output = Some(output);
                if std::mem::take(&mut self.unheard) {
                    tracing::info!("there is an output to listen to again");
                }
            }
            Err(cause) if self.unheard => tracing::debug!(%cause, "still no output"),
            Err(cause) => {
                self.unheard = true;
                tracing::warn!(
                    %cause,
                    "no output can be listened to: nothing is heard until one can"
                );
            }
        }
        Duration::ZERO
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::time::Instant;

    use super::*;
    use crate::Heard;
    use crate::sound::{FRAME_LEN, FRAME_TIME, Sound};

    /// How often a machine may be asked for its output. A listener that
    /// never stops asking runs into it.
    const MOST_ASKED: usize = 100;

    /// What becomes of the default output when it is asked for.
    #[derive(Debug, Clone, Copy)]
    enum Opening {
        /// It is there, plays samples of this value, and goes away after
        /// that many packets of 10 ms.
        There(f32, usize),
        Missing,
    }
    use Opening::{Missing, There};

    /// What tests and doubles know of a machine whose time passes as its
    /// output plays.
    #[derive(Debug, Default)]
    struct Machine {
        now: Cell<Duration>,
        /// When its default output was asked for, to listen to it.
        opened: RefCell<Vec<Duration>>,
        /// When it was asked whether an output is still the default one.
        compared: RefCell<Vec<Duration>>,
        /// Whether the user has chosen another since one was opened.
        moved: Cell<bool>,
        /// Whoever wants to listen, until an output goes away.
        wanted: RefCell<Option<Sender<Infallible>>>,
    }

    #[derive(Debug)]
    struct Played {
        machine: Rc<Machine>,
        /// What happens each time. Afterwards there is no output.
        openings: VecDeque<Opening>,
    }

    #[derive(Debug)]
    struct PlayedOutput {
        machine: Rc<Machine>,
        value: f32,
        left: usize,
        /// Packets that were played and not taken yet.
        waiting: usize,
    }

    impl Outputs for Played {
        type Output = PlayedOutput;

        fn open(&mut self) -> Result<PlayedOutput, Failure> {
            let mut opened = self.machine.opened.borrow_mut();
            opened.push(self.machine.now.get());
            assert!(opened.len() <= MOST_ASKED, "asked without end");
            self.machine.moved.set(false);
            match self.openings.pop_front() {
                Some(There(value, left)) => Ok(PlayedOutput {
                    machine: Rc::clone(&self.machine),
                    value,
                    left,
                    waiting: 0,
                }),
                Some(Missing) | None => Err("no output".into()),
            }
        }

        fn is_default(&mut self, _: &PlayedOutput) -> Result<bool, Failure> {
            let now = self.machine.now.get();
            self.machine.compared.borrow_mut().push(now);
            Ok(!self.machine.moved.get())
        }
    }

    impl Output for PlayedOutput {
        fn wait(&mut self) -> Result<(), Failure> {
            if self.left == 0 {
                self.machine.wanted.take();
                return Err("unplugged".into());
            }
            self.left -= 1;
            self.waiting += 1;
            let now = &self.machine.now;
            now.set(now.get() + FRAME_TIME);
            Ok(())
        }

        fn next(&mut self, block: &mut Vec<Stereo>) -> Result<Option<Packet>, Failure> {
            if self.waiting == 0 {
                return Ok(None);
            }
            self.waiting -= 1;
            block.extend([[self.value; 2]; FRAME_LEN]);
            Ok(Some(Packet {
                since: Some(FRAME_TIME),
            }))
        }
    }

    type Following = Listener<Played, Box<dyn Fn() -> Duration>>;

    fn machine(openings: &[Opening]) -> (Rc<Machine>, Played) {
        let machine = Rc::new(Machine::default());
        let played = Played {
            machine: Rc::clone(&machine),
            openings: openings.iter().copied().collect(),
        };
        (machine, played)
    }

    fn following(openings: &[Opening]) -> (Rc<Machine>, Following) {
        let (machine, played) = machine(openings);
        let clock = Rc::clone(&machine);
        let listener = Listener::new(played, Box::new(move || clock.now.get()) as Box<_>);
        (machine, listener)
    }

    /// Lets `listener` go on for that many turns, with the pauses it asks
    /// for, and gives what it heard.
    fn heard(machine: &Machine, listener: &mut Following, turns: usize) -> Vec<Sound> {
        let queue = Queue::default();
        let mut heard = Vec::new();
        for _ in 0..turns {
            let pause = listener.turn(&queue);
            machine.now.set(machine.now.get() + pause);
            while let Ok(Heard::Sound(sound)) = queue.take(Duration::ZERO) {
                heard.push(sound);
            }
        }
        heard
    }

    fn values(sounds: &[Sound]) -> Vec<f32> {
        sounds.iter().map(|sound| sound.samples[0][0]).collect()
    }

    fn millis(times: &[Duration]) -> Vec<u128> {
        times.iter().map(Duration::as_millis).collect()
    }

    #[test]
    fn what_an_output_plays_is_heard_and_dated() {
        let (machine, mut listener) = following(&[There(0.5, 100)]);

        let sounds = heard(&machine, &mut listener, 4);

        assert_eq!(values(&sounds), [0.5; 3]);
        let times: Vec<Duration> = sounds.iter().map(|sound| sound.pts).collect();
        assert_eq!(millis(&times), [0, 10, 20]);
    }

    #[test]
    fn an_output_that_goes_away_is_followed_by_the_next_at_once() {
        // Long enough after it was asked for.
        let (machine, mut listener) = following(&[There(0.5, 30), There(0.25, 100)]);

        let sounds = heard(&machine, &mut listener, 35);

        assert_eq!(values(&sounds[..30]), [0.5; 30]);
        assert_eq!(values(&sounds[30..]), [0.25; 2]);
        assert_eq!(millis(&machine.opened.borrow()), [0, 300]);
    }

    #[test]
    fn an_output_the_user_chose_instead_is_listened_to_soon() {
        let (machine, mut listener) = following(&[There(0.5, 1_000), There(0.25, 1_000)]);
        heard(&machine, &mut listener, 31);
        // Asked now and then, not all the time.
        assert_eq!(millis(&machine.compared.borrow()), [250]);
        assert_eq!(machine.opened.borrow().len(), 1);

        machine.moved.set(true);
        let sounds = heard(&machine, &mut listener, 60);

        assert_eq!(sounds.last().map(|sound| sound.samples[0][0]), Some(0.25));
        let opened = millis(&machine.opened.borrow());
        assert_eq!(opened.len(), 2);
        assert!(opened[1] <= 300 + 2 * ASK_AFTER.as_millis(), "{opened:?}");
    }

    #[test]
    fn outputs_that_go_away_each_time_they_come_are_asked_for_now_and_then() {
        let (machine, mut listener) = following(&[There(0.5, 1); 8]);

        heard(&machine, &mut listener, 20);

        let opened = machine.opened.borrow();
        assert!(opened.len() > 3, "{opened:?}");
        for pair in opened.windows(2) {
            assert!(pair[1] >= pair[0] + ASK_AFTER, "{opened:?}");
        }
    }

    #[test]
    fn a_machine_without_an_output_is_silent_until_it_has_one() {
        let (machine, mut listener) = following(&[Missing, Missing, Missing, There(0.5, 100)]);

        let sounds = heard(&machine, &mut listener, 10);

        assert_eq!(values(&sounds), [0.5; 3]);
        assert_eq!(sounds[0].pts, 3 * ASK_AFTER);
    }

    /// Counts the warnings of the thread it is set for.
    struct Warnings(Arc<AtomicUsize>);

    impl tracing::Subscriber for Warnings {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() == tracing::Level::WARN
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, _: &tracing::Event<'_>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    #[test]
    fn a_machine_without_an_output_says_so_once_each_time() {
        let warnings = Arc::new(AtomicUsize::new(0));
        let openings = [Missing, Missing, There(0.5, 50), Missing, Missing];
        let (machine, mut listener) = following(&openings);

        tracing::subscriber::with_default(Warnings(Arc::clone(&warnings)), || {
            heard(&machine, &mut listener, 100);
        });

        assert!(machine.opened.borrow().len() > openings.len());
        assert_eq!(warnings.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn listening_ends_once_nobody_wants_it() {
        let (machine, played) = machine(&[There(0.5, 5)]);
        // A real clock, so that one that never ends asks for more outputs
        // than it may.
        let started = Instant::now();
        let listener = Listener::new(played, || started.elapsed());
        let (wanted, stopped) = mpsc::channel();
        machine.wanted.replace(Some(wanted));
        let queue = Queue::default();

        listener.listen(&queue, &stopped);

        let left = std::iter::from_fn(|| match queue.take(Duration::ZERO) {
            Ok(Heard::Sound(sound)) => Some(sound),
            _ => None,
        });
        assert_eq!(left.count(), 5);
    }
}
