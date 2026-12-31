# 0078. A picture in heavy motion

- Status: accepted; refined by 0082 (Media Foundation is measured the same
  way) and 0084 (a Windows host captures while it encodes)
- Date: 2026-12-29
- Refines: 0021 (the floor on quality), 0036 (what NVENC is asked for) and
  0015 (what a host reports)

## Context

What NVENC is asked for was chosen on a desktop: its fastest preset, a floor
on quality at a quantizer of 22, nothing else. Nobody had measured a picture
that moves all over, a film or a game, which is where a stream is worst.

And in a real trial a Windows host sent 21 to 43 frames of the 60 asked for
in the seconds with most motion. Its report could not say whether the screen
had no more, or where they were lost.

## Decision

**The source is made up**, and the same every time (`tests/motion.rs`):

- *Film*: soft pictures under grain that is new in every frame, panned and
  zoomed slowly, with a cut every second.
- *Game*: smooth and rough surfaces that go by at 9 to 24 pixels a frame, the
  nearer the faster, pillars in front of them, and writing that stands still.
- *Text*: letters of strokes one pixel wide, in colours, that scroll by at
  three pixels a frame, with a new page every second.

120 frames each at 60 a second, encoded from memory, decoded by NVDEC and
compared in brightness: PSNR and SSIM over blocks of 8 by 8, on average and of
the worst frame of twenty. On an RTX 3060 Ti with driver 620.85.02.

**The floor on quality falls to a quantizer of 18.** At 22 the card left
much of a high rate unspent on a picture in motion: 22.5 Mbit/s of 40 on the
game, 16.7 on the film. It costs no time to encode. Below 18 little is left to
gain: at 16 the game is 0.3 dB closer in HEVC and 0.6 in H.264.

A picture that stands still is sent again until it is at 22, as before, and no
further. By the brightness of a desktop nothing finer was worth its size
([ADR 0021](0021-a-still-picture-and-the-floor-on-quality.md)), and at 2 Mbit/s
H.264 did not reach 18 in 90 frames where it had reached 22 in 38.

**After a loss the floor is 22 again for half a second.** The frame after one
that was lost has all to say that changed since an older one. On a desktop where
someone types, at 4 Mbit/s in HEVC and with a frame lost ten before, a floor of
18 made that frame as large as a keyframe:

| kB | The first | Ten frames | Thirty |
|---|---|---|---|
| Floor of 18 | 23 | 75 | 147 |
| Floor of 22 for 30 frames, as it is now | 13 | 42 | 76 |
| With a keyframe instead | 24 | 47 | 185 |

The card changes its floor in the session that runs, without a keyframe, as it
changes its rate.

**H.264 looks at each picture twice**, first at a quarter of its size
(`NV_ENC_TWO_PASS_QUARTER_RESOLUTION`). It then knows what the picture will
cost before it spends on the first rows. From 10 Mbit/s on, text comes back 1
to 2.4 dB closer by it at 1080p and 0.3 to 2.2 at 1440p, and from 20 on the
frames after a new page are less coarse, .746 → .859 at 1080p.
It takes 0.4 ms more at 1080p and 0.7 at 1440p.

What both give, before and after, in decibels, with SSIM behind:

| 1080p | Asked | Film | Game | Text |
|---|---|---|---|---|
| HEVC | 5 | 36.6 .901, the same | 30.5 .801, the same | 24.6 .877, the same |
| | 10 | 37.1 .909, the same | 32.5 .871, the same | 31.8 .942, the same |
| | 20 | 37.4 .914 → 37.5 .915 | 34.5 .917 → 34.6 .919 | 36.7 .971 → 37.7 .971 |
| | 40 | 37.4 .914 → 37.8 .921 | 35.1 .927 → 36.9 .950 | 38.9 .989 → 41.4 .989 |
| H.264 | 5 | 36.2 .890 → 36.3 .891 | 29.6 .751 → 29.7 .750 | 22.4 .866 → 22.6 .866 |
| | 10 | 37.0 .907, the same | 32.0 .846 → 32.0 .848 | 26.7 .924 → 28.1 .938 |
| | 20 | 37.3 .911 → 37.4 .914 | 34.6 .912 → 35.0 .919 | 30.8 .959 → 34.1 .977 |
| | 40 | 37.3 .911 → 37.7 .918 | 34.9 .920 → 37.2 .949 | 32.7 .982 → 36.5 .991 |

