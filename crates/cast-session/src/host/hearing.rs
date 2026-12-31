//! The thread that listens to the client of a host.
//!
//! The thread that streams waits for frames, encodes them and hands them to
//! the connection, and each of those takes its time. What the client says
//! meanwhile is taken off the connection here, as it arrives, and left for
//! the thread that streams to serve between two frames. What the user of the
//! client does is done here, at once: it has nothing to do with the frames.

use std::num::NonZeroU16;
use std::sync::mpsc::{
    Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError, sync_channel,
};
use std::thread;
use std::time::{Duration, Instant};

use cast_frame::Input;
use cast_proto::Message;
use cast_transport::MessageReceiver;

use super::Until;
use super::control::Control;
use crate::messaging::{self, Incoming};
use crate::stop::RequestOnDrop;
use crate::{SessionError, StopSignal};

/// How much of what a client said may wait to be served. A client that says
/// more is not listened to until some of it was: what it goes on saying
/// waits on its side of the connection, and is not held here.
pub(super) const MOST_WAITING: usize = 64;

/// How long a client may be silent while it holds something down before that
/// is let go of.
///
/// A client asks what the clock reads every half a second, so one that is
/// silent for so long is held up or gone, which the transport tells only
/// seconds later. A key it held would repeat on the desktop until then.
const MOST_SILENCE: Duration = Duration::from_millis(1_500);

/// How long to wait before looking again whether there is room for what a
/// client said.
const ROOM_INTERVAL: Duration = Duration::from_millis(5);

/// What a client said after its greeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Heard {
    /// That it leaves: it closed the connection.
    Left,
    /// That it cannot go on without a keyframe.
    KeyframeRequest,
    /// That it lacks the frames from `since` on.
    Missing {
        /// The first of them.
        since: u64,
    },
    /// That it wants to know what the stream clock reads.
    Ping {
        /// What the client's own clock read when it asked.
        asked: Duration,
        /// When its question arrived.
        arrived: Instant,
    },
    /// How many frames a second it is to be sent at the most.
    DecodeRate {
        /// That many, or as many as there are.
        most: Option<NonZeroU16>,
        /// When it said so.
        arrived: Instant,
    },
    /// How often its display refreshes.
    DisplayRate {
        /// So many times a second, or that it does not know.
        refreshes: Option<NonZeroU16>,
        /// When it said so.
        arrived: Instant,
    },
    /// That its user, who controls this machine, wants to see its next
    /// display.
    NextDisplay,
    /// What its user did, to a desktop that takes no more input: it does
    /// not control this machine any longer.
    ControlEnded,
}

impl Heard {
    /// What `message` says, which `arrived` then, for the thread that
    /// streams to serve, if it is not served already: what its user did is,
    /// by `control`.
    ///
    /// After its greeting a client may ask for a keyframe or for what the
    /// clock reads, say which frames it lacks, how many frames it
    /// decodes and how often its display refreshes, say what its user did if
    /// it has `control`, and nothing else, so anything else it sends is an
    /// error.
    fn from(
        message: &Message,
        arrived: Instant,
        control: Option<&mut Control>,
    ) -> Result<Option<Self>, SessionError> {
        let unexpected = || SessionError::UnexpectedMessage(message.kind());
        Ok(Some(match *message {
            Message::KeyframeRequest => Self::KeyframeRequest,
            Message::Missing { since } => Self::Missing { since },
            Message::Ping { asked } => Self::Ping { asked, arrived },
            Message::DecodeRate { most } => Self::DecodeRate { most, arrived },
            Message::DisplayRate { refreshes } => Self::DisplayRate { refreshes, arrived },
            Message::Input(input) => return Ok(Self::of(input, control.ok_or_else(unexpected)?)),
            Message::Hello { .. }
            | Message::Video(_)
            | Message::Sound(_)
            | Message::Pong { .. }
            | Message::Control { .. }
            | Message::Rumble(..)
            | Message::HostPointer(_)
            | Message::Pairing(_)
            | Message::Refused(_) => return Err(unexpected()),
        }))
    }

