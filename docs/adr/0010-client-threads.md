# 0010. The client presents on the thread that runs it

- Status: accepted; refined by 0012 (a panic, and a window that is closed),
  0014 (what the receiving thread does when a frame is missing), 0017 (a
  device the two threads share), 0022 (presentation paced to the display),
  0025 (a receiving thread that falls behind), 0034 (the newest frame taken
  just before each refresh), 0047 (a third thread, which sends where the user
  points), 0048 (and all else they do), 0049 (the size of the window, and full
  screen), 0054 (and how they hold their gamepads) and 0076 (the thread that
  presents outlives a connection that is lost)
- Date: 2026-12-16
- Refines: 0002 (synchronous layer traits), 0007 (stopping a pipeline)

## Context

[ADR 0002](0002-synchronous-layer-traits.md) made every stage `Send` and
ran a pipeline on the thread that calls `run`. A window does not fit:

- A window belongs to the thread that made it, and what happens to it is
  told to that thread only. On Windows and macOS that is in practice the
  first thread of the program. SDL's types cannot change threads.
- A window has to be attended to many times a second, whether frames arrive
  or not. One that is not stops answering its user, and the system takes
  its program for a hung one.
- The client received, decoded and presented in one loop. The renderer was
  reached only when a frame arrived, and a renderer that took long delayed
  the next receive.

## Decision

**The renderer stays on one thread**

- `Renderer` is no longer `Send`. A renderer is used on the thread that
  made it. Every other stage is still `Send`.
- A renderer is attended to between frames (`Renderer::attend`), and says
  whether its surface is still open.

**The client runs on two threads**

- `ClientPipeline::run` presents on the thread that calls it. A second
  thread, which `run` starts and joins, greets the host, receives and
  decodes.
- An app with a window builds the renderer on its first thread and calls
  `run` there. The app still has no loop of its own.
- While no frame arrives, the presenting thread attends to the renderer
  every 10 ms.

**Only the newest frame waits**

- The two threads meet in a slot that holds one frame. A frame that arrives
  while another still waits there replaces it.
- A queue was not chosen: a renderer that falls behind would turn it into
  delay that grows, and a frame shown late is worse than one not shown.
- A replaced frame counts as skipped (`frames_skipped`), apart from the
  frames that never arrived (`frames_lost`). Every frame is still decoded:
  later frames may depend on it.

**How a stream ends on the client**

- The host closes the connection, somebody asks the pipeline to stop, or
  the user closes the window. In the last two cases the client closes the
  connection in an orderly way.
- When the renderer fails, the other thread is told to leave, which it does
  in order, and `run` returns the failure of the renderer.

**The window**

- A frame is shown as soon as it is presented, without waiting for the
  display to refresh. Waiting costs up to one refresh per frame; not
  waiting lets a screen tear where the system allows it.
- The picture keeps its shape and is centered, with black around it.
- SDL leaves signals alone: what an interrupt does is for the program to
  say ([ADR 0007](0007-bounded-waits-and-stopping.md)).

Not chosen:

- **A thread of its own for the window, inside the backend.** The pipeline
  could stay on any thread, but it only works where a window may live away
  from the first thread, which is not everywhere.
- **The app runs the window and takes frames from the pipeline.** The loop
  that joins receiving to presenting would live in every app.

## Consequences

- A window answers its user while no frame arrives, and a slow renderer
  no longer delays receiving.
- A `ClientPipeline` cannot change threads: it is built on the thread that
  runs it.
- Which frames a client presents depends on how fast its renderer is. A
  test that says which ones sends a frame only after the one before it was
  presented.
- The window opens at a fixed size, has no full-screen mode and never waits
  for the display. All three are in the roadmap.
- When decoding moves to the graphics card, the frame that crosses between
  the threads will be a resource of that card, and the decoder and the
  renderer will have to share it.
- Input will come from the same window. `attend` is where its events are
  read today, and it discards all but the ones about the window itself.
