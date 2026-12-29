# 0031. A screen that stays on the graphics card

- Status: accepted; refined by 0036 (the context of CUDA made by the
  encoder's own backend, not by FFmpeg), 0056 (what a host does without
  being asked), 0057 (the same on Windows), 0058 (an encoder that takes
  pictures of Direct3D 11) and 0060 (a picture on the card, for a renderer)
- Date: 2026-12-21
- Refines: 0009 (a native library loaded when a program runs, not
  linked), 0011 (frames in memory), 0013 (the copies on the way to the
  card), 0017 (a picture on the card, on Linux)

## Context

The user asked on 2026-12-21 for what makes Parsec fast: the picture goes
from the frame buffer to the hardware encoder without leaving the
graphics card. On the host it left it twice. The desktop read every frame
back into memory for PipeWire ([ADR 0011](0011-screen-capture-on-linux.md)),
the capturer copied it once out of the memory PipeWire lends, and the
encoder copied it into FFmpeg's picture and FFmpeg onto the card again
([ADR 0013](0013-hardware-encoding.md)).

The first question was whether this stack can do it at all: Fedora 45,
KDE Plasma 6.8.4 on Wayland, an RTX 3060 Ti with NVIDIA's own driver
620.85.02, PipeWire 1.6.12, and Fedora's FFmpeg 9.0.3. On that driver a
DMA-BUF cannot be handed to CUDA, which NVENC takes pictures through, and
nothing may be installed. The answer was sought with throwaway programs
before any code was written.

**What the desktop offers.** Asked for DMA-BUFs with the modifiers this
card's EGL reads, KWin offers BGRx and BGRA, each in the block-linear
tiles of NVIDIA, uncompressed (`0x0300000000606010` to `…15`) and
compressed (`0x0300000000e08010` to `…15`), and leaves the modifier open
for a first round. Given the list with the flag that leaves the choice to
it (`SPA_POD_PROP_FLAG_DONT_FIXATE`), it allocates and settles on one in a
second round: `0x0300000000e08014` for a 2560×1440 screen, in BGRx, one
plane at offset 0, rows 10240 bytes apart, three buffers that take turns.
It announces no explicit synchronization: it has no parameter of the
kind `SPA_META_SyncTimeline`, and a consumer that asks for one gets
buffers with nothing in them while KWin logs "Received stream buffer that
does not contain user data". What a consumer owes before reading is
therefore what the driver does with a DMA-BUF's implicit fences, and
KWin's own wait before it hands a buffer on.

**The ways from a DMA-BUF to NVENC, tried.** Each was tried with buffers
made as KWin makes them, by GBM in BGRx with its modifier, drawn into
with OpenGL, and every picture was read back and compared with what was
drawn:

| Way | What happened |
|---|---|
| FFmpeg alone: the DMA-BUF as a frame of DRM, mapped to Vulkan, transferred to CUDA | KWin's compressed tiles cannot be mapped (`VK_ERROR_FORMAT_NOT_SUPPORTED`). Uncompressed ones are, but the transfer to CUDA fails: FFmpeg refuses a context of frames derived from DRM as the source of a transfer, and with a context of its own exporting the semaphore fails (`VK_ERROR_FEATURE_NOT_PRESENT`): memory imported from a DMA-BUF cannot go on to CUDA |
| EGL reads the DMA-BUF, CUDA registers the image of EGL (`cuGraphicsEGLRegisterImage`) | `CUDA_ERROR_INVALID_VALUE` for every modifier: that interface takes no DMA-BUF on a desktop card |
| EGL reads it as a texture of OpenGL, CUDA registers that texture | `CUDA_ERROR_INVALID_VALUE` |
| The same texture drawn into a texture of one's own (`glBlitFramebuffer`), which CUDA registers once and copies from into NVENC's memory | Works, every picture as drawn, for every modifier the card reads. `glCopyImageSubData` instead of the blit refuses the copy between the two formats |

The last is what Sunshine does for NVENC on Wayland. NVENC through FFmpeg
then takes the picture as a frame of CUDA in RGB0 and turns it into YUV
itself, as it did BGRx in memory; it encodes memory it did not allocate.
The frames came back from NVENC and OpenH264 as close to the picture
drawn as those encoded from memory, to the hundredth.

## Decision

**The capturer copies the screen on the card into memory of the
encoder's CUDA**

