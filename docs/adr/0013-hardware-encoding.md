# 0013. Hardware encoding through FFmpeg

- Status: accepted; refined by 0014 (FFmpeg on Windows, decoding, and
  keyframes on request in place of one every two seconds), 0021 (the
  floor on quality and the preset, measured), 0027 (a bitrate that
  changes while a stream runs), 0031 (pictures already on the card) and
  0033 (what else NVENC can do through FFmpeg after a lost frame, and
  intra-refresh, which stays off), 0039 (how far the encoder may run
  ahead of its rate) and 0058 (cards that are not NVIDIA's, on Windows); in part superseded by 0036 (NVENC through its own
  interface, in place of FFmpeg)
- Date: 2026-12-16
- Refines: 0001 (technology stack), 0003 (wire format), 0009 (native
  backends)

## Context

A screen sent as it is takes 8 MB a frame. [ADR 0001](0001-technology-stack.md)
chose FFmpeg to reach the encoders of graphics cards, NVENC first, HEVC
before H.264. This record settles how: which bindings, how the encoder is
set up, how host and client come to use the same codec, and who decides
when a keyframe is sent.

Numbers below were measured on the development machine: an RTX 3060 Ti,
FFmpeg 9.0, pictures of 1280×720 at 60 frames per second unless said
otherwise.

## Decision

**The bindings are the raw ones, behind a wrapper of our own**

- `ffmpeg-sys-next` with `libavcodec` alone, and one file,
  `backend/ffmpeg/ffi.rs`, that owns what FFmpeg hands out and frees it.
  Nothing outside that file is unsafe. It calls sixteen functions.
- The safe wrapper everyone uses, `ffmpeg-next`, does not build without
  `libavformat`, which nothing here needs. The other bindings link all
  seven libraries of FFmpeg, or lag behind the version the system has.
- The crate's licence, WTFPL, allows everything and is on no list of ours.
  `deny.toml` excepts that one crate.

**The library is the system's, on Linux, for now**

- The backend is the feature `ffmpeg` of `cast-codec`, as
  [ADR 0009](0009-native-backends.md) has it, and its dependency exists on
  Linux only: the host runs nowhere else yet. Where FFmpeg comes from on
  Windows is settled by the step that first needs it there, decoding.
- Only parts of FFmpeg under the LGPL are used. NVENC needs nothing that is
  GPL or not free. Which build is shipped with an installer is a question
  for M6.
- FFmpeg writes on the terminal of the process, past the log. It is told
  not to. A failure comes back as an error with the reason FFmpeg gives
  for its code.

**An app asks for the hardware's encoders without naming the hardware**

- `Hardware::probe()` finds which codecs the machine encodes by opening an
  encoder of each, once, when the host starts: a third of a second. A host
  without such hardware finds none, says so, and streams uncompressed.
- `Hardware::encoders(target)` makes one encoder for each, for one stream.
  An encoder holds nothing of the card until its first frame, opens for
  the size and layout of that frame (112 ms at 1080p), and opens anew when
  they change. The old session is closed first: a card has few to give.

**NVENC is set up for the shortest delay, and to cost nothing when
nothing happens**

- Its fastest preset with the tuning for ultra-low latency, no frame held
  back, no frame that depends on a later one. Encoding takes 3.1 ms at
  1080p and 5.2 ms at 1440p, the copy to the card included.
- No keyframe unless one is asked for, and one that is asked for starts
  the stream anew, with its parameter sets.
- The encoder may run ahead of its rate by what one frame takes at that
  rate, so no frame takes longer to send than the next takes to come.
- **A capped rate, not a constant one.** At a constant rate the card pads
  H.264 up to the target: a still picture took 20 Mbit/s of a 20 Mbit/s
  target, and 0.04 with a cap.
- **A floor on quality** (a quantizer no lower than 16). Without one the
  card goes on refining a picture that does not change: a still desktop in
  HEVC took 4.4 Mbit/s for as long as it stayed, and 0.4 with the floor.
  Moving stripes took 17.4 Mbit/s without it and 3.4 with it, for a
  difference nobody sees.
- The pixels go to the card as the screen has them, BGRX or BGRA, and the
  card turns them into the colours of the stream: BT.601, limited range.
  The stream says so, and that its primaries and transfer are sRGB's.

**Host and client agree on a codec in their greetings** (protocol
version 5)

- A greeting lists the codecs of its side: a host's in the order it wants
  them, HEVC, H.264, raw. The stream uses the first of the host's that the
  client lists. Each side works it out, so no message says it and no round
  trip is spent.
- Without a codec in common both end the connection, with an error that
  names what each has.
- A greeting of another version is read no further than its version. A
  version that changes the greeting is then still reported as a version
  that differs.

**The session decides when a keyframe is sent**

- The encoder contract gains `request_keyframe`. A host asks at the start
  of every stream, whatever the encoder did before, and every two seconds
  after that: a frame that goes missing takes with it every frame that
  depends on it, and a client cannot ask yet.
- The target bitrate is given when an encoder is made, from `--bitrate`.
  Nothing changes it while a stream runs, so the contract has no way to.

## Consequences

- **Nothing shows these streams yet.** The client has only the raw codec,
  so the two programs still agree on raw. What the card encodes is checked
  by tests that read the stream's structure: where it can be picked up,
  what each frame is made of, what it costs.
- Those tests need the card and are ignored by the gates. They are run by
  hand: `cargo test -p cast-codec --features ffmpeg -- --ignored`.
- The pictures cannot be looked at on the development machine either:
  Fedora's FFmpeg has no HEVC decoder, and H.264 only through OpenH264.
  The quality floor and the preset are first guesses until step 6 shows
  them.
- A frame is copied once into FFmpeg's picture and once more onto the
  card. Handing the card a frame that is already there belongs to M3.
- A keyframe every two seconds costs a burst the stream would not need if
  the client could ask. It goes when the client can.
- The encoder is told 60 frames per second for a screen, which is what
  capture asks for. A source that gives more spends more than the target.
- Cards that are not NVIDIA's have no encoder here yet.
