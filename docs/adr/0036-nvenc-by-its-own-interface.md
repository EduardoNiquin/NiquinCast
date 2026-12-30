# 0036. NVENC through its own interface

- Status: accepted; refined by 0037 (the start of a stream over a link
  narrower than `--bitrate`), 0038 (Missing once a second repair has had its
  time, by the round trip frames see), 0039 (a buffer of four frames), 0058
  (what is looked for after NVENC on Windows), 0060 (the CUDA driver, shared
  with a decoder), 0066 (fewer pictures kept in H.264 above 1080p), 0076 (a
  picture larger than the card encodes is made smaller) and 0078 (a lower floor
  on quality, and two passes in H.264)
- Date: 2026-12-21
- Refines: 0009 (bindings of a driver's library, written by hand and held
  to its header), 0013 (the encoder is no longer FFmpeg's), 0014 (what a
  client asks for after a frame it cannot use), 0025 (what a client that
  caught up asks for), 0027 (a change of rate costs no keyframe), 0030
  (what a client asks for once repair has had its time), 0031 (who makes
  the context of CUDA), 0033 (recovery without a keyframe), 0035 (an
  answer waits for the client's pace)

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

### What a decoder is asked to keep

With 16 pictures kept, the card signals the level that a buffer of 16
pictures of that size calls for; through FFmpeg, with the preset's 3 in
H.264 and 4 in HEVC, it signalled less:

| | 1080p | 1440p | 4K |
|---|---|---|---|
| H.264, 16 references (`max_dec_frame_buffering` 16, no reordering) | 5.1 | 6.0 | 6.0 |
| H.264 through FFmpeg, 3 | 4.2 | 5.1 | 5.2 |
| HEVC, 16 (`sps_max_dec_pic_buffering` 16) | 5.0 | 6.0 | 6.0 |
| HEVC through FFmpeg, 4 | 4.1 | 5.0 | 5.1 |

- **What the Windows client lends its decoder.** FFmpeg sizes the pool of
  Direct3D 11 surfaces of every H.264 and HEVC stream for the most
  references the codecs allow, whatever the stream says: one and 16
  (`ff_dxva2_common_frame_params`, FFmpeg 7.1), and the client adds the
  three it lends out (`PICTURES_LENT`): 20. A stream of 16 references uses
  at most 16 and the picture being decoded, and the three lent: all of the
  pool, and no more. Before, it used 4 of the 17. The pool does not grow:
  it already has room for the most a stream can ask. A frame that finds
  no room fails, and the client asks for a keyframe.
- **What could make a decoder refuse it.** A decoder of Direct3D 11 is
  made for a profile, a size and a format; FFmpeg checks the profile and
  passes no level, so level 6.0 is no reason to refuse. A card whose
  decoder takes no 4K, or fewer than 16 references, would refuse the
  stream at 4K or fail its frames; the structures of DXVA hold 16
  references in H.264, and 15 and the picture being decoded in HEVC, as
  many as these streams use. The gaps in H.264's frame numbers: FFmpeg fills
  them with pictures it does not decode on the card, which the frames
  after never refer to. Not tried on the laptop, which this machine cannot
  stand in for: it decodes no HEVC in the programs. In the roadmap.

### Protocol version 9

On top of version 8 ([ADR 0035](0035-a-client-says-what-it-decodes.md)),
whose Decode rate keeps its tag:

- **Video** gains `independent from`, a `u64` after `sequence`: the frame
  depends on no frame numbered this or higher. Its own number for an
  ordinary frame, zero for a keyframe. A larger number than its own is an
  error. 8 bytes a frame.
- **Missing** (`0x07`, reliable, a `u64` `since`): the client lacks the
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
- **A frame that answers Missing waits for the client's pace**, as a
  keyframe that is asked for does ([ADR 0035](0035-a-client-says-what-it-decodes.md)):
  the decoder has to decode it as it does any frame, and one sent sooner
  would be a frame more than it decodes, which the next would wait behind.
  Nothing is lost by the wait: the report is kept until a frame goes, and
  answered by that one, whichever frame of the source it is.
- The line of the second gains `recoveries`, and the metric
  `host.recoveries`; the summary `frames_recovering`.

### Recovery beside repair

Since video on datagrams ([ADR 0030](0030-video-on-datagrams.md)) a frame
that loses more than its parity is asked for again by the transport, an
eighth of a round trip and 10 ms after it is known short, and comes a
round trip later; a request that does not bring it is made again after a
round trip, 25 ms and the same allowance, five in all. The frames after it
wait their turn. So there are two ways to mend a stream: the repair brings
the lost frame itself, and every frame is shown, late; a frame independent
of the lost one makes the stream go on without it, and the frames in
between are never shown.

**Repair first; the answer to Missing where the repair has had its time.**
The client sends Missing at the moment it asked for a keyframe before: when
the frames that wait have waited a round trip and a half and 30 ms
([ADR 0026](0026-frames-wait-their-turn.md)). By then a repair that took
one request has come: one request takes a round trip and about an eighth
more. What is still missing has lost its first repair too, and its second
comes about two round trips and a quarter and 45 ms after the loss; the
answer to Missing comes two round trips and a half and 30 ms after it, and
a frame and the encoding later. So the next repair comes first, by about a
quarter of a round trip. Measured (below), the client sent Missing 15
times for a frame still on its way, at round trips of 30, 50 and 260 ms:
each time the frame came 1.3 to 200 ms after it asked, and no frame was
dropped for an answer that came first. It sent it 8 times for 7 frames the
transport gave up, all at 260 ms, out of reach: keyframes answered them,
as on `main`. The answer is for what the repairs do not bring.

- **Never both at once:** a client sends one request, Missing or a
  keyframe request, and the host answers it with one frame: independent of
  the lost ones where the encoder still refers to a frame before them, a
  keyframe otherwise. A report that the next frame cannot answer costs a
  keyframe, as the request did before.
- **Where it reaches:** the card keeps the 16 last frames, so a lost frame
  can be left out until it has made 14 after it. The report reaches the
  host about two round trips, 30 ms and a frame after the loss: at 60 frames
  a second, with round trips up to about 90 ms. Beyond, the host answers
  with a keyframe, as before this step; the client does not have to know
  the line, and asks the same way.
- **Nothing in the transport's contract.** The client sees numbers and
  arrival times; it is not told that a message is short, asked for, or given
  up. Being told when a message is given up would let it ask then, after
  five requests, which is later than it asks now, never sooner. Being told
  that a repair is on its way would spare an answer that the repair makes
  needless: in the runs, the one or two answers to Missing a run cost a
  frame each, up to 19.4 kB where frames were 17 kB, and no frame shown.
  Nothing measured pays for it.
- **What it changes, measured:** the frames lost and the frames shown are
  those of repair alone (below); the keyframes asked for at round trips of
  30 and 50 ms are frames made from an older picture, of a frame's size.

### Rate control

Left as it was. Its steps and its waits before going up were made for
changes that cost a keyframe; with changes that cost nothing, finer steps
and shorter waits could follow the link more closely, but nothing measured
asks for a particular change. On the link of 2.5 Mbit/s and 260 ms that
loses one packet in 50, three runs a side on datagrams: 3 keyframes where
`main` sent 16, the same 15 to 22 changes of rate, `queue` 6.8 to 7.0 ms
where `main`'s was 8.4 to 9.0, and 161 ms from capture to presentation
where it was 164. The 30 ms more in `queue` measured on QUIC's streams is
gone: there a frame that lost a packet held the frames behind it for a
round trip, and more frames were in flight. At one packet in 500 the
stream goes up a step or two when the connection says it carries 3 Mbit/s,
which a link of 2.5 does not, and comes down within seconds, as on `main`;
that is the connection's estimate, not the steps. Rate control stays
correct for an encoder that needs a keyframe to change: that is still what
`retarget` allows. Left in the roadmap.

### Alternatives ruled out

- Refresh on request, long-term references: see above.
- Missing sooner than frames wait their time, so that the answer races
  the first repair: a frame that loses more than its parity, about once a
  second at 2% in bursts, would cost a frame made from an older picture
  and the frames between it and the answer, which the repair shows.
- Missing later, once the transport gives a frame up: after five
  requests, beyond the reach of the card at any round trip worth the name,
  and through a contract the transport does not have.
- A client that does not ask for an answer above some round trip: the
  host already answers what is out of reach with a keyframe, as a
  keyframe request would be.
- A client that drops a late frame once it has said it lacks it, so that
  its decoder holds what the encoder assumes: not needed, the answer refers
  only to frames before the lost one.
- Leaving FFmpeg's NVENC encoder as a fallback: it needs the same driver,
  and would not be run.

## Consequences

- A change of rate costs nothing. On video on datagrams, over a link of
  2.5 Mbit/s and 260 ms, a 1080p test pattern takes 2 or 3 keyframes in
  30 s where it took 15 to 21; over 2.5 Mbit/s and 30 ms in bursts, 1
  where it took 24 to 38, and its frames wait 4 to 6 ms less. Rate control
  measured anew is in the roadmap.
- A frame lost for good costs a frame made from an older picture, while
  NVENC keeps one: until it has made 14 frames after the lost one, about
  230 ms at 60 frames a second, which round trips up to about 90 ms
  reach. Repair by request comes first; the answer is for what the repair
  did not bring. Long-term references or frames nothing refers to would
  reach further: in the roadmap.
- **The start of a stream over a link narrower than `--bitrate` loses
  frames that `main` did not.** Until the connection finds what it
  carries, rate control asks the encoder for all of `--bitrate`
  ([ADR 0027](0027-rate-control.md)); the connection starts at 1 Mbit/s and
  grows until packets queue. Over 2.5 Mbit/s and 260 ms it found its limit
  at 0.96 s, at 3.0 Mbit/s, the link's queue overflowed by 24 packets, the
  host sent nothing for a second, and five frames were given up by the
  transport: 17 to 24 frames lost in the first three seconds, the same in
  three runs out of three. The frames are the same, byte for byte, as
  those FFmpeg made: what differs is that FFmpeg opened its encoder 110 ms
  after the first frame was captured, and the connection then found its
  limit at 0.56 s, at 0.74 Mbit/s, below the link. With 110 ms of sleep
  put before this encoder's first frame, the connection found its limit at
  0.56 s, at 0.74 Mbit/s, in both runs, and one of them lost no frame. A
  start that does not depend on such timing is the connection's or rate
  control's to give: in the roadmap.
- The host encodes 15 to 20% faster from pictures in memory, where the copy
  into FFmpeg's own picture goes, and as fast from pictures on the card;
  the stream is as large.
- Two NVENC sessions of one process, one opened and closed while the other
  runs, now and then crash a thread of driver 620.85.02 in `libnvcuvid`:
  reproduced with two threads in C against the header, with or without a
  context of their own. A host never holds two: it probes its card once,
  before it listens, one codec after the other; it serves one client at a
  time, in one thread, and a stream's encoders are gone before the next
  client is taken; of a stream's encoders only the one chosen opens a
  session, and a session of another size is closed before the next opens.
  The hardware tests take turns by a lock of their own, as SDL's do, so
  the plain command runs them: side by side they also ran past the
  sessions a GeForce card gives at once, and opening one failed with 21
  (`NV_ENC_ERR_INCOMPATIBLE_CLIENT_KEY`) in four runs out of four. More than one client (M2) will have to look
  at it.
- The decoders' test streams were made anew: H.264 allows gaps, and both
  keep 16 pictures.
- Tests: the layouts, the marking of H.264's parameter sets, the protocol,
  the client's and the host's handling of reports, and the host with an
  encoder that can and one that cannot, run everywhere. The card's
  behaviour is in ignored tests:
  `cargo test -p cast-codec --all-features -- --ignored nvenc --skip the_streams_that_decoders_are_tested_with_are_made`.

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

**Against `main`, on video on datagrams**: `cast-host --test-pattern`,
`cast-link` and `cast-client --no-window` on this machine, 32 s a run, the
client's reports of each second, the first two left out, as medians, with
the least frames shown a second of all the runs of a row; frames lost over
the whole run; on the host, keyframes, changes of rate, answers to Missing
and its largest frame. The client decodes H.264 alone, through OpenH264.
`main` is `427b978` (video on datagrams, protocol 8), with FFmpeg's NVENC;
after is this step merged onto it. Scattered losses (`--scatter-losses`)
towards the client, and towards the host too where the row says; 20 Mbit/s
unless the row says less.

| Link; stream | | Shown a second | Lost | `queue` | Capture to presentation | Keyframes (changes of rate) | Answers to Missing | Largest |
|---|---|---|---|---|---|---|---|---|
| 50 ms each way, nothing lost; 720p at 4 | `main` | 60.0 (59.4) | 0 | 1.5 ms | 72.5 ms | 1 (0) | | 7.3 kB |
| | **after** | **60.0 (59.4)** | **0** | **1.5 ms** | **72.2 ms** | **1 (0)** | **0** | **7.5 kB** |
| 50 ms, 1 in 50 | `main` | 60.0 (59.4) | 0 | 1.5 ms | 72.6 ms | 1 (0) | | 7.3 kB |
| | **after** | **60.0 (59.4)** | **0** | **1.5 ms** | **72.3 ms** | **1 (0)** | **0** | **7.5 kB** |
| 50 ms, 1 in 50 each way | `main` | 60.0 (59.4) | 0 | 1.5 ms | 72.6 ms | 1 (0) | | 7.3 kB |
| | **after** | **60.0 (59.4)** | **0** | **1.5 ms** | **72.3 ms** | **1 (0)** | **0** | **7.5 kB** |
| 50 ms, 1 in 50 in fives | `main` | 60.0 (55.8) | 2 | 12.6 ms | 84.8 ms | 6 (5) | | 7.3 kB |
| | **after** | **60.0 (52.8)** | **0** | **12.5 ms** | **84.4 ms** | **1 (2)** | **0** | **7.5 kB** |
| 130 ms, 1 in 50 | `main` | 60.0 (59.4) | 0 | 1.5 ms | 152.6 ms | 1 (0) | | 7.4 kB |
| | **after** | **60.0 (59.4)** | **0** | **1.5 ms** | **152.3 ms** | **1 (0)** | **0** | **7.3 kB** |
| 130 ms, 1 in 50 in fives, three runs | `main` | 60.0, 60.0, 60.0 (42.7) | 0, 0, 0 | 56.4, 57.3, 56.5 ms | 212.6, 213.8, 212.7 ms | 2, 1, 1 (0) | | 7.5 kB |
| | **after** | **60.5, 60.0, 60.0 (6.0)** | **43, 0, 0** | **65.4, 63.7, 56.3 ms** | **222.0, 221.3, 212.2 ms** | **3, 1, 2 (0)** | **0** | **7.3 kB** |
| 2.5 Mbit/s, 130 ms, 1 in 50; 1080p at 20, three runs | `main` | 59.9, 59.5, 59.8 (8.0) | 0, 0, 0 | 8.5, 8.4, 9.0 ms | 164.6, 163.9, 163.4 ms | 16, 16, 16 (15, 15, 15) | | 16.1 kB |
| | **after** | **59.7, 59.5, 59.5 (7.9)** | **24, 24, 17** | **6.9, 6.8, 7.0 ms** | **161.3, 161.2, 161.5 ms** | **3, 3, 3 (17, 22, 22)** | **0** | **18.8 kB** |
| 2.5 Mbit/s, 130 ms, 1 in 500; 1080p at 20, three runs | `main` | 59.5, 58.9, 59.5 (12.9) | 25, 33, 34 | 13.8, 11.2, 9.5 ms | 171.4, 167.8, 167.5 ms | 21, 17, 16 (20, 16, 15) | | 16.1 kB |
| | **after** | **59.0, 59.5, 59.5 (6.0)** | **18, 24, 18** | **43.5, 8.9, 14.7 ms** | **203.8, 170.4, 182.8 ms** | **2, 2, 2 (24, 18, 19)** | **0** | **18.8 kB** |
| 2.5 Mbit/s, 15 ms, 1 in 50 in fives; 1080p at 20, three runs | `main` | 56.8, 59.4, 56.7 (38.8) | 2, 3, 0 | 17.0, 15.8, 18.8 ms | 60.0, 57.1, 61.3 ms | 38, 24, 37 (36, 22, 34) | | 14.8 kB |
| | **after** | **59.7, 59.9, 59.6 (44.0)** | **0, 0, 0** | **12.5, 12.2, 11.4 ms** | **52.8, 52.0, 51.5 ms** | **1, 1, 1 (20, 15, 19)** | **1, 2, 3** | **16.8 kB** |
| 25 ms, 1 in 50 in fives; 720p at 4, three runs | `main` | 60.0, 60.0, 60.0 (50.9) | 0, 0, 0 | 5.8, 5.9, 5.9 ms | 52.3, 52.2, 52.4 ms | 5, 5, 3 (3, 3, 2) | | 7.3 kB |
| | **after** | **60.0, 60.0, 60.0 (54.0)** | **0, 0, 0** | **5.9, 5.9, 5.9 ms** | **52.2, 52.0, 52.2 ms** | **1, 1, 1 (5, 3, 3)** | **1, 0, 1** | **7.5 kB** |
| 15 ms, 1 in 50 in fives; 1080p at 8, three runs | `main` | 60.0, 60.0, 60.0 (56.6) | 2, 0, 3 | 7.9, 8.5, 8.2 ms | 51.0, 51.7, 51.4 ms | 6, 4, 4 (5, 2, 2) | | 16.8 kB |
| | **after** | **60.0, 60.0, 60.0 (55.8)** | **0, 0, 0** | **8.3, 8.4, 7.9 ms** | **50.3, 50.6, 50.0 ms** | **1, 1, 1 (0, 2, 3)** | **1, 1, 1** | **19.4 kB** |
| 10 ms, 1 in 50 in tens; 1080p at 8, three runs | `main` | 60.0, 60.0, 60.0 (55.8) | 0, 0, 0 | 6.0, 6.0, 6.0 ms | 43.3, 43.4, 43.4 ms | 1, 1, 1 (0) | | 17.0 kB |
| | **after** | **60.0, 60.0, 60.0 (56.8)** | **0, 0, 0** | **6.0, 5.9, 6.0 ms** | **42.7, 42.6, 42.9 ms** | **1, 1, 1 (0)** | **0** | **16.7 kB** |

- **Better:** every row where `main` changed its rate or asked for a
  keyframe. Over 2.5 Mbit/s and 15 ms, three frames a second more at the
  least, no frame lost, 5 ms less in `queue` and 7 ms less to the screen;
  in bursts at 15 and 50 ms, no frame lost where `main` lost 2 or 3. After,
  every keyframe beyond the first answered a report at 260 ms, out of
  reach.
- **Worse:** the start of a stream over 2.5 Mbit/s and 260 ms (above, in
  Consequences): 17 to 24 frames lost in its first three seconds, in every
  run, where `main` lost none at one in 50. Over the rest of the run, no
  frame lost there at one in 50, and fewer than `main` at one in 500.
- **Within what runs of one side differ by:** the rest. The first run in
  fives at 130 ms lost 43 frames where the others lost none: a frame whose
  repairs the transport could not send ("a datagram grew too large for
  the path", twelve times), given up after five requests, and answered with
  a keyframe; it happened in no other run of either side. At one in 500 on
  the narrow link, one run's `queue` of 43.5 ms is that of three of its
  seconds in which the stream had gone up past the link, as `main`'s did
  in others.
- The answers to Missing, all at round trips of 30 and 50 ms, were frames
  of a frame's size, up to 19.4 kB where the frames around them were 17
  kB.

**On QUIC's streams**, before video on datagrams, against `b6182fb`, the
commit this step started from: `cast-host --test-pattern`,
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
