# 0049. The window over the whole display

- Status: accepted; refined by 0048 (the keys of the system reach the host,
  and no key of a chord does), 0051 (a notice in the middle of the
  window), 0053 (the window is painted again for a pointer too) and 0083 (at
  which moment)
- Date: 2026-12-28
- Refines: 0010 (the size of the window), 0022 (a picture shown that is no
  frame), 0032 (what full screen takes out of `screen`), 0034 (which
  frames say how long drawing takes) and 0047 (what a window does for a
  host it controls)

## Context

The window opened at 1280 by 720 whatever the stream, could not cover the
display, and said how the stream was doing in its title bar alone, which a
window in full screen does not have.

Full screen is also about latency. On the user's laptop (Windows 11, Iris
Xe, 60 Hz), in a window and with `--no-vsync`, a stream of a 1440p desktop
took 42.1 ms in the median second, and 26.7 ms of them were `screen`: one
to two refreshes in the desktop's composition, after the client had done
its part. Windows can hand the pictures of a window that covers its display
to the display itself (independent flip), and that wait is then gone. It
decides so by itself, for a swap chain of the flip model whose pictures are
as large as the display, in a window with nothing over it.

## Decision

**The window takes the size of the stream, once**

- When the first frame has arrived: one pixel of the screen for each of the
  picture, or the largest size of its shape that fits, without the bars of
  the desktop and the frame of the window. After that its size is the
  user's.
- Sizes are asked for in the units of the desktop, so the pixels are
  divided by how many there are to a unit. Where that is no whole number
  the window may be a pixel off, and the picture is scaled by it.
- A window that covers its display, or is maximized, has no size of its own
  to give. It takes that of the stream when it no longer does.

**Full screen is a window without a frame, as large as the display**

- Never another mode of the display. `--full-screen` starts in it.
- Read in the sources of SDL 3.4.22 for what could keep Windows from
  independent flip, and nothing was found:
  - the window has the style of a plain popup. It is layered only if it was
    made see-through or its opacity set, and topmost only if asked to be:
    this client does neither. It is taken out of rounded corners;
  - the swap chain is resized to the window (`ResizeBuffers`), whose size
    is that of the display in its own pixels: SDL makes the process aware
    of the scale of each display. It stays in the flip model
    (`DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL`), and is never given the display
    for itself (`SetFullscreenState`), so its statistics go on;
  - a picture of another shape or size is scaled, with its black bars, into
    a buffer of the display's size, and the report is drawn into the same
    one. There is no second window and no second plane.
- **Nothing is changed in how frames queue.** SDL's swap chain has two
  buffers, and SDL sets the device to one frame ahead at most
  (`IDXGIDevice1::SetMaximumFrameLatency(1)`), the least there is. It asks
  for no waitable object, which a swap chain has from its making or never.
  One would say when the display takes the next frame; the statistics of
  [ADR 0034](0034-the-newest-frame-just-before-each-refresh.md) already
  date the refreshes. It would need a swap chain of our own.

**Keys with Ctrl, Alt and Shift held are the client's**

- F switches full screen, S the report, Q closes the client. They go by the
  place of the key and not by its letter, so that they work on any layout.
- What a key asks for is a type of its own (`Command`), without a window,
  so that whoever sends keys to the host can ask it which to leave out.

**The keys of the system are taken in full screen alone**

- Alt+Tab and the Windows key go to the client while it covers the display,
  has the focus and controls its host. In a window beside others they are
  how the user leaves it.
- The renderer is told that the window controls the host
  (`Renderer::controls_host`), in place of `hide_pointer`. What follows
  from it, a hidden pointer and these keys, is for the renderer to know.

**The report over the picture**

- The caption, drawn in the top left corner in SDL's own font, on a black
  that lets a third of the picture through. A dot of the font is a whole
  number of pixels, one and a half times the scale of the desktop, rounded.
  No library is added. It is hidden until asked for, with S or `--report`,
  and the title bar goes on saying it.
- It is drawn with each frame, in the time that drawing takes. One that
  changes waits 100 ms for a frame to be drawn with, and only then has the
  window painted again: a picture shown for its sake alone can take the
  refresh of a frame that comes right behind it.

**A window painted again is not a frame**

- It was not counted before and is not now: the frames counted are those
  of the stream, on both sides of `Renderer::on_screen`. The system numbers
  that picture too, and the numbers of the frames around it stay right. A
  frame it replaces before the system was asked is not dated.
- It did have a fault. The frame after it can wait in `present` for the
  display to take that picture, and that wait counted as drawing: the next
  eight frames were handed over up to a refresh early. That frame no longer
  says how long drawing takes.

## Consequences

- What full screen gains on the laptop is not measured yet. If Windows
  takes the window past the composition, `screen` should fall from one or
  two refreshes to about the margin of ADR 0034, and with `--no-vsync` to
  nothing, where the screen may tear. That would be some 25 of the 42 ms.
  `screen` in the report shows whether it happened.
- In a window the wait stays. Whether a swap chain of our own shortens it
  there is in the roadmap.
- Until the keyboard is sent to the host, the keys of the system reach
  nobody in full screen. The chords are the way out.
- On Wayland a program is not told how much of the display the desktop's
  bars and the window's frame take, nor may it say where its window goes:
  a picture as large as the display opens a window as large as it.
- The tests run on SDL's window in memory. On Windows CI one checks that in
  full screen the buffers are as large as the display, the model is flip,
  the display is not taken, one frame at most waits and frames are still
  numbered. Whether Windows then skips the composition is seen only on a
  real display.
