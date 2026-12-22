# 0036. NVENC through its own interface

- Status: accepted
- Date: 2026-12-21
- Refines: 0009 (bindings of a driver's library, written by hand and held
  to its header), 0013 (the encoder is no longer FFmpeg's), 0014 (what a
  client asks for after a frame it cannot use), 0025 (what a client that
  caught up asks for), 0027 (a change of rate costs no keyframe), 0031
  (who makes the context of CUDA), 0033 (recovery without a keyframe)

## Context

Through FFmpeg 9.0.3, NVENC costs a keyframe at every change of rate, about
twenty times a minute on a narrow link ([ADR 0027](0027-rate-control.md)),
and a lost frame costs a keyframe many times a frame's budget: FFmpeg
reaches neither reference invalidation, nor long-term references, nor a
refresh started on request ([ADR 0033](0033-recovery-from-a-lost-frame.md)).
NVENC's own interface, the `nvEncodeAPI.h` of NVIDIA's Video Codec SDK,
offers all of them. The user asked for a stream that behaves on a bad link
the way Parsec's does, and M3 ends when a stream holds 2% packet loss
without visible artifacts.

The first question was whether NVENC does on this machine what the
interface says, and where bindings to it would come from. It was answered
with a throwaway program in C against the header, on the card: an RTX 3060
Ti, driver 620.85.02, which serves the interface up to 13.1; Fedora 45 has
no package of the header installed, and nothing was installed.

## Decision

### Where the bindings come from

**Written by hand in the tree**, `cast-codec`'s `backend/nvenc/api.rs`:
the 21 functions called, out of NVENC's table, and the 14 structures they
take, field by field as far as a field is set or read, the rest kept as
bytes so that each structure has its size. They are of version 13.0 of the
interface, which drivers from 570 on serve.

**How their layout is known to be right.** A program in C included
`nvEncodeAPI.h` of FFmpeg's nv-codec-headers at the tag `n13.0.19.0` and
printed, with GCC 15 for x86-64, the size and alignment of each structure,
the offset of every field the Rust declares, the bit each flag sets, the
value of each constant and version, and the three GUIDs. The tests of
`api.rs` hold the Rust declarations to those numbers; the header of
`n13.1.15.0` gives the same layouts. To make them again: compile such a
program against a newer header, and compare. The driver checks the version
of every structure it is given, and the hardware tests drive every call.
Linux and Windows lay these structures out alike on 64 bits: none holds a
`long`, every enumeration is four bytes, and bit fields are of one type.
Breaking a padding or adding a field turns the tests red.

**Loaded when an encoder is looked for**, as EGL and CUDA are
([ADR 0031](0031-a-screen-that-stays-on-the-card.md)):
`libnvidia-encode.so.1` on Linux, `nvEncodeAPI64.dll` on Windows, through
`libloading`, already a dependency. A build needs no package and CI no
driver; a host without them streams uncompressed. The backend is the
feature `nvenc` of `cast-codec`, which `cast-host` turns on instead of
`ffmpeg`: the host no longer links FFmpeg.

**Not chosen:**

| Source | Why not |
|---|---|
| `mini-nvcodec` 0.2.1 (MIT or Apache-2.0) | The best of the crates: hand-written for SDK 13.1, loaded at run time, checked against the header with bindgen. Three weeks old, one author, and it brings `mini-cuda`, `log` and a second `libloading`; every call still needs this project's own `unsafe`. A dependency for what 21 functions and a test do |
| `nvidia-video-codec-sdk` 0.4.0 (MIT), `kodecs-nvenc` 0.5.0 (MIT) | SDK 12.1, generated; the first links the library when it is built, which CI cannot; both bring `cudarc` |
| `shiguredo_nvcodec` 2026.3.0 (Apache-2.0) | Runs bindgen when it is built, which needs `libclang` and the CUDA headers on every machine that builds |
| `nvenc` 0.1.0, `rusty_nvenc` 0.7.0 | One version a year ago; one published today |
| The header, or bindings generated from it, in the tree | A vendoring decision of the user's: not taken, and not needed for 21 functions |

### What the card does, through its own interface

