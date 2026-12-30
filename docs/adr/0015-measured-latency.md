# 0015. Measured latency

- Status: accepted; refined by 0018 (the way of a frame, split in two),
  0022 (`present` includes waiting for the display), 0025 (`decode`
  includes the whole wait for the decoder), 0032 (a frame's way ends
  on the screen, where the system says when) and 0078 (a host says what
  became of the pictures of its screen)
- Date: 2026-12-16
- Refines: 0003 (wire format), 0004 (transport contract), 0010 (client
  threads), 0011 (screen capture on Linux)

## Context

The first stream between two machines was watched and looked right, and
nobody could say how late it was: the programs counted frames and bits and
nothing else. A frame is captured on one machine and shown on another, by
two clocks that have nothing to do with each other.

Measuring was step 7 of the roadmap, after hardware decoding on Windows. The
user moved it first: without numbers, nothing says what that step, or any
other, would gain.

## Decision

**The clock of a stream is the one of its capture source**

- A `Capturer` has an `epoch`: the moment the timestamps of its frames count
  from. The host reads the stream clock as the time since that epoch, so a
  frame's timestamp is its capture on a clock the host can read at any
  moment, also before the first frame.
- The alternative was a clock of the session's own, with every frame
  carrying the moment it was captured. It would have given each frame two
  times that differ by a constant.
- The synthetic capturer fixes its epoch when it is first asked for a frame
  or for the epoch, so that it owes no frames for the time a stream took to
  set up, and its timestamps stay exact.

**A frame says when it was captured and when it was sent** (protocol
version 7)

- Video gains `sent`: what the stream clock read when the host handed the
  frame to the transport. Between the two the frame was with its host;
  from `sent` to its arrival it was on the way.

**A client asks its host what the clock reads**

- `Ping` carries the client's own clock. `Pong` brings it back with two
  readings of the stream clock: when the ping arrived and when the answer
  left. The time between them is the host's and is taken out of the round
  trip; the way there is taken to be as long as the way back.
- A client asks when its stream starts and 500 ms after each answer, with
  one ping open at most. Both messages are reliable, so an answer always
  comes and nothing has to time out. Of its last 16 answers it goes by the
  one with the shortest round trip: that one can be off the least.
- QUIC has a round trip of its own. It is not used: a transport would have
  to expose it, a client that sends next to nothing has an old one, and it
  says nothing about clocks.

**A transport says when a message arrived**

- `Received::Message` carries the moment the message had arrived whole.
- Without it, a message "arrives" when a pipeline gets to it, and both are
  busy: a host waits for its source, up to a frame at a time, and a client
  decodes. On one machine, where the way takes no time, that made the round
  trip 4.9 ms and the way 2.6 ms. Taking the best of many answers did not
  help: pings every 500 ms and frames every 16.7 ms keep in step.
- With it the same run gives 0.1 ms and 0.2 ms.

**Latency is the sum of four stages**

| Stage | From | To |
|---|---|---|
| host | capture | handed to the transport |
| network | handed to the transport | arrived at the client |
| decode | arrived | its picture left the decoder |
| present | picture ready | the renderer had taken it |

- Waiting counts where it happens: a frame that waits for the decoder is in
  `decode`, one that waits to be shown in `present`.
- A decoder may give the picture of an earlier frame than the one it was
  just given. The client remembers the arrival of each frame it gave the
  decoder and finds the one a picture names by its timestamp, so a decoder
  that is a frame late shows as one frame more of `decode`.
- The host measures its own part in more detail: from capture until the
  pipeline had the frame, encoding, and sending.

**Each side reports once a second**

- As metrics (`client.latency` and its `.max`, `.host`, `.network`,
  `.decode`, `.present`; `client.round_trip`; the rates `client.fps`,
  `.bitrate`, `.skipped`, `.lost`; and `host.latency` with `.max`,
  `.capture`, `.encode`, `.send`), as one line of the log, and on the client
  as the caption of its renderer. The SDL renderer shows a caption in the
  title of its window.
- `client.fps` now counts frames shown. It counted frames decoded.
- The thread that presents closes the windows: it never waits for long. A
  window in which nothing moved is not logged, so a screen that stands
  still does not fill the log.
- Metrics are many and made for programs. The console leaves them out
  unless `CAST_LOG` asks for them; the file has them all.

## Consequences

- A stream can be read from another machine: the log file of each program
  has a line a second with every stage.
- What is measured starts when the desktop hands a picture to the host and
  ends when the renderer has taken it. What the two displays add is outside
  it.
- A way that is longer in one direction puts half the difference into
  `network`, with the sign of the longer side.
- A message arrives when the transport has read it. The QUIC backend reads a
  frame only once it has a place to keep it, so behind a client that takes
  nothing for long, arrivals are late too.
- `Received::Message` no longer compares by its bytes alone, and a
  `Capturer` has one more method to write.

## Measurements

Host and client on the development machine, test pattern at 1080p60, H.264
(the decoder of Fedora's FFmpeg is a frame late):

| | ms |
|---|---|
| host: until the pipeline has the frame | 1.8 |
| host: encode | 3.4 |
| host: send | 0.0 |
| network | 0.2 |
| decode, a frame late | 22.6 |
| present, without a window | 0.0 |
| **capture to presentation** | **28.0** |

From the Fedora host to the Windows client on another network, over a link
of about 2 Mbit/s with a round trip of 272 ms: test pattern at 720p60, HEVC,
`--bitrate 2`, no window. The client's numbers, read from its log over SSH:

| | ms |
|---|---|
| host | 2.3 |
| network | 145 to 160 |
| decode, in software | 9 |
| present, without a window | 0.1 |
| **capture to presentation** | **156 to 175** |

Half the round trip is 136 ms. The rest of `network` is what waits while the
link carries less than the stream asks of it: the host skipped a third of
the frames in that run.
