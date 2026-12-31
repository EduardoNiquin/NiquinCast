//! When to hand a frame to a window that waits for the display: as late
//! as it can be and still reach the screen at the next refresh, so that
//! it is the newest frame there is by then.
//!
//! How late that is depends on how long the frame takes to draw and on how
//! long before a refresh the system wants it. Both are learned from the
//! frames before it (ADR 0077).

mod drawing;
mod extra;
mod margin;
mod refreshes;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use self::drawing::Drawing;
use self::margin::Margin;
pub(super) use self::refreshes::Refreshes;
use crate::Shown;

/// How many frames handed over are remembered until they are shown at most.
const HANDED_AT_MOST: usize = 8;

/// How many frames in a row are late before they are taken to wait behind one
/// another, and one refresh is left out.
const WAITING: u32 = 2;

/// How many are before it is taken that the system goes another way about it
/// than what was learned of it.
const LATE_AT_MOST: u32 = 3;

/// Names the moments to hand frames over, and learns from what became of
/// those that were.
#[derive(Debug, Default)]
pub(super) struct Handovers {
    drawing: Drawing,
    margin: Margin,
    /// The moment named last, until a frame comes.
    named: Option<Named>,
    /// The frames not known to be shown yet, oldest first.
    handed: VecDeque<Handed>,
    /// Frames in a row that were late.
    late: u32,
    /// The last frame handed over when one was found to be late. What became
    /// of those up to it was settled before anything was done about it.
    settled: u64,
    /// The refresh the last frame was for, or what was shown instead of one.
    taken: Option<Instant>,
    /// The moment after which refreshes are for a frame again.
    left_out_until: Option<Instant>,
}

/// Whether a window may be painted again now for something else than a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Repaint {
    /// It is not known when the display refreshes, or nobody asks for the
    /// moment to hand a frame over.
    AnyTime,
    /// A frame may still come for the next refresh, or was handed over for it.
    NotNow,
    /// None came for it.
    Now,
}

/// A moment to hand a frame over, and the refresh it is for.
#[derive(Debug, Clone, Copy)]
struct Named {
    handover: Instant,
    refresh: Instant,
}

/// A frame that was handed over.
#[derive(Debug, Clone, Copy)]
struct Handed {
    /// Its count among the frames of the renderer.
    frame: u64,
    named: Named,
    /// When the system had it.
    at: Instant,
}

impl Handovers {
    /// The latest moment, from `now` on, at which a frame can be handed
    /// over and still be shown at the next refresh it can make. None where
    /// it is not known when the display refreshes.
    ///
    /// At most a refresh before it: a frame handed over earlier would wait
    /// in the system for the one before it. And no refresh is named for two
    /// frames, as it would be when the second is given less than the first:
    /// the system would show one of them at most.
    pub(super) fn next(&mut self, now: Instant, refreshes: Refreshes) -> Option<Instant> {
        self.named = None;
        if !refreshes.are_known_at(now) {
            return None;
        }
        let every = refreshes.every();
        let ahead = self.drawing.allowance(every) + self.margin.given(self.most(every));
        let free = self.taken.map(|taken| taken + every / 2);
        let soonest = now
            .checked_add(ahead)?
            .max(free.unwrap_or(now))
            .max(self.left_out_until.unwrap_or(now));
        let refresh = refreshes.first_after(soonest)?;
        let handover = refresh.checked_sub(ahead)?;
        self.named = Some(Named { handover, refresh });
        Some(handover)
    }

    /// The most a frame can be given before a refresh, beside what is allowed
    /// for drawing it: `every` in all, which is how long a refresh lasts.
    fn most(&self, every: Duration) -> Duration {
        every.saturating_sub(self.drawing.allowance(every))
    }

    /// Whether the window may be painted again at `now` without a frame: once
    /// the moment that was named has passed and nobody handed one over.
    pub(super) fn repaint(&self, now: Instant) -> Repaint {
        match (self.named, self.taken) {
            (Some(named), _) if now >= named.handover => Repaint::Now,
            (Some(_), _) => Repaint::NotNow,
            (None, Some(taken)) if now < taken => Repaint::NotNow,
            (None, _) => Repaint::AnyTime,
        }
    }

    /// Takes note that the window was painted again without a frame, or has
    /// another title, which is what the refresh shows that was named.
    pub(super) fn painted(&mut self) {
        if let Some(named) = self.named.take() {
            self.taken = Some(named.refresh);
        }
    }

    /// Takes note that the system had the `frame`-th frame at `at`, which was
    /// drawn from the moment named last on, if one was.
    pub(super) fn handed_over(&mut self, frame: u64, at: Instant) {
        let Some(named) = self.named.take() else {
            return;
        };
        self.taken = Some(named.refresh);
        if self.handed.len() == HANDED_AT_MOST {
            self.handed.pop_front();
        }
        self.handed.push_back(Handed { frame, named, at });
    }

    /// Takes note of the newest frame that is known to have reached the
    /// screen, and learns from it.
    pub(super) fn reached(&mut self, shown: Shown, refreshes: Refreshes) {
        while let Some(&handed) = self.handed.front() {
            if handed.frame > shown.frame {
                break;
            }
            self.handed.pop_front();
            if handed.frame == shown.frame && handed.frame > self.settled {
                self.learn(handed, shown.at, refreshes);
            }
        }
    }

    /// Learns from a frame that was `handed` over and shown at `shown`.
    fn learn(&mut self, handed: Handed, shown: Instant, refreshes: Refreshes) {
        let every = refreshes.every();
        let after = refreshes.between(handed.named.refresh, shown);
        if self.margin.usual().is_some_and(|usual| after > usual) {
            self.late += 1;
            let last = self.handed.back().unwrap_or(&handed);
            self.settled = last.frame;
            if self.late >= WAITING {
                // One that missed its refresh was still waiting when the next
                // came, which then waited in its turn, and so they would go
                // on, each a refresh late. Without a frame for one refresh,
                // the system takes what waits.
                let taken = refreshes.first_after(last.at);
                self.left_out_until = taken.map(|taken| taken + every * 3 / 2);
            }
            if self.late == LATE_AT_MOST {
                self.late = 0;
                self.margin = self.margin.after_trouble();
                return;
            }
        } else {
            self.late = 0;
        }

        if self.late < WAITING {
            // A thread that woke late counts too: it takes as much time.
            let took = handed.at.saturating_duration_since(handed.named.handover);
            self.drawing.drew(took);
        }
        if let Some(first) = refreshes.first_after(handed.at) {
            let margin = first.saturating_duration_since(handed.at);
            let later = refreshes.between(first, shown);
            self.margin.learn(margin, later, self.most(every));
        }
    }
}

#[cfg(test)]
mod tests;