    /// Does `input` by `control`. Leaves nothing to serve, unless that is
    /// where the control ends, or it is about what is shown.
    fn of(input: Input, control: &mut Control) -> Option<Self> {
        if input == Input::NextDisplay {
            // Which display is shown is part of the control, and ends with it.
            return (!control.is_over()).then_some(Self::NextDisplay);
        }
        let error = control.act(input).err()?;
        let error = cast_core::app::chain(&error);
        tracing::warn!(error, "the client no longer controls this machine");
        Some(Self::ControlEnded)
    }
}

/// What a client said and nobody has served yet, in the order it was said.
///
/// The end comes last: that the client left, or how it was lost or broke
/// the protocol.
#[derive(Debug)]
pub(super) struct Said(Receiver<Result<Heard, SessionError>>);

impl Said {
    /// What the client said next, if it said anything.
    ///
    /// # Errors
    ///
    /// Returns a [`SessionError`] when the connection was lost, or the
    /// client said what it may not.
    pub(super) fn next(&self) -> Result<Option<Heard>, SessionError> {
        match self.0.try_recv() {
            Ok(said) => said.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            // The thread that listens ends after the last word of the
            // client, which ends the stream. One that ended before it
            // panicked, which is told as soon as the stream has ended.
            Err(TryRecvError::Disconnected) => Ok(Some(Heard::Left)),
        }
    }

    /// Whether the client leaves before `deadline`, whatever else it has to
    /// say until then.
    pub(super) fn that_it_left_by(&self, deadline: Instant) -> bool {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.0.recv_timeout(left) {
                Ok(Ok(Heard::Left)) => return true,
                // A client that goes on asking does not stretch the wait.
                Ok(Ok(_)) if Instant::now() < deadline => {}
                Ok(_) | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    return false;
                }
            }
        }
    }
}

/// Runs `serve` on this thread, with what the client at the other end of
/// `receiver` says while it runs, which another thread listens for. That
/// one does what the user of a client that has `control` does, and lets go
/// of what they hold down when the client is silent, gone or no longer
/// served. The control ends as soon as `until` asks the stream to, also
/// while `serve` waits for a client that takes what it is sent slowly.
///
/// What the client has said by now is there when `serve` starts: what it
/// says together with its greeting holds from the first frame on.
///
/// # Errors
///
/// Returns what `serve` does, or [`SessionError::Thread`] when there is no
/// thread to listen on.
pub(super) fn while_listening_to<T>(
    receiver: &mut dyn MessageReceiver,
    control: Option<Control>,
    until: Until<'_>,
    serve: impl FnOnce(&Said) -> Result<T, SessionError>,
) -> Result<T, SessionError> {
    let over = StopSignal::new();
    let (saying, said) = sync_channel(MOST_WAITING);
    let mut listening = Listening {
        receiver,
        control,
        heard_at: Instant::now(),
        saying,
        until,
        over: &over,
    };
    let mut next = Next::MayCome;
    for _ in 0..MOST_WAITING {
        if next == Next::MayCome {
            next = listening.pass_on(Some(Instant::now()));
        }
    }
    thread::scope(|threads| {
        let listening = thread::Builder::new()
            .name("cast-listen".to_owned())
            .spawn_scoped(threads, move || {
                while next != Next::Never {
                    next = listening.pass_on(None);
                }
            })
            .map_err(SessionError::Thread)?;

        // However serving ends, the other thread must not be left running:
        // the scope waits for it. It stops at the signal, or, if nobody
        // served what waits, as soon as nobody can.
        let served = {
            let _over = RequestOnDrop(&over);
            let said = Said(said);
            serve(&said)
        };
        if let Err(panic) = listening.join() {
            std::panic::resume_unwind(panic);
        }
        served
    })
}

/// Whether a client has more to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// It may.
    MayCome,
    /// It said nothing in the time it was listened to.
    NotYet,
    /// It said its last word, or nobody serves it any more.
    Never,
}

