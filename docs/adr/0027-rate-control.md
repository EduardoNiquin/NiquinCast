# 0027. Rate control

- Status: accepted; refined by 0030 (parity comes out of what a connection
  carries, and the tests narrow a link by its rate), 0035 (the encoder is
  told no more frames a second than the client is sent), 0036 (a change of
  rate that costs NVENC no keyframe), 0037 (what a connection carries comes
  down to its path at once, and congestion is judged by the newest round
  trip), 0039 (the bitrate goes up one step at a time, and NVENC's buffer is
  four frames) and 0086 (what a connection says it carries on a short path,
  and of a stream that uses little of it)
- Date: 2026-12-21
- Refines: 0006 (real-time flow), 0013 (a bitrate set when an encoder is
  made), 0016 (the rate a desktop gives), 0019 (a controller that grows
  only while the window is full), 0021 (the pace of a picture sent again)

## Context

An encoder was made for one bitrate, `--bitrate`, and kept to it for as
long as a stream ran. On a link that carried less, the host held each frame
back while the connection was congested and left it out when a newer one
came ([ADR 0006](0006-real-time-flow.md),
[ADR 0016](0016-second-audit.md)): the frame rate fell and each frame
stayed as large. On the user's link to the laptop, 260 ms there and
back and about 2.5 Mbit/s, a 1080p60 stream showed about 33 frames a
second. The user asked for a stream that behaves as Parsec's does on a bad
link: the picture gets coarser instead of late.

Three more things stood in the way:

- The encoder spends by the frame, a second's worth divided by the frames a
  second it was told of. A source that gives fewer frames gets less than
  its bitrate, and a desktop that gives more than it was asked for gets
  more ([ADR 0016](0016-second-audit.md)). A still picture is sent again
  every 50 ms, 20 frames a second, whatever the rate
  ([ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md)).
- The transport told the host only whether the connection was congested,
  which says nothing of how much smaller a frame should be.
- The controller of the transport grows its rate only while its window is
  full ([ADR 0019](0019-congestion-control-for-video.md)), and its window
  is twice what the rate carries in a round trip. A stream that keeps to
  the rate never fills it, so it would never learn that the link carries
  more.

## Decision

**The transport says what a connection carries.** `MessageSender::capacity`
is the rate, in bits a second, that the connection is found to carry
without a queue building on its way: what a source of real-time data can
keep to and stay clear of `is_congested`, which keeps its meaning. It is
none while no limit has been found: the connection has carried all it was
given, or has only begun, or the transport has none, as the loopback
transport has none. QUIC answers from its controller once the rate it
starts with has been too high for the path; until then the rate is a guess
that doubles. A connection that has not found a limit is taken by the host
to have none, so a stream starts at the most it may take, and the start of
the controller finds the path as it did before.

**The controller grows while the sender uses half its rate.** Besides a
full window, a round trip without a queue in which half the rate or more
was acknowledged makes the rate grow, by 5% after the start, so that the
rate stays within twice what the sender uses. That is how a stream finds
out that a link got better: it uses what it is given, the connection's
estimate grows ahead of it, and the host steps up into it. A step that is
too much shows as a queue within a round trip or two, and the stream comes
down. Growth stays tied to what came through, which is what kept BBR's
estimate of 14 MB from being repeated
([ADR 0006](0006-real-time-flow.md)).

**The encoder contract gains `target` and `retarget`.** `target` is what an
encoder keeps to, the bitrate and the frames a second it is given, and
`retarget` changes both from the next frame on, without a keyframe where
the encoder can. `Target` moves to the root of `cast-codec`. The raw codec
keeps to none: its frames are the pixels, its target is none and it takes
no notice. The host asks the encoder for its target when a stream starts:
what it was made for is the most the stream may take, so `--bitrate` is a
limit, and the encoder of a codec without a target is left alone.

