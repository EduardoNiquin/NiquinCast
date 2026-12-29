# 0017. Decoding on the graphics card of Windows

- Status: accepted; refined by 0020 (a frame where it arrived), 0031 (a
  picture on the card, on Linux, for an encoder), 0034 (the thread that
  presents waits for a refresh without the device), 0057 (pictures that
  a capturer makes) and 0060 (the same on Linux, on NVIDIA cards)
- Date: 2026-12-21
- Refines: 0010 (client threads), 0014 (decoding on the client)

## Context

[ADR 0014](0014-decoding-and-keyframes-on-request.md) left decoding on the
processor and held decoding on the graphics card until a Windows machine
with such a card could check it. The user named one: the work PC, a laptop
with an i7-1260P and an Iris Xe graphics card.

Step 8 of the roadmap, fewer copies per frame, came first in the list. It
was measured before it was started, at 1080p60 from the NVENC host to a
client on the same machine:

- Telling the allocator to keep the memory it is given back changes
  nothing: over 15 seconds the host's processor time went from 3.04 s to
  3.01 s and the client's from 5.24 s to 5.33 s. The cost that
  [audit 0001](../audits/0001-before-hardware-encoding.md#speed) found was
  that of raw frames, which a video codec replaced.
- Copying a decoded 1080p picture takes 0.06 ms, a captured one 0.18 ms
  and a captured 1440p one 0.37 ms, into a new buffer or a kept one. An
  encoded frame is about 40 kB.
- Decoding on the processor takes about 6 ms a frame.

The user moved step 8 to M3 and took this step instead. Two things shape
it:

- The decoder works on the thread that receives, and the renderer on the
  first thread of the program ([ADR 0010](0010-client-threads.md)).
- Layers do not know each other: the decoder and the renderer meet only in
  `cast-frame`, and only a `backend/` module names a platform.

## Decision

**One device: the window's**

- The SDL3 window draws with Direct3D 11, which SDL picks first on
  Windows, and hands out its device (`Sdl3Renderer::gpu_device`). The
  client gives it to `cast_codec::backend::decoders`.
- With one device, the card copies a picture from the textures of the
  decoder into the texture of the window, and the processor does nothing
  with it. Two devices would need textures shared between them and a
  synchronization of their own.
- SDL is told to make the device for several threads, and the renderer
  protects the context it draws with (`ID3D11Multithread`): the calls of
  the decoder and those of SDL take turns, one call at a time. The card
  runs the commands of one context in order, so the copy of a picture
  comes after its decoding without anything to wait on.

**A picture on the card is a kind of frame**

- `FrameBuffer::Gpu(GpuPicture)`. On Windows a `GpuPicture` is a slice of
  an array of NV12 textures, with what keeps the slice for it: FFmpeg's
  reference to the frame it decoded. Dropping the frame gives the slice
  back to the decoder.
- `cast-frame` gains a `backend/` of its own. `GpuPicture` and `GpuDevice`
  are types of Direct3D on Windows, from Microsoft's `windows` crate, and
  types without values elsewhere: code that handles them compiles on every
  system and is reached only where they exist.
- A decoder lends three pictures at a time beyond those it keeps: one on
  its way to the renderer, one waiting in the slot, one being shown. FFmpeg
  makes room for them when it opens.

**FFmpeg chooses, stream by stream, and falls back**

- A decoder that is given a device opens with it. FFmpeg decodes on the
  card when the first frame shows that the card takes the stream, and on
  the processor when it does not: a card without that codec or profile,
  or the one Windows draws with in software. The client logs where it
  decodes at the first picture, and again if that changes.
- A device FFmpeg cannot use at all leaves the decoder on the processor,
  with a warning.
- The renderer refuses a picture on another device, or not in NV12, and
  copies the picture rounded up to even sides, as NV12 is laid out.

## Consequences

- A Windows client whose card decodes the codec of its stream neither
  decodes nor copies a picture on the processor. What that gives on the
  laptop is in the roadmap, with the step.
- The `decode` stage of the report now ends when the card has the frame,
  not when the picture is ready: the card decodes in the background, and
  the copy waits for it on the card.
- CI has no card that decodes video. On Windows it checks that decoders
  given the software card decode on the processor, and every picture is
  right, and that the window shows a picture on its device from the slice
  it is in, and refuses one on another device. Decoding on a real card is
  checked by hand.
- A client run with `--no-window` has no device, and decodes on the
  processor.
- Nothing changes on Linux. Decoding on the card there (VA-API or Vulkan)
  belongs to the Linux client of M4.
- Step 8 moves to M3, with these measurements.
