# 0021. A still picture, and the floor on quality

- Status: accepted; refined by 0027 (a picture sent again counts among the
  frames the encoder is told of), 0053 (a pointer that moves is no change
  of the screen) and 0078 (the floor falls to 18 for NVENC)
- Date: 2026-12-21
- Refines: 0013 (the floor on quality and the preset of NVENC), 0014 (a
  decoder that is a frame late), 0016 (a frame held for the connection)

## Context

A screen that stands still gives no frames
([ADR 0011](0011-screen-capture-on-linux.md)), so the last frame a client
got is what it goes on showing. Two things are wrong with that frame:

- It had to keep to the bitrate. After a window changes at 2 Mbit/s the
  frame of the change is 29 dB close to the screen, and NVENC makes it finer
  only if it is given the picture again.
- A decoder that is a frame late, as Fedora's H.264 is
  ([ADR 0014](0014-decoding-and-keyframes-on-request.md)), shows it only
  when another frame comes, which is when the screen changes again.

[ADR 0013](0013-hardware-encoding.md) set the floor on quality (a quantizer
no lower than 16) and the fastest preset as first guesses. ADR 0014 then
found what comes back within 51 dB of what went in for a desktop: more than
the eye tells apart, so the floor could rise and cost less.

## Decision

**After the screen stops changing, the host sends its last picture again,
until it is as fine as the encoder makes it, and once more after that.**

- The picture is due again when it has stood for 50 ms, and every 50 ms
  after that. A video of 24 frames a second or more is never sent twice.
  The card spends as much on a frame 50 ms after the last as on one 17 ms
  after it, so the picture takes a third of what the encoder may spend at
  60 frames a second, which leaves the connection room for the next change.
- The encoder says whether the last frame could come out finer:
  `Encoder::can_refine`. The raw codec never can. NVENC can while the
  average quantizer of the frame is above the floor, which FFmpeg reports
  with every packet (as the quantizer less one, in its own lambda). A card
  that reports nothing is taken as able to refine.
- The host stops when a frame sent again is as fine as it gets, and so was
  the one before it: a decoder that is a frame late then shows the finest.
  For the raw codec that is one frame more after every pause. It stops
  after 30 in any case, a second and a half. A frame at the floor is not
  quite the finest: the card goes on refining for a few more, and the host
  stops within 0.7 dB of where it would.
- What is sent again is stamped with what the stream clock reads then: the
  screen still shows that picture. It numbers like any frame, counts in
  `frames_sent` and in the report of the second, and as `frames_repeated`.
- It goes through the same door as a captured frame: it waits while the
  connection is congested, and a captured frame that comes meanwhile takes
  its place without counting as skipped.
- A keyframe that is due while the screen stands still is made of the
  picture, with the spacing of [ADR 0014](0014-decoding-and-keyframes-on-request.md).
  Made anew, it is refined anew. Before, a client that asked then waited
  until the screen changed.

**The floor rises to a quantizer of 22, and the preset stays the fastest,
p1, tuned for the shortest delay.** Measured as below:

- At 22 a still desktop comes back 49.9 dB close in HEVC and 47.8 in H.264.
  The test that gave the 51 dB of ADR 0014 (H.264 at 720p, decoded by
  OpenH264) now reads 46.9 for its desktop and 53.7 for its stripes,
  above the 45 it holds the card to. The text of a window, magnified six
  times, shows next to no difference from the screen at 22; noise around
  letters starts to show at 24 to 26 and is plain at 30.
- From 16 to 22 a still picture is refined in 7 frames instead of 10 at
  20 Mbit/s, 20 instead of 32 at 2, and once refined costs 0.5 kB a frame
  in HEVC instead of 2.2. A desktop that scrolls costs 4.1 kB a frame
  instead of 6.6.
- A slower preset makes a still picture no finer: it comes out the same at
  p1 and p7. In HEVC each one costs 1.2 to 3 ms more a frame at 1080p, for
  up to 1.1 dB more while a picture builds up at 2 Mbit/s. In H.264, p2 costs
  what p1 does and p3 half a millisecond more, for 0.6 and 1.8 dB more
  there. H.264 is what a client gets that decodes no HEVC, and one
  measurement of one picture is no reason for a preset of its own.

**Alternatives ruled out**

- One frame more, always, and nothing else: at 2 Mbit/s the last picture
  would stay 29 dB close.
- A keyframe after a pause: tens of kilobytes at once, above what a frame
  may take, where frames sent again keep to it.
- The client saying that its decoder is late: a change of the protocol, for
  a frame that costs less than a kilobyte.
- Sending again at the full frame rate: a picture is refined three times
  sooner, but takes the whole bitrate, and a change that comes then waits
  behind it.
- The encoder keeping the picture and encoding it again by itself: the host
  holds the frame already, and the contract needs one question instead of a
  second way to encode.
- A floor of 24 or more: H.264 falls to 45.7 dB, to send a sixth less while
  the desktop scrolls.

## Consequences

- A client whose decoder is a frame late shows the last picture 50 ms after
  the screen stops changing, plus its way there. The limit of ADR 0014 is
  closed.
- A still picture reaches the floor in about a second at 2 Mbit/s for a
  1080p desktop whose window changed, and then nothing is sent until the screen
  changes.
- A frame sent again reports a `capture` of nothing: it is taken when it
  is stamped.
- The pace of 50 ms does not follow the rate the encoder is told. It
  belongs to rate control, the next step.
