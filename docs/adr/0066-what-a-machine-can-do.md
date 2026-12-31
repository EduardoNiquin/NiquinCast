# 0066. What a machine can do

- Status: accepted; refined by 0069 (what `check` found, for a program to
  read), 0076 (a codec that is not decoded any more is done without, and a
  screen larger than the card encodes is made to fit), 0079 (the displays
  there are, in the same way) and 0087 (level 5.2 bounds the frames a second
  too)
- Date: 2026-12-28
- Refines: 0009 (each layer says which of its backends work), 0014 (a
  keyframe that fails goes to another decoder), 0036 (fewer pictures kept in
  H.264 above 1080p) and 0060 (the processor goes on with a stream that the
  card gives up on)

## Context

Each layer has several backends by now, and one build has to serve machines
with different cards. The roadmap asked for a choice at run time. This is
where the choice was made before this record:

| Layer | By the build | At run time | When the first choice fails |
|---|---|---|---|
| Capture | PipeWire on Linux, DXGI on Windows | the test pattern, by an option | the host does not start, and says why. There is no other way to the screen |
| Encoding | which backends are there | `Hardware::probe`: NVENC, and then Media Foundation on Windows; HEVC, H.264, and then uncompressed, by what the client decodes | another backend, or uncompressed, when the host starts. **In a stream, the stream ends** |
| Decoding | which backends are there | for each codec NVDEC and then FFmpeg, or FFmpeg on the card and then on the processor | another backend when the client starts. In a stream FFmpeg goes on on the processor on Windows; **on Linux the stream ends** |
| Control | libei and `uinput`, or `SendInput` | - | the host does not start with `--allow-control`, or goes on without gamepads, and says why. A client that comes later watches |
| Sound | PipeWire or WASAPI; Opus; SDL3 | - | the stream goes on without sound, and says so |
| Window | SDL3 | SDL's own choice of what to draw with; no window, by an option | the client ends, and names the option |

So most of the step was done. What was missing:

- On Linux a stream ended when the card gave up on it, although FFmpeg might
  have decoded it.
- Which backends work was in the log in pieces, in the words of each, and
  only of a program that streams. Of a client, only once it had reached a
  host.
- A client that decodes H.264 with OpenH264, as Fedora's FFmpeg does, ended at
  the first keyframe of a 1440p picture: "giving a frame to the decoder
  failed". That was no matter of choice, but of what was chosen not working.

**The cause of the last** was looked for with streams of NVENC's given to
OpenH264 2.6.0:

| Picture | Pictures kept | Level | OpenH264 |
|---|---|---|---|
| 2560×1440 | 16 | 6.0 | refuses every frame |
| 2560×1440 | 16 | 5.2, written over the 6.0 by hand | decodes all, and warns of more pictures than the level allows |
| 2560×1440 | 13 | 6.0 | refuses every frame |
| 2560×1440 | 12 | 5.1 | decodes all |
| 3840×2160 | 6 | 6.0 | refuses every frame |
| 3840×2160 | 5 | 5.2 | decodes all |

It knows no level above 5.2, and looks no further. NVENC signals the level
that the pictures kept call for, and [ADR 0036](0036-nvenc-by-its-own-interface.md)
had it keep 16 at any size.

## Decision

**H.264 keeps what level 5.2 has room for**

- 184,320 macroblocks, 16 pictures at the most: 16 up to 1080p, 12 at 1440p,
  5 at 4K. HEVC keeps 16 as before.
- It costs reach: a lost frame is answered without a keyframe only while a
  frame before it is kept. At 60 frames a second, 5 pictures are 83 ms, so in
  4K H.264 only a close client is spared the keyframe. Who takes H.264 from
  NVENC is a client that has no HEVC, and of those known that is the one with
  OpenH264, which had no stream at all.
- Not chosen: writing 5.2 into the stream and keeping 16. It worked, but the
  stream would lie about what it asks of its decoder, and a decoder in
  hardware makes room by what it is told.

**A decoder that fails on a keyframe hands it to the next one of its codec**

- `cast_codec::backend::decoders` returned the first decoder that opened for
  each codec. It now returns all that did as one, which decodes with the first
  until that fails on a keyframe, and with the next from that keyframe on. The
  session knows nothing of it.
- Only a keyframe tells. Any other frame may fail for one that was lost, and
  the client asks for a keyframe then, as before.
