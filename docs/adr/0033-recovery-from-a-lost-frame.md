# 0033. Recovery from a lost frame

- Status: accepted; refined by 0036 (recovery without a keyframe, through
  NVENC's own interface) and 0038 (the longer wait by the round trip
  frames see, which this record left for video on datagrams)
- Date: 2026-12-21
- Refines: 0013 (what NVENC can do through FFmpeg), 0014 (when a client
  asks for a keyframe) and 0026 (how long a frame waits for the one
  before it)

## Context

A frame that a client cannot decode costs a keyframe
([ADR 0014](0014-decoding-and-keyframes-on-request.md)): the frame never
came, it came after the frames that waited for it had given it up
([ADR 0026](0026-frames-wait-their-turn.md)), the client left it out to
catch up ([ADR 0025](0025-a-bound-on-how-late-a-client-falls.md)), or it
failed to decode. Until the keyframe comes the picture stands still: a
round trip, the spacing of 250 ms the host keeps between keyframes, and
the time the keyframe takes on the link. A keyframe of a 1080p desktop is
14 kB at 2 Mbit/s, where a frame may take 4.2 kB, and tens of kilobytes at
20 ([ADR 0027](0027-rate-control.md)).

The user asked for a stream that behaves on a bad link the way Parsec's
does, and M3 ends when a stream holds 2% packet loss without visible
artifacts. This step was to find out how a stream can recover from a lost
frame without a keyframe, with the encoder of this machine: NVENC, through
FFmpeg 9.0.3, on an RTX 3060 Ti. Three ways were known:

- **Intra-refresh:** a band of blocks coded without reference to earlier
  frames moves down the picture over some frames, so that no frame is much
  larger than another, and a decoder that lost a frame has a whole picture
  again after one pass of the band.
- **An intra frame that is no IDR:** a keyframe without the parameter sets.
- **Reference invalidation, or long-term references:** the client says
  which frame it lost, and the host encodes the next one from a frame the
  client has. Nothing is damaged and nothing is large. NVIDIA's own
  streaming does this.

## Decision

**What NVENC can do through FFmpeg 9.0.3**, read in `libavcodec/nvenc.c`
at the tag `n9.0.3` and tried on the card:

| | FFmpeg's source | On the card |
|---|---|---|
| Intra-refresh | `intra-refresh` turns on NVENC's periodic refresh: its period is the group of pictures, `gop_size`, a pass takes one frame less, the group becomes endless, and a recovery point is written (lines 1176 to 1183 for H.264, 1355 to 1364 for HEVC). `single-slice-intra-refresh` turns it on too (1775) | With a group of 30, a pass starts at frame 30 and every 30 frames after it, and takes 29 frames. The frame that starts it carries a recovery point of 29 frames; in HEVC the same code word, which the standard reads as a signed count of 15 |
| A refresh started on request | Not reachable: FFmpeg sets no `forceIntraRefreshWithFrameCnt` in the parameters of a picture (`nvenc_codec_specific_pic_params`, 2389) | |
| An intra frame that is no IDR | `forced-idr=0` and a picture marked `AV_PICTURE_TYPE_I` give `NV_ENC_PIC_FLAG_FORCEINTRA` (3017 to 3020) | 19,100 bytes where the IDR of the same picture took 19,135: the same size, without parameter sets, so a decoder cannot start from it |
| Long-term references, reference invalidation | Not reachable: FFmpeg calls neither `nvEncInvalidateRefFrames` nor sets anything of long-term references; `dpb_size` and `refs` say only how many references there are | |
| A coarser keyframe, by a quantizer for one frame or a region | Not reachable: no map of quantizers and no regions of interest | |
| A change of rate | Starts the rate control anew from an IDR (2853 and 2854), as [ADR 0027](0027-rate-control.md) found | With intra-refresh on, the IDR also ends the pass that runs. An IDR asked for does not, in HEVC, and the next pass starts 30 frames after it |

So the only recovery without a keyframe that FFmpeg reaches is a refresh
that runs all the time.

**Intra-refresh is not turned on: it costs more than it saves.** Measured
on the card (the tables below), a refresh that passes every 30 frames
costs the link as much as two and a half to eight keyframes of the same
picture each pass, every pass, lost frame or not:

