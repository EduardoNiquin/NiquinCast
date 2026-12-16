# Audit 0001. Before hardware encoding

- Date: 2026-12-16
- Scope: everything merged or open after step 4 of M1: the seven library
  crates, the two programs, `xtask`, the manifests, CI and the documents
- Decisions taken because of it:
  [ADR 0012](../adr/0012-first-audit.md)

## Method

- **Reading.** Four reviewers who had not written the code read it with one
  question each: correctness and memory in the native backends; the session
  and the transport under a peer that misbehaves; structure, modularity and
  the written rules; tests and documents. Every finding was checked against
  the code before it was acted on.
- **Running.** The two programs, built for release, on the Fedora machine:
  - sixty seconds at 720p60 into a window kept in memory;
  - forty clients one after another on a test pattern and fifteen on the
    real screen;
  - a client killed and a client frozen in mid-stream;
  - processor time per thread at 720p, 1080p and on a 1440p screen.
- **Measuring.** A throwaway benchmark of what one frame costs each side.
- **Mutating.** Every repair has a test, and every test was seen to fail
  with its repair taken out: twenty-one mutations for the code, six for
  the gate.

Tools that would have said more are not installed: no memory checker, no
profiler. What they would have covered is listed under
[What was not checked](#what-was-not-checked).

## Findings

### Memory and resources

| | Finding | State |
|---|---|---|
| High | The PipeWire listener was dropped after its stream. A listener unhooks itself from a list that lives in the stream, so every capturer that ended wrote into freed memory. | Fixed: the order of the fields. Only a comment guards it |
| High | QUIC's default windows let a client fill 1.25 MB on each of 64 streams, 80 MB, before anyone had accepted it. | Fixed: windows follow what the side accepts. Test with a flooding client |
| Low | A window whose scaling could not be set left its texture behind. | Fixed: scaling first |
| | No leak found: memory, threads and descriptors of both programs stay flat for a minute of stream and return to the same numbers after each of forty clients. | |

### Behaviour under a peer that misbehaves

| | Finding | State |
|---|---|---|
| High | A host skips frames while its connection is congested, and a client that takes nothing keeps it congested: the host skipped for ever and never ran the rule that gives up on such a client. | Fixed: one frame is sent anyway after two seconds of skipping |
| High | A renderer that panicked left the receiving thread running behind a scope that waited for it: the client hung. | Fixed: a guard stops the other thread. Tests for both threads |
| Medium | A connection this side dropped was reported to its own receiver as an orderly end. | Fixed: both halves share one account of the end |
| Medium | A side that accepts no unreliable message accepted an empty one. | Fixed |
| Medium | An endpoint that went left clients in mid-handshake to time out. | Fixed |
| Medium | A frame captured while a stop was requested was still sent. | Fixed |
| Low | Any failed send was checked against "the client left", also failures that say nothing about the connection. | Fixed |
| Low | The reason of a loss was given once, and "closed" after that. | Fixed |
| Low | A session ended by a peer that broke the protocol was logged as a warning: a stranger could fill the log. | Fixed: `debug` |

### Capture

| | Finding | State |
|---|---|---|
| Medium | The kinds of buffer were not negotiated; a desktop was free to hand over memory of the graphics card, which was then dropped in silence. | Fixed: readable memory is asked for, and anything else is a failure with a name |
| Medium | A frame that arrived after the end of its stream revived the stream. | Fixed |
| Medium | Every failure was one flat sentence; its cause was lost. | Fixed |
| Medium | The end of the portal session was watched only after the session had started. | Fixed |
| Low | Buffers the desktop marks as corrupted were shown. | Fixed: skipped |
| Low | A stride that is not a whole number of pixels was accepted and would be drawn sheared. | Fixed: refused by `cast-frame` |

### Protocol and documents

| | Finding | State |
|---|---|---|
| Medium | The raw payload gained a pixel layout in step 4 under the same protocol version, and the document did not describe the payload at all. | Fixed: version 4, payload specified, version pinned by a test |
| Medium | [ADR 0005](../adr/0005-host-identity.md) requires pairing before real capture. Step 4 captures the real screen without it. | **Open: the user's decision.** Meanwhile the host warns when it listens beyond this machine |
| Low | Known limits said that other clients "wait their turn"; they give up after five seconds. Three more limits were missing. | Fixed |
| Low | Reserved flag bits, the limits of the greeting and the numbers of the QUIC mapping had no test. | Fixed: pinned |
| Low | Records did not name the records that refine them. | Fixed |

### Structure and rules

| | Finding | State |
|---|---|---|
| Medium | The architecture gate could be walked around: a backend turned on by default or through a feature of another crate, a manifest without the workspace lints, platform code in any directory called `backend`, `use x::backend;`. | Fixed, each with a test |
| Low | The client program chose among a host's addresses itself, with tests of its own: logic in an app. | Moved into the transport |
| Low | Options of the test pattern were accepted, and ignored, without `--test-pattern`. | Fixed: refused |
| Low | An empty `CAST_LOG` silenced the console, errors included. | Fixed |
| Low | Items public without a user outside their crate; derives nothing used; one interval defined twice. | Fixed |
| Low | Files out of the order the conventions give (`frame.rs`, `cast-session/src/lib.rs`, `metrics.rs`). | Fixed |
| | The layering holds: no layer crate knows another, the session names no backend, no platform is named outside a backend. No unused dependency. Licenses of the new dependencies are on the list. | |

### Speed

Processor time over ten seconds of a 60 fps test pattern, after the repairs:

| | Host, main | Host, QUIC | Client, QUIC | Client, receive | Client, present | Frames sent |
|---|---|---|---|---|---|---|
| 1280×720 | 3.3 s | 2.6 s | 2.3 s | 0.3 s | 0.4 s | 602 of 602 |
| 1920×1080 | 5.5 s | 4.7 s | 4.9 s | 1.0 s | 1.4 s | 523, 32 skipped |

- **Fixed:** a receive that does not wait cost a millisecond, once per frame
  on the host, because it went through the runtime. It is answered from
  what is already there.
- **Found, not fixed: it is step 8.** Copying a 1080p frame takes 0.18 ms.
  What the host does with it (frame, raw encoding, message) takes 10 ms,
  and the client's two decodings 7 ms. With the allocator told to keep
  memory it has been given back, the same work takes 1.0 ms and 0.4 ms: the
  cost is in asking the system for eight megabytes and returning them, three
  times a frame, not in the copies. In the programs that setting alone took
  40 % off the host's main thread. Buffers that are kept, or passed on
  instead of copied, end it; NVENC changes what is copied, so the work
  belongs after step 5.
- **Found, not fixed:** half of each side's time is QUIC encrypting eight
  megabytes a frame. A real codec makes that a hundredth.

## What is left

In `docs/roadmap.md`, under the step or the milestone that needs it:

- the cost of allocation per frame (step 8);
- tests in files of a thousand lines, to be split by what they cover, with
  the helpers they repeat;
- two newest-only slots that are one idea (`cast-session` and the PipeWire
  backend);
- the second interrupt ends the process without flushing the log;
- `xtask`'s pipeline of gates has no tests.

## For the user to decide

1. **ADR 0005 against step 4.** Pairing before the real screen is streamed,
   or the record's condition relaxed to "on this machine and on a network
   its user trusts" until M5.
2. **`unsafe` on the module or on the function.** `CLAUDE.md` and the
   conventions say the module; `sdl3.rs` allows it on the one function that
   needs it, which is narrower.
3. **Import groups.** The conventions name four; `rustfmt` makes three
   (standard library, other crates, this crate), and every file has three.
4. **Where an error type lives.** The conventions say `lib.rs`;
   `FrameError` is in `frame.rs`, next to the only type that returns it.
5. **A client that connects while another is served** is kept waiting and
   gives up after five seconds. A refusal that says why is an M2 item.

## What was not checked

- Memory errors in the native backends beyond reading: there is no memory
  checker on the machine. The teardown order above was found by reading.
- The Windows client by hand. CI builds it, runs its tests and packages it.
- A network that loses packets.
- Stopping the share from the desktop's own controls.