**The stream is the one FFmpeg made.** Set up as FFmpeg 9.0.3 set up its
NVENC encoders for this project (preset P1, ultra-low latency, a capped
rate with a buffer of one frame, a floor of 22, no lookahead, one frame out
for every frame in, an infinite group, parameter sets with every keyframe,
BT.601 for screens: [ADR 0013](0013-hardware-encoding.md),
[ADR 0016](0016-second-audit.md),
[ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md)), the card
made the same HEVC stream bit for bit, and the same H.264 but for the
length of a field of time codes that FFmpeg turns on (3 bytes in 150
frames). H.264 says, as FFmpeg's did, that no picture is shown later than
it is decoded.

**A new rate holds from the next frame, without a keyframe.**
`NvEncReconfigureEncoder` without `resetEncoder` nor `forceIDR` takes 50 to
100 µs. Frames a second, from the frame of the change on:

| Picture, rate | Through FFmpeg | Through NVENC's own interface |
|---|---|---|
| Noise at 720p, HEVC, 20 → 10 Mbit/s | a keyframe of 90.8 kB; then 13.0, 9.2, 9.2 | a frame of 6.0 kB; then 6.6, 9.1, 9.3 |
| Noise at 720p, HEVC, 10 → 20 Mbit/s | a keyframe of 145 kB; 24.2, 17.7, 17.6 | 40.3 kB; 18.5, 17.8, 17.7 |
| Noise at 720p, H.264, 20 → 10 Mbit/s | a keyframe of 82 kB; 12.5, 8.4, 8.9 | 27.5 kB; 12.7, 12.2, 12.0 |
| Noise at 720p, H.264, 40 → 20 Mbit/s | | 28.4 kB; 14.2, 17.3, 17.5 |
| Stripes at 1080p, H.264, 8 → 4 Mbit/s | a keyframe of 73.1 kB; 6.0, 4.2, 5.6 | 6.6 kB; 3.0, 5.5, 4.9 |

The three figures are the first ten frames, the next twenty, and the rest
of two seconds. No frame of the change was larger than the frames around
it. Noise at 720p in H.264 does not come down to 10 Mbit/s, before or
after, from a stream that was finer: the card is at its coarsest
quantizer; a stream that starts at 10 takes 9.

**A frame left out of what later frames refer to.** `NvEncInvalidateRefFrames`
with the stamp of a frame makes the card refer to none of it, nor of the
frames made from it, and code the next frame from an older one still among
those it keeps. A desktop whose text changes, 1080p at 2 Mbit/s, frame 40
lost, and the card told after the K frames made since:

| Codec, pictures kept | K | Next frame | Without the loss |
|---|---|---|---|
| HEVC, the preset's | 0, 2, 3 | P, 8.5, 10.8, 11.8 kB | 7.0, 8.5, 4.8 kB |
| HEVC, the preset's | 6 | IDR, 27.2 kB | 0.5 kB |
| HEVC, 16 | 6, 14 | P, 9.8, 9.8 kB | 0.5, 0.1 kB |
| HEVC, 16 | 15, 20 | IDR, 27.3, 24.7 kB | |
| H.264, the preset's (3) | 0 | P, 6.4 kB | 4.8 kB |
| H.264, the preset's | 3, 6 | IDR, 29.5 kB | |
| H.264, 16 | 6, 14 | P, 15.0, 8.8 kB | 4.0, 0.1 kB |
| H.264, 16 | 15 | IDR, 29.5 kB | |

- Every frame after the gap decoded, in a decoder that never got the lost
  frames, bit for bit as in one that got them all: GStreamer's NVDEC
  decoders and FFmpeg's own H.264 and HEVC decoders (7.1.3, those a Windows
  client decodes with). The card keeps as many pictures as it is let, at
  most 16: K up to 14. Beyond, it makes a keyframe by itself.
- **OpenH264**, which Fedora's FFmpeg decodes H.264 with, fails every frame
  after the gap: the frame numbers of H.264 jump, and NVENC's sequence
  parameter set says that is a loss. With `gaps_in_frame_num_value_allowed_flag`
  set, the frames after the gap decoded bit for bit in OpenH264, NVDEC and
  FFmpeg alike. NVENC has no setting for it, so the encoder sets that bit
  in every sequence parameter set of H.264 it makes; HEVC has no such
  numbers.
- 16 pictures kept cost nothing measured: the same rate and closeness in
  H.264, 1.45 Mbit/s where the preset took 1.65 in HEVC, and the same
  encoding time on the card.
- No context of CUDA has to be current for NVENC's calls. The encoder
  makes its own current around each, as FFmpeg did.