- A still 1080p desktop took 0.04 Mbit/s in H.264 and 0.5 to 0.7 in HEVC.
  With a pass every 30 frames it takes 1.7 and 2.4 to 2.5, at 2 Mbit/s as
  at 20.
- Where the rate is the limit, the picture pays instead: a desktop whose
  text changes, at 2 Mbit/s, is 40.1 dB close to the screen in HEVC
  without the refresh and 32.3 with it (37.4 and 31.9 in H.264), which is
  plain on text. A shorter period is worse, a longer one heals later.
- Only a picture that moves everywhere, in H.264, takes it lightly: 5%
  more.
- It does not even keep frames small where it matters: at 2 Mbit/s the
  largest frame of the desktop whose text changes was 19.2 kB with it, and
  14.5 kB without.

And a viewer would see a lost frame for longer. A decoder that lost a
frame decodes the frames after it with damage, which the exit criterion
forbids showing, so the picture would stand still until a pass that
started after the loss is over: one to two passes, half a second to a
second at 30 frames a pass and 60 a second, longer when frames come more
slowly. By the waits of [ADR 0026](0026-frames-wait-their-turn.md), a
keyframe on request comes two round trips and a half and 30 ms after a
frame is missed, and its time on the link: sooner, on average, on every
link up to a round trip of about 250 ms.

**A refresh on request and reference invalidation need NVENC's own
interface.** The encoder FFmpeg opens keeps its handle to itself (ADR 0027
ruled out reaching into it). An encoder of our own on NVENC's interface
would reach both, and a change of rate without a keyframe as well. That is
a step of its own, left in the roadmap.

**A frame that came late mends the stream.** The keyframes of the runs
below came mostly from frames that were not lost at all: on a stream of
QUIC every frame arrives, and one that loses a packet arrives once the
packet is sent again. On a path that queues, that took longer than the
round trip and a half the frames after it waited
([ADR 0026](0026-frames-wait-their-turn.md)), whose round trip is the
shortest one. They went on without it, could not be decoded, and the frame
came, most often 18 to 21 ms after their wait was over, to be discarded.
Now:

- When a frame has waited a round trip and a half and 30 ms, at most
  500 ms, for the one before it, the client asks for a keyframe, as it
  did. But the frame waits on, with those after it.
- Whichever comes first lets the stream go on. The frame waited for: it
  and those that waited are taken in order, and nothing is lost. The
  keyframe: the frames before it are dropped, and count as lost.
- The wait is given up, as before, when more than 128 frames or 32 MiB
  would wait, and when the stream ends.
- While frames wait beyond their time the client asks again, no more often
  than every 500 ms, as it does while frames it cannot decode arrive.
- The keyframe asked for still comes, and is decoded like any frame: a
  request cannot be taken back in time.

What a viewer sees after a frame is late: the last picture, until the frame
comes, instead of until a keyframe comes. The picture is never damaged.
This does not depend on how the transport carries a frame: a frame that a
later transport recovers late mends the stream the same way.

**What a decoder does with a frame missing**, for whoever builds a refresh
later:

- Fedora's FFmpeg decodes H.264 through OpenH264, which FFmpeg opens without
  error concealment (`libopenh264dec.c`, line 73) and fails every frame
  after a missing one until an IDR: in the run below through two passes of
  a refresh.
- GStreamer's NVDEC decoders, used only to measure, decode every frame
  after a missing one, damaged, 21 to 25 dB from what the whole stream
  decodes to, and the picture is whole again once a pass that started after
  the loss is over.
- FFmpeg's own decoders, which a Windows client decodes with on the card,
  do not say that a picture is damaged. H.264 puts the frame before in
  place of a missing one and marks every picture after the first IDR as
  whole (`h264_slice.c`, lines 1510 to 1560 and 1666 to 1681); HEVC makes
  up a missing reference, grey in memory and left as it is on the card
  (`hevc/refs.c`, 465 to 496). A client that decodes on after a loss would
  then need its host to say, in each frame, from which frame on its
  picture is whole.

**A keyframe stays the way to recover** when a frame did not come before
the keyframe asked for in its place, when the client left frames out to
catch up, when a frame fails to decode, and at the start of a stream. The
protocol does not change.