- The floor was chosen by the brightness of a desktop made for the purpose,
  on one card: not by colour, and not by eye on a real screen. Whoever looks
  at a real desktop may move it.
- The streams the decoder tests read were made anew for the new floor.

## Measurements

On the development machine: an RTX 3060 Ti, driver 620.85, Fedora's FFmpeg
9.0.3. Pictures of 1920×1080, encoders opened as the host opens them, at
60 frames a second, with a one-frame buffer.

**Pictures.** A desktop: a KDE wallpaper and a window of text, this
repository's `architecture.md` in Liberation Sans at 15 points. A window
that changes: its text replaced at once by another part of the document,
after 29 frames of the first, then 60 frames of the same. A window that
scrolls: 3 rows a frame for 30 frames. The test pattern of the synthetic
capturer.

**How close.** HEVC cannot be decoded through Fedora's FFmpeg, and its
H.264 decoder is a frame late, so the streams were decoded on the card by
GStreamer's NVDEC decoders, for the measurement only. What a frame is held
to is the same frames encoded without loss in HEVC and decoded the same way:
the colours the card makes of the screen, which are 62.5 to 63.3 dB from
BT.601 worked out by hand. H.264 at its finest quantizer is 60 to 65.5 dB
from that, so both codecs start from the same colours. Closeness is the
PSNR of the brightness, and nothing else. Two runs gave the same figures
to the tenth.

**How long.** From the copy into FFmpeg's picture to the encoded frame,
in a release build: the median of the 29 frames after the first, in two
runs while three other builds ran on the machine (load average 2 to 3). Of
the 56 medians of a run, the two runs differ by less than 0.4 ms but for
five, by 0.6 to 2.4 ms, each slower in the second run. The floor changes
nothing of it: 2.5 to 3 ms at every floor, in a third run.

**Pace.** The same streams with the frames of the still picture 50 ms apart
in time instead of 17 came out the same to the byte.

The floor, at p1:

| Floor | Still desktop, HEVC / H.264 | Frames to the finest at 20, 8 and 2 Mbit/s, HEVC | The same, H.264 | A frame of a refined picture, HEVC | A scrolling desktop at 20 Mbit/s, HEVC | The test of ADR 0014, 720p, H.264 |
|---|---|---|---|---|---|---|
| 16 | 53.8 / 51.9 dB | 10, 18, 32 | 8, 14, 30 | 2.2 kB | 6.6 kB | 51.1 dB |
| 18 | 52.6 / 51.2 dB | 9, 16, 27 | 8, 13, 29 | 1.0 kB | 5.5 kB | |
| 20 | 51.1 / 49.1 dB | 7, 13, 23 | 7, 12, 25 | 0.7 kB | 4.6 kB | |
| **22** | **49.9 / 47.8 dB** | **7, 11, 20** | **7, 11, 23** | **0.5 kB** | **4.1 kB** | **46.9 dB** |
| 24 | 48.6 / 45.7 dB | 6, 9, 19 | 6, 9, 19 | 0.3 kB | 3.4 kB | |
| 26 | 47.2 / 44.0 dB | 5, 9, 18 | 5, 9, 18 | 0.2 kB | 3.0 kB | |
| 28 | 45.4 / 42.3 dB | 5, 7, 16 | 4, 6, 13 | 0.1 kB | 2.5 kB | |
| 30 | 43.7 / 40.6 dB | 4, 6, 14 | 3, 5, 12 | 0.1 kB | 2.1 kB | |

"Still desktop" is the finest the window that changed came to at
20 Mbit/s; at 2 it came within 0.3 dB of it. "Frames to the finest" counts
the frames of the same picture until one within 0.2 dB of the finest. The
frame of the change itself was 28 to 34 dB close at every floor. H.264 sends
0.1 to 0.5 kB a frame for a refined picture.

The preset, at a floor of 22, in two runs:

| Preset | HEVC, a frame | H.264, a frame | Still desktop, HEVC / H.264 | A picture building up at 2 Mbit/s, HEVC / H.264 |
|---|---|---|---|---|
| **p1** | **2.55, 2.58 ms** | **2.94, 3.30 ms** | **49.9 / 47.8 dB** | **41.6 / 40.3 dB** |
| p2 | 3.74, 3.74 ms | 2.98, 2.92 ms | 49.9 / 47.8 dB | 42.5 / 40.9 dB |
| p3 | 4.21, 5.14 ms | 3.58, 3.46 ms | 49.9 / 47.9 dB | 42.5 / 42.1 dB |
| p4 | 4.89, 4.85 ms | 3.99, 3.88 ms | 49.9 / 47.9 dB | 41.5 / 41.2 dB |
| p5 | 5.38, 5.65 ms | 6.13, 6.17 ms | 49.9 / 47.9 dB | 41.7 / 40.9 dB |
| p6 | 5.54, 5.92 ms | 5.99, 5.85 ms | 49.9 / 48.0 dB | 41.7 / 40.9 dB |
| p7 | 5.56, 5.45 ms | 5.68, 5.72 ms | 49.9 / 48.1 dB | 42.7 / 41.2 dB |

"A picture building up" is the median of the 15 frames from half a second
after a keyframe of the desktop, the window standing. On the test pattern
the times are the same within 0.4 ms, but for one run of p7 in H.264, and
p1 is the finest of the presets in HEVC (55.4 dB still at 20 Mbit/s,
against 53.5 to 54.7).

The figures come from a harness that is not kept: it needs GStreamer's
NVDEC plugin and ImageMagick, which nothing else here does.