**The alternatives, tried.** Long-term references (`ltrMarkFrame`, a
reference kept every 30 frames, the frame lost 30 frames before the card
was told): a P frame of 6.8 kB in HEVC and 16.9 kB in H.264, decoded whole
by NVDEC and FFmpeg when the card was also told to forget the lost frames.
OpenH264 fails the whole stream of H.264 from the first long-term
reference on, lost frame or not. A refresh started on request
(`forceIntraRefreshWithFrameCnt`, 10 frames at 720p): 16 to 23 kB a frame
while it runs, and without invalidation the decoders show the damage, in
H.264 to the end. Neither is used.

### Encoding

**`cast-codec`'s backend `nvenc`** replaces FFmpeg's NVENC encoder, which
goes: the same contract and options, HEVC first and H.264 as fallback,
pictures in memory and in CUDA memory of its own context, the probe of
each codec at start. A second path that is never run would rot, and
FFmpeg's needs the same driver.

- **The context of CUDA is the encoder's.** `Hardware::probe` makes it
  (`cuCtxCreate`, as FFmpeg made it) and hands it out as before: the
  capturer copies the screen into memory of it, which the encoder registers
  with NVENC and reads where it is, as FFmpeg did. No copy more.
- **`retarget`** reconfigures the session in the stream that runs.
- **`Encoder::forget(lost)`** is new: the encoder leaves the frame shown at
  `lost`, and every frame it made after it, out of what the next frame
  refers to, and says whether it did. NVENC does where that frame is among
  the 16 last since the last keyframe and not the first of them: a frame
  before it is still there to refer to. The card is told just before the
  next frame. The raw codec, whose frames are all keyframes, does not.
- Decoding stays with FFmpeg. Other vendors' encoders, and the Windows
  host of M4, would come in beside this one: the interface's library is
  already loaded on Windows, and what is missing there is a device of
  Direct3D 11 to open a session on (`no_device.rs`).

### Protocol version 9

- **Video** gains `independent from`, a `u64` after `sequence`: the frame
  depends on no frame numbered this or higher. Its own number for an
  ordinary frame, zero for a keyframe. A larger number than its own is an
  error. 8 bytes a frame.
- **Missing** (`0x06`, reliable, a `u64` `since`): the client lacks the
  frames from `since` on, and has decoded every one before it.
- A frame never depends on a frame that a frame before it was independent
  of: what the host left out stays out.

### Client

- The stream breaks at the first frame it lacks. A frame independent of
  that frame on mends it, as a keyframe does; the client asks with Missing
  where it asked for a keyframe: when a frame arrives that depends on a
  missing one, when frames have waited their time for one before them
  ([ADR 0026](0026-frames-wait-their-turn.md)), and when it left frames
  out to catch up ([ADR 0025](0025-a-bound-on-how-late-a-client-falls.md)).
  The same spacing of 500 ms.
- A frame that fails to decode, and a stream that has decoded nothing, ask
  for a keyframe: a decoder that failed is not trusted with less.
- Frames that wait for the one awaited go on when a frame independent of it
  comes first, and are dropped, as they are when a keyframe comes first.
  The late frame that comes after is discarded. One that comes before goes
  on, and the answer after it decodes too: it refers to frames the decoder
  has.

### Host

- Missing reports are kept until the next frame, by the earliest number
  they say. The host looks the frame up among the last 64 it sent, by the
  time it was shown at, and asks the encoder to forget it; the frame it
  then sends says from which number on it is independent. An encoder that
  cannot, or a number it does not know, is answered with a keyframe, at the
  spacing of keyframes. A keyframe that is due answers the reports too.
  While the screen stands still the picture is sent again to answer, and
  refined anew, as for a keyframe.
- **What a client can cost its host** ([ADR 0008](0008-clients-the-host-does-not-trust.md)):
  one report acted on a frame, a look-up among 64, up to 16 calls of 1 µs,
  and a frame made from an older picture, which costs what a frame does and
  is counted by rate control. Everything else is a keyframe at the spacing
  of keyframes.
- The line of the second gains `recoveries`, and the metric
  `host.recoveries`; the summary `frames_recovering`.

### Rate control

Left as it was. Its steps and its waits before going up were made for
changes that cost a keyframe; with changes that cost nothing, finer steps
and shorter waits would follow the link more closely, but nothing measured
asks for a particular change, and on a narrow link the stream already keeps
closer to what it carries than before (see below). It stays correct for an
encoder that needs a keyframe to change: that is still what `retarget`
allows. Left in the roadmap.