**How the rest goes on with it:**

- *Requests and their spacing:* unchanged. A client asks no more often
  than every 500 ms, and a host makes a keyframe no more often than every
  250 ms ([ADR 0014](0014-decoding-and-keyframes-on-request.md)). What a
  client may cost its host stays bounded as before
  ([ADR 0008](0008-clients-the-host-does-not-trust.md)).
- *The still picture sent again*
  ([ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md)): a
  request that comes while the screen stands still is still answered with
  a keyframe made of the picture. Frames sent again are frames like any
  other: one that came late mends the stream as another would.
- *Rate control* ([ADR 0027](0027-rate-control.md)): every change of rate
  is a keyframe, which answers requests made before it, as any keyframe
  does. Frames that wait for one before them are dropped when such a
  keyframe arrives first.
- *A client that falls behind*
  ([ADR 0025](0025-a-bound-on-how-late-a-client-falls.md)): frames that
  waited arrive, for the decoder, when their wait ends, so frames that
  waited long for a late one are not taken for a decoder that fell
  behind.

**The host's report says what recovery costs the link**: its line of the
second gains `keyframes`, the keyframes it sent a second, and `largest_kb`,
its largest frame, and the metrics `host.keyframes`.

**Alternatives ruled out**

- *A refresh that runs all the time*, at a period of 10, 15, 20, 30, 60 or
  120 frames, in one slice or in several: see above and the tables. One
  slice costs as much; a pass every 120 frames adds a fifth of what one
  every 30 adds, and heals in two to four seconds.
- *An intra frame that is no IDR:* the same size as a keyframe.
- *Reaching NVENC's handle inside FFmpeg* to invalidate references: a
  structure of FFmpeg's own that changes between versions, as
  [ADR 0027](0027-rate-control.md) found.
- *Showing what a decoder makes of the frames after a missing one:* the
  picture is damaged until a refresh or a keyframe.
- *A longer wait before asking for a keyframe*, by the round trip frames see
  now, their `queue` with it, instead of the shortest: a round trip and a
  half of that would have saved 40 of the 45 keyframes asked for in the
  runs at 1080p over 20 Mbit/s below, but a frame that is lost for good
  would cost the picture as much more. It belongs with video on QUIC
  datagrams, where frames are lost for good and are not sent again; left
  in the roadmap.
- *A request that names the newest frame the client has, so that a host
  does not answer one that a keyframe on its way already answers:* the
  runs below gave no sign of two keyframes for one loss. At 1080p over
  20 Mbit/s the host made one keyframe for each time frames waited their
  time, the first keyframe aside.

## Consequences

- A frame that is only late no longer costs the picture a keyframe's wait.
  At 1080p over a link of 100 ms that loses one packet in 50, a client
  shows 60 frames a second where it showed 45 to 57, and loses 3 to 59
  frames in 30 seconds where it lost 260 to 380; see the measurements.
- The keyframes are still made: a client asks for one when the wait runs
  out, as before, and the frame it waited for usually comes first.
- A frame that waits for a late one waits longer, and so does its latency;
  the picture stood still as long before.
- A client holds the frames that wait until the late one or a keyframe
  comes, up to 128 frames or 32 MiB, as before.
- A lost frame still costs a keyframe, with its burst on the link, until
  the encoder is driven through NVENC's own interface.

## Measurements

**On the card**: an RTX 3060 Ti, driver 620.85.02, Fedora's FFmpeg 9.0.3,
encoders opened as the host opens them with `intra-refresh` and a group of
pictures of the period added, 1920×1080 at 60 frames a second, 240 frames,
the first 60 left out of the averages. Pictures: a desktop of a flat
background, a grid of thin lines and a block of strokes as thin as text,
still; the same desktop with its text moved every four frames; stripes that
move everywhere. Closeness is the PSNR of the brightness against the
picture, decoded by GStreamer's NVDEC decoders. Megabits a second and
closeness:

| | No refresh | Every 60 frames | Every 30 | Every 15 |
|---|---|---|---|---|
| HEVC, still desktop at 20 Mbit/s | 0.48, 50.5 dB | 1.37, 51.7 dB | 2.43, 51.7 dB | 4.72, 51.2 dB |
| HEVC, still desktop at 2 Mbit/s | 0.67, 50.8 dB | 1.35, 51.7 dB | 2.50, 51.7 dB | 2.54, 43.3 dB |
| HEVC, text that changes, at 2 Mbit/s | 2.91, 40.1 dB | 3.22, 36.0 dB | 3.19, 32.3 dB | 2.88, 26.4 dB |
| HEVC, stripes that move, at 8 Mbit/s | 3.09, 53.6 dB | 3.71, 53.1 dB | 4.20, 52.8 dB | 4.62, 52.6 dB |
| H.264, still desktop at 20 Mbit/s | 0.04, 49.5 dB | 0.95, 51.5 dB | 1.67, 51.8 dB | 3.04, 51.4 dB |
| H.264, still desktop at 2 Mbit/s | 0.04, 48.1 dB | 0.96, 51.3 dB | 1.67, 51.8 dB | 2.59, 48.3 dB |
| H.264, text that changes, at 2 Mbit/s | 2.99, 37.4 dB | 3.92, 37.3 dB | 3.28, 31.9 dB | 2.65, 26.4 dB |
| H.264, stripes that move, at 8 Mbit/s | 3.53, 53.5 dB | 3.77, 53.4 dB | 3.72, 53.3 dB | 3.63, 53.2 dB |

- The text that changes takes more than 2 Mbit/s even without a refresh:
  the card cannot make it as small at the floor on quality.
- The keyframe of the still desktop is 48.0 kB in HEVC and 31.7 in H.264 at
  20 Mbit/s, 13.8 and 13.9 kB at 2. A pass of the refresh every 30 frames
  costs 121 kB more than the same frames without it in HEVC at 20 Mbit/s,
  2.5 keyframes, and 115 kB at 2 Mbit/s, 8.3 keyframes; in H.264, 102 kB at
  either rate, 3.2 and 7.3 keyframes.
- The largest frame at 20 Mbit/s, the first aside: 2.9 kB without the
  refresh and 10.3 kB with a pass every 30 frames, in HEVC; at 2 Mbit/s on
  the text that changes, 14.5 kB and 19.2 kB.
- In one slice, a pass every 30 frames took 3.41 Mbit/s for the still
  desktop at 2 Mbit/s in HEVC and 1.48 in H.264; every 120 frames, 1.18 and
  0.29, at 50.5 and 50.0 dB. Every 10 frames, 23.8 dB for the text that
  changes in HEVC.
- **A frame left out**, frame 40 of 125 at 2 Mbit/s with a pass every 30
  frames, on the text that changes: NVDEC through GStreamer decodes every
  frame after it 21 to 25 dB from what the whole stream decodes to, and
  the same as the whole stream from frame 71, in H.264 and HEVC: sooner
  than the pass that started at frame 60 ends, at frame 88, which depends
  on where the damage lies. OpenH264 through FFmpeg fails every frame from
  41 to 124.

The figures come from a harness that is not kept: it needs GStreamer's
NVDEC plugin, which nothing else here does.

**Over a link made worse on purpose**: `cast-host --test-pattern`,
`cast-link` with 50 ms each way, and `cast-client --no-window`, all on the
development machine; the client decodes H.264 alone, through OpenH264, so
the stream was H.264. 30 seconds a run; medians of the client's reports of
each second, the first two left out, and in brackets the least and the
most; on the host, the keyframes it sent, the changes of rate among them,
and its largest frame. Before is the commit this step started from, with
the report of keyframes added.

