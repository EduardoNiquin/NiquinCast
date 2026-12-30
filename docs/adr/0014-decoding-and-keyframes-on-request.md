# 0014. Decoding on the client, and keyframes on request

- Status: accepted; refined by 0017 (decoding on the graphics card of
  Windows), 0021 (a still picture sent again, for a decoder that is a frame
  late), 0025 (a keyframe asked for by a client that fell behind), 0026 (a
  frame that arrives out of order waits), 0033 (a keyframe asked for while
  frames wait on for the one before them), 0036 (a frame independent of the
  missing ones asked for in place of a keyframe), 0060 (NVIDIA cards on Linux,
  without FFmpeg), 0066 (a keyframe that fails goes to another decoder) and
  0076 (a client that decodes a codec no more connects again without it)
- Date: 2026-12-16
- Refines: 0003 (wire format), 0009 (native backends), 0010 (client
  threads), 0013 (hardware encoding)

## Context

[ADR 0013](0013-hardware-encoding.md) gave the host encoders that nothing
could decode. A client has to decode what they make, show it, and go on
when a frame is lost: the frames of a video codec depend on the ones before
them, which the raw codec's never did. FFmpeg has to come from somewhere on
Windows, where the client matters most.

Numbers below were measured on the development machine, host and client on
it: an RTX 3060 Ti, Fedora's FFmpeg 9.0, 60 frames per second.

## Decision

**Decoders are FFmpeg's, whichever the system's build has**

- `cast_codec::backend::decoders()` opens FFmpeg's decoder for each video
  codec and returns the ones that open. An app lists them to its host and
  adds the raw one. What a system decodes is a fact about that system: the
  FFmpeg of Fedora has no HEVC decoder at all, and for H.264 only OpenH264.
- A decoder is asked for no delay: no threads that work on whole frames,
  which give each picture a frame late.
- **A decoder may still be a frame late**, and OpenH264 is: of each frame
  it makes the picture of the one before. The contract admits it. `decode`
  returns the picture that is ready, if one is, with the time of its own
  frame, which goes into the decoder with the frame and comes back with
  the picture. FFmpeg's own decoders, the ones a Windows client has, are
  not late.

**On Windows FFmpeg is built from source by vcpkg, and linked in**

- `ffmpeg[core,avcodec]` for `x64-windows-static-md`: its codecs and
  nothing else, as a static library. Nothing under the GPL is in that set,
  and a client is one file with nothing to install beside it, as
  [ADR 0009](0009-native-backends.md) did with SDL3.
- Built from source, pinned by vcpkg, instead of a build someone else made
  and offers for download.
- CI builds it once, which takes a quarter of an hour, and keeps it until
  what is built changes. A test that runs on Windows alone holds that
  build to decoding both codecs.

**A decoded picture stays in the planes it was decoded to**

- `cast-frame` gains a second kind of buffer: brightness for every pixel
  and colour for every square of two by two, in three planes. The pixel
  format moves from the frame to the packed buffer, the one it describes.
- The renderer puts the planes in a texture of that kind and the graphics
  hardware turns them into colours. Turning them into packed pixels on the
  processor first would cost a pass over every pixel and three times the
  memory to hand over.
- What the numbers mean as colours is in the protocol: BT.601, limited
  range. SDL takes exactly that for such a texture, and a test holds it to
  it.

**A stream that lost a frame waits for a keyframe, and asks for one**
(protocol version 6)

- A client follows the frames by their numbers. When one is missing, every
  frame after it is of no use until a keyframe: it is discarded, not
  decoded, because a decoder makes a picture of such a frame and the
  picture is wrong. A stream starts in the same state.
- The client then asks: the one message a client sends after its greeting.
  It asks again every 500 ms until a keyframe comes, since a request can
  be late like anything else.
- A frame that fails to decode and is no keyframe is treated the same way.
  A keyframe that fails to decode ends the session: it depends on nothing,
  so another would fail as well.
- A host sends a keyframe first and then when asked, in the next frame it
  sends, no more often than every 250 ms. A client that asks more often is
  given fewer than it asks for. The keyframe every two seconds of ADR 0013
  is gone.

## Consequences

- **The two programs now stream video.** At 1080p60 the host spends a
  quarter of a core where the raw stream took one, sends every frame where
  it skipped some, and the transport all but disappears from the
  processor. What comes back is within 51 dB of what went in for a desktop
  and 55 dB for moving stripes: the same picture, to the eye.
- Decoding in software takes 6 ms a frame at 1080p on this machine, on one
  thread. Decoding on the graphics card of a Windows client, and showing
  the picture without bringing it back to memory, is the next step and not
  this one: it cannot be checked without such a machine.
- **A client on Fedora is a frame behind**, and the last frame before a
  screen stops changing is shown only when it changes again. FFmpeg's
  decoders do not have this. A host that sent one more frame after a pause
  would end it, and would also let a still picture reach full quality.
- A frame that arrives out of order costs a keyframe: the client does not
  wait for the frame it depends on. Waiting a little would be cheaper on a
  network that reorders, and belongs to M3.
- The streams kept for the decoder tests were made by one card. Whoever
  changes what the card is asked for makes them anew, with the test that
  says so.
- The Windows client is built and its tests run in CI, where it decodes
  the streams kept for both codecs. Nobody has watched a stream on it yet.
- Linked in as a static library, FFmpeg leaves two libraries of Windows for
  the program to name, for encoders of that system this project does not
  use.