- With an encoder's card, the PipeWire capturer asks for DMA-BUFs in
  each layout it reads some modifier of, with the modifiers EGL lists for
  that layout on that card and does not read only as an external
  texture, the choice left to the desktop; and after those, for memory,
  as before.
- Each picture is read through EGL on the card's own display (the
  device platform, without a window), drawn into a texture of the
  capturer's, and copied by CUDA into memory of the encoder's context,
  in the capturer's own stream, which it waits for. The DMA-BUF goes back
  to the desktop at once, as memory did.
- The picture is the capturer's from then on: memory of a pool that a
  frame gives back when it goes, and that the capturer and its last frame
  free. A host that keeps the last picture of a still screen to send it
  again ([ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md))
  keeps that memory and none of the desktop's three buffers, which the
  desktop draws on meanwhile.
- A frame is stamped before it is copied, as one in memory, so the copy
  counts in `capture`.

**A picture on the card is a kind of frame on Linux too**

- `cast-frame`'s `backend/` gains `cuda.rs`. On Linux `GpuDevice` is a
  context of CUDA, as a number with what keeps it, and `GpuPicture` rows
  of RGBX pixels in memory of it, with what keeps them. On Windows they
  are still the textures of Direct3D 11 a decoder makes
  ([ADR 0017](0017-decoding-on-the-graphics-card.md)), and the same names
  serve a capturer there in M4. Neither holds anything of a library.
- A renderer and a decoder off Windows refuse such a device or picture:
  none decodes onto the card here.

**The app hands the encoder's card to the capturer, and the session
keeps the capturer to memory when the encoder takes nothing on the
card**

- `Hardware::probe` opens a context of CUDA through FFmpeg where NVENC
  encodes, and `Hardware::gpu_device` hands it out. `screen(memory,
  device)` takes it. The host passes one to the other, as the Windows
  client passes its window's device to its decoders.
- NVENC's encoders take a frame on that card where it lies, and one in
  memory as before. A frame from the other place opens the session anew,
  with a keyframe.
- `Encoder::takes_gpu_pictures` says which encoders take such frames.
  The raw codec takes none. A host that streams raw pixels to a client
  that decodes no video calls `Capturer::keep_to_memory` once it has
  chosen its encoder, before it takes a frame.
- That, a picture that cannot be copied, and a desktop that lends none on
  the card all end the same way: the capturer tells the desktop it takes
  memory alone, which starts the stream anew, and leaves out every
  picture on the card meanwhile. A host never fails to stream because of
  the card.

**EGL, OpenGL and CUDA are loaded when a capture starts**

- They are the libraries of the card's driver (`libEGL.so.1`, which
  hands out OpenGL's functions, and `libcuda.so.1`), loaded with
  `libloading`. A build needs no package of theirs, CI none, and a host
  that lacks them, or whose card is not NVIDIA's, captures in memory and
  says so in its log. This is not a feature of its own: it is part of the
  `pipewire` backend, which has the libraries wherever it has a card.
- The bindings are written by hand: 24 functions of EGL and OpenGL and 15
  of CUDA, in `cast-capture`'s `backend/pipewire/card/`; FFmpeg's frames of
  CUDA in `cast-codec`'s `ffi/card.rs`.

**A host does it when asked, until it has been seen on a real screen**

- `cast-host --on-card` hands the card to the capturer; without it the
  screen comes through memory, as before this record.
- The way was proven on buffers made as KWin makes them, not on KWin's
  own: the portal asked its user again each time it was opened for the
  step, and nobody was there to answer. A copy that fails falls back to
  memory by itself; a picture that is copied while the desktop still draws
  it does not, and the desktop offers no explicit synchronization. What a
  host does by default must not rest on that unseen.
- Once the picture has been looked at, the option goes and the card is the
  default: the roadmap keeps the check.

**Alternatives ruled out**

- A frame that is the DMA-BUF itself, imported by the encoder. It would
  have to keep the desktop's buffer until the frame goes, and a still
  picture is kept for as long as the screen stands still: the desktop has
  three. Giving one back means queueing it on the loop of PipeWire, from
  the thread that drops the frame.
- The device given by the session after the handshake, instead of by the
  app when the capture opens. Every stream would start in memory, open
  NVENC twice and renegotiate with the desktop; it is kept for the raw
  codec alone.
- Linking EGL and CUDA as a feature, as other native libraries are
  ([ADR 0009](0009-native-backends.md)). CUDA has no package a build can
  link on CI, and a host built with it would not start on a machine
  without NVIDIA's driver.