/// What it takes to listen to a client.
struct Listening<'a> {
    receiver: &'a mut dyn MessageReceiver,
    /// What the client controls, if it does.
    control: Option<Control>,
    /// When it last said something.
    heard_at: Instant,
    /// Where what it said is left to be served.
    saying: SyncSender<Result<Heard, SessionError>>,
    /// What ends the control before the stream is over.
    until: Until<'a>,
    /// Requested once the stream is over.
    over: &'a StopSignal,
}

impl Listening<'_> {
    /// Takes what the client says next, and leaves it to be served unless
    /// it is served here. Waits for it until `deadline`, if there is one,
    /// and otherwise for a moment, but no longer than until the stream is
    /// over.
    fn pass_on(&mut self, deadline: Option<Instant>) -> Next {
        let deadline = deadline.unwrap_or_else(|| {
            let moment = Instant::now() + StopSignal::CHECK_INTERVAL;
            self.lets_go_at().map_or(moment, |at| at.min(moment))
        });
        let said = messaging::recv(self.receiver, Some(deadline), self.over);
        // Looked at after the wait, so that nothing is done that was said
        // while the stream was asked to end.
        let is_to_end = self.end_control_if_asked();
        let said = match said {
            Ok(Incoming::Message(Message::Input(_), ..)) if is_to_end => None,
            Ok(Incoming::Message(message, _, arrived)) => {
                self.heard_at = Instant::now();
                Heard::from(&message, arrived, self.control.as_mut()).transpose()
            }
            Ok(Incoming::Ended) => Some(Ok(Heard::Left)),
            Ok(Incoming::TimedOut) => match self.let_go_if_silent() {
                Some(heard) => Some(Ok(heard)),
                None => return Next::NotYet,
            },
            Ok(Incoming::Stopped) => return Next::Never,
            Err(error) => Some(Err(error)),
        };
        let Some(said) = said else {
            return Next::MayCome;
        };
        let last = matches!(said, Ok(Heard::Left) | Err(_));
        if last {
            // What the client held down is let go of now, and not when
            // there is room to say that it left.
            self.control = None;
        }
        if self.leave_to_be_served(said) && !last {
            Next::MayCome
        } else {
            Next::Never
        }
    }

    /// Leaves `said` to be served once there is room for it. Returns whether
    /// anybody still serves the client.
    fn leave_to_be_served(&mut self, mut said: Result<Heard, SessionError>) -> bool {
        loop {
            said = match self.saying.try_send(said) {
                Ok(()) => return true,
                Err(TrySendError::Disconnected(_)) => return false,
                Err(TrySendError::Full(said)) => said,
            };
            // The thread that serves may be waiting for the client, for as
            // long as that one likes.
            self.end_control_if_asked();
            thread::sleep(ROOM_INTERVAL);
        }
    }

    /// Lets go of what the client controls if the stream is to end, and
    /// returns whether it is.
    fn end_control_if_asked(&mut self) -> bool {
        let is_to_end = self.until.requested().is_some();
        if is_to_end {
            self.control = None;
        }
        is_to_end
    }

    /// When what the client holds down is let go of, if it holds anything
    /// down and stays silent.
    fn lets_go_at(&self) -> Option<Instant> {
        let control = self.control.as_ref()?;
        control
            .holds_something()
            .then(|| self.heard_at + MOST_SILENCE)
    }

    /// Lets go of what the client holds down if it has been silent for too
    /// long. Returns what there is to serve because of it.
    fn let_go_if_silent(&mut self) -> Option<Heard> {
        self.lets_go_at().filter(|&at| at <= Instant::now())?;
        tracing::debug!("a client that holds something down is silent: it is let go of");
        Heard::of(Input::LetGo, self.control.as_mut()?)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use cast_frame::{Button, Switch};
    use cast_input::{Action, Injector, InputError};
    use cast_transport::{Received, TransportError};

    use super::super::pads::Pads;
    use super::*;
    use crate::testing::{PlayedDesktop, ScriptedPeer};

    /// Longer than anything here takes: a test that waits it out has failed.
    const PATIENCE: Duration = Duration::from_secs(5);

    fn message(message: &Message) -> Received {
        Received::Message(message.encode(), Instant::now())
    }

    /// Runs `serve` for a stream that nobody asks to end.
    fn listening_to<T>(
        receiver: &mut dyn MessageReceiver,
        control: Option<Control>,
        serve: impl FnOnce(&Said) -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        let never = StopSignal::new();
        let until = Until {
            stop: &never,
            evicted: &never,
        };
        while_listening_to(receiver, control, until, serve)
    }

    /// Waits for `count` things to be done on `desktop`, and returns all that
    /// were a while later.
    fn done_on(desktop: &PlayedDesktop, count: usize) -> Vec<Action> {
        let deadline = Instant::now() + PATIENCE;
        while desktop.done().len() < count && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        thread::sleep(2 * StopSignal::CHECK_INTERVAL);
        desktop.done()
    }

    /// Waits for what the client says next.
    fn next(said: &Said) -> Result<Heard, SessionError> {
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            if let Some(heard) = said.next()? {
                return Ok(heard);
            }
            thread::sleep(Duration::from_millis(1));
        }
        panic!("the client was not heard");
    }

    #[test]
    fn what_a_client_says_is_heard_in_order_up_to_its_leaving() {
        let mut client = ScriptedPeer::saying([
            message(&Message::Missing { since: 3 }),
            message(&Message::KeyframeRequest),
            Received::Ended,
        ]);

        listening_to(&mut client, None, |said| {
            assert_eq!(next(said)?, Heard::Missing { since: 3 });
            assert_eq!(next(said)?, Heard::KeyframeRequest);
            assert_eq!(next(said)?, Heard::Left);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn what_a_client_has_said_already_is_there_from_the_start() {
        let mut client = ScriptedPeer::saying([
            message(&Message::KeyframeRequest),
            message(&Message::Missing { since: 3 }),
        ]);

        listening_to(&mut client, None, |said| {
            assert_eq!(said.next()?, Some(Heard::KeyframeRequest));
            assert_eq!(said.next()?, Some(Heard::Missing { since: 3 }));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_client_that_says_more_than_is_served_is_not_listened_to_without_end() {
        let request = Message::KeyframeRequest;
        let mut client =
            ScriptedPeer::saying(std::iter::repeat_with(|| message(&request)).take(500));
        let waits = Arc::clone(&client.waits);
        let taken = || waits.lock().unwrap().len();

        listening_to(&mut client, None, |_unserved| {
            // As many as may wait, and the one there is no room for.
            let deadline = Instant::now() + PATIENCE;
            while taken() <= MOST_WAITING && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            // Time to take more, were it to.
            thread::sleep(Duration::from_millis(50));
            Ok(())
        })
        .unwrap();

        assert_eq!(taken(), MOST_WAITING + 1);
    }

    #[test]
    fn a_client_that_leaves_lets_go_though_nobody_serves_what_it_said_before() {
        let button = Switch::Button(Button::Left);
        let request = Message::KeyframeRequest;
        let unserved = std::iter::repeat_with(|| message(&request)).take(MOST_WAITING);
        let mut client = ScriptedPeer::saying(unserved.chain([
            message(&Message::Input(Input::Down(button))),
            Received::Ended,
        ]));
        let desktop = PlayedDesktop::default();
        let control = Control::over(&desktop, Box::new(desktop.clone()), Pads::none());

        let done = listening_to(&mut client, control, |_unserved| {
            let deadline = Instant::now() + PATIENCE;
            while desktop.done().len() < 2 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            Ok(desktop.done())
        })
        .unwrap();

        assert_eq!(done, [Action::Press(button), Action::Release(button)]);
    }

    #[test]
    fn a_client_goes_to_no_other_display_once_the_desktop_has_ended_its_control() {
        /// A desktop that takes no input any more.
        struct Over;
        impl Injector for Over {
            fn inject(&mut self, _action: Action) -> Result<bool, InputError> {
                Err(InputError::Ended)
            }
        }
        let next_display = || message(&Message::Input(Input::NextDisplay));
        let mut client = ScriptedPeer::saying([
            next_display(),
            message(&Message::Input(Input::Down(Switch::Button(Button::Left)))),
            next_display(),
            message(&Message::KeyframeRequest),
        ]);
        let control = Control::over(&PlayedDesktop::default(), Box::new(Over), Pads::none());

        listening_to(&mut client, control, |said| {
            assert_eq!(next(said)?, Heard::NextDisplay);
            assert_eq!(next(said)?, Heard::ControlEnded);
            assert_eq!(next(said)?, Heard::KeyframeRequest);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_client_that_goes_on_asking_does_not_stretch_the_wait_for_its_leaving() {
        let request = Message::KeyframeRequest;
        let mut client =
            ScriptedPeer::saying(std::iter::repeat_with(|| message(&request)).take(10));
        let wait = Duration::from_millis(50);

        let (left, waited) = listening_to(&mut client, None, |said| {
            let started = Instant::now();
            let left = said.that_it_left_by(started + wait);
            Ok((left, started.elapsed()))
        })
        .unwrap();

        assert!(!left);
        assert!(waited >= wait, "gave up after {waited:?}");
    }

    #[test]
    fn a_thread_that_panics_while_it_listens_takes_the_stream_down() {
        struct Broken;
        impl MessageReceiver for Broken {
            fn recv(&mut self, _timeout: Duration) -> Result<Received, TransportError> {
                panic!("broken on purpose");
            }
        }

        let outcome = std::panic::catch_unwind(|| {
            listening_to(&mut Broken, None, |said| next(said).map(drop))
        });

        assert!(outcome.is_err(), "the panic went unnoticed: {outcome:?}");
    }

    /// A client that holds a button down, says `then`, and is asked to leave
    /// while the thread that serves it waits for something else. Returns
    /// what was done on the desktop.
    fn done_for_one_asked_to_leave(then: impl IntoIterator<Item = Message>) -> Vec<Action> {
        let press = Message::Input(Input::Down(Switch::Button(Button::Left)));
        let said = std::iter::once(press).chain(then);
        let mut client = ScriptedPeer::saying(said.map(|said| message(&said)));
        let desktop = PlayedDesktop::default();
        let control = Control::over(&desktop, Box::new(desktop.clone()), Pads::none());
        let (stop, evicted) = (StopSignal::new(), StopSignal::new());
        let until = Until {
            stop: &stop,
            evicted: &evicted,
        };
        while_listening_to(&mut client, control, until, |_unserved| {
            assert_eq!(done_on(&desktop, 1).len(), 1);
            evicted.request();
            Ok(done_on(&desktop, 2))
        })
        .unwrap()
    }

    #[test]
    fn a_client_that_is_to_leave_lets_go_though_nobody_serves_what_it_said() {
        let button = Switch::Button(Button::Left);
        let requests = std::iter::repeat_n(Message::KeyframeRequest, 2 * MOST_WAITING);

        for done in [
            done_for_one_asked_to_leave([]),
            done_for_one_asked_to_leave(requests),
        ] {
            assert_eq!(done, [Action::Press(button), Action::Release(button)]);
        }
    }

    #[test]
    fn what_the_user_does_of_a_client_that_is_to_leave_is_not_done_and_no_error() {
        let button = Switch::Button(Button::Left);
        let desktop = PlayedDesktop::default();
        let control = Control::over(&desktop, Box::new(desktop.clone()), Pads::none());
        let mut client = ScriptedPeer::saying([
            message(&Message::Input(Input::Down(button))),
            message(&Message::KeyframeRequest),
        ]);
        let (stop, evicted) = (StopSignal::new(), StopSignal::new());
        stop.request();
        let until = Until {
            stop: &stop,
            evicted: &evicted,
        };

        let heard = while_listening_to(&mut client, control, until, next).unwrap();

        assert_eq!(heard, Heard::KeyframeRequest);
        assert_eq!(desktop.done(), []);
    }
}