| Link and stream | Client | Frames shown a second | Frames lost in 30 s | `queue` | Capture to presentation | Keyframes (changes of rate) | Largest frame |
|---|---|---|---|---|---|---|---|
| 20 Mbit/s, 1 packet in 100 lost; 720p at `--bitrate 4` | before | 60.0 (54.5 to 65.4) | 0 | 17.4 ms | 91.6 ms | 1 (0) | 7.3 kB |
| | **after** | **59.5 (52.9 to 66.5)** | **0** | **17.2 ms** | **90.2 ms** | **1 (0)** | **7.3 kB** |
| 20 Mbit/s, 1 in 50; 720p | before | 60.6 (53.9 to 65.5) | 0 | 35.9 ms | 111.8 ms | 1 (0) | 7.3 kB |
| | **after** | **60.7 (52.8 to 66.0)** | **0** | **35.6 ms** | **110.5 ms** | **1 (0)** | **7.3 kB** |
| 20 Mbit/s, 1 in 50 each way; 720p | before | 60.7 (52.7 to 65.5) | 0 | 35.8 ms | 110.6 ms | 1 (0) | 7.3 kB |
| | **after** | **60.6 (52.8 to 66.7)** | **0** | **36.9 ms** | **114.0 ms** | **1 (0)** | **7.3 kB** |
| 20 Mbit/s, 1 in 50, `--jitter 30 --reorder`; 720p | before | 58.6 (34.9 to 65.6) | 13 | 35.9 ms | 116.7 ms | 20 (19) | 6.5 kB |
| | **after** | **54.5 (37.8 to 69.4)** | **17** | **36.9 ms** | **114.7 ms** | **21 (20)** | **8.0 kB** |
| 20 Mbit/s, 1 in 50; 1080p at `--bitrate 8`, three runs | before | 45.0, 57.0, 49.8 (12.0 at the least) | 337, 260, 380 | 63.5 to 64.8 ms | 157.7 to 159.7 ms | 18, 14, 21 (0) | 16.7 to 17.1 kB |
| | **after** | **59.7, 59.9, 59.9 (39.9 at the least)** | **6, 3, 59** | **70.1 to 71.7 ms** | **159.2 to 164.1 ms** | **11, 14, 19 (0)** | **16.7 to 17.0 kB** |
| 20 Mbit/s, 1 in 50 each way, `--jitter 30 --reorder`; 1080p | before | 11.9 (5.0 to 29.8) | 4 | 56.6 ms | 210.9 ms | 4 (3) | 13.9 kB |
| | **after** | **8.9 (2.0 to 23.0)** | **0** | **66.7 ms** | **269.4 ms** | **3 (3)** | **13.9 kB** |
| 2.5 Mbit/s, 1 in 50; 1080p at `--bitrate 20`, three runs | before | 55.5, 55.8, 55.5 (4.0 at the least) | 107, 130, 101 | 41.9 to 51.5 ms | 131.2 to 137.7 ms | 29, 25, 27 (27, 25, 24) | 15.8 to 16.5 kB |
| | **after** | **53.7, 52.5, 52.8 (19.9 at the least)** | **19, 53, 62** | **44.2 to 50.3 ms** | **132.1 to 139.8 ms** | **31, 32, 35 (27, 30, 35)** | **15.8 to 16.5 kB** |

- Out of the 720p runs without a varying delay no frame was late beyond
  its wait, before or after: the frames are small, and the link did not
  queue.
- At 1080p over 20 Mbit/s the frames that waited asked for a keyframe 11,
  15 and 19 times, and the frame they waited for came first 11, 15 and 17
  times: 39 times 18 to 21 ms after the wait ran out, and 39, 137, 140 and
  155 ms after it. The keyframes asked for still came. Of the 1,782 frames
  the host sent, the client showed 1,381 to 1,503 before and 1,705 to
  1,760 after.
- Over 2.5 Mbit/s most keyframes are the changes of rate of
  [ADR 0027](0027-rate-control.md), which answer the requests too. The
  frame waited for came first 6, 8 and 9 times of as many, 2 to 394 ms
  after the wait ran out. The host left out 191 to 247 frames before and
  274 to 278 after, and changed its rate a little more often after: this
  step does not touch either, and the client showed 90.0 to 92.5% of the
  frames sent before and 94.5 to 97.3% after.
- With a delay that varies, the controller of the transport takes the
  variation for a queue, and the rate falls to 0.3 to 0.7 Mbit/s
  ([ADR 0019](0019-congestion-control-for-video.md)); the host leaves out
  47 to 52 frames a second at 1080p. Those runs differ more from one to
  the next than from before to after.
- The latency holds the frames that waited for a late one, which were
  dropped before: it is a few milliseconds higher where frames were late.
- The load on the machine came from other builds at the same time: a load
  average of 2 to 6.
