# 0011. Screen capture on Linux

- Status: accepted; refined by 0012 (the buffers asked for, and the end of
  a stream), 0031 (pictures on the graphics card), 0051 (a client waits
  for the user's answer, and is told if there is none), 0053 (the pointer
  beside the picture), 0057 (the screen of Windows), 0075 (for which
  program a desktop remembers the answer) and 0079 (the desktop asks again
  when its user wants that)
- Date: 2026-12-16
- Refines: 0001 (technology stack), 0007 (bounded waits), 0009 (native
  backends)

## Context

The host streamed a test pattern. [ADR 0001](0001-technology-stack.md)
chose the desktop portal with PipeWire for the real thing, which on Wayland
is the only way a program is given the screen: the program asks the portal,
the desktop asks its user, and what the user picks arrives as a PipeWire
stream.

That source differs from the test pattern in ways the pipeline had to learn:

- It sends a picture when the screen changes, not at a fixed rate. A screen
  that stands still sends nothing, for as long as it stands still.
- Its user has to agree, in a dialog, and can take the agreement back.
- It exists on one platform, and an app may not name platforms.

## Decision

**Capturing has a time limit**

- `Capturer::next_frame` takes a timeout and reports a frame, that the time
  ran out, or that the source ended. This closes what
  [ADR 0007](0007-bounded-waits-and-stopping.md) left open.
- The host waits at most 50 ms for a frame, and looks at its stop signal and
  at its client after every wait, with or without a frame.

**One way to open the screen, on every platform**

- `cast_capture::backend::screen` opens the capturer of this machine's
  screen with the backend the system has, or says that this build has none.
  Apps call it; the platform is named only inside `backend/`.
- The host streams the screen unless it is started with `--test-pattern`.

**The portal, once per stream**

- The backend asks for one screen, with the pointer drawn into it.
- The desktop's answer comes with a token that makes it answer the same way
  the next time without asking. The token is kept in a file among the
  application's data, and replaced by the new one each answer brings.
- The host opens the screen once when it starts, which is when its user is
  asked, and again for every stream. With the token that takes about 10 ms
  and shows nothing.
- A capturer kept for the whole life of the host was not chosen. It would
  capture while nobody watches, and its timestamps would not start with the
  stream.

**Frames in system memory**

- Only memory buffers are negotiated, not buffers of the graphics card.
  Each picture is copied once, out of the memory PipeWire lends, into a
  frame. Capture without that copy belongs to a later milestone.
- The backend asks for BGRx and BGRA, which is what a desktop draws in, so
  no pixel is converted. `cast-frame` gains `Bgrx8` for the first.
- A frame is stamped with the time since the first picture arrived, by this
  machine's clock.

**Threads**

- PipeWire calls back on a thread that runs its loop. Between that thread
  and the pipeline only the newest frame waits, for the reason given in
  [ADR 0010](0010-client-threads.md).
- A second thread carries the conversation with the portal, over a
  connection of its own. The one the bindings share between all their users
  stops answering when the runtime that first used it is gone.

**How a capture ends**

- When the desktop ends the session, which is what its user stopping the
  share does, the capturer reports that the source ended and the host ends
  the stream in an orderly way.
- A user who says no is reported as that, not as a failure of the backend.

**Tests**

- What can run without PipeWire is tested as always: turning a buffer into
  a frame, the place where frames wait, and the memory of the token.
- One test follows a real PipeWire node, without the portal. It is ignored
  unless asked for, because a test cannot bring such a node along.
- The dialog and the stream of a real screen are checked by hand.

## Consequences

- Stopping the host no longer waits for a frame, and a client that leaves
  is noticed while the screen stands still.
- With the raw codec a screen of 2560 by 1440 is 15 MB a frame. On the
  machine it was tried on about 20 frames a second reach a client on the
  same machine, and the rest are skipped. Useful rates come with the
  encoder.
- Building the host on Linux needs the development package of PipeWire and
  `clang`, with which the bindings are generated.
- On Windows the host has no screen to stream yet: it says so and offers
  the test pattern.
- If the token is lost, the desktop asks again when the next client
  connects, and that client gives up after five seconds without a greeting.
- While a capturer waits for the user's answer it does not look at the stop
  signal. A second interrupt is the way out.
- Stopping the share from the desktop's own controls has not been tried by
  hand yet. It is in the roadmap.
