# 0022. Presentation paced to the display

- Status: accepted; refined by 0032 (the wait for the refresh that shows
  a frame, measured where the system says), 0034 (the newest frame just
  before each refresh), 0049 (a window painted again without a frame) and
  0077 (SDL does not wait for the display where Wayland says when it
  refreshes)
- Date: 2026-12-21
- Refines: 0010 (client threads: the window), 0015 (measured latency: what
  `present` holds)

## Context

[ADR 0010](0010-client-threads.md) had the window show a frame the moment
it was presented, without waiting for the display to refresh, and left
waiting for later. A display reads its picture from top to bottom over a
whole refresh. A frame that replaces the picture halfway through shows its
top above the bottom of the frame before: the screen tears, along a line
that moves with every frame wherever the picture moves.

Whether it tears depends on the system, not on the program:

- On Windows, SDL draws with Direct3D 11 into a swap chain of two buffers,
  allowed to tear when it does not wait (`DXGI_PRESENT_ALLOW_TEARING`), and
  never more than one frame ahead of the card (`SetMaximumFrameLatency(1)`).
  A window the desktop composes does not tear; one that Windows lets go to
  the screen directly, because it covers the screen or the card has a plane
  of its own for it, does. The program is not told which.
- Wayland compositors never tear unless a program asks them to, and SDL
  does not ask. On X11 without a compositor a window may tear.

Latency comes first in this product, and the stream and the display keep
time apart: a 60 Hz stream may be shown on a 144 Hz display, or on a 60 Hz
one that is a little faster or slower than its host. Whatever the waiting
costs has to show in the latency the client reports, and it must not build
a queue: as the slot between the two threads already makes sure, only the
newest frame may wait.

## Decision

**The window waits for the display unless it is told not to**

- `Sdl3Renderer::open` takes a `Pacing`: `Display`, where SDL waits for the
  refresh before it shows a frame (vsync), or `Immediate`, as before.
- The client waits for the display by default. `--no-vsync` shows each
  frame at once.
- Nothing else changes. The renderer contract does not, because the
  pipeline does nothing different: it already presents on one thread, and
  a renderer that takes long is handed the newest frame when it is done,
  the others being skipped (`frames_skipped`) and never queued. A renderer
  that waits for the display is one that takes long.

**What a frame waits, compared with being shown at once**

Two waits, in refreshes of the display (16.7 ms at 60 Hz, 6.9 ms at
144 Hz):

- *For the frame before it to reach the screen.* `present` waits there,
  inside SDL, and the time counts in the `present` stage (`show` in the
  caption), from the moment the picture was decoded. Frames that arrive no
  faster than the display, evenly, find the frame before already shown, and
  wait nothing. Two frames ready within one refresh (a stream faster than
  its display, or a late frame followed by an early one) make the second
  wait for that refresh: up to one. A frame that is decoded while the
  thread already waits so waits for that wait to end and then for its own:
  up to two, and the frames between are skipped.
- *For the refresh that shows it.* Up to one refresh, half of one on
  average, after `present` has returned. It is not measured: what the
  display adds is a later step of M3. Where the desktop composes the window
  this wait was there before this step too, since the composition happens
  once a refresh; it is new only where the frame would have gone to the
  screen torn.

So a frame typically waits half a refresh more than a torn one, and none
of it in `show`; at worst three refreshes from its decoding to the screen,
two of them in `show`: 50 ms at 60 Hz, 21 ms at 144 Hz.

**Why waiting is the default**

- A torn picture is a fault that anyone sees, on every frame that moves.
  The program cannot tell whether its window would tear, so it cannot wait
  only where that is needed.
- The cost is bounded, it never builds into a queue, and the part of it
  that is the program's own is in the report for the user to judge. Whoever
  prefers the time has `--no-vsync`.

**Every wait is bounded**, as [ADR 0007](0007-bounded-waits-and-stopping.md)
requires: for the next refresh, or, where SDL has no display to wait for
or its renderer cannot wait, for as long as a refresh lasts, which SDL
then waits itself. On Wayland SDL gives up on the compositor after 50 ms.

Not chosen:

- **Taking the frame only once the display can show it.** The thread would
  wait for the refresh first and take the newest frame after it, so that
  no frame is held while a newer one arrives. SDL has no call that waits
  for the display without showing something, and the frame taken just
  after a refresh still waits a whole one for the next. It shortens only
  the worst case.
- **Showing the newest frame just before each refresh.** The least a frame
  can wait without tearing: half a refresh on average, and a stream as fast
  as its display never keeps a frame waiting behind another. It needs to
  know when each refresh comes and how long drawing takes, and nothing
  measures either yet. It is in the roadmap, with the step that brings the
  display into the measured latency.
- **A swap chain that keeps only the newest frame** (a mailbox, which the
  desktop gives a composed window that does not wait). SDL makes the swap
  chain of Direct3D 11 and offers no such mode; replacing its presentation
  would mean working around SDL's own state.
- **Waiting by default only on some systems.** The same system tears or not
  depending on the window; a choice by system would be wrong both ways.

## Consequences

- A client's picture is not torn unless its user asks for `--no-vsync`.
- `show` now includes waiting for the display. A stream as fast as its
  display can stay in a state where each frame finds the one before still
  waiting, and spends up to a refresh in `show`, until a late or a skipped
  frame ends it. Showing the newest frame just before each refresh removes
  that; see the roadmap.
- On Windows the wait happens inside Direct3D's `Present`, on the device
  the decoder shares ([ADR 0017](0017-decoding-on-the-graphics-card.md)).
  If Direct3D holds the device while it waits, decoding waits with it, and
  the `decode` stage grows. The report shows it; this has to be looked at
  on the laptop, with and without `--no-vsync`.
- While the thread waits for the display it does not attend to the window:
  for up to a refresh, or two, where it attended every 10 ms before. A
  window still answers its user well within the time that is felt.
- The tests check, without a display, that a window that waits shows at
  most one frame a refresh and one that does not shows them as fast as
  they come; SDL waits as long as a refresh there. Those of the client
  already showed that a renderer that takes long is handed the newest
  frame, and that its time counts in the latency. Whether a screen tears
  is checked by eye.