| 1440p | Asked | Film | Game | Text |
|---|---|---|---|---|
| HEVC | 5 | 36.1 .891, the same | 29.3 .742, the same | 20.3 .791, the same |
| | 10 | 36.8 .904, the same | 31.3 .830, the same | 26.9 .901, the same |
| | 20 | 37.2 .911, the same | 33.3 .890, the same | 33.4 .951, the same |
| | 40 | 37.4 .915 → 37.5 .918 | 35.3 .928 → 35.5 .932 | 37.3 .975 → 38.8 .975 |
| H.264 | 5 | 35.0 .864 → 35.3 .870 | 28.4 .677 → 28.3 .667 | 19.6 .793 → 19.6 .790 |
| | 10 | 36.4 .896 → 36.6 .898 | 30.4 .787 → 30.6 .791 | 23.3 .878 → 23.6 .881 |
| | 20 | 37.1 .910 → 37.1 .909 | 32.8 .870 → 33.0 .875 | 27.7 .932 → 29.5 .947 |
| | 40 | 37.3 .912 → 37.5 .916 | 35.0 .918 → 35.8 .932 | 31.4 .964 → 35.0 .981 |

The grain of the film is most of what is lost there: it alone is 38 dB.

Milliseconds from a picture in memory to its frame, the median of all of
these: 2.4 at 1080p and 4.4 at 1440p in HEVC, before and after; in H.264 2.3
and 2.7 at 1080p, 4.3 and 5.0 at 1440p.

The largest frame after the first, in kB at 20 Mbit/s and 1080p, before and
after: in HEVC 110 and 90 for the film, 58 and 58 for the game, 155 and 153
for the text; in H.264 126 and 100, 79 and 111, 141 and 123. A frame of
100 kB takes 8 ms on a link of 100 Mbit/s.

**Tried and left out**, at 1080p from 10 to 40 Mbit/s; from the preset P2 on,
with a floor of 22 and text of one colour:

| | Gives | Takes |
|---|---|---|
| Two passes in HEVC | The worst frames are better from 20 Mbit/s on (game .876 → .908), but text is 1.3 to 5 dB further off on average, with 40 to 80 % of the rate unspent. At 1440p and 10 Mbit/s text is worse by every measure | 0.5 ms, 0.7 at 1440p |
| Preset P2 | Text 0.3 to 0.4 dB closer in HEVC and 0.7 to 0.8 in H.264, where the game is 0.1 to 0.3 further off | 0.9 ms in HEVC, 0.1 in H.264 |
| Preset P3 | HEVC: 0.3 to 0.6 dB on the game. H.264, with two passes: 0.6 to 0.8 dB on text, 0.1 on the rest | 1.4 ms in HEVC. 0.5 in H.264, and 1.6 with the two passes at 1440p |
| Preset P4 | HEVC: 0.7 to 1.3 dB on the game | 2.1 ms |
| Two passes at full size | HEVC: 0.5 to 2.3 dB on text | 1.5 ms |
| Spatial adaptive quantization | SSIM up to .005 higher on film and game, text 0.6 to 2.7 dB further off | 0.6 ms in HEVC |
| Temporal adaptive quantization | Nothing: the same frames but for a few | 0.7 ms in HEVC |
| Tuned for low latency instead of ultra-low | The same frames | Nothing |

HEVC stays the first choice. At 5 and 10 Mbit/s it is 0.5 to 1 dB closer
than H.264 on the game, and on text 0.7 to 5 at every rate. From 20 Mbit/s on
the two are level on the game.

**4:4:4 is left for later.** Every picture is sent with a quarter of its
colours, which blurs the edges of coloured letters. The text
above in HEVC, by FFmpeg's NVENC and compared in red, green and blue: at
10 Mbit/s there is no difference, 20.5 and 20.6 dB on average. At 40 it is
24.0 and 25.5, for 3.8 and 2.7 MB a second, and the best frame is 26.6 and
45.6: without all of their colours, coloured letters stay blurred whatever the
rate. NVDEC decodes such HEVC on this card. It would take a
format of its own in frames, decoders and windows, and a word between client
and host.