- Vulkan of our own (`ash`), importing the DMA-BUF and copying it into
  memory that CUDA imports: more bindings than EGL and OpenGL for the
  same copy, and the semaphores FFmpeg could not export.
- Converting to YUV on the way, as Sunshine does with shaders: NVENC does
  it, and a shader would be one more thing to keep.

## Consequences

- On this machine a picture neither goes to memory nor comes back. See
  the measurements: half of what capture and encoding took at 1440p, and
  the desktop no longer reads the screen back.
- The host holds a context of CUDA from its start, where it has an
  NVIDIA card, and the capturer one of OpenGL while it captures. The
  pictures kept, a few, are in memory of the card: 14.7 MB each at 1440p.
- On Linux a picture on the card is NVIDIA's: other vendors' encoders,
  which take DMA-BUFs as they are, would want the DMA-BUF in the frame.
  They are in the roadmap.
- Not checked on the real screen: the portal asked its user twice when
  the throwaway programs opened it again, and the brief says not to go on
  then. KWin's negotiation, its tiles and the copy were each checked
  apart: the negotiation and the fall back to memory against a source of
  PipeWire made to behave as KWin does, the copy against buffers made as
  KWin makes them. Whether a picture is read before KWin has finished
  drawing it, which only implicit synchronization prevents, is to be
  looked at by eye. The roadmap says how.
- Tests: what is negotiated, where a format says the pictures are, the
  kinds of buffer, the fall back of the slot and of the session, and the
  frame type run everywhere. The copy, NVENC on the card, and the node of
  PipeWire need the card and are ignored, run by hand:
  - `cargo test -p cast-capture --features pipewire -- --ignored pipewire::card::`
  - `cargo test -p cast-codec --all-features -- --ignored on_the_card`
  - `CAST_PIPEWIRE_NODE=<id> cargo test -p cast-capture --features pipewire -- --ignored on_the_card_from`,
    with a node that lends DMA-BUFs.

## Measurements

On the development machine: an RTX 3060 Ti, driver 620.85.02, FFmpeg
9.0.3, a release build. Buffers made as KWin makes them: GBM, BGRx, in
tiles `0x0300000000e08014`, three that take turns, each drawn into with
OpenGL and waited for before it is read. 120 frames a run, the first
three left out; medians. The 90th percentile was up to 0.26 ms above the
median on the card, and up to 1.1 ms in memory. Other agents built and tested on
the machine meanwhile (load average 1.5 to 3).

"In memory" is what the host did: the desktop's read-back
(`glReadPixels` of the buffer into memory, as KWin does for a consumer of
memory), the capturer's copy out of it, and FFmpeg's copy into its
picture with the encoding. "On the card" is EGL, the blit, CUDA's copy and
the wait for it, then the encoding of the frame of CUDA.

| | Desktop's read-back | Capture | Encode, HEVC | Encode, H.264 | Capture and encode, HEVC |
|---|---|---|---|---|---|
| 1920×1080 in memory | 0.74 to 0.77 ms | 0.35 to 0.49 ms | 2.49 to 2.50 ms | 3.43 to 3.49 ms | 2.85 ms |
| 1920×1080 on the card | none | 0.44 to 0.50 ms | 1.40 to 1.44 ms | 2.04 ms | 1.84 ms |
| 2560×1440 in memory | 1.31 to 1.49 ms | 0.79 to 1.32 ms | 4.65 to 5.93 ms | 6.36 to 6.41 ms | 5.4 to 7.2 ms |
| 2560×1440 on the card | none | 0.48 to 0.58 ms | 2.29 to 2.31 ms | 3.45 ms | 2.8 to 2.9 ms |

Ranges are over three runs for HEVC and two for H.264; one run of the
capture on the card at 1080p took 0.79 ms, while a build ran. A picture
decoded by OpenH264 came back within 0.72 of the drawn brightness, on a
scale of 255, at 1440p, and 0.88 at 1080p, either way.

The same with the host itself, on the screen: not measured, see above.
The figures to compare are the medians of `capture` and `encode` in the
host's line of the second, before and after, with the same picture on
the screen; and the desktop's own time, which the host's report does not
show, with `pidstat -p $(pidof kwin_wayland) 1` and `nvidia-smi dmon -s u`.
The harnesses are not kept: they need GBM, and what they show the
ignored tests hold the code to.