**NVENC is told through FFmpeg, and every change costs a keyframe.**
FFmpeg's NVENC encoder compares, before every picture, its context's
bitrate, maximum rate and buffer with what the card was given, and hands
any change to the card (`reconfig_encoder` in `libavcodec/nvenc.c` of 9.0.3,
the version installed here). It asks the card to start its rate control
anew from a keyframe whenever any of the three changes, which NVENC itself
does not need. So the host changes the bitrate seldom, in steps, and the
same rate given again changes nothing. The maximum moves with the bitrate,
as before, and the buffer stays one frame at the new rate
([ADR 0013](0013-hardware-encoding.md)). The frame rate of a session
cannot change, so another frame rate is kept to by the bitrate that gives
each frame what the target gives it: half the frames, twice the bitrate a
session opened at 60 is told.

**The host follows the connection** (`host/rate.rs`, with time handed in):

- The bitrate asked for is four fifths of what the connection carries, at
  or below it in steps of a fifth, four to a doubling, between a floor and
  `--bitrate`. The fifth left over is for what else travels, for packets
  sent again, and for the controller to show that the link carries more.
- It comes down at once when the stream would take more than all the
  connection carries. The controller's estimate falls by 15% at a time, so
  a queue that is gone in a round trip, as a keyframe makes, moves nothing;
  one that lasts two round trips brings the stream down.
- It goes up after the connection has had room for a higher step for a
  second, by two steps at the most, half as much again.
- A bitrate that was too much is not asked for again for two seconds; the
  steps below it are. While the stream is still coming down from it,
  further falls wait for the same one. One that is too much again within
  30 seconds, or one above it, waits twice as long, up to 16 seconds: on a
  link the stream fills, that is how often it tries for more.
- What the encoder spends on a frame, keyframes aside, is measured over a
  second since it was last told a rate, from ten frames on. An encoder
  that spends more than it is asked for, on a picture that does not get
  smaller, is asked for less in proportion: the connection carries what it
  spends.
- The floor is 1/128 of a bit a pixel of a frame, 0.97 Mbit/s at 1080p60.
  The stream is never asked for less. Below it, as where the encoder
  cannot make a frame as small as it is asked, the host skips frames as
  before: holding back a frame while the connection is congested stays,
  as the last resort.

**The encoder is told the frames a second it is really given**, counted
over the last second: frames of the source the connection had room for,
and pictures sent again. It is told in halves and doubles of what the
source was asked for, at once when the count is a tenth above what it was
told, and a lower one once the count has kept to it for two seconds. A
screen that stands still changes nothing: it gives no frames, and pictures
sent again stop within a second and a half
([ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md)). A source
that changes slowly but steadily, as typing does, gives its frames and
pictures sent again in between, about 20 a second, and is told 30 with a
source asked for 60. The encoder is told no fewer than the 20 a second of
a picture sent again, so that no frame is larger than one of those, which
takes 50 ms at the rate. A desktop at 165 Hz that ignores the limit is told
240.

**The report says what was asked and what was carried.** The host's line
of the second gains `asked_mbit`, `asked_fps` and `carried_mbit`, and the
metrics `host.asked.bitrate`, `host.asked.fps` and `host.carried`.

**Alternatives ruled out**

- The window of the transport as what it carries: it lets through twice
  the rate, and a stream that kept to it would queue on every path whose
  rate the controller had right.
- The host probing by itself, above what the connection says: with the
  window at twice the rate, a stream of 60 frames a second fills it, by
  the window's own sum, only past 1.9 times the rate on a path of 270 ms,
  so a probe would have to overshoot by as much for the rate to grow.
- A keyframe-free change through NVENC's own interface: the encoder that
  FFmpeg opens keeps its handle to itself, in a structure of its own that
  changes between versions.
- Opening a new session at each change: a tenth of a second at 1080p, and
  a keyframe all the same.
- Telling the encoder the rate the source was asked for, and dropping the
  frames a desktop gives beyond it: what the step asked for is the rate
  the source really has, and the frames it gives are on the screen.
- Coming down at nine tenths of what the connection carries, which the
  first version did: one fall of the estimate by 15% crosses it, and the
  stream changed its rate every two seconds on the link below.

## Consequences

- On a link narrower than the stream, frames get smaller instead of fewer,
  and arrive sooner; see the measurements.
- Every change costs a keyframe with NVENC, a few frames' worth at the new
  rate: 14 kB for a 1080p desktop at 2 Mbit/s, where a frame may take
  4 kB. On the link below the bitrate changed about 20 times a minute,
  mostly between two steps near the floor.