### Alternatives ruled out

- Refresh on request, long-term references: see above.
- Missing sooner than frames wait for a packet sent again: on QUIC's
  streams every frame comes, a round trip late; every lost packet would
  cost a frame made from an older picture, and at a round trip of 100 ms
  the report would still come too late.
- A client that drops a late frame once it has said it lacks it, so that
  its decoder holds what the encoder assumes: not needed, the answer refers
  only to frames before the lost one.
- Leaving FFmpeg's NVENC encoder as a fallback: it needs the same driver,
  and would not be run.

## Consequences

- A change of rate costs nothing. Over a link of 2.5 Mbit/s and 260 ms that
  loses one packet in 50, a 1080p test pattern took 6 to 8 keyframes in
  30 s where it took 21 to 26, and lost 1 to 11 frames where it lost 108
  to 147. Its frames waited 165 to 194 ms in `queue` where they waited 143
  to 150, and arrived 352 to 368 ms after their capture where they arrived
  324 to 334: without keyframes the connection is found to carry more, and
  the stream keeps closer to what the link carries. Rate control measured
  anew is in the roadmap.
- A frame lost for good costs a frame made from an older picture, while
  NVENC keeps one: until it has made 14 frames after the lost one, about
  230 ms at 60 frames a second. With the waits of
  [ADR 0026](0026-frames-wait-their-turn.md), on a round trip longer than
  about 80 ms the report comes too late, and a keyframe answers it. On
  QUIC's streams, which send every frame again, none of the runs below
  reached a recovery: frames are late, not lost. Datagrams, where frames
  are lost for good and known to be at once, are where it will tell, and
  long-term references or frames nothing refers to would reach further:
  in the roadmap.
- The host encodes 15 to 20% faster from pictures in memory, where the copy
  into FFmpeg's own picture goes, and as fast from pictures on the card;
  the stream is as large.
- Two NVENC sessions of one process, one opened and closed while the other
  runs, now and then crash a thread of driver 620.85.02 in `libnvcuvid`:
  reproduced with two threads in C against the header, with or without a
  context of their own. A host has one session at a time; the hardware
  tests run one at a time. More than one client (M2) will have to look at
  it.
- The decoders' test streams were made anew: H.264 allows gaps, and both
  keep 16 pictures.
- Tests: the layouts, the marking of H.264's parameter sets, the protocol,
  the client's and the host's handling of reports, and the host with an
  encoder that can and one that cannot, run everywhere. The card's
  behaviour is in ignored tests, one at a time:
  `cargo test -p cast-codec --all-features -- --ignored nvenc --skip the_streams_that_decoders_are_tested_with_are_made --test-threads 1`.

## Measurements

**On the card**, as above: the throwaway program encoded the same
generated pictures through NVENC's interface and through FFmpeg, decoded
them with GStreamer's NVDEC decoders, FFmpeg 7.1.3's own decoders (of the
flatpak runtimes on this machine) and Fedora's OpenH264, and compared the
brightness of every picture. Encoding times, the median of 290 frames of
the desktop whose text changes at 1080p and 2 Mbit/s, three runs:

| | NVENC's interface, 16 pictures | FFmpeg |
|---|---|---|
| HEVC, from memory | 1.99 to 2.07 ms | 2.05 to 2.29 ms |
| H.264, from memory | 2.21 ms | 2.39 to 2.43 ms |
| HEVC, on the card | 1.28 ms | 1.29 ms |
| H.264, on the card | 1.66 ms | 1.66 ms |

**Over a link made worse on purpose**: `cast-host --test-pattern`,
`cast-link` and `cast-client --no-window` on this machine, 32 s a run, the
client's reports of each second, the first two left out, as medians, with
the least and most frames shown; on the host, keyframes and recoveries sent,
its largest frame, changes of rate, and `encode`. The client decodes H.264
alone, through OpenH264. Before is the commit this step started from,
`b6182fb`. Load average 0.3 to 2.

