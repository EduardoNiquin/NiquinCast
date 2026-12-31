# 0082. HEVC and large pictures on Windows

- Status: accepted
- Date: 2026-12-31
- Refines: 0058 (which codecs Media Foundation is asked for, and what is put
  right in their streams), 0076 (a picture larger than an encoder takes, there
  too) and 0078 (how its settings are to be measured)

## Context

A Windows host encoded in H.264 alone
([ADR 0058](0058-an-encoder-for-any-card-on-windows.md)). Then its client was a
Fedora machine whose FFmpeg has no HEVC. That client decodes on its NVIDIA card
now ([ADR 0060](0060-a-linux-client-on-the-card.md)), and the client of Windows
decodes HEVC too. At 5 and 10 Mbit/s HEVC is 0.5 to 1 dB closer than H.264 on
a game and up to 5 on text, by NVENC
([ADR 0078](0078-a-picture-in-heavy-motion.md)).

A screen larger than the card encodes ended the stream there, where a host with
NVENC makes the picture smaller. And the settings of that encoder were chosen by
NVENC's, and never measured.

## Decision

**A card is asked for both codecs, HEVC first.** Each encoder that its driver
brings is tried with one picture, as before, and the first of each codec that
makes a frame of it at once is used. A codec that fails is left out, and the
other goes on.

**HEVC is used only if it takes a mean with a cap.** The host changes the rate
all the time, and an encoder left with a constant rate may not follow: Intel's
of H.264 did not (ADR 0058). Microsoft asks of HEVC's no more than a rate mode
of some kind, and its own does the constant one alone. H.264 is used without
this, because there is nothing to use in its place.

**The stream of HEVC is put right as that of H.264 is.** Its sequence parameter
set is made to say the colours, and that no picture is shown later than it is
decoded; a keyframe that comes without its three parameter sets gets them. The
quantizer is read from the first slice of each picture. In HEVC it stands behind
the list of pictures that the slice refers to, so all of that is read too.
A stream of another profile than Main, or slices that weigh what they refer to,
is not read: at the trial, the first leaves the codec out, and the second leaves
a picture taken for fine.

**Long-term references mean H.264.** Windows describes them for no other codec.
A host started with `--long-term-references` encodes in H.264 alone, if its card
does. That is also how a user goes back to H.264.

**An encoder is asked how large a picture it takes.** Media Foundation has no
question for the limit. It can say whether it would take one size, so it is
asked for the screen's own, and then for the largest that fits each of six
limits that cards have. The first that it takes is encoded. A picture on the
card is made smaller there, by the video processor that the capturer uses; one
in memory by the processor, as for NVENC. An encoder that does not answer such
questions is given the picture as it is, as before.

**What it is asked for is in one place** (`settings.rs`), and is what it was: a
floor of 22, the least effort, a rate with a cap. `cargo xtask hardware quality`
tries that and seven others on a Windows machine.

## Consequences

- **No card has run any of this.** What is tested without one: the parameter
  sets and slices of HEVC, on a real stream of NVENC's and on slices written to
  look like Intel's; that NVDEC makes the same pictures of a stream after it was
  put right; which sizes are asked for. On CI, Windows' own encoder of H.264 is
  given a picture too wide for any level. It has no HEVC there.
- A Windows host whose driver brings HEVC uses it without being asked, with every
  client that decodes it.
- A larger screen comes softer instead of not at all, and with it all that is
  written there. The pointer of the host is drawn too large over it, as with
  NVENC ([ADR 0076](0076-streams-that-go-on.md)).
- The floor stays 22 until somebody measures it. Below it NVENC gave a game 2 dB
  more at 40 Mbit/s.

### To try it on a Windows machine

From a PowerShell in its desktop:

1. `cast-host check`: a line for HEVC and one for H.264, each with the name of
   the encoder or why there is none.
2. `cargo xtask hardware direct3d`, which takes more than
   ten minutes. Two of its tests say what
   the card does not do, and whether a picture 16,384 wide is made smaller.
3. A stream to a client that decodes HEVC, with a window dragged about and then
   a film. The host's log names the codec. Watch `asked_mbit` when the
   connection is slowed down: the stream has to follow without a keyframe. If
   anything is worse than before, `--long-term-references` goes back to H.264.
4. `$env:CAST_QUALITY_TABLE = "table.tsv"; cargo xtask hardware quality`. A lower
   floor is worth taking where `dB` rises and `ms` does not; the column
   `refused` says which rows say nothing. What it finds goes into
   `Settings::of`.
