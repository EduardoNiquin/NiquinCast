# 0032. The display in the measured latency

- Status: accepted; refined by 0034 (the refreshes it learns of pace the
  window), 0049 (full screen, without the desktop's composition) and 0077
  (`screen` told in two parts, and Wayland asked too)
- Date: 2026-12-21
- Refines: 0015 (measured latency: where a frame's way ends), 0022
  (presentation paced to the display: the wait for the refresh that shows
  a frame)

## Context

[ADR 0015](0015-measured-latency.md) measures a frame from the moment the
desktop of its host hands it over until the renderer of its client has
taken it. Since [ADR 0022](0022-presentation-paced-to-the-display.md) the
window waits for the display: after `present` returns, a frame still waits
for the refresh that shows it, up to one and half of one on average, more
where the desktop composes the window. None of that was in the report, and
latency comes first in this product.

What each end can know is up to its system, as far as the libraries the
program uses let it ask.

**The client, on Windows.** SDL draws with Direct3D 11 into a swap chain
of the flip model (`DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL`, two buffers, SDL
3.4.22) and hands it out (`SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER`).
Such a swap chain keeps statistics also for a window
(`IDXGISwapChain::GetFrameStatistics`): the number of the last frame it
showed (`PresentCount`, the number `GetLastPresentCount` gave that frame
when it was presented), the refresh that showed it
(`PresentRefreshCount`), and a refresh whose time it knows
(`SyncRefreshCount`, `SyncQPCTime`), on the counter that `Instant` reads
on Windows. Microsoft warns that they are not reliable with several
monitors or with other programs in full screen, and that on some cards
they lag. SDL makes the swap chain without a waitable object, so that
way of learning of a refresh is closed.

**The client, elsewhere.** SDL draws with OpenGL or Vulkan and says
nothing about when its frames reach the screen. Wayland has a protocol for
it (`wp_presentation`) that SDL does not use; X11 has an extension of
OpenGL for it. Reaching either means talking to the display server
alongside SDL.

**The host.** The capturer stamps a frame when PipeWire hands it over.
KWin writes into the header of each buffer the time of the refresh of its
own at which it recorded the picture: the picture was composed by then.
Nothing in what a desktop hands over says when the picture was on the
host's own screen, and nothing needs to: the way of a stream parts from
the way to that screen where the desktop composes the picture, and the
viewer looks at the client's screen. What the host's screen adds is not
part of what the viewer waits for.

## Decision

**A renderer says when its frames reached the screen, if its system says**

- `Renderer::on_screen` gives the newest frame the system said reached
  the screen, by its count among the frames presented, and when the
  refresh that began to show it came. Or it says that the system does not
  say (`OnScreen::Untold`), which is what a renderer is unless it says
  otherwise: the null renderer, and SDL's window outside Windows.
- SDL's window on Windows numbers each frame it presents by
  `GetLastPresentCount`, and asks for the statistics whenever it is asked.
  A frame shown at a refresh before the one timed is dated back by the
  length of a refresh, which two timed refreshes give. A frame the system
  replaced before it was asked, or that it showed before the length of a
  refresh was known, is not dated.
- A system that goes 120 frames without dating one is taken to say
  nothing: a window that is hidden shows nothing, and a system whose
  numbers do not match what it says would otherwise leave every frame
  unmeasured. It is taken to say again once it dates a frame.

**A frame is measured once its way is over**

- The client keeps up to 8 frames it presented until the renderer says
  when they reached the screen. A frame it dates is measured to that
  refresh. Where the system does not say, a frame is measured as before,
  when the renderer has taken it.
- A frame the system does not date counts as shown, and is not measured:
  measured without the time it took to the screen, it would make the
  latency look shorter than it was.

**The stage is `screen`**

- From the moment the renderer had taken a frame until the refresh that
  began to show it: `screen` in the caption, after `show`; `screen_ms` in
  the log; `client.latency.screen` in the metrics. It counts in the
  latency of the frame.
- It is absent where the system does not say, as the latency is before
  the clocks of host and client are related: a caption without it is the
  latency until the renderer had the frame.
- With `--no-vsync` it is measured the same way. Where a frame goes to the
  screen at once, torn, the refresh that showed it began before the frame
  was handed over, and the stage is nothing.

**Nothing is built on the host**: the host's screen is not on the way of
the stream. KWin's time in the header of a buffer would date a picture a
little earlier than the capturer does, by the time PipeWire takes to hand
it over; that belongs to the capturer, which zero-copy capture is
rewriting now, and is in the roadmap.

Not chosen:

- **A waitable swap chain**, or a wait for the refresh on the output
  (`IDXGIOutput::WaitForVBlank`): either says when a refresh comes, not
  when a given frame was shown, and SDL makes no waitable swap chain.
- **The time of the screen as a constant** (half a refresh, or one): it
  would be a guess, and differs between a composed window and one that
  goes to the screen directly.
- **A display server client of our own on Linux**, beside SDL's, for
  `wp_presentation`: the Linux client is M4's.

## Consequences

- On Windows the latency of a frame runs to the refresh that began to show
  it, from the top of the picture. A display takes a refresh more to draw
  its picture to the bottom, and adds what its panel takes; neither is
  measured.
- Frames are measured a refresh or two after they were presented, in the
  window of the report when that happens.
- Where the desktop composes the window, the refresh that showed a frame
  is the one at which the composed picture reached the screen, so the
  composition is in `screen`.
- On Linux, and with the null renderer, nothing changes: the caption has
  no `screen`.
- The tests check, without a display, how statistics become a refresh of
  a frame, how the client measures what it is told, and that SDL's window
  in memory says nothing. On Windows CI they check that the swap chain
  numbers the frames it presents. Whether the statistics say anything on a
  real card, and what `screen` reads, is checked on the laptop.