| Link; stream | | Shown a second | Lost | `queue` | Capture to presentation | Keyframes (changes of rate) | Recoveries | Largest | `encode` |
|---|---|---|---|---|---|---|---|---|---|
| 20 Mbit/s, 50 ms each way, 1 in 100; 720p at 4 | before | 60.0 (54.5 to 65.4) | 0 | 16.8 ms | 89.3 ms | 1 (0) | | 7.3 kB | 1.3 ms |
| | **after** | **60.0 (52.9 to 66.5)** | **0** | **16.9 ms** | **89.3 ms** | **1 (0)** | **0** | **7.5 kB** | **1.1 ms** |
| 20 Mbit/s, 50 ms, 1 in 50; 1080p at 8 | before | 60.7 (46.0 to 65.9) | 8 | 70.5 ms | 161.1 ms | 20 (0) | | 17.1 kB | 3.3 ms |
| | **after** | **59.8 (50.8 to 70.9)** | **2** | **72.1 ms** | **161.6 ms** | **18 (0)** | **0** | **17.1 kB** | **2.7 ms** |
| the same, 1 in 50 to the host too | before | 59.8 (33.8 to 64.0) | 11 | 67.5 ms | 156.9 ms | 10 (0) | | 16.6 kB | 3.3 ms |
| | **after** | **59.7 (53.5 to 63.8)** | **13** | **68.4 ms** | **156.1 ms** | **14 (0)** | **0** | **16.9 kB** | **2.7 ms** |
| the same, 1 in 50 in bursts of 3 | before | 59.9 (54.7 to 66.5) | 0 | 27.8 ms | 112.3 ms | 1 (0) | | 17.2 kB | 3.3 ms |
| | **after** | **59.0 (54.7 to 66.5)** | **0** | **28.0 ms** | **111.4 ms** | **1 (0)** | **0** | **16.8 kB** | **2.7 ms** |
| 20 Mbit/s, 20 ms each way, 1 in 50; 1080p at 8 | before | 59.8 (57.7 to 62.8) | 0 | 16.9 ms | 67.9 ms | 1 (0) | | 16.8 kB | 3.4 ms |
| | **after** | **59.9 (56.8 to 62.8)** | **0** | **17.2 ms** | **67.0 ms** | **1 (0)** | **0** | **16.8 kB** | **2.8 ms** |
| 20 Mbit/s, 20 ms, 1 in 20 in bursts of 4; 1080p at 8 | before | 60.0 (55.9 to 61.9) | 0 | 7.6 ms | 53.7 ms | 14 (13) | | 16.1 kB | 3.3 ms |
| | **after** | **59.9 (53.7 to 61.9)** | **0** | **9.3 ms** | **55.1 ms** | **1 (30)** | **0** | **16.5 kB** | **2.7 ms** |
| 20 Mbit/s, 25 ms, 1 in 8 in bursts of 8; 720p at 4 | before | 59.7 (48.0 to 65.4) | 11 | 18.7 ms | 64.9 ms | 21 (20) | | 7.1 kB | 1.3 ms |
| | **after** | **59.5 (48.8 to 68.3)** | **0** | **19.5 ms** | **66.2 ms** | **1 (24)** | **0** | **7.3 kB** | **1.1 ms** |
| 20 Mbit/s, 25 ms, `--jitter 30 --reorder`, 1 in 50; 720p at 4 | before | 58.9 (25.9 to 63.4) | 2 | 23.8 ms | 75.3 ms | 16 (14) | | 6.1 kB | 1.3 ms |
| | **after** | **57.7 (36.8 to 62.8)** | **0** | **24.4 ms** | **75.9 ms** | **1 (25)** | **0** | **5.9 kB** | **1.1 ms** |
| 2.5 Mbit/s, 130 ms each way, 1 in 50; 1080p at 20, three runs | before | 53.6, 52.9, 51.9 (9.0 at the least) | about 180, 147, 108 | 142.5 to 150.4 ms | 323.6 to 334.0 ms | 24, 26, 21 (21, 21, 17) | | 15.0 to 18.1 kB | 3.2 ms |
| | **after** | **54.0, 52.9, 48.6 (9.9 at the least)** | **1, 2, 11** | **165.2 to 194.3 ms** | **351.9 to 368.4 ms** | **6, 6, 8 (22, 25, 23)** | **0** | **18.1 kB** | **2.5 ms** |

- No recovery in any run: where frames waited their time, on round trips of
  100 and 260 ms, the card no longer kept the picture before the lost
  frame, and a keyframe answered, as before. On shorter ones no frame
  waited its time: QUIC's packets sent again came first.
- Every keyframe beyond the first came from a change of rate before, and
  none after.
- Changes of rate came more often after on the links where the stream
  fills the link; they cost nothing now.
- The first run "before" on the narrow link lost about 180 frames by the
  client's reports of each second; its summary was not written.