- The stream takes room back in steps of a second or more: from 1 to
  20 Mbit/s in nine steps when the connection has room for all of it. A
  720p stream that the start of the controller left at 0.6 Mbit/s was at
  3.5 ten seconds later.
- The test pattern at 1080p cannot be made as small as 1 Mbit/s: the host
  skips some of its frames on a link of 2.5 Mbit/s. A desktop costs far
  less ([ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md)).
- The floor and the share were set without looking at the picture on the
  real link. Whoever looks may move them.
- The tests of the session narrow a link by dropping what goes beyond a
  rate: the relay of `cast-impair` cannot change its rate while it runs.
- Pictures sent again count among the frames of a second: a screen that
  changes now and then spends more on each picture than before, and the
  picture after a change is refined sooner.

## Measurements

On the development machine: an RTX 3060 Ti, driver 620.85.02, Fedora's
FFmpeg 9.0.3, sixteen threads.

**On the card**, encoders opened as the host opens them, 60 frames a
second, a frame of noise as the most a picture costs:

| | HEVC | H.264 |
|---|---|---|
| Noise at 720p, 20 Mbit/s, then 10 from frame 60 | 17.9, then 9.3 Mbit/s | 17.4, then 8.8 Mbit/s |
| The frame of the change | a keyframe of 91 kB | a keyframe of 82 kB |
| The same, told 30 frames a second | 1.93 times as large a frame | 1.97 times |
| A moving picture at 1080p, 8 Mbit/s, then 2 | 3.3, then 3.2 Mbit/s | 3.5, then 3.4 Mbit/s |
| A desktop at 1080p, at 2 Mbit/s: the frame of the change | 13.8 kB | 13.9 kB |

No other frame was a keyframe, and the same target given again made none.
The tests `a_new_rate_is_kept_to_from_the_next_frame_at_the_cost_of_a_keyframe`,
`a_source_that_gives_half_the_frames_gets_frames_twice_as_large` and
`the_rate_the_encoder_keeps_to_already_changes_nothing` hold the card to
this.

**Over a link made worse on purpose.** `cast-host --test-pattern` at
1920×1080 and 60 frames a second with `--bitrate 20`, `cast-link` at
2.5 Mbit/s with 130 ms each way and its queue of 128 kB, and `cast-client
--no-window`, all on this machine; the client decodes H.264 alone, so the
stream was H.264. Averages from the tenth second on, over 34 seconds
before and 49 after; the host of before is that of the commit this step
started from.

| | Before | This step | Before, one packet in 500 lost | This step, the same |
|---|---|---|---|---|
| Frames shown a second | 16.5 | 52.3 | 14.5 | 47.7 |
| Frames the host left out a second | 43.6 | 7.1 | 43.4 | 6.5 |
| Sent | 1.95 Mbit/s | 1.51 | 1.87 | 1.66 |
| A frame, on average | 14.9 kB | 3.6 kB | 14.1 kB | 3.9 kB |
| Asked of the encoder | 20 Mbit/s | 1.18 | 20 | 1.32 |
| What the connection said it carries | | 2.75 | | 3.01 |
| Capture to presentation, median | 272 ms | 165 ms | 279 ms | 172 ms |
| `queue`, median | 63 ms | 9 ms | 63 ms | 12 ms |
| Changes of the bitrate a minute, at least | | 21 | | 19 |

The first version of the policy, which came down at nine tenths and did not
measure what the encoder spends, showed 51 frames a second, and changed its
rate every two seconds. The encoder spent a third to two thirds more than
it was asked for on this picture. A 720p pattern, which takes 2.2 Mbit/s, showed 52
frames a second either way, losses included, and was asked for 3.5 Mbit/s
for its last 33 seconds without a change.

The session's tests do the same with an encoder that keeps to what it is
told, over the relay of `cast-impair` on the loopback interface: 2 Mbit/s
for a stream made for 8 brings frames to a third of their size or less,
and six in ten of them or more arrive; a link narrowed to 1.5 Mbit/s and
widened after 2.5 seconds carries, four seconds later, frames half as
large again as the narrow link could at the most: the stream is back at
its most, 8 Mbit/s, unless the machine is busy.