**The default of 20 Mbit/s stays, and should follow the size of the screen.**
It is only the most a stream may take: the host already comes down to what the
connection carries, so there is nothing for the default to follow there. But
the same rate is a worse picture on a larger screen. For the game in HEVC:

| Asked | 1080p | 1440p |
|---|---|---|
| 10 | 32.5 .871 | 31.3 .830 |
| 20 | 34.6 .919 | 33.3 .890 |
| 40 | 36.9 .950 | 35.5 .932 |

Each doubling is worth 2 dB, and 1440p is 1.3 further off at the same rate: it
needs about one and a half times as much for the same picture, with 1.8 times
the pixels. So 20 Mbit/s at 1080p would be 30 at 1440p. Where the connection
has room, 40 at 1080p is better still. How much of a
connection a stream takes unasked is the user's to decide: it is in the
roadmap, and until then `--bitrate 40` does it.

**A host says what became of the pictures of its screen**, each second, in
`host stream` and as metrics:

- `screen_fps`: how many it had. On Windows by `AccumulatedFrames`, which
  counts those between two that are taken; on Linux those that the desktop
  sent, which are no more than it was asked for.
- `beyond_rate`: left out because the screen has more than the 60 asked for.
- `missed`: replaced by a newer one by the time the host came back for it.
- `skipped_for_connection`, `skipped_for_client` and `skipped_for_encoder`, the
  last after the encoder failed
  ([ADR 0076](0076-streams-that-go-on.md)): captured, and left out
  because a newer one came while they waited.
- `repeated`: sent, but a picture that was sent before.
- `encode_max_ms`: the slowest frame to encode.

**Where a Windows host can lose pictures**, by its code: capture and encoding
take turns on one thread. While a picture is encoded, Windows only notes that
there are others. When a frame takes longer than a refresh, 16.7 ms,
pictures are lost in the long run. On the laptop a frame of
its 2560×1600 screen took 10.8 ms in the median and 14.9 in the slowest twentieth
([ADR 0068](0068-an-encoder-served-on-time-on-windows.md)), with a card that
did nothing else. A game shares that card. So `missed` with a high
`encode_max_ms` is what to expect; it is not changed before it is seen.

## Consequences

- A desktop that moves costs more while the rate has room: one that scrolls
  takes 7.6 Mbit/s of 20 in HEVC where it took 4.1, and 3.6 in H.264 where it
  took 2.2. At 2 Mbit/s nothing changes.
- One that stands still is fine sooner at 20 Mbit/s: after 5 frames in HEVC
  that took 109 kB, where it took 12 and 144 kB, and in H.264 after 2 of
  89 kB, where it took 8 and 72 kB.
- Media Foundation keeps its floor of 22: this was measured on NVENC alone.
- On a fast connection a stream takes more of it than before while the picture
  moves, up to `--bitrate`.
- The numbers are of made up pictures, in brightness. They compare settings
  with each other, and do not say what a film looks like.
- `CAST_QUALITY_TABLE=<file> cargo xtask hardware quality` writes the table
  again, for the settings there are then. A test of the group `nvidia` fails if
  a picture in motion comes back as it did before.

### To find out where the frames go

On the Windows host, with its log: a film in full screen for a minute, then a
game, then a window dragged about, watched from the other machine. For each,
the lines `host stream` of the seconds with most motion:

1. `screen_fps` near `fps`: the screen had no more. The film has 24 or 30
   pictures a second, or the game does not reach 60.
2. `missed` high: the host was busy. If `encode_max_ms` or `encode_ms` is
   above 16, the encoder is why, and the next step is to capture while it
   encodes, or to raise the host's priority on the card. If not, look at
   `capture_ms`.
3. `skipped_for_connection` high: the link. Compare `carried_mbit`.
4. `skipped_for_client` high: the client decodes no more. `client_fps` says
   how many it asked for.
5. `beyond_rate` high: a screen faster than 60 Hz, and nothing is wrong.