- There is no way back to the card within a stream. Going back and forth would
  cost a keyframe each time.
- A keyframe is copied before it is given to a decoder that another waits
  behind: some hundred kilobytes, seldom.

**Each layer says what it can do, by trying it**

- `Ability`, in `cast-core`, is one thing a program does and the backends it
  has for it, in the order it takes them, each with how it works or why not.
  The first that works is the one that is used.
- The layers fill it in, because only they know their backends:
  `screen_ability`, `Hardware::abilities`, `decoding_abilities`,
  `system_sound_ability`, `control_abilities`, and an `ability` for each of the
  window and the speakers of SDL3. A graphical interface (M6) calls the same
  functions and shows what they return.
- **What is said is what is used.** `Hardware::probe` notes what came of each
  backend while it chooses. `decoders` and `decoding_abilities` go through one
  list of candidates.
- **Tried, not asked, wherever that disturbs nobody.** NVENC opens a session
  of each codec, and an encoder of Media Foundation makes a frame, as before. A
  decoder decodes a keyframe that the program brings along, 195 and 240 bytes,
  which also tells whether its pictures stay on the card: FFmpeg on Windows
  knows that only after the first frame. The sound of the machine is listened
  to for up to half a second. A window is opened that nobody sees, for the card
  that decoders share with it.
- **Nobody is asked anything.** On Linux the desktop's portal says which
  sources and devices it offers, without a session and so without a question.
  That its user will agree is not known, and the report says so.

**`check`, a word after the name of either program**

- `cast-host check` and `cast-client check` run these functions, log what came
  of them and end. A client needs no host for it.
- It is a subcommand and not an option, because it does not go with any of
  them: `cast-client` needs an address and a fingerprint for everything else.
- It goes to the log, as everything these programs say does: the console shows
  it, and the log file has it as fields that programs read. What a user sends
  with a report of a problem has it either way.
- The program ends well whatever the machine cannot do: it was asked, and it
  answered.

**A place for NVENC on Windows.** `Hardware::probe` asks NVENC first on every
system, and on Windows opening its device fails until there is one of Direct3D
11 (`nvenc/no_device.rs`). A Windows host with an NVIDIA card is served by
Media Foundation until then. Once the device opens nothing else has to change,
and nothing was added for it.

## Consequences

- What still ends a stream, although something else here would have served:
  - HEVC that a card gives up on, where the processor decodes H.264 alone. The
    client would have to tell its host anew what it decodes.
  - A screen that the encoder does not take in the codec agreed on, as NVENC
    takes no H.264 wider than 4,096. The codec is agreed on before the screen
    is open.
- A client whose card fails once in the middle of a stream, on a keyframe, goes
  on on the processor until it connects again, and says so with a warning.
- The decoder of the processor is open beside that of the card, and idle.
- A new backend has to be put into the function of its layer that tries them,
  next to the one that opens it.

## Checked

On the development machine, an RTX 3060 Ti and Fedora 45:

- The tests of NVENC and NVDEC that need the card, with a new one that decodes
  1440p and 4K by every decoder there is. It fails with 16 pictures kept.
- The test pattern in 1440p and 4K to a client with `CUDA_VISIBLE_DEVICES=-1`:
  both streams run to their end. At 1440p it ended at the first keyframe
  before.
- A client made to fail in NVDEC after 40 frames of 1080p H.264: one frame was
  lost, and the stream went on on the processor at 60 a second.
- `cast-client check` with the card and without, in SDL's `offscreen` driver.
  `cast-host check` with the card and without, on a private D-Bus: with no
  portal, with a stand-in that offers everything, and with one that offers
  windows alone and is too old for libei.

**Not checked: Windows, and a real desktop.** No portal of a desktop was asked,
and no window was opened on one. By hand:

1. On the Linux desktop, `cast-host check`. No question may appear. The screen
   and the pointer have to be said to work through PipeWire and libei.
2. There, `cast-client check`. No window may be seen. The window has to share
   its card with a decoder, and HEVC and H.264 to be decoded by NVDEC with
   pictures that stay on the card.
3. On the Windows laptop, `cast-host check`: DXGI, H.264 through Media
   Foundation with the name of the encoder, WASAPI, `SendInput`; NVENC and HEVC
   with why not; and no gamepads.
4. There, `cast-client check`: both codecs by FFmpeg, with pictures that stay
   on the card. If they come in memory, its driver does not decode them.
