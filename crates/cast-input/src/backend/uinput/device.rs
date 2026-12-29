//! One gamepad made up through uinput.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cast_frame::{Pad, Rumble};
use evdev::uinput::VirtualDevice;
use evdev::{
    AttributeSet, EventSummary, FFEffectCode, FFEffectData, FFEffectKind, InputEvent, UInputCode,
};
use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
use rustix::io::retry_on_intr;

use super::effects::{self, Effect, Effects};
use super::xbox;

/// A gamepad that is plugged in until this is dropped.
pub(super) struct Device {
    made: Arc<Mutex<VirtualDevice>>,
    /// Written to when the thread that answers is to end.
    over: Arc<OwnedFd>,
    answering: Option<JoinHandle<()>>,
}

impl Device {
    /// Plugs in a gamepad at rest. `on_rumble` is told how strongly it is to
    /// rumble from then on, each time that changes.
    pub(super) fn plugged_in(on_rumble: impl Fn(Rumble) + Send + 'static) -> io::Result<Self> {
        let mut builder = VirtualDevice::builder()?
            .name(xbox::NAME)
            .input_id(xbox::id())
            .with_keys(&xbox::keys().collect::<AttributeSet<_>>())?
            .with_ff(&AttributeSet::from_iter([FFEffectCode::FF_RUMBLE]))?
            .with_ff_effects_max(effects::MOST);
        for axis in xbox::axes() {
            builder = builder.with_absolute_axis(&axis)?;
        }
        // Made before the device, which has to be answered for from the
        // moment it is there.
        let over = Arc::new(eventfd(0, EventfdFlags::CLOEXEC)?);
        let made = builder.build()?;
        let readable = made.as_fd().try_clone_to_owned()?;
        let made = Arc::new(Mutex::new(made));
        let answering = thread::Builder::new()
            .name("cast-rumble".to_owned())
            .spawn({
                let (made, over) = (Arc::clone(&made), Arc::clone(&over));
                move || {
                    if let Err(error) = answer(&made, readable.as_fd(), over.as_fd(), on_rumble) {
                        tracing::warn!(%error, "a gamepad no longer rumbles");
                    }
                }
            })?;
        Ok(Self {
            made,
            over,
            answering: Some(answering),
        })
    }

    /// Has it held as `pad` says.
    pub(super) fn hold(&self, pad: Pad) -> io::Result<()> {
        now(&self.made).emit(&xbox::events(pad))
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // Fails only if it was written to more often than it can count.
        let _ = rustix::io::write(&self.over, &1_u64.to_ne_bytes());
        if let Some(answering) = self.answering.take() {
            // A panic there has been logged, and leaves nothing to undo.
            // The kernel answers a game that waits by itself once the
            // device is closed.
            let _ = answering.join();
        }
    }
}

/// The device, which the thread that writes to it and the one that answers
/// share: neither keeps it for longer than a call into the kernel.
fn now(made: &Mutex<VirtualDevice>) -> MutexGuard<'_, VirtualDevice> {
    made.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Answers the games that have the device `made` rumble, and tells
/// `on_rumble` how strongly it does, until `over` is written to. `readable`
/// is another handle of the device, to wait for games by.
fn answer(
    made: &Mutex<VirtualDevice>,
    readable: BorrowedFd<'_>,
    over: BorrowedFd<'_>,
    on_rumble: impl Fn(Rumble),
) -> io::Result<()> {
    let mut effects = Effects::default();
    let mut told = Rumble::default();
    loop {
        let wait = effects
            .change_after(Instant::now())
            .map(|change| change.saturating_duration_since(Instant::now()));
        let mut ready = [
            PollFd::new(&readable, PollFlags::IN),
            PollFd::new(&over, PollFlags::IN),
        ];
        wait_for(&mut ready, wait)?;
        let [games, over] = ready.map(|ready| ready.revents().contains(PollFlags::IN));
        if over {
            return Ok(());
        }
        if games {
            // Read only when there is something: a wait here would keep the
            // device from the thread that holds the gamepad.
            let mut made = now(made);
            let asked: Vec<_> = made.fetch_events()?.collect();
            for event in asked {
                // One that cannot be answered has given up, and the next
                // game is to be answered all the same.
                if let Err(error) = serve(&mut made, event, &mut effects) {
                    tracing::debug!(%error, "what a game asked of a gamepad was not answered");
                }
            }
        }
        let rumble = effects.rumble(Instant::now());
        if rumble != told {
            told = rumble;
            on_rumble(rumble);
        }
    }
}

/// Waits until one of `ready` is, for no longer than `wait` if there is one.
fn wait_for(ready: &mut [PollFd<'_>], wait: Option<Duration>) -> io::Result<()> {
    let wait = wait.and_then(|wait| Timespec::try_from(wait).ok());
    retry_on_intr(|| poll(ready, wait.as_ref()))?;
    Ok(())
}

/// Does what a game asks of the device `made` by `event`, and answers if it
/// waits for that.
fn serve(made: &mut VirtualDevice, event: InputEvent, effects: &mut Effects) -> io::Result<()> {
    match event.destructure() {
        EventSummary::UInput(request, UInputCode::UI_FF_UPLOAD, _) => {
            // Answered when it is dropped.
            let upload = made.process_ff_upload(request)?;
            if let (Ok(id), Some(effect)) =
                (u16::try_from(upload.effect_id()), effect(upload.effect()))
            {
                effects.put(id, effect, Instant::now());
            }
        }
        EventSummary::UInput(request, UInputCode::UI_FF_ERASE, _) => {
            let erasure = made.process_ff_erase(request)?;
            if let Ok(id) = u16::try_from(erasure.effect_id()) {
                effects.erase(id);
            }
        }
        EventSummary::ForceFeedback(_, FFEffectCode(id), times) => {
            effects.play(id, times, Instant::now());
        }
        _ => {}
    }
    Ok(())
}

/// The effect a game means by `data`, if it is a rumble. The kernel lets no
/// other through to a device that has only this.
fn effect(data: FFEffectData) -> Option<Effect> {
    let FFEffectKind::Rumble {
        strong_magnitude: strong,
        weak_magnitude: weak,
    } = data.kind
    else {
        return None;
    };
    Some(Effect {
        rumble: Rumble { strong, weak },
        delay: Duration::from_millis(data.replay.delay.into()),
        length: Duration::from_millis(data.replay.length.into()),
    })
}

#[cfg(test)]
mod tests;
