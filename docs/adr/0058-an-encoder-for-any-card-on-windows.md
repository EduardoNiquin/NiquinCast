# 0058. An encoder for any card on Windows

- Status: accepted; refined by 0076 (a card that is lost is looked for anew)
  and 0082 (HEVC too, and pictures larger than it takes)
- Date: 2026-12-28, amended 2026-12-29 with what a first card made of it
- Refines: 0009 (a library of the system's, loaded when a program runs),
  0013 (cards that are not NVIDIA's), 0031 (an encoder that takes pictures
  of Direct3D 11), 0036 (what is looked for after NVENC, and recovery
  without a keyframe where there is no NVENC) and 0039 (the buffer of four
  frames, for other encoders)

## Context

The first Windows machine to be a host is a laptop with Intel's Iris Xe and
no NVIDIA card. A host encodes through NVENC alone
([ADR 0036](0036-nvenc-by-its-own-interface.md)), so that laptop would send
its screen uncompressed.

An encoder for this project has to give one frame for each picture before it
is given the next, change its rate and make a keyframe while it runs, and,
better, leave a lost frame out of what the next ones refer to. It should take
pictures where a capturer puts them, in textures of Direct3D 11. These ways
lead to the encoder of a card that is not NVIDIA's:

| | Media Foundation | FFmpeg `h264_mf` | FFmpeg `h264_qsv` | oneVPL itself |
|---|---|---|---|---|
| Cards | Intel, AMD, NVIDIA, Qualcomm | the same | Intel | Intel |
| A new rate in the stream that runs | yes | no, only when it is opened | yes, by a reset of the encoder | yes |
| A keyframe when asked | yes | yes | yes | yes |
| Leaves a lost frame out | long-term references, where the driver has them | no | no | lists of references |
| Low latency can be asked for | yes | not in 8.0 | yes | yes |
| Waits for a stuck encoder | as long as we choose | without end | - | as long as we choose |
| What the build carries | nothing | FFmpeg in the host | FFmpeg and libvpl in the host | libvpl, and bindings for it |

This was read from the sources of FFmpeg 8.0 and from the documentation of
Microsoft and Intel, not measured. The host does not link FFmpeg today;
only the client does.

## Decision

**Media Foundation, called by its own interface.** It reaches every
vendor's card by one way, does while it runs all that FFmpeg's use of it
cannot, and the `windows` crate that the workspace already has declares it.
NVENC is looked for first, and Media Foundation on Windows after it.

**Its library is loaded when a host looks for its encoders.** The N editions
of Windows and Windows Server lack `mfplat.dll`, and a program that names it
among the libraries it needs does not start there. Without it the host says
so in its log and streams uncompressed, as before.

**The first card with an encoder that encodes.** Cards are asked in the order
Windows names them. Each encoder is tried with one black picture; one that
does not give its frame within two seconds holds pictures back, and is not
used. The device made for it is the one a capturer is handed.

**What an encoder is asked for:**

| | Asked | Without it |
|---|---|---|
| Rate | the bitrate as the mean, with a cap 1.75 times as high | a constant rate |
| Buffer | the bits of four frames ([ADR 0039](0039-an-encoder-that-keeps-to-its-rate.md)) | the driver's own |
| Delay | low latency, no frame that depends on a later one | found out by the first picture |
| Keyframes | every 65,535 frames, and when asked | when the driver likes |
| Finest quantizer | 22 ([ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md)) | no floor: a still picture may go on costing bits |
| Speed over quality | the fastest | the driver's own |
| Profile | High, with CABAC | CAVLC |

Microsoft certifies an encoder only if it does the rate, the buffer, the
keyframes and the speed. The delay, the floor and CABAC are up to the
driver. What an encoder refuses is in the host's log, by name, and is no
error: it still encodes.

**The stream is put right afterwards.** An encoder writes what it likes into
its sequence parameter set, so ours is written in its place: the colours, that
frames may be missing (which the [protocol](../protocol.md) promises), and
that nothing is held back, without which a decoder may wait for several
frames. A keyframe without parameter sets gets them.

**How fine a frame is, is read from it**: the quantizer its first slice
starts with. The attribute Media Foundation has for it is not one that
drivers must set. It is where the slice starts, not the mean of the frame.

**Whether a picture can be made finer is judged by its size too.** Intel's
encoder starts every slice at 26 and chooses anew in each macroblock, and
the attribute says one number for the whole stream. By either, a still
picture would never be done. So `can_refine` also says no when a frame costs
less than a bit for each macroblock: it left nearly all of the picture as it
was. One such frame may come in the middle, and the host stops only after
two in a row ([ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md)).

**A new rate is a new mean, and nothing else.** On Intel's driver a new
buffer, or a mean and a cap together, starts the stream anew with a keyframe.
And the encoder dies when two frames at the new mean do not fit in the buffer
it was opened with: it posts an error without a reason, and refuses every
picture after it with `MF_E_NOTACCEPTING`. Opened at 2 Mbit/s and 60 frames a
second:

| Buffer | Lives through a rise to | Dies at |
|---|---|---|
| 16,666 bytes | 3 Mbit/s | 4 |
| 66,666 bytes, four frames | 10 | 16 |
| 133,333 bytes | 30 | 34 |

So a stream has room for 1.75 times the rate it was opened with, which is
its cap, and starts anew with a keyframe above that.

**An encoder that dies in a stream is replaced once**, and the picture is
encoded by the next one, as a keyframe. If that one fails too, the session
ends.

**Recovery is a keyframe, unless the user of the host asks for more.** Media
Foundation has no way to say that a frame was lost. What it has is long-term
references: two frames are kept, the older one replaced every 30 frames, and
after a loss the next frame refers only to those from before it. They reach
half a second to a second back, further than NVENC's 16 frames. But OpenH264,
which decodes H.264 on Fedora, failed the whole stream from the first
long-term reference on when NVENC made them (ADR 0036), and the host does not
know what decodes at the other end. So `--long-term-references` turns them
on.

**H.264 alone.** The client of this laptop is a Fedora machine, whose FFmpeg
has no HEVC. HEVC would need its own way to put parameter sets right and to
read a quantizer, and Microsoft documents long-term references for H.264
only.

**A picture in memory is turned into NV12 on the processor**, straight into
the buffer the encoder reads. The video processor of the card would need the
picture copied there first. On one thread of a Ryzen 7 5700X the conversion
takes 2.1 ms at 1080p and 3.8 ms at 1440p; the video processor was not
measured. A picture on the card is given as it is. It has
to be NV12, on the device the encoder was opened on, and in a texture of
exactly its size: an encoder is told the size once and is not told of a
texture that is larger.

## Consequences

- **One card has run this**: Intel's Iris Xe, whose encoder refuses none of
  the wishes above and honours the distance between keyframes. AMD's,
  Qualcomm's and NVIDIA's drivers have not.
- After a cut it follows within 0.2 s, and then spends too much for a while,
  as it uses what it saved before: 12.6 Mbit/s where 8 were asked for. The
  host sees that and asks for less, and with that the second after a cut
  from 20 to 8 took 9.3.
- **The cap costs quality after a change of the whole picture.** At 2 Mbit/s
  a new 720p desktop starts at 27 dB and takes about 100 frames to reach 42.
  With a rate that has a mean and no cap it starts at 41, but single frames
  take 5 to 20 times their share, which a narrow connection holds back for
  as long. The cap stays, because of the delay. Which one looks better is
  for a person to judge. A constant rate is no way out: that encoder then
  ignores a new mean.
- How long a frame takes, and what it takes of Windows to have it on time, is
  in [ADR 0068](0068-an-encoder-served-on-time-on-windows.md).
- What decides is tested without Windows: whose turn it is, what may be
  referred to, the parameter sets, the quantizer of a real stream of NVENC's,
  the conversion.
- On CI, Windows' own encoder in software goes through the same code, and
  FFmpeg decodes what it makes. It works when it is called, not on its own,
  so the thread that listens to a card's encoder is not part of that.
- That thread, the textures, the device manager and the order of the calls
  were tried once under Wine with a stand-in for a card's encoder: 70
  pictures, half from memory and half from textures, arrived byte for byte as
  they should. The stand-in is not kept.
- An encoder that fails is closed, and the next frame opens another.
- A picture of odd width or height is refused, and the session ends.
- Frames are numbered at the rate the encoder was opened for. When the host
  gives fewer, the bitrate is raised to make up for it, as with NVENC.
- Intel's own interface could do recovery without long-term references. It
  is worth its bindings if they turn out to be missing or slow.
