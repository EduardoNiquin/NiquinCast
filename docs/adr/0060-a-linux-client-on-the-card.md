# 0060. A Linux client on the graphics card

- Status: accepted; refined by 0066 (the processor goes on with a stream
  that the card gives up on)
- Date: 2026-12-28
- Refines: 0009 (another library of a card's driver, loaded when a program
  runs), 0014 (decoding on the client, without FFmpeg), 0017 (decoding on
  the card and showing it there, on Linux), 0031 (a picture on the card that
  a decoder makes, for a renderer) and 0036 (the CUDA driver, which NVENC
  shares)

## Context

A client on Linux decoded with the FFmpeg of its system. Fedora's has no
decoder of HEVC, and decodes H.264 with OpenH264, a frame late. Each picture
came in memory and was copied to the card to be shown. On Windows the client
decodes on the card and its picture never leaves it
([ADR 0017](0017-decoding-on-the-graphics-card.md)).

Two families of cards matter: NVIDIA's with its own driver, which the
development machine has (an RTX 3060 Ti, driver 620.85.02, Fedora 45), and
Intel's and AMD's with Mesa. Only the first can be tried here.

**The ways to decode, as they are on this machine**

| Way | What was found |
|---|---|
| NVDEC through its own interface, `libnvcuvid.so.1` | The driver brings it. Its library has a parser that takes the stream apart, keeps the reference pictures and says what to decode. HEVC and H.264 both came out right, a picture for every frame |
| FFmpeg's decoding on a card | Fedora's FFmpeg 9.0.3 lists `cuda`, `vaapi` and `vulkan`, but each is a part of FFmpeg's own decoders of H.264 and HEVC, which that build leaves out, as it does `h264_cuvid` and `hevc_cuvid`. Asked to decode HEVC with either of `cuda` and `vulkan`, it finds no decoder |
| VA-API, `libva` | No driver for this card: `vainfo` fails. It takes a stream already taken apart, so the parser and the reference pictures would be this program's. Fedora took H.264 and HEVC out of its Mesa in 2022, which leaves AMD's cards without them until the user adds a package from elsewhere; Intel's driver is not Mesa's |
| Vulkan Video | This driver offers both codecs, and Mesa's drivers do as well where they are built with them. It too takes a stream already taken apart. GStreamer's decoders, whole programs over 1,200 frames of 1080p HEVC on a busy machine: 2.1 and 2.4 s through Vulkan, 1.4 and 1.6 s through NVDEC. Mesa's driver in software, `llvmpipe`, offers no video |

**The ways to show it.** SDL 3.4 tries OpenGL first on Linux, then OpenGL ES,
Vulkan, its GPU interface and software. Its OpenGL renderer keeps an NV12
picture in two textures and says their numbers, and CUDA fills textures of
OpenGL. It takes a DMA-BUF through no interface of its own. A picture decoded
by Vulkan would reach it only through memory shared between the two; SDL's
Vulkan renderer would have to be handed a device made with a queue for video.

## Decision

**NVDEC through its own interface, for NVIDIA cards**

- `cast-codec` gains a backend `nvdec`, a feature the client turns on. It is
  built on Linux alone. The bindings are written by hand as NVENC's are
  ([ADR 0036](0036-nvenc-by-its-own-interface.md)): ten functions, and the
  eight structures they take, held to the size the fields of the header add
  up to.
- **A frame in, its picture out.** The parser is told that every packet is a
  whole frame, without which it waits for the next to see where this one
  ends, and that no picture waits to be shown.
- What a client says it decodes is what the card says it decodes, asked when
  the client starts. HEVC comes first, as before, and a codec the card does
  not take is left to FFmpeg.
- A frame that gives no picture, or one of which the card made up a part, is
  an error, for which the client asks its host for a keyframe. The next frame
  starts the stream on the card anew.
- The decoder lends its picture where the card left it, up to four at a time:
  the three of ADR 0017 and the one just made. A picture keeps its decoder
  alive, so that a stream may change size while one is shown.

**The window hands out the card it draws with, as on Windows**

- The window makes a context of CUDA on the card that OpenGL draws with, and
  the decoder decodes in it. Where OpenGL draws on another maker's card, or
  SDL does not draw with OpenGL, the window has none to hand out.
- Each picture is copied once on the card, into the two textures of the
  window, which are registered with CUDA when the first picture comes. Both
  the decoder's and the window's work go into the stream of the context,
  which the card does in order: the memory of a picture that was given back
  is written again only after it was copied. Nothing waits for that on the
  processor.
- **A picture that cannot be copied so goes through memory**: the window reads
  it back and hands it to SDL, says so once in the log, and keeps to it for
  that size of the stream.
- **A decoder that was given no card has one of its own**, the first of the
  machine, and hands its pictures out in memory. A window drawn in software,
  or on the other card of a laptop, takes HEVC all the same.

**What a picture on the card is says how it lies**

