# Audit 0002. After the first stream between two machines

- Date: 2026-12-16
- Scope: everything in `main` after step 6a of M1, and step 7 as it was
  being written: the seven library crates, the two programs, `xtask`, the
  manifests, CI and the documents
- Decisions taken because of it:
  [ADR 0016](../adr/0016-second-audit.md)

## Method

- **Watching.** The user streamed their 1440p desktop from the Fedora host
  to the Windows client over the internet. The logs of both sides are where
  the first two findings come from.
- **Reading.** Four reviewers who had not written the code read it with one
  question each: the transport; the session, the protocol and the programs;
  the codecs, the capture and the renderer; the structure, the gates and
  the documents. They read the sources of quinn, FFmpeg's NVENC wrapper,
  SDL, KWin and mutter where a claim depended on them. Every finding was
  checked against the code before it was acted on.
- **Measuring.** With step 7 in place: the two programs on the Fedora
  machine, and the Fedora host against the Windows client over a link with a
  round trip of 272 ms, read from the logs of both.
- **Mutating.** Every repair has a test, and every test was seen to fail
  with its repair taken out: six mutations.

## Findings

### Found by watching

| | Finding | State |
|---|---|---|
| High | **A screen faster than 60 Hz was followed at its own rate.** The offer to the desktop named 60 as a wish, and a desktop goes by another property, which was not offered. A 165 Hz screen sent up to 135 pictures a second: each one a copy of 14.7 MB, and the encoder, told of 60, spent twice the bitrate it was given. | Fixed: the offer names the most pictures a second. KWin settles on 60 and says so in the log. Nothing limits a desktop that ignores it, see [What is left](#what-is-left) |
| High | **A stream takes many seconds to reach the rate of its link.** One lost packet in the first second cut the window to 11 kB; Cubic then needed 15 seconds to reach the 100 kB that 2.5 Mbit/s take at that round trip, and the host skipped two frames in three meanwhile. The way the host asks whether the connection is congested also keeps the window from growing: it stops offering as soon as what is in flight exceeds the window, and a window that is not full does not grow. | Not fixed: it is the congestion controller of M3, now with the numbers and a per-second log of the path to work from |

### Session and protocol

| | Finding | State |
|---|---|---|
| High | A frame captured while the connection had no room was left out for good. When the screen then stood still, the client went on showing an older picture until something changed. | Fixed: the newest such frame is held and goes when there is room. Test with a source that changes and then stands still |
| Medium | A client that decodes slower than its host sends builds a delay of about 70 frames and keeps it: frames wait in 64 streams and nothing measures how long. | Not fixed. Step 7 measures the wait (`decode`); bounding it is left, see below |
| Medium | One failed `encode` ends the session, although the encoder opens anew on the next frame. | Left |
| Medium | A host that refuses a greeting drops the connection, which may discard its own greeting on the way: the client then reports a lost connection instead of the versions that differ. The host logs the refusal at `debug`. | Left: needs a test over QUIC with a peer of another version |
| Low | The host opens the capture, and with it a session of the desktop's portal, before it has greeted its client. | Left for the step that moves the serve loop into `cast-session` |
| Low | The count of lost frames overflowed for a host that numbers a frame at the end of the range. | Fixed |
| Low | A frame that could not be decoded was logged without its cause. | Fixed |
| | The protocol document said a client asks again for a keyframe every 500 ms. It asks again when another frame it cannot use arrives, and no more often than that. | Fixed: the document |

### Transport

| | Finding | State |
|---|---|---|
| Medium | The state of the path was logged once, when the connection ended, and on a client for the direction nothing travels in. | Fixed: the sending side logs it every second, at the level of the log file |
| Low | A limit of zero accepted an empty reliable message, against the contract. Nobody passes zero today. | Fixed |
| Medium | Socket buffers are the system's defaults. A keyframe of 300 kB arrives in a few milliseconds on a LAN; a small buffer drops part of it, and the window is cut. | Left: needs a count of what the client's socket drops, before and after |
| Low | `send` is documented to block while the transport has no room. QUIC's send window is 10 MB, so it buffers 32 seconds of a 2.5 Mbit/s link first; only asking `is_congested` prevents it. | Left |
| Low | A handshake has no deadline and holds one of the places to wait. | Left, with the other limits of a host that is not safe to expose |
| | The warning `sendmsg error 10040` on Windows is the search for the largest packet the path carries: the first probe is larger than Tailscale takes and Windows refuses it locally. Harmless, and the settings are right. | No change |
| | No panic, leak or wait without a bound that a peer can reach was found. | |

### Codecs, capture and renderer

| | Finding | State |
|---|---|---|
| | Every `unsafe` block was read against its `SAFETY` claim, error paths included. None is unsound. | |
| Medium | A stream of odd width or height ends the client: SDL's Rust wrapper refuses planes of odd size, which `cast-frame` and the decoder support on purpose. Screens are even; `--test-pattern --width 161` with a video codec is not. | Left |
| Medium | A reset of the graphics device on Windows frees every texture; the next frame fails and ends the session. | Left: needs Windows to be checked on, with step 6b |
| Low | The decoder is given no limit on the size of a picture, so a host can make its client allocate one of 16k. | Left |
| Low | One buffer of PipeWire that does not add up ends the capture for good. | Left |
| Low | The test that writes the streams decoders are held to ran with every other ignored test, and replaced them. | Fixed: it writes only when told to |
| Low | Asking a machine without a card what it encodes is how every host without one starts, and no test did it. | Fixed |
| | Two helpers and a list existed twice in the FFmpeg backend; the PipeWire backend was public although an app that named it would build on one system only. | Fixed |

### Structure, gates and documents

| | Finding | State |
|---|---|---|
| Medium | `cargo xtask arch` passes four things the rules forbid: platform code in a `backend/` folder of a crate that is no layer; a dependency for one platform in an app or in `cast-session`; platforms named through `std::env::consts::OS`, `std::os::fd` and the like; `unsafe` outside `backend/` with an `#[allow]`. None is in the code today. | Left |
| Medium | No gate builds a layer without its features, so the branches for a build without FFmpeg, SDL or PipeWire are compiled nowhere. | Left |
| Medium | FFmpeg for Windows is whatever the CI image's vcpkg builds the day its cache is empty, and the cache of Rust's build keeps bindings made from the headers before. | Left |
| Low | The README did not say that building needs libclang on Windows too. | Fixed |
| Low | A run started by hand repeats the gates and shares its place in the queue with the run of the last push: one cancels the other. | Left |
| | Two rules are not kept to the letter, see [Decided by the user](#decided-by-the-user). | |
| | Checked and consistent: the dependency table against all eleven manifests, the crate checklist against all eight crates, every known limit, the README's options against the programs, every tick of the roadmap against what is merged. | |

## What is left

Everything marked "Left" above is in [the roadmap](../roadmap.md): under M3
where it is about the rate of a stream, under M2 where it goes with the
serve loop, and under Housekeeping otherwise.

Two things follow from the first finding and are not there as steps of
their own, because rate control in M3 covers both:

- A desktop that ignores the limit on its rate is still followed at its
  own. A guard belongs in the host's loop, which then needs to be told the
  rate its encoder was told.
- The encoder spends by the frame. A source that sends fewer frames than it
  was told of spends less than its bitrate, and quality does not rise.

## Decided by the user

Nothing was changed where a written rule and the code disagree; the rules
are the user's.

- **`unsafe` on the smallest item.** `ffi/mod.rs` allows it for a module of
  three files, every function of which calls C. Either the rule says that a
  module named `ffi` may opt in whole, or the allow moves onto each `impl`.
- **No `unwrap` outside tests.** Four constants are made with
  `NonZeroU32::new(..).unwrap()`, which is checked when the program is
  built. The rule could say "outside tests and constants".
- **The order of the steps.** Step 6b is held, and the roadmap says so. The
  next unticked step after it is 8, fewer copies per frame.

## What was not checked

- Nothing was run under a memory checker or a profiler: none is installed.
- The renderer on Windows was watched, not measured: `present` was measured
  without a window on both systems.
- The numbers of the transport's finding come from one link. Whether the
  slow start is the lost packet or the way the host asks about congestion
  was not separated: both are there to read in the code.
- The ten tests that need hardware were run by hand on the Fedora machine
  for step 6a and not again here.