- `GpuPicture` on Linux gains a `GpuLayout`: packed pixels, which a capturer
  makes for an encoder, or the two planes of NV12, which a decoder makes for
  a renderer. Encoder and renderer each match on both, and refuse the one
  that is not theirs.
- The CUDA driver moves out of NVENC's backend into one that both share. The
  window has its own few functions of it, as the capturer does: layers do not
  know each other. The roadmap keeps bringing them together.

**Intel's and AMD's cards wait.** Vulkan Video is the way for them, because
one backend would serve both, and NVIDIA's too. It costs a parser of the
headers of both codecs and the keeping of their reference pictures, some of
the hardest code to get right, and there is neither a card nor a software
driver here to try it on. Such a client decodes as before.

**No option.** With `CUDA_VISIBLE_DEVICES=-1` in its environment, which is
the driver's own, a client finds no card and decodes on the processor.

## Consequences

- A Fedora client with an NVIDIA card takes HEVC, and neither decodes nor
  copies a picture on the processor.
- Without such a card or its driver all is as it was, and the log says what
  was missing.
- FFmpeg falls back to the processor within a stream when the card gives up
  on it. This decoder does not: the client's requests for a keyframe go on,
  and a keyframe that fails ends the stream, as with any decoder. The host's
  streams are of what the card says it takes.
- The client holds a context of CUDA and the pictures the stream refers to:
  258 MiB of the card at 1080p, 308 at 1440p.
- **Not looked at on a real screen**, because nothing may open a window there.
  What was seen is SDL's `offscreen` driver, which draws with the same
  OpenGL on the same card, read back. To look at it, on the machine with the
  card: `cast-host --test-pattern --width 1920 --height 1080`, and
  `cast-client` at it, in a window and with `--full-screen`. The log has to
  say `pictures_stay_in=Card` and no warning; the colours have to be those of
  a client started with `CUDA_VISIBLE_DEVICES=-1`; and nothing may tear or
  jump back. `present` with the display waited for, and the desktop's own
  part, are only known there: the report says the first.
- Tests that need the card are ignored, and run by hand:
  - `cargo test -p cast-codec --all-features -- --ignored nvdec`
  - `cargo test -p cast-render --all-features -- --ignored cuda`
- NVENC's own tests now check HEVC as well, by decoding it on the card: what
  comes back after a loss is what a decoder that had every frame makes.

## Measurements

On the development machine, release builds, host and client on it, the
host's test pattern at 60 frames a second for 20 seconds with `--no-vsync`,
two runs of each while little else ran. The client before this record against
the client after it. "OpenGL" is SDL's `offscreen` driver with its OpenGL
renderer, "software" its `dummy` driver with the one in software. Medians of
the seconds after the fifth; processor time is that of the whole client,
divided by its frames.

| 1920×1080 | Codec | `decode` | `present` | Latency | Processor, a frame |
|---|---|---|---|---|---|
| Before, OpenGL | H.264 | 21.8 ms | 0.2 to 0.3 ms | 27.0 to 27.1 ms | 5.6 to 6.3 ms |
| After, OpenGL, on the card | HEVC | 0.7 and 1.1 ms | 0.1 and 0.4 ms | 5.5 and 10.9 ms | 0.9 to 1.0 ms |
| After, OpenGL, no card found | H.264 | 21.8 to 21.9 ms | 0.3 ms | 27.0 ms | 5.7 to 5.8 ms |
| Before, software | H.264 | 21.8 to 22.0 ms | 2.0 ms | 29.1 to 29.2 ms | 7.4 to 7.5 ms |
| After, software, through memory | HEVC | 1.8 ms | 2.0 ms | 8.5 to 8.9 ms | 3.5 to 3.6 ms |

| 2560×1440 | Codec | `decode` | `present` | Latency | Processor, a frame |
|---|---|---|---|---|---|
| Before, either; after, no card found | H.264 | ends at the first keyframe | | | |
| After, OpenGL, on the card | HEVC | 1.1 ms | 0.1 ms | 9.2 to 9.4 ms | 0.6 to 0.9 ms |
| After, software, through memory | HEVC | 3.0 to 3.5 ms | 2.8 to 3.9 ms | 13.8 to 17.2 ms | 5.2 to 6.7 ms |

- The slower run on the card at 1080p was one in which others built on the
  machine: its host took 8.6 ms instead of 4.6 too.
- Of the 21.8 ms before, 16.7 are the frame that OpenH264 is late.
- `decode` ends when NVDEC hands the picture out, and `present` when the copy
  was asked for, as on Windows: the card may still be at work. With the
  picture read into memory, which waits for all of it, `decode` is 1.8 ms.
- What was decoded was shown whole. 3,000 pictures of 2560×1440, half in
  each codec, each of one shade, decoded on one thread as fast as another
  showed them and read back from the window: none held any of another.
- **Not measured:** the wait for a display, and what the desktop's
  composition adds, which these drivers have none of.
