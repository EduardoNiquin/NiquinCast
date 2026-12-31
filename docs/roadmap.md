# Roadmap

Where the project stands and what comes next. This file is the checklist:
whoever finishes a step ticks it here, in the same pull request.

## How to use this file

- Work on the first unticked step of the current milestone, one step per
  branch and pull request.
- A step is done when it is merged into `main` with `cargo xtask ci` and CI
  green on Linux and Windows. Tick it in the pull request that finishes it.
  The numbers of pull requests from #1 to #52 below are those of the private
  repository the project was in until 2026-12-28; steps ticked since then
  name none.
- When a step leaves something for later, add it here: under the milestone
  that needs it, or under [Housekeeping](#housekeeping) if none does.
- When a known limit in [architecture.md](architecture.md) is closed, remove
  it there in the same pull request.
- Do not build ahead of the current step. Reordering steps or milestones is
  the user's decision.

## Milestones

| Milestone | Goal | Exit criterion | Status |
|---|---|---|---|
| M0 Foundations | Workspace, CI, hardware-free backends, protocol skeleton | Synthetic host to null client over loopback, green on Linux and Windows | done |
| M1 Video on a LAN | Linux host (PipeWire, NVENC) to Windows client (D3D11VA, D3D11) | 1080p60 stable, with measured latency | exit check left |
| M2 Interaction | Input, gamepads, audio | Playable on a LAN | **in progress** |
| M3 Quality | Rate control, error correction, zero-copy capture | Holds 2% packet loss without visible artifacts | steps left |
| M4 Symmetry | Windows host, Linux client | All four host and client combinations work | |
| M5 Internet | Signaling, pairing, NAT traversal, relay | Connects outside the LAN without opening ports | |
| M6 Product | Graphical interface, installers, updates, unattended access | Installable by a third party | |

M2 is the current milestone by the user's decision of 2026-12-24: the host
is to be controlled from the client, the pointer first. What is unticked in
M3, the current one from 2026-12-21 until then, waits. The exit check of M1
waits for both machines to be on one network.

## M0 Foundations

- [x] Workspace, pinned toolchain, lints, `cargo xtask ci`, CI on Linux and
      Windows (#1)
- [x] Layer crates with their contracts and hardware-free backends: synthetic
      capturer, raw codec, loopback transport, null renderer (#1)
- [x] Wire format and protocol document (#1)
- [x] Host and client pipelines, tested end to end in one process (#1)
- [x] Architecture rules enforced by `cargo xtask arch` (#1)

## M1 Video on a LAN

Done:

- [x] QUIC transport, with the host identified by a pinned fingerprint;
      protocol v2; host and client as separate programs (#2)
- [x] On-demand CI job that packages release binaries (#2)
- [x] Real-time flow: the host skips frames while the connection is
      congested; closing delivers everything or reports a loss (#3)
- [x] QUIC mapping specified and versioned; hostile-peer tests; slow-link
      test relay (#3)
- [x] First runs between two machines on different networks, both
      directions (#3)

Next, in order:

- [x] **1. Receiving with a deadline, and stopping a pipeline.** `recv` and
      `accept` take a time limit
      ([ADR 0007](adr/0007-bounded-waits-and-stopping.md)); the greeting has
      a deadline and a limit on what is discarded before it; both pipelines
      run with a stop signal, which the programs raise when they are
      interrupted; protocol v3 (#4)
- [x] **2. Host hardening.** Needed before the host accepts clients it does
      not trust (#5)
  - [x] The host reads what the client sends after the greeting and ends the
        session on anything the protocol forbids.
  - [x] A client that leaves in an orderly way ends its stream without an
        error.
  - [x] Separate limits for sending and receiving, and a small one for
        reliable messages
        ([ADR 0008](adr/0008-clients-the-host-does-not-trust.md)).
  - [x] `send` and `close` give up on a peer that stops taking or
        acknowledging data.
  - [x] Listener lifecycle: stop admitting and close waiting clients when it
        is dropped, free the place of a client that left, refuse early when
        full, validate addresses, log failed attempts at `debug`; QUIC
        mapping v2.
- [x] **3. Client window.** An SDL3 renderer. The thread that runs the
      client owns the window and its events; a second thread hands it
      decoded frames through a slot that keeps only the latest. `Renderer`
      loses its `Send` bound
      ([ADR 0010](adr/0010-client-threads.md)) (#6)
  - [x] Decide first how native backends are selected and built: a Cargo
        feature per backend, turned on by its app, and libraries installed
        in CI ([ADR 0009](adr/0009-native-backends.md)).
- [x] **4. Screen capture on Linux.** xdg-desktop-portal ScreenCast with
      PipeWire, frames in system memory first. `cast-frame` learns the
      formats it delivers; a backend-failure variant joins `CaptureError`.
      Capturing gets a time limit, so that a stop does not wait for a screen
      that does not change
      ([ADR 0011](adr/0011-screen-capture-on-linux.md)) (#7)
- [x] **5. Hardware encoding.** FFmpeg with NVENC, HEVC first and H.264 as
      fallback. The encoder contract gains a keyframe request, and an
      encoder is made for a target bitrate; the protocol negotiates the
      codec (protocol version 5)
      ([ADR 0013](adr/0013-hardware-encoding.md)) (#9)
- [x] **6a. Decoding on the client, in software.** Through FFmpeg, which
      vcpkg builds for Windows. A client lists the codecs it decodes, a
      decoded picture stays in its planes up to the graphics hardware, and
      a frame that is missing or cannot be decoded asks for a keyframe
      instead of ending the session (protocol version 6)
      ([ADR 0014](adr/0014-decoding-and-keyframes-on-request.md)) (#10)
- [x] **6b. Decoding on the graphics card, on Windows.** D3D11VA, with the
      picture shown by Direct3D 11 without coming back to memory. Checked on
      the laptop, an i7-1260P with Iris Xe graphics, by the user's
      decision of 2026-12-21
      ([ADR 0017](adr/0017-decoding-on-the-graphics-card.md)) (#13)
  - [x] A stream watched on the Windows client, by hand: 1440p from the
        Fedora host over the internet, on 2026-12-16.
  - [x] The decoder decodes on the device of the window and falls back to
        the processor; the window copies the picture on the card.
  - [x] Checked on the laptop on 2026-12-21: a 1080p60 test pattern from
        the Fedora host over the internet, at 2 Mbit/s, which the link
        carried at about 33 frames a second. HEVC is decoded on the card.
        Medians over 45 seconds, against the client of `main`: processor
        time per frame 2.8 ms instead of 13.0 ms, `decode` 0.6 ms instead
        of 7.0 ms, latency 161 ms instead of 172 ms.
  - [x] The picture looked at on the laptop by the user, on 2026-12-21.
- [x] **7. Measured latency.** A frame says when it was captured and when
      it was sent, a client asks its host what its clock reads, and the
      transport says when each message arrived. Both programs report once a
      second, stage by stage: in the metrics, in a line of the log, and the
      client in the title of its window (protocol version 7)
      ([ADR 0015](adr/0015-measured-latency.md)) (#11)
- [x] **7b. The way of a frame, split in two.** `network` becomes `path`,
      half the shortest round trip, and `queue`, what a frame took beyond
      it. Asked for by the user on 2026-12-21, before the exit check
      ([ADR 0018](adr/0018-the-way-split-in-two.md)) (#14)
- [x] **7c. Congestion control for video.** Moved from M3 by the user on
      2026-12-21, ahead of the exit check, while the laptop is on another
      network. The transport's own controller goes by delay, takes a few
      lost packets for the path, and grows only while the window holds the
      sender back. The relay of the tests delays and loses packets
      ([ADR 0019](adr/0019-congestion-control-for-video.md)) (#15)
- [ ] **Exit check:** 1080p60 from the Fedora host to the Windows client on
      the same network, stable for ten minutes, with latency reported.

## M2 Interaction

The pointer of the host, moved from the client, in order:

- [x] **1. A client proves who it is**, as a host does, and the host is told
      which one it serves (QUIC mapping 4) (#42). A first form of the pairing of
      M5, moved up by the user on 2026-12-24: a host takes no input from a
      client it has not authenticated
      ([ADR 0012](adr/0012-first-audit.md),
      [ADR 0044](adr/0044-a-client-proves-who-it-is.md))
- [x] **2. The host hears its client on a thread of its own.** It took one
      message for each frame, and waited up to 50 ms for a frame while the
      screen stood still: a pointer that moves 125 times a second would
      have fallen ever further behind. 40 messages to the host of a still
      screen are served in 0.1 s instead of 2
      ([ADR 0045](adr/0045-a-host-that-listens-all-the-time.md)) (#43)
- [x] **3. `cast-input`:** moves the pointer of this machine. On Linux
      through the desktop's portal for remote control and libei, instead of
      the `uinput` of [ADR 0001](adr/0001-technology-stack.md), by the
      user's decision of 2026-12-24: it knows where each display is. On the
      user's KDE it went to the exact place on both displays
      ([ADR 0046](adr/0046-moving-the-pointer-on-linux.md)) (#44)
- [x] **4. The pointer, end to end.** The window says where in the picture
      the pointer is, the client sends the newest place, and the host moves
      its own there, for the clients whose fingerprint it was started with
      (`--allow-control`). On one machine KDE had its pointer there 0.6 ms
      after the window said so, 1.1 ms at the most
      ([ADR 0047](adr/0047-the-pointer-end-to-end.md)) (#45)
  - [x] Tried by hand from the laptop by the user, on 2026-12-28, over the
        direct path: the pointer follows the hand, and the delay is hardly
        felt. A desktop of 2560x1440 in a window with `--no-vsync`, over 63
        seconds with 5 frames or more: 42 ms from capture to the screen in
        the median second, 27 of them in `screen`, and none lost

Then:

- [x] Buttons and the wheel, and the keyboard, by the same way. What the user
      does travels in one stream, in order; keys by their place on the
      keyboard. Nothing stays down on the host when the window loses the
      focus, or the client leaves, is lost or falls silent. In full screen
      the keys of the client's system reach the host
      ([ADR 0048](adr/0048-buttons-the-wheel-and-the-keyboard.md)) (#48)
  - [x] Tried by hand from the laptop by the user, on 2026-12-28, and all of
        it works: clicks, a double click, dragging a window, the wheel, and
        typing with accents, `ñ` and AltGr. In full screen Alt+Tab and the
        Windows key act on the host
  - [ ] Tried by hand too: a touchpad, back and forward, a key held while
        the connection is cut, and Alt+F4 in full screen
  - [ ] Keys that are not on the HID page of keyboards, as play and pause
- [x] The host's pointer drawn by the client, so that it follows the hand
      at once instead of coming with the picture. The desktop leaves it out
      of the picture and says what it looks like; the client's own system
      shows it where the hand is, and it is drawn over the picture where
      something else moves it. One that moves over a still screen costs no
      frame any more
      ([ADR 0053](adr/0053-a-pointer-that-follows-the-hand.md))
  - [x] Tried by hand from the laptop by the user, on 2026-12-28, in a
        window: one pointer that goes with the hand, takes the shapes of the
        host and clicks where it points; one that somebody moves at the host
        is seen in the picture, and the client's own comes back with the hand
  - [ ] Tried by hand too: the size of the pointer in full screen, and one
        that a video player hides
  - [ ] Seen that KDE does not ask again which screen to share, and that the
        screen still stays on the card without the pointer in it
  - [ ] If it is felt: a pointer that looks different without having moved,
        which KDE tells only with the next move or picture
- [x] A pointer that a program holds, as games do: motion instead of places.
      The host finds out by itself: a pointer that stays hidden when the
      client moves it is held. The window then holds the mouse, and gives
      the pointer back where the program shows it again
      ([ADR 0059](adr/0059-a-pointer-that-a-program-holds.md))
  - [x] A first-person game on KDE played from the laptop by the user, on
        2026-12-29, in full screen: the view turns without end, and its menu
        has the pointer where it belongs
  - [ ] Tried by hand on KDE too, in a window and in full screen: a game that
        turns its view, with a button held as it takes the pointer and as it
        gives it back, its menu, and one that runs before the client comes;
        a video player that hides the pointer; and leaving a game with
        Alt+Tab and coming back
  - [ ] Seen that KDE does not ask again for the pointer and the keyboard
  - [ ] Tried by hand with a client on Windows: that the motion is the plain
        one of the mouse, and that the pointer comes out where the game has
        left it
  - [ ] If it is felt: a pointer that a program hides without holding it, and
        that goes to another display of the host
- [x] A window that opens at the size of the stream, and a full-screen mode,
      with the report of the stream drawn over the picture: a window without
      a title bar has nowhere to show it. Chords with Ctrl, Alt and Shift
      switch both, and the keys of the system are taken in full screen
      ([ADR 0049](adr/0049-the-window-over-the-whole-display.md)) (#47)
  - [x] Full screen looked at on the laptop by the user, on 2026-12-28: it
        covers the display. A test pattern of 1080p60 over the direct path,
        25 s a run, from capture to the screen in the median second, none
        lost: 19 ms in full screen with `--no-vsync`, of which `screen` is
        0.4, where a window took 40 and 25.5; with the display waited for,
        39 ms where a window took 53
  - [ ] If a window beside others is still to lose that wait: a swap chain
        of our own in place of SDL's, with a waitable object, and measured
        against it
- [x] Gamepads: up to four of the client's, plugged into a Linux host as ones
      of the Xbox 360 through `uinput`, and rumble back. They travel in the
      stream of the keys, of which only the newest place of a stick counts,
      and rest and go by the same rules. On one machine a button reaches a
      program there in 1.1 ms, and a rumble comes back in 7.9
      ([ADR 0054](adr/0054-gamepads.md))
  - [x] Tried by hand from the laptop with an Xbox controller by the user, on
        2026-12-28: every button, stick and trigger answers in the settings of
        the host's desktop
  - [ ] Tried by hand too: in a game, plugged in and out while the stream
        runs, two at once, rumble, and the window without the focus
  - [ ] What the gamepad of an Xbox 360 has no place for, once somebody
        misses it: paddles, a touchpad, motion, motors in the triggers
  - [ ] A gamepad the host made is not taken for one of the client's when
        both run on one machine
- [x] **Audio, first half: `cast-audio`.** What a Linux host plays, captured
      with PipeWire, in Opus both ways, evened out by a buffer that holds as
      little as the network allows, and played through SDL3, which is WASAPI
      on Windows. On an even network the buffer adds 7.5 ms, and 27 where
      packets vary by 20; 2% of losses add nothing
      ([ADR 0050](adr/0050-a-crate-for-sound.md)) (#49)
  - [ ] Heard by hand on a sound card, on Linux and on Windows, with what
        SDL says its period is and the delay that is felt
- [x] **Audio, second half: sound in the stream.** A message for it, sent
      beside the video and played by the client, in time with the picture;
      a host without sound to capture and a client without an output go on
      without it. It goes ahead of the frames, in datagrams that are never
      sent again, each with the piece before it once more
      ([ADR 0055](adr/0055-sound-in-the-stream.md))
  - [ ] What sound takes, off the rate that the encoder is asked for, and less
        of it on a link too narrow for both
  - [ ] Heard by hand at the laptop, over the network, beside a video with
        speech: whether the lips fit, and whether anything crackles
  - [ ] Host and client on one machine without hearing each other: the
        output of the client left out of what the host captures. Windows can
        leave out a process and its children, from some version of Windows 10
        on, through an asynchronous way of opening a stream; the host would
        have to know which process its client is
        ([ADR 0063](adr/0063-the-sound-of-windows.md))
  - [x] Sound that comes back by itself on a Windows host when its output
        goes away or fails
        ([ADR 0063](adr/0063-the-sound-of-windows.md))
  - [ ] The same on a Linux host whose PipeWire goes away or fails, which
        ends the sound until the next client, and for the output of the
        client on both
  - [ ] A client that says it plays no sound, so that none is sent to it
  - [ ] Opus told how many packets are lost, once the connection says so:
        it recovers sooner, and is 2 dB worse meanwhile
  - [x] What Windows plays, captured, by the loopback of WASAPI: M4
- [x] More than one client, or a clear refusal: a `Listener` contract, with
      the serve loop moved from the app into `cast-session`. With it, the
      host greets before it opens the capture, and a greeting that is
      refused reaches the peer before the connection is dropped, so that a
      client of another version is told so. One client is streamed to at a
      time; the others hear at once that the host is busy, and one that
      crashed takes its place back
      ([ADR 0051](adr/0051-a-host-that-says-why-not.md)) (#50)
  - [ ] Tried by hand with two machines: the second is told that the host is
        busy, and a client that is killed and started again is streamed to
        at once
  - [ ] Tried by hand with the remembered answers of the desktop removed: a
        client waits while the user of the host is asked, and is told if
        they say no
  - [x] What a client is refused for, and that it waits for the host's user,
        in its window instead of its log alone
  - [ ] Both looked at in a window on a real screen, on Linux and Windows,
        also in full screen
  - [x] Words in the window for a client that loses its connection, which
        connects again by itself, for up to five minutes
        ([ADR 0076](adr/0076-streams-that-go-on.md))
  - [ ] A connection cut for a while and taken up again, looked at on two
        machines: by pulling the cable, by stopping and starting the host, and
        by taking a laptop from one network to another
  - [x] Of the windows of one machine the last one opened has the stream, also
        when an older one is back after it had lost its connection (protocol
        version 18, [ADR 0076](adr/0076-streams-that-go-on.md))
  - [ ] That looked at too: a cable pulled, a second window opened, and the
        cable put back
  - [ ] Words for the user when the QUIC mappings differ, where TLS says "no
        application protocol"
  - [ ] A client that leaves while the desktop asks for the screen keeps the
        place until the user of the host has answered

## M3 Quality

- [x] Fewer copies per frame, moved from M1 by the user on 2026-12-21 once
      it was measured with a video codec
      ([ADR 0017](adr/0017-decoding-on-the-graphics-card.md)). Decode takes
      ownership of a frame, the client reads a frame's header and leaves
      its payload in the message, the receive path leaves the room FFmpeg
      reads past a bitstream, and the stream window fits the largest
      message: an encoded frame is copied once on the client, where it was
      three times. A raw 1080p stream on one machine: `decode` 0.02 ms
      instead of 1.6 ms, 4K 0.02 ms instead of 12.7 ms, and 54 frames a
      second instead of 10
      ([ADR 0020](adr/0020-a-frame-where-it-arrived.md)) (#19)
- [x] A bound on how late a client lets its decoder fall. One that decodes
      slower than its host sends kept a delay of about 70 frames. A client
      takes every frame that has arrived before it decodes the next, and
      one that is more than 100 ms behind goes on from the newest keyframe
      that waits, or leaves every frame out and asks for a keyframe, ever
      more rarely while it keeps falling behind. A decoder of 20 ms a frame
      behind a raw stream of 60: `decode` stays at 69 to 85 ms, where it
      grew by 170 ms a second
      ([ADR 0025](adr/0025-a-bound-on-how-late-a-client-falls.md)) (#23)
- [x] A frame that arrives before the one it depends on waits for it a
      little, instead of costing a keyframe
      ([ADR 0014](adr/0014-decoding-and-keyframes-on-request.md)): for a
      round trip and a half and 30 ms, at most 500 ms, 128 frames or
      32 MiB; a keyframe waits for nothing. What it waits is in `queue`.
      Over a link of 100 ms that loses one packet in 50, 60 frames a second
      are shown where 16 were, and none is lost
      ([ADR 0026](adr/0026-frames-wait-their-turn.md)) (#24)
- [x] One more frame after a screen stops changing, so that a still picture
      reaches full quality and a decoder that is a frame late shows the
      last one: the host sends it again every 50 ms while the encoder can
      make it finer, and once more. The floor on quality rises from a
      quantizer of 16 to 22, and the preset stays the fastest, by
      measurements on the card
      ([ADR 0021](adr/0021-a-still-picture-and-the-floor-on-quality.md))
      (#20)
- [x] Rate control: the encoder follows what the connection can carry, so
      frames get smaller instead of fewer. The transport says what a
      connection carries, and its controller grows while the sender uses
      half of it; the host asks its encoder for four fifths of it, in
      steps, up to `--bitrate`, and tells it the frames a second it is
      really given. Over a link of 2.5 Mbit/s and 260 ms, a 1080p60 test
      pattern showed 52 frames a second instead of 16, and arrived 165 ms
      after its capture instead of 272
      ([ADR 0027](adr/0027-rate-control.md)) (#25)
  - [x] Checked on the real link to the laptop with the test pattern, on
        2026-12-23: at 1080p, 267 ms there and back, `--bitrate 20`, seven
        runs of 12 to 30 s showed 55 to 60 frames a second in their median
        second and lost none; the host asked for 20 Mbit/s all along in six
        of them, of which the pattern took 5.6, and changed it twice in one
  - [x] The same with a desktop, and the picture by eye, by the user on the
        same day: a desktop of 2560x1440 with a moving test page, 74 busy
        seconds at 9.4 Mbit/s, 55 frames a second in the median one and
        fewer than 45 in 17 of them, none lost, no tearing seen
- [x] A change of NVENC's rate without a keyframe. The host encodes
      through NVENC's own interface, which changes the rate in the stream
      that runs: no keyframe and no frame out of budget at the change, and
      the new rate kept to within ten frames. Over a link of 2.5 Mbit/s and
      260 ms that loses one packet in 50 or in 500, a 1080p test pattern
      took 2 or 3 keyframes in 30 s where it took 15 to 21, and its frames
      waited as long. It lost 17 to 24 frames, all in the first three
      seconds (below), where `main` lost none at one in 50, and 25 to 34
      over the whole run at one in 500
      ([ADR 0036](adr/0036-nvenc-by-its-own-interface.md)) (#33)
  - [x] The start of a stream over a link narrower than `--bitrate`, the
        climb of the connection past the link every ten seconds, and the
        second the host then sent nothing. The connection comes down at once
        to what came through a queue, from the start as after it; whether
        it is congested goes by the round trip of the newest packet
        acknowledged; and every datagram is of QUIC's least size, so that
        QUIC never refuses one, nor its repair. Over 2.5 Mbit/s and 260 ms
        that loses one packet in 50 or in 500, a 1080p test pattern showed
        1645 to 1750 frames in 32 s and lost none, where it showed 1413 to
        1548 and lost 17 to 48, and `main` 1585 to 1725 and lost 0 to 34;
        no second without frames, where there were up to three. A link that
        narrows from 20 to 2.5 Mbit/s under the stream costs it a second of
        17 frames where it cost three of none. Datagrams of 1,200 bytes
        cost a fifth more packets, and at 720p over 260 ms in bursts some
        7 to 20 ms more from capture to presentation
        ([ADR 0037](adr/0037-a-connection-that-keeps-to-its-path.md)) (#35)
  - [x] Rate control measured anew for an encoder whose changes cost
        nothing. The bitrate goes up one step at a time instead of two:
        over 2.5 Mbit/s and 260 ms that loses one packet in 50, a 1080p
        test pattern shows 1789 to 1832 frames in 32 s where it showed
        1626 to 1758, and after its first two seconds none with fewer than
        50, where four or five were.
        The second of room before a step and the four fifths of what the
        connection carries stay: half a second, two seconds, seven tenths
        and nine tenths were no better
        ([ADR 0039](adr/0039-an-encoder-that-keeps-to-its-rate.md)) (#52)
  - [x] NVENC asked for 1.0 Mbit/s soon after 2.1 to 2.5 went on sending
        5 Mbit/s of the 1080p test pattern for three to five seconds. Its
        rate control had room for one frame's bits, too little for it to
        keep to any rate; with room for four it keeps to a new rate from
        the first second on. Keyframes of a desktop at 8 Mbit/s are about
        twice as large for it, 35 to 43 kB
        ([ADR 0039](adr/0039-an-encoder-that-keeps-to-its-rate.md)) (#52)
  - [ ] The second second of a stream over a link of 2.5 Mbit/s and 260 ms:
        in about two starts of three the connection finds its limit after
        a second instead of half of one, and the stream shows 9 to 31
        frames in that second, half a second late. So does the second in
        which a link narrows from 20 to 2.5 Mbit/s: 10 to 23 frames,
        up to 0.8 s late. Both are the congestion controller's (ADR 0039)
  - [x] Parity sized for losses in bursts: with datagrams of 1,200 bytes a
        burst of five exceeded the parity of more frames, and their repairs
        cost 7 to 20 ms of median latency at 720p over 260 ms (ADR 0037).
        The sender measures how many packets the path loses in a row, from
        QUIC's acknowledgements, and parity covers whole runs of that
        length. With one packet in 50 lost, five in a row, a 1080p test
        pattern at 8 Mbit/s over 20 took 167 to 172 ms from capture to
        presentation at 260 ms where it took 368 to 414 and lost 10 to 21
        frames in 24 s, and 85 to 90 at 100 ms where it took 130 to 133,
        for a quarter more on the wire; on 2026-12-28, 161 where it took 330
        to 332, and 81 to 82 where 115 to 122. 720p over 260 ms took 215 to
        220 where it took 239 to 255. Losses that fall apart get the parity
        they got. Over 2.5 Mbit/s and 30 ms it neither gains nor costs
        anything that shows
        ([ADR 0040](adr/0040-parity-for-losses-in-bursts.md))
  - [ ] Parity for runs by the room the link has. A frame of fewer datagrams
        than a run gets the parity of losses that fall apart; as much
        parity as data took 720p over 20 Mbit/s and 260 ms in bursts from
        215 to 220 ms to 157, 211 and 157, and cost almost a quarter of the
        frames over 2.5 Mbit/s, where parity for whole runs gains nothing
        either. What the connection carries, against what the stream
        sends, would tell the two apart (ADR 0040)
  - [x] A start whose first keyframe filled the window while only the
        packets that set the connection up came back, 30 ms late, fell to
        the least rate, 128 kbit/s, and grew from there by 5% a round
        trip: the rate fell to what one round trip acknowledged, whatever
        had left the round trip before. It falls to what came through a
        queue where that was measured, and to a round trip's bytes only
        after another with a full window. It made
        `a_connection_whose_queue_drained_carries_every_frame_again_within_a_second`
        fail on CI's Windows runner, and 14 runs of 28 on Linux with every
        processor taken twice over; the test also started before the queue
        had drained, and streamed 97% of its link. 0 of 30 now
        ([ADR 0041](adr/0041-a-start-judged-by-what-came-through.md)) (#36)
  - [x] A late round trip that carried a few hundred bytes ended the
        doubling of the start, at 850 kbit/s (ADR 0041). One says nothing
        now unless the sender uses half the rate, its window is full, or
        enough came through a queue to tell
        ([ADR 0086](adr/0086-a-rate-that-holds.md))
  - [ ] The congestion controller while a queue drains: it comes down by
        15% in each round trip in which the smoothed round trip is 30 ms
        above the shortest, four or five times over after one burst, to
        half of what it measured the path to carry each time (ADR 0041).
        Stopping once the newest packet meets no queue, or at 85% of what
        was measured, left out more frames on narrow links (ADR 0086). On 2026-12-28, with every processor taken twice over, 5
        runs of 60 of a stream of 4.3 Mbit/s over 100 ms sent in four
        seconds a quarter to a half of what the others did, as they do when
        the start is made to end there
  - [x] A message that takes long to cross its link, as a keyframe over a
        narrow one, was given up after one pause of the path or of either
        machine, while it went on arriving: the client asked for all it
        lacked, the host sent what had not left yet twice over, and the
        client counted the requests to the end all the same. The host sends
        again only what has left, and keeps a message from when it has; the
        client does not give up a message that goes on arriving. It made
        `a_delivery_that_takes_long_is_waited_for_at_the_close` fail on
        CI's Windows runner in three runs; held up for 150 ms, the test
        failed 5 times of 5, and in none of 54 with one to eight pauses now
        ([ADR 0042](adr/0042-a-message-that-is-still-arriving.md)) (#38). It
        also made `messages_that_lost_datagrams_arrive_whole` lose its
        second message with every processor taken twice over: in 7 runs of
        200 before, and in 1 of 920 since
  - [x] After a queue had drained, a stream stood still for as long as the
        queue had taken, and a round trip more, if the path lost the one
        acknowledgement of its next frame; and the time a path stood idle
        before a burst counted as time it was busy. It made
        `a_connection_whose_queue_drained_carries_every_frame_again_within_a_second`
        fail on CI's Windows runner in two runs of 2026-12-28
        ([ADR 0052](adr/0052-a-queue-that-has-drained.md))
  - [x] A client that had something to say, as its first ping, to a host
        that had just closed the connection ended with an error and dropped
        the frames that had arrived. The receiving half now says how the
        connection ended
  - [x] A client gave a direct path up for good if the first answer over it
        was late. It checks for the whole second now
        ([ADR 0043](adr/0043-a-direct-path.md)). It is what is
        thought to have failed `both_ends_move_to_the_direct_path_they_find`
        on CI's Windows runner on 2026-12-28; the test now shows what the
        client found
  - [ ] A connection says it is free while the end of a burst still waits on
        its path: a message counts as in flight for a round trip from when
        it was handed to QUIC, which holds up to 64 KiB of them for longer
        than that after its window came down. Seen for 370 to 450 ms, with
        45 to 56 kB on their way (ADR 0052)
  - [ ] `tls::tests::a_client_that_proves_an_identity_is_let_in` said once
        "a client was neither let in nor told", in 40 runs of the crate on
        two processors each. Not looked at
  - [ ] `a_datagram_delayed_less_overtakes_one_before_it_when_the_link_reorders`
        of `cast-impair` failed on CI's Windows runner twice on 2026-12-22:
        the second datagram to the client did not come in 20 s. Not seen on
        Linux in 40 runs with every processor taken three times over, nor
        on that runner in 320 runs, 64 at a time, on 2026-12-23. Both
        failures took 22.1 s, what the test takes if one of the two never
        entered the relay; one lost in it later would have made it 21.7. A
        receive that gives up as a datagram comes was suspected of it, and
        lost none of 1,920 sent about when the relay's gives up. The test
        now says what the relay did. In two runs of six on 2026-12-28 the
        numbers of the test of a queue that drained were those of one lost
        datagram too (ADR 0052). The 1,920 all went to the host, and what
        failed here went to the client. The relay no longer gives up a
        receive, after which Windows does not say what state a socket is
        in, and no longer connects its socket to the host. Whether that was
        it is not known: `a_datagram_that_comes_alone_is_carried` sends
        1,280 each way about when it gave up, and says at which hop one is
        lost. Tick this once CI has run it on Windows and it passed for a
        few weeks
- [x] A client whose decoder is slower than its stream says how many frames
      it decodes, and its host sends it no more (protocol version 8). Once
      it is more than 100 ms behind and its decoder takes longer over a
      frame than there is between frames, it asks for nine tenths of what
      its decoder decodes, and catches up; it asks for more once its
      decoder has room for them. The host holds frames back until the
      client is due one, and tells its encoder that many frames a second,
      so that each gets more of the bitrate. A 4K test pattern at 40 frames
      a second, to a decoder held to 20: 166 ms from capture to
      presentation instead of 1.6 s, 15 to 17 frames shown a second instead
      of 19 to 20 that were late
      ([ADR 0035](adr/0035-a-client-says-what-it-decodes.md)) (#31)
  - [ ] Checked on the laptop, whose decoder is on the card: whether it
        ever says anything, and what it says with `--no-vsync` at a size
        it decodes slowly
- [x] Socket buffers sized for a keyframe that arrives at once, with a
      count of what the client's socket drops before and after. Each
      socket asks for 1.5 MiB to receive and 726 KiB to send, and says
      what it got; on Linux it counts what it dropped. A client kept from
      reading for 16 ms as each keyframe arrived dropped 260 to 539
      datagrams of 4K keyframes with a socket as small as Windows gives,
      and none with the new one
      ([ADR 0028](adr/0028-socket-buffers-for-a-keyframe.md)) (#22)
  - [ ] Counted on the laptop: "Receive Errors" of `netstat -s -p udp`
        over a minute of a busy screen, with the client of `main` and with
        this one, as the ADR says. With the test pattern at 1080p, on
        2026-12-23, it stayed at 0 in seven runs; Windows gives a socket
        64 KiB unasked and gave the client the 1.5 MiB it asked for
- [x] Video on QUIC datagrams with fragmentation and forward error
      correction, as a new version of the QUIC mapping. An unreliable
      message is cut into datagrams, a Reed-Solomon code over all of them
      adds the parity that the losses of the last second or two call for,
      and the receiver asks for what parity could not rebuild (QUIC
      mapping 3). Over a link of 100 ms that loses one packet in 50, a
      720p stream showed 60 frames a second, lost none, and took 74 ms
      from capture to the client instead of 108, for three tenths more on
      the wire; in bursts of five, none lost either, as before
      ([ADR 0030](adr/0030-video-on-datagrams.md)) (#32)
  - [x] Checked on the real link to the laptop with the test pattern, in
        the same runs: no frame lost, 2 to 42 packets of 6,500 to 19,300
        lost, some of them in bursts, `queue` 6 to 9 ms in the median
        second, and headers, parity and repairs 1.5 to 5.5% of the wire.
        A frame that lost more than its parity came 316 to 334 ms after it
        was known short, and those after it waited: a second or two of
        390 to 480 ms from capture to presentation in four of the runs
  - [x] The same with a desktop, in the user's own run above: no frame
        lost, `queue` 5.3 ms in the median second, and six seconds of more
        than 230 ms from capture to presentation
- [x] Intra-refresh, and recovery from a lost frame without a full keyframe,
      looked into. NVENC through FFmpeg 9.0.3 refreshes the picture only
      all the time, which costs a still 1080p desktop 1.7 to 2.5 Mbit/s
      where it took 0.04 to 0.7, and a desktop whose text changes 5 to
      8 dB at 2 Mbit/s: it stays off. It reaches neither a refresh on
      request nor reference invalidation. A frame that comes after a
      keyframe was asked for in its place now lets the stream go on: at
      1080p over a link of 100 ms that loses one packet in 50, 60
      frames a second are shown where 45 to 57 were, and 3 to 59 frames
      are lost in 30 seconds where 260 to 380 were. The host's report
      counts keyframes and its largest frame
      ([ADR 0033](adr/0033-recovery-from-a-lost-frame.md)) (#30)
- [x] Recovery from a lost frame without a keyframe, through NVENC's own
      interface: the client says which frame is the first it lacks
      (protocol version 9), the host has NVENC leave it and those after it
      out of what the next frame refers to, and the video message says
      from which frame on a frame is independent. NVENC keeps 16 pictures
      to refer to; beyond them, and for a frame that fails to decode, a
      keyframe as before. H.264 allows gaps in frame numbers, so that
      OpenH264 goes on. On the card, the frames after a lost one decode
      bit for bit as if it had come, in NVDEC, FFmpeg's own decoders and
      OpenH264, and ten of them cost 20 to 40 kB where a keyframe and its
      nine cost 49 kB. Repair by request comes first: the client says
      Missing when it asked for a keyframe before, by when the next repair
      is about to land, and the answer reaches back far enough on round
      trips up to about 90 ms; beyond, a keyframe. In every run that asked,
      the frame came before the answer, and none was dropped for it
      ([ADR 0036](adr/0036-nvenc-by-its-own-interface.md)) (#33)
  - [ ] Recovery that reaches further back than NVENC's 16 pictures:
        long-term references, which HEVC takes and OpenH264 does not decode
        in NVENC's H.264; or every other frame one that nothing refers to,
        which doubles the reach. Being told by the transport that a frame
        is given up would come later than Missing does, not sooner
  - [ ] Checked on the laptop, whose decoder is HEVC through D3D11VA: a
        stream over a link of 30 ms that loses in bursts, at 1080p and at
        4K (levels 5.0 and 6.0, 16 pictures kept), decodes on the card with
        no frame that fails, and the host's `recoveries` are not zero
  - [ ] More than one NVENC session in a process (M2, more than one
        client): opened and closed side by side, they crash a thread of
        driver 620.85.02 now and then, in C as in Rust
        ([ADR 0036](adr/0036-nvenc-by-its-own-interface.md))
- [x] The time a frame waits for the one before it until a keyframe is
      asked for, by the round trip frames see then and not the shortest.
      Most asks for frames still on their way were for frames that a
      second repair of the transport brought, two round trips and a
      quarter and 45 ms after they were known short, and the rest for
      repairs a queue delayed. A frame now waits until a second repair
      would have come, by the shortest round trip and the least queue the
      frames that wait found: two of those round trips and a quarter and
      65 ms, at most a second. Over 27 runs of 30 s, at round trips of 30,
      100 and 260 ms, losses in bursts and links of 20 and 2.5 Mbit/s,
      the client asked for no frame that came, where 10 of its 18 asks
      were for such frames; the host sent 4 keyframes and 6 frames made
      from an older picture fewer, and frames shown, `queue` and latency
      are as before outside the seconds of a frame lost for good. Such a
      frame stands the picture still longer: 57 ms at 30 ms, 110 at 100,
      230 at 260, measured 265 to 275 ms at the start of a stream over
      2.5 Mbit/s and 260 ms, where the stall of the connection gives one
      up in every run and 10 to 13 frames more are lost; at 45 to 75 ms
      it costs a keyframe where it cost a frame made from an older
      picture. Measured again on the transport of
      [ADR 0037](adr/0037-a-connection-that-keeps-to-its-path.md), which
      gives no frame up in these runs: 12 runs with this wait asked for no
      frame and lost none, where 12 with the wait of before asked for 10
      and lost 22
      ([ADR 0038](adr/0038-a-wait-by-the-round-trip-frames-see.md)) (#34)
  - [x] Frames given up mid-run by the transport after five requests: the
        host's answers never left, each dropped as a datagram grown too
        large for the path while its log counted it sent. One in a run or
        two over 20 Mbit/s at 100 and 260 ms in bursts of five; each cost
        a keyframe and the whole wait. Datagrams of the size every path
        carries are never refused (ADR 0037, ADR 0038) (#35)
- [x] Zero-copy capture: the screen goes from the desktop to NVENC without
      leaving the card. KWin lends it as a DMA-BUF in NVIDIA's tiles,
      which CUDA cannot read: the capturer reads it through EGL, draws it
      into a texture of its own and copies it with CUDA into memory of the
      encoder's context, and falls back to memory for good when that
      fails or the encoder takes nothing on the card. EGL and CUDA are
      loaded when a capture starts. On buffers made as KWin makes them,
      capture and HEVC encoding take 2.8 ms a frame at 1440p where they
      took 5.4 to 7.2, and the desktop no longer reads the screen back.
      ([ADR 0031](adr/0031-a-screen-that-stays-on-the-card.md)) (#29)
  - [x] Checked on the real screen by the user, on 2026-12-28, watching from
        the laptop in full screen with a video and windows that move: no
        part of the picture came late. A desktop of 2560x1440, in the median
        busy second: 5.1 ms from capture to sending where it was 6.2, and
        2.7 of them encoding where it was 4.3. It is what a host does now
        without being asked, and `--through-memory` turns it off
        ([ADR 0056](adr/0056-on-the-card-without-being-asked.md)) (#51)
  - [ ] The desktop's own processor time with and without it, with the same
        picture on the screen
- [x] Presentation paced to the display. The window waits for the display
      to refresh, so that a picture is not torn, and `--no-vsync` shows
      each frame at once; what the wait costs is in `show`
      ([ADR 0022](adr/0022-presentation-paced-to-the-display.md)) (#17)
  - [ ] Checked on the laptop by eye: no tearing by default, tearing or
        none with `--no-vsync`, and `show` and `decode` with and without
        it
- [x] The newest frame shown just before each refresh, where the system
      says when the display refreshes (Windows), instead of at the first
      refresh after the frame before: a stream as fast as its display
      keeps no frame waiting behind another. The renderer names the latest
      moment a frame can be handed over for the next refresh, as long
      before it as presenting took over the last 8 frames and 2 ms more,
      and the thread that presents sleeps until then, without the device
      the decoder shares, and takes the newest frame. Elsewhere, and with
      `--no-vsync`, nothing changes
      ([ADR 0034](adr/0034-the-newest-frame-just-before-each-refresh.md))
      (#28)
  - [ ] Checked on the laptop with a stream as fast as its display, with
        the client of before and this one: `show` and `screen` together,
        `decode`, and the picture by eye
  - [ ] On the laptop, with the display waited for, the picture stood still
        for a moment twice in 15 s with no packet lost: a second with 39
        frames shown, then one of 60 with 17 or 18 left out and 230 to
        250 ms in `decode`. Not seen with `--no-vsync` (2026-12-23)
- [x] A tool that adds loss and delay to a link between two machines, to
      test all of the above. `cast-link` puts the relay of the transport's
      tests, now the crate `cast-impair`, between a client and its host,
      with losses that can come in bursts and a queue it counts the drops
      of ([ADR 0023](adr/0023-a-link-made-worse-on-purpose.md)) (#18)
- [x] Losses on the way to the host, and a delay that varies, on the link
      of `cast-impair`. What the client sends is lost at places of its own,
      and each datagram takes the delay and up to a chosen amount more,
      fixed by its place so that a run can be repeated; datagrams keep
      their order unless the link is told to let one overtake another.
      `cast-link` has `--lose-one-in-to-host`, `--jitter` and `--reorder`,
      and counts the losses each way
      ([ADR 0029](adr/0029-losses-both-ways-and-a-delay-that-varies.md))
      (#21)
- [x] Losses at places that do not fall in step with a regular stream.
      One in N at fixed places loses the same packet of every frame when N
      is a multiple of the packets in a frame, so forward error correction
      would meet one pattern only. With `--scatter-losses` the burst of
      each period falls at a place that the mixing function of the delay
      chooses, still the same every run
      ([ADR 0029](adr/0029-losses-both-ways-and-a-delay-that-varies.md),
      [ADR 0030](adr/0030-video-on-datagrams.md)) (#32)
- [x] The display of the client in the measured latency. On Windows a
      frame's way ends at the refresh that began to show it, which the
      statistics of the swap chain say, in the new stage `screen`; a frame
      they do not date is not measured. SDL says nothing elsewhere, and
      there the stage is absent. The host's screen is not on the way of a
      stream, and nothing is built on the host
      ([ADR 0032](adr/0032-the-display-in-the-measured-latency.md)) (#27)
  - [ ] Checked on the laptop: that the caption has `screen`. What it
        reads there at 1080p, on 2026-12-23, by the client's log: 25 to
        33 ms with the display waited for, 22 to 27 with `--no-vsync`, in
        the median second
- [x] A stream keeps its rate and its frames on a path that carries them.
      On a direct path of 5 ms and more than 100 Mbit/s a large frame held
      back those after it, the rate fell to a tenth for a moment's delay, and
      that of a screen that stood still faded from 80 Mbit/s to 0.3. In a
      simulation of such a path a desktop left out 64 frames of 3000, and
      none now; over 10 Mbit/s and 5 ms, 431 and 40
      ([ADR 0086](adr/0086-a-rate-that-holds.md))
  - [ ] Measured end to end, before and after, with NVENC and `cast-link`:
        2.5 Mbit/s at 260 ms losing one in 50 and at 30 ms in bursts, 20
        that narrow to 2.5 and widen again, and 20 at 100 ms, as in
        [ADR 0039](adr/0039-an-encoder-that-keeps-to-its-rate.md). The
        machine was in use when this was built. The commands are at the end
        of ADR 0086
  - [ ] `a_stream_over_a_short_link_leaves_out_no_frame_that_the_link_carries`
        twenty times with every processor taken twice over, by the commands
        at the end of ADR 0086
  - [x] A path or a machine that stood still for a moment is not taken for a
        queue. In a real trial that took the rate from 114 to 10.8 Mbit/s
        in 0.3 s, and the stream, which used 3, needed 38 s to be asked for
        20 again
  - [ ] Looked at in a real trial with that: a film and a game at full
        screen, a desktop left alone for half an hour and then used, and what
        the log says at `the rate comes down to what came through a queue`.
        What stood still in the trial of 2026-12-31 at 15:08:46 is not known
  - [ ] The rate grows back while a stream uses less than half of it, without
        a queue on narrow links. After a real fall that of a desktop stays
        where it fell to. Growing up to what was seen to come through lately
        came closest, and made frames over 2.5 Mbit/s and 260 ms 15 ms older
        (ADR 0086)
  - [ ] The threads that capture, encode and send go ahead of others on a
        host whose processors are taken. With a browser on ten of sixteen
        threads the screen gave 34 pictures a second in the median and
        encoding took 9 ms instead of 3. The frames left out there were the
        window's, not the threads' (ADR 0086), so it is to be measured again
        first. In the simulation a host held up for 60 ms every two seconds
        still loses a frame each time
- [ ] A stream of more than 60 frames a second, for a client whose display
      refreshes faster. `SCREEN_FRAME_RATE` in `cast-capture` is a constant
      of 60, for PipeWire and for DXGI alike, and the encoder and the rate
      control are told so from the start
- [ ] A capture dated by the desktop: KWin writes into the header of each
      PipeWire buffer the refresh at which it recorded the picture, a
      little before the capturer has it. With zero-copy capture, which
      rewrites the capturer
      ([ADR 0032](adr/0032-the-display-in-the-measured-latency.md))

## M4 Symmetry

- [ ] Windows host: capture of the screen, NVENC over D3D11, `SendInput`,
      WASAPI capture. Gamepads take a driver there. NVENC's own interface
      already loads its library there; what it lacks is a device of Direct3D
      11 to open a session on
      ([ADR 0036](adr/0036-nvenc-by-its-own-interface.md))
  - [x] The screen of Windows: the primary display, through DXGI's
        duplication and not Windows Graphics Capture, which draws a border
        that only a packaged program may ask to leave out. On the
        encoder's card the video processor turns each picture into NV12;
        otherwise it comes through memory. A display that is locked,
        unplugged or changes its mode is asked for again until it is back
        ([ADR 0057](adr/0057-the-screen-of-windows.md))
  - [ ] Checked on the laptop, by the procedure of
        [ADR 0057](adr/0057-the-screen-of-windows.md): the picture, the
        pointer that is not in it, the lock screen, a change of
        resolution, a display that is turned; and `place=Card` with its
        colours once an encoder takes pictures there
  - [ ] Whether an encoder that works on threads of its own is held up by
        the capture, which keeps the device while it waits for a picture. The
        thread that looks ahead while a frame is encoded never waits there
        ([ADR 0084](adr/0084-a-picture-taken-while-one-is-encoded.md)); that
        this is enough is for `cargo xtask hardware screen` to say on the
        laptop
  - [x] What the pointer of Windows looks like and where it is, for the
        client to draw, and to find out when a game holds it. The three ways
        Windows draws one become pixels, what inverts the picture black with
        a white edge; one that Windows draws into the picture is not taken
        for held
        ([ADR 0062](adr/0062-the-pointer-of-windows.md))
  - [ ] That pointer tried on the laptop, by the procedure of
        [ADR 0062](adr/0062-the-pointer-of-windows.md): each way it is drawn,
        a display that is scaled and one that is turned, and a game that
        holds it
  - [ ] How often a mouse that somebody moves at a Windows host wakes it. If
        it is as often as the mouse reports, a client that only watches is
        sent as many places, and one for each refresh would do
  - [ ] A Windows host without a mouse: whether it shows a pointer once input
        is injected. If not, its client sees none and has its mouse caught
  - [x] The display chosen by the user, and not the primary one alone: at the
        host, in the interface and with `--display`, and by a client that
        controls it, which goes from one to the next. On Linux the desktop asks
        again with a button
        ([ADR 0079](adr/0079-the-display-that-is-shown.md))
  - [x] A window that is back after its connection, or the graphics card of its
        host, was lost sees the display that it had turned to
        ([ADR 0079](adr/0079-the-display-that-is-shown.md))
  - [ ] That tried on a Windows machine with two displays, and *Choose another*
        on a Linux desktop, by the procedure of
        [ADR 0079](adr/0079-the-display-that-is-shown.md)
  - [ ] Several screens of a Linux desktop, which the portal can share at once,
        for a client to go from one to the next
  - [x] Control of a Windows host, through `SendInput`: the pointer, its
        buttons, the wheel and the keyboard, on displays of any scale. The
        region that control goes by follows a display that changes its size
        or place while it is streamed
        ([ADR 0061](adr/0061-a-windows-host-under-control.md))
  - [ ] Tried on the laptop, by the procedure of
        [ADR 0061](adr/0061-a-windows-host-under-control.md): with one
        display, with a scaled one, with two of different scales, and with
        what Windows refuses
  - [ ] Whether another primary display, chosen while it is streamed, ends the
        duplication of the one before, as a change of its mode does. If not,
        the stream and the region stay with the old one
  - [x] A client that clicks into the console the host runs in does not stop it
        any more ([ADR 0080](adr/0080-less-to-do-by-hand.md))
  - [ ] That tried in a console of Windows, not in Windows Terminal: a click in
        it from the client and from the machine itself, and whether the mouse
        selects again once the host has ended
  - [ ] Gamepads on a Windows host, which take a driver
  - [ ] The display kept from going to sleep while it is streamed, and
        woken when a client connects
  - [ ] The lock screen and the questions for an administrator, which only
        a program that runs as the system may duplicate: with unattended
        access (M6)
  - [x] What a Windows host plays: the default output through the loopback of
        WASAPI, whichever it is and whatever its format, with silence played
        beside it so that an idle one behaves as on Linux
        ([ADR 0063](adr/0063-the-sound-of-windows.md))
  - [ ] Heard by hand on the laptop, by the procedure of
        [ADR 0063](adr/0063-the-sound-of-windows.md): speech beside the
        picture, a pause, another output, another rate, a muted output, and
        what `powercfg` says of a machine whose client listens to nothing
  - [x] An encoder on cards that are not NVIDIA's: H.264 through Media
        Foundation, from memory or from textures of Direct3D 11
        ([ADR 0058](adr/0058-an-encoder-for-any-card-on-windows.md))
  - [x] That encoder tried on the laptop with the Iris Xe, on 2026-12-29. It
        refuses nothing it is asked for. Six of its eight ignored tests
        passed at first, and a stream of the test pattern ended after 2.6 s:
        a rise of the rate beyond what the buffer had room for killed the
        encoder. The two that failed: a cut in the rate made keyframes, and
        a still picture was never found to be fine. All three are put right:
        both tests pass, streams of a minute with changes of rate and one of
        the laptop's screen did not fail, and five minutes with a new rate
        every second made one keyframe
        ([ADR 0058](adr/0058-an-encoder-for-any-card-on-windows.md))
  - [x] A frame of that encoder in time: 5 ms at 1080p on the card where it
        took 31, and 8 to 10 while the processors are busy, by the timer of
        Windows and by not being slowed down to save power. Late frames of
        the test pattern are left out
        ([ADR 0068](adr/0068-an-encoder-served-on-time-on-windows.md))
  - [ ] The three tests of that encoder that decode with FFmpeg, run again
        on the laptop with the program that CI builds. They passed before the
        changes above. Since then two passed without the part that decodes,
        and the third, which does nothing else, was not run
  - [ ] `encode_ms` of a host on the laptop read again, for its screen and
        for the test pattern
  - [ ] By eye at 2 to 8 Mbit/s, whether a rate without a cap looks better
        there than the capped one when the whole picture changes, and
        whether its large frames are felt as delay
  - [ ] The slowest frames on a machine that is busy, which take 13 to 33 ms
  - [ ] What the laptop's decoder and Fedora's make of its long-term
        references; on by themselves if the client says that it takes them
  - [ ] HEVC through Media Foundation: its parameter sets put right and its
        quantizer read, as for H.264
  - [ ] Pictures in textures larger than they are, if the capturer makes such
  - [ ] One reader of H.264's parameter sets for NVENC's backend and Media
        Foundation's: the second reads and writes more, and could serve both
- [x] **Linux client: hardware decoding and presentation.** On an NVIDIA card
      with its own driver, HEVC and H.264 are decoded through NVDEC's own
      interface and shown by SDL's OpenGL without leaving the card, a picture
      out for every frame in. A Fedora client takes HEVC with it
      ([ADR 0060](adr/0060-a-linux-client-on-the-card.md))
  - [ ] Looked at on a real screen. It was measured in a window nobody sees;
        the record says what to look for
  - [ ] Intel and AMD cards, with Mesa: they decode in software. Vulkan
        Video reaches both, and needs the headers of the stream taken apart
        and its reference pictures kept by this program; Fedora leaves
        H.264 and HEVC out of what its Mesa decodes on AMD's. No software
        driver decodes there, so it needs such a machine
  - [x] A stream that the card gives up on goes on on the processor, as on
        Windows, where the processor decodes its codec
        ([ADR 0066](adr/0066-what-a-machine-can-do.md))
  - [x] A stream of HEVC that the card gives up on where the processor
        decodes H.264 alone, as on Fedora: the client connects again without
        HEVC ([ADR 0076](adr/0076-streams-that-go-on.md))
- [x] The Linux client says when a frame reached the screen and when the
      display refreshes, as the Windows one does, and so shows the newest
      frame just before each refresh: Wayland's `wp_presentation`, which
      SDL does not use, asked on SDL's own connection. On both systems it is
      learned how long before a refresh that is, and frames no longer wait
      behind one another after one was late. A test pattern of 1080p took 19
      to 31 ms from capture to screen in KWin without a display, and 45 to 57
      before ([ADR 0077](adr/0077-on-time-everywhere.md))
  - [ ] Measured on the laptop with Windows and on a real desktop of Wayland,
        by the procedure of [ADR 0077](adr/0077-on-time-everywhere.md): in a
        window, in full screen, and with `--no-vsync`, with the client of
        before and this one
  - [x] Why `--no-vsync` was quicker without a display: the caption changed the
        title of the window just before a frame, the desktop began its picture
        without that frame, and more was then given to all of them. The rest was
        when in a refresh the frames were ready. A title now goes with a frame,
        and the window is painted without one only once none came for a refresh
        ([ADR 0083](adr/0083-nothing-just-before-a-frame.md))
  - [ ] What that wins, measured on a quiet machine by the procedure of
        [ADR 0083](adr/0083-nothing-just-before-a-frame.md). One to three runs
        at each of four places within a refresh had it quicker at one, 15 and 25
        ms where it was 26 to 31, and as quick at the others once a stream had
        settled. About ten of each are needed, by the commands of
        [ADR 0090](adr/0090-on-time-from-the-start.md)
  - [x] A title that changes has a refresh to itself: with a frame, it still
        made that one late
        ([ADR 0090](adr/0090-on-time-from-the-start.md))
  - [ ] That measured, by the commands there: no compositor has run it yet
  - [ ] Frames that come unevenly, at 60 a second on a display of 60 Hz. A client
        on Windows left out 154 in 85 s with none lost: one of them at most for
        the clocks, and most of the others likely for this. One frame held back
        would show them, for a refresh more of latency. First a line in the log
        for each frame left out, which says why: too late, two at once, or a
        refresh left out by the lead
        ([ADR 0090](adr/0090-on-time-from-the-start.md))
  - [ ] The first ten seconds of a stream, in which it is learned how long before
        a refresh a frame is handed over: some are left out or a refresh late.
        Learned sooner, or begun from what was learned for that display before
  - [ ] Why Windows takes the layer of the display away from a window in full
        screen, and has the desktop put its picture together at times. With a
        video of 24 frames a second the log went between the two, and
        `desktop_ms` was 18 in the median and 33 in the 95th percentile over
        81 s, on 2026-12-31
  - [ ] The host captures at the moment that suits the display of its client:
        half a refresh is lost on average, 8 ms at 60 Hz, because the two know
        nothing of each other. The client would have to say when its display
        refreshes, which the protocol has no message for
  - [ ] On Windows, a late frame shown at once where nothing tears, as on
        Wayland: while the desktop composes the window, which its swap chain
        says. Windows changes that when it likes, so it has to be tried on a
        real display first
- [x] Run-time choice among the backends compiled in. Most of it was there:
      this step let the processor go on where a card gives up, kept H.264
      within the level its decoders know, and gave both programs `check`,
      which says what the machine can do and why it cannot do the rest
      ([ADR 0066](adr/0066-what-a-machine-can-do.md))
  - [ ] `check` run on the laptop, as a host and as a client, and on a real
        desktop of Linux, by the procedure of
        [ADR 0066](adr/0066-what-a-machine-can-do.md)
  - [x] A host whose encoder does not take the size of its screen in the codec
        agreed on, as NVENC takes no H.264 wider than 4,096: the picture is
        made smaller ([ADR 0076](adr/0076-streams-that-go-on.md))
    - [ ] The same for the encoder of Media Foundation, which nobody asked how
          large a picture it takes
    - [ ] The pointer of the host as large over such a picture as it is there:
          it is drawn as many times too large as the picture was made smaller
- [ ] All four combinations tested. Linux to Windows and Windows to Linux
      are, by hand with control, on 2026-12-29

## M5 Internet

- [x] Pairing: the host authenticates its clients. Identity moves out of the
      QUIC backend; its fingerprint already has
      ([ADR 0064](adr/0064-pairing.md))
  - [x] Two machines paired by hand over a network, one of them with Windows,
        in both directions, on 2026-12-29
  - [ ] One of them forgotten by hand while it watches
  - [ ] `spake2` 0.5.0 in the place of the version before it, once it is out
  - [x] A new code without starting the host again: the interface asks for it
        ([ADR 0069](adr/0069-an-interface.md))
  - [ ] Whether a host listens on the network by default, now that it lets in
        nobody it does not know
  - [ ] A client finds a host it knows at another address, by the fingerprint
        it proves there, instead of pairing again. Through a server it does
        ([ADR 0070](adr/0070-found-through-a-server.md))
- [ ] A floor on the pace of a peer. One that takes or acknowledges a little
      now and then is never given up on
      ([ADR 0008](adr/0008-clients-the-host-does-not-trust.md)). A host hangs
      up on one that has to leave, and on its client when it stops
      ([ADR 0064](adr/0064-pairing.md)). What is left: a client that may stay
      keeps the only place while it takes next to nothing, and a client whose
      user closes it waits for a host that does the same
- [x] Signaling service (`cast-signal`): host and client reach it over TLS on
      port 443, and it carries between them what they need to open a direct
      path, which it cannot read. A host tells it nothing of whom it knows, and
      whoever is not paired with a host does not learn that it is there
      ([ADR 0070](adr/0070-found-through-a-server.md)). What is left:
  - [ ] Tried by hand over the internet, with the server on a machine there:
        found from the network that learns, the server started again, the host
        started again, and what the client says where no path opens
  - [x] It runs in a container, with podman or Docker. Tried on 2026-12-29 with
        the server in one at the host: a client at the laptop, on the network
        that learns, found the host by it alone in two tries of two, and had a
        path of 5 to 7 ms three seconds after it began to look
  - [ ] CI builds the container
  - [ ] A stream whose path dies looks for another through the server instead
        of ending: the server in the place of the first connection of
        [ADR 0065](adr/0065-a-direct-path-that-may-fail.md). One whose server
        passes streams on has that since
        [ADR 0072](adr/0072-a-relay-of-the-users-own.md); this is for the others
  - [x] Pairing through the server. A client that has a code does not know whom
        to ask for: a short name for a host while it pairs, which says nothing
        of the code and cannot be guessed in the time there is
        ([ADR 0085](adr/0085-paired-from-another-network.md))
  - [ ] That tried by hand between two networks, in the interface of both
  - [ ] A computer that was let in to this one shown here without a code and without
        an address, where both have the same server: it is known by its fingerprint,
        which is all that the server takes
  - [x] The interface: where to enter the server, the option in the orders of
        `cast-local`, and troubles of their own for a server that is not there,
        a host that is not, and no way between the two
        ([ADR 0073](adr/0073-an-interface-in-use.md))
  - [x] The address of the server handed over with the pairing, so that it is
        entered at the host alone ([ADR 0080](adr/0080-less-to-do-by-hand.md))
  - [ ] The same from a client that has a server to a host that has none, once
        the user of the host has said yes
  - [ ] Two machines behind one router find each other so: their addresses
        inside, taken only from a peer that the same router is in front of
  - [ ] A server behind a web server that has port 443: the PROXY protocol, which
        says where each connection came from, believed from the address of that
        web server alone. Until then all would share the limits of one address
  - [ ] New identities on P-256 in the place of P-384, those that are there staying as
        they are: what a server spends on a handshake would go from 1.05 to
        0.14 ms, where both have one
  - [x] A client that tries the known address, and the server a second later,
        so that nobody has to say which
        ([ADR 0073](adr/0073-an-interface-in-use.md))
- [ ] NAT traversal, as asked for by the user on 2026-12-21 after the way
      Parsec connects: each side learns its public address from a STUN
      server, the signaling service exchanges them, and both send to each
      other at once so that each router takes the other's packets for
      answers. What it gains on a way measured on 2026-12-23:
      7.5 ms there and back instead of 270. A network may send plain QUIC
      a long way round, and a session that begins with the connectivity
      checks of ICE (STUN binding requests, both ways) by the short one,
      with whatever follows them. Through a
      bridge that opens the path so and carries the datagrams of
      NiquinCast, the test pattern at 1080p took 59 ms from capture to
      presentation in the median second instead of 183 to 205, and 53
      with `--no-vsync` instead of 169 to 177, in one run of each, with
      no frame lost
  - [x] The checks go out of the socket QUIC uses, before its handshake, and
        again when nobody answers: on both ports tried, the first session
        that began with them did not arrive, and all those after it did
        ([ADR 0043](adr/0043-a-direct-path.md), #40)
  - [x] Until there is a signaling service, host and client hand each other
        their addresses over a connection they already have, such as the one
        through Tailscale (#40)
  - [x] A stream whose direct path stops working goes back to the first
        connection instead of ending, and takes a direct path again once
        one opens
        ([ADR 0065](adr/0065-a-direct-path-that-may-fail.md))
  - [ ] That tried by hand between two machines, with the port of the path
        blocked in the middle of a stream
  - [x] A path is not given up for a standstill of the whole network, which cost
        two streams two seconds of picture each on 2026-12-31; the first
        connection carries pictures as soon as it is back, and another path
        is looked for at once after one that lasted
        ([ADR 0091](adr/0091-ways-that-come-back.md)). What is left:
    - [ ] Seen between the two machines: a stream over the Wi-Fi of the laptop
          for an hour, and in the log of the host no *the direct path stopped
          working*, or how often. If it is still there, whether the way of the
          address stood still as well, which nothing says now: the round trips
          and losses of the ways that are not in use belong into the log
    - [ ] Measured with all processors busy: how often a path that works is
          given up then, and the tests of ADR 0091 twenty times beside 32 busy
          loops
    - [ ] A stream that finds a new path begins on it with the rate it had come
          down to, and takes 16 seconds to be at 20 Mbit/s again. What the last
          path carried could be where the next begins
    - [ ] A client whose address changes while its radio is gone, between two
          real networks: over the loopback the first connection goes on
    - [ ] Why a search found no path for five seconds in one simulated run of
          six, with pictures too large for the first connection
    - [ ] The path kept and gone back to when it answers again, where it stood
          still alone, in place of a search. It takes a word for *resting* in
          the beat, and with it a new version of the mapping
  - [x] A direct path opens whichever of the two is on a network that takes
        the first session to an address the long way: it did only for the
        client
        ([ADR 0065](adr/0065-a-direct-path-that-may-fail.md))
  - [x] That tried between two machines, with the host on such a network, on
        2026-12-29: the path opened in three runs of three, at the second
        attempt, with 5 to 13 ms there and back in place of 280 to 299, and
        the whole latency went from 160 to 185 ms down to 21 to 36
  - [x] The second attempt sooner, since the first never works towards such a
        network: half a second after the first where it was 1.3
        ([ADR 0091](adr/0091-ways-that-come-back.md)). What is left:
    - [ ] That tried between the two machines: at which attempt the path opens,
          which the log of the client says, and how long after the start. If it
          is the fourth, the network takes longer to learn than was hoped
  - [x] The first connection made again when it is lost while the stream
        goes by the direct path: until then nothing is left to go back to
        ([ADR 0091](adr/0091-ways-that-come-back.md)). What is left:
    - [ ] The same for one that goes through a relay, whose server was away for
          longer than five seconds: the server has to introduce the two anew,
          and the transport to be told how to ask it
    - [ ] That tried between two machines: the VPN of one off for ten seconds
          while the stream goes by the path and on again, and the port of the
          path blocked a while later
  - [x] Without being asked, unless it is turned off at either machine; the
        stream begins at once and goes over when a path is there, and where
        one side has it off the other says so
        ([ADR 0080](adr/0080-less-to-do-by-hand.md))
  - [ ] That tried between the two machines without any option: the first
        picture as soon as without a path, and the title and the interface of
        both saying *by a direct path* some seconds later
- [x] A relay both sides connect out to when traversal fails: symmetric
      NAT, or a carrier's. `cast-signal --relay` passes the stream on, which it
      cannot read, by UDP or by TCP. A connection begins there and goes over to
      a direct path when one opens
      ([ADR 0072](adr/0072-a-relay-of-the-users-own.md)). What is left:
  - [x] Tried between two machines on 2026-12-29, with the server beside the
        host and 280 ms away from the client, twice: the picture began through
        the server three to four seconds after the client started, one of them
        spent on the known address, and went over to a direct path of 5 ms
        within half a second
  - [ ] Tried by hand over the internet: from a mobile network, from one that lets
        out nothing but TCP 443, the server started again in the middle, and
        what the traffic of an hour comes to beside what the provider counts
  - [x] The interface shows how a stream goes at both machines: by the address,
        by a direct path or through the server, and how late it is
        ([ADR 0080](adr/0080-less-to-do-by-hand.md))
  - [ ] By TCP a packet that is lost costs a round trip in which nothing arrives:
        whether BBR on the server makes that better, measured over the internet
  - [ ] A side that began by UDP goes over to TCP when a network stops UDP in the
        middle of a stream

## M6 Product

- [x] Graphical interface, first version: one program, `niquincast`, that
      shows the computers it knows and connects to them, says whether others
      may come in to this one, shows them a code, and has the few settings,
      in Spanish and English. A stream and a host are programs of their own
      ([ADR 0069](adr/0069-an-interface.md)). What is left:
  - [x] The window opened and used on a real desktop, on Linux and on
        Windows, by the user on 2026-12-29: pairing, and a stream each way
        with control. They found nothing wrong. From the Linux host, 58
        frames a second in the median, none lost, with 43 ms from capture to
        presentation while waiting for the display. The other way, half an
        hour the same day with the programs of the command line and without
        that wait: 18 ms in the median, none lost in most seconds
  - [ ] The same with a screen reader
  - [x] What the window of a stream says to its user, in their language, and
        the check of what a computer can do
        ([ADR 0073](adr/0073-an-interface-in-use.md))
  - [x] A computer that proves another identity told apart from one that does
        not answer
  - [x] Settings of a host that runs: a button starts it again to use them
  - [x] Two computers that are paired in one direction need no code for the
        other: each user does one half at their own
        ([ADR 0080](adr/0080-less-to-do-by-hand.md))
  - [ ] That tried between the two machines, with a Linux host that runs and
        whose desktop is asked for control then
  - [ ] The address of a client filled in when it is to be seen from its host,
        where the host can know it
  - [ ] Letters for names in scripts that Noto Sans does not have
  - [x] An icon of its own ([ADR 0071](adr/0071-installers.md))
  - [x] A tray icon that says whether others may come in and who is there, of
        the host itself, and a notification when somebody comes
        ([ADR 0073](adr/0073-an-interface-in-use.md))
  - [ ] That icon seen by hand: on KDE Plasma, also after `plasmashell` was
        started again, on Windows with the keyboard too, and on a desktop
        without a place for icons
  - [ ] A window that is open already comes to the front on Wayland when the
        icon is pressed. It takes the token of the desktop, which the first
        window would have to use, and winit has no call for that
  - [x] A port that the system keeps told from one that a program has, and what
        to do about either ([ADR 0080](adr/0080-less-to-do-by-hand.md))
  - [ ] A host on Windows whose port the system keeps, and one that the firewall
        blocks, seen by hand: whether the page says so, and whether the command
        it offers helps, on a private and on a public network
  - [ ] AccessKit on `zbus` 6, and the three exceptions in `deny.toml` gone
- [x] Installers: an RPM for Fedora, with an entry in the menu, a systemd unit
      that is left off and the rule for gamepads, and an MSI for Windows, for
      one user and without an administrator. `cargo xtask package` makes
      them, and CI tries them
      ([ADR 0071](adr/0071-installers.md)). What is left:
  - [ ] Each installed by hand on a machine somebody uses, by the steps of the
        README: the entry and its icon, a stream each way, an update while a
        host runs, and removing it
  - [ ] The switch for access at login turned on for some days: whether the
        desktop asks for the screen again after a restart
  - [ ] The MSI on a Windows that never had Visual Studio or its runtime, and
        for a user who is no administrator, whom the firewall blocks whatever
        they answer
  - [ ] Signing, once somebody decides which way
  - [ ] A page in the software centres of Linux, which takes a description in
        AppStream's form and pictures of the window
- [x] Updates: a tag that makes a release with both installers, and a window
      that says when there is a newer one
      ([ADR 0074](adr/0074-releases-and-newer-versions.md)). What is left:
  - [ ] The first release, by the first tag: whether the workflow publishes all
        three files, and a window of an earlier version tells of it a day later
        with a link that leads there
  - [ ] A record of how each installer came to be, signed by GitHub, for who
        wants to check one by hand
  - [ ] A repository for `dnf` with signed packages, by which Fedora updates
        NiquinCast with everything else
  - [ ] A program that installs a newer version by itself on Windows. It takes
        a key that is not at GitHub, and a certificate
  - [ ] The proxy that is set in Windows, for the question about versions
- [x] Unattended access, as far as it goes without more rights: a host that
      starts when its user logs in, and a machine that does not go to sleep
      while it is streamed, or while others may come in
      ([ADR 0075](adr/0075-access-when-nobody-is-there.md)). What is left:
  - [ ] On KDE Plasma by hand: the switch, a restart, and whether the desktop
        goes on without asking; the machine that would suspend and does not
        while somebody is connected, and what the battery icon says of it
  - [ ] On Windows by hand: the switch and the Task Manager, each seen in the
        other; a restart, without a console; `powercfg /requests` while somebody
        is connected
  - [ ] Whether a locked desktop of KDE is seen and typed into, and one whose
        display has turned off
  - [ ] A host that starts again when it crashed on Windows
  - [ ] Waking a machine by the network: a client that sends the packet, and a
        host at home that passes one on. It takes a version of the protocol and
        no more rights. Recommended first
  - [ ] The lock screen of Windows and its questions for an administrator, by a
        service, once the programs are signed. The user decides whether
  - [ ] The screen to log in on Linux: not recommended

## Housekeeping

Small things found along the way that no milestone needs yet. Take one when
it is in the way, or between steps.

- [x] The desktop of KDE at the laptop over the direct path, looked at by the
      user on 2026-12-29 in full screen with `--no-vsync`: like sitting in
      front of it, and no fault seen in the picture. From capture to the
      screen 11.3 ms in the median second of ten minutes, 32.7 in the worst
      one of twenty, nothing lost. Nearly all of it took less than 1 Mbit/s,
      so it says little of a picture that moves all over
- [ ] A picture in heavy motion for minutes, looked at and measured: a film or
      a game that fills the bitrate. From the Windows host the seconds with
      most motion had 21 to 43 frames of the 60 asked for: whether its
      screen gave no more, or the capture falls short, is not known. The line
      `host stream` answers it now, by the procedure of
      [ADR 0078](adr/0078-a-picture-in-heavy-motion.md)
  - [x] What NVENC makes of it, measured with a film, a game and a document
        made up for it, from 5 to 40 Mbit/s: a lower floor on quality gives a
        game 2 dB more at 40 Mbit/s for no time, and a second pass gives text
        in H.264 up to 2 dB more for half a millisecond
        ([ADR 0078](adr/0078-a-picture-in-heavy-motion.md))
  - [x] Capture on Windows goes on while a frame is encoded: a second thread
        takes the pictures that come meanwhile and keeps the newest. Done
        before the trial, which can now tell what the encoder alone loses
        ([ADR 0084](adr/0084-a-picture-taken-while-one-is-encoded.md))
    - [ ] What it gains on a real host, by the procedure of that record
  - [ ] The most a stream takes by default follows the size of the screen:
        1440p needs one and a half times what 1080p does for the same picture,
        and 40 Mbit/s gives a game at 1080p 2 dB more than the 20 of now. How
        much of a connection a stream takes unasked is the user's to decide
  - [ ] Colours at full size (4:4:4), for coloured letters: a format of its
        own in frames, decoders and windows, and a word between client and host
  - [ ] The floor of Media Foundation, still 22, measured as NVENC's was
- [x] A host on Windows may not get its port: the laptop refuses those around
      47800, though `netstat` shows nobody on them; perhaps the mirrored
      network of WSL keeps them. The error says so and how to see which ones are
      kept, and the interface offers a port that is free
      ([ADR 0080](adr/0080-less-to-do-by-hand.md))
- [x] A stream of odd width or height on the client: SDL's Rust wrapper
      refuses planes of odd size
      ([audit 0002](audits/0002-after-the-first-stream.md),
      [ADR 0076](adr/0076-streams-that-go-on.md))
- [x] The client on Windows ended in an access violation whenever its
      window closed, since video is decoded on the graphics card: SDL
      unloads the library of Direct3D 11 with its window, and the client
      let go of the device after that. The renderer now keeps the library
      loaded once it hands the device out. Seen on the laptop on
      2026-12-23, in every run with a window; nothing of the stream was
      lost to it (#37)
- [x] The renderer after a reset of the graphics device on Windows: its
      textures were gone and the next frame ended the session
      ([ADR 0076](adr/0076-streams-that-go-on.md))
  - [ ] A reset on a real card of Windows: `dxcap -forcetdr`, or the driver
        turned off and on in the Device Manager, while a stream is shown
  - [ ] What SDL does not make anew after one: the letters of the report and of
        the notices. The window would need another renderer of SDL's
  - [ ] A keyframe asked for after one, so that the window does not stay black
        over a screen that stands still
  - [ ] The decoder back on the card after one: the processor decodes from then
        on until the client is started again
- [x] A host that goes on after an `encode` that failed
      ([ADR 0076](adr/0076-streams-that-go-on.md))
- [x] A host on Windows that streams again after its graphics card was lost, as
      when the driver starts anew: the client connects again, and the capture
      and the encoders are opened on a new device
      ([ADR 0076](adr/0076-streams-that-go-on.md))
  - [ ] Seen on a real card: `dxcap -forcetdr` on the host, or its driver turned
        off and on in the Device Manager, while it streams
  - [ ] The same on Linux: a context of CUDA that is lost, which NVENC and the
        capture share, and which nothing tells from another failure yet
  - [ ] The encoder alone lost, on another card than the screen: the stream ends
        after five seconds
  - [ ] Both opened anew within the connection, for the second that a new one
        takes
- [x] A limit on the size of a picture a decoder accepts, and a capture
      that survives one buffer that does not add up
      ([ADR 0076](adr/0076-streams-that-go-on.md))
- [x] What a hostile host can have its client hold: 864 MiB of messages at the
      most, and 384 now
      ([ADR 0076](adr/0076-streams-that-go-on.md))
  - [ ] The 192 MiB that a second way adds, and the 128 of the messages being
        put together, out of one budget for all the ways
- [ ] A picture decoded on the processor handed to the renderer in
      FFmpeg's memory, as one on the card is, instead of copied out of it:
      0.06 ms at 1080p ([ADR 0017](adr/0017-decoding-on-the-graphics-card.md))
- [ ] `cargo xtask arch`: a `backend/` folder shelters platform code only
      in a layer crate; no dependency for one platform outside a layer;
      `std::env::consts::OS`, `std::os::fd` and the like count as naming a
      platform; `unsafe` outside `backend/` is reported
- [x] A rate of `cast-impair` that changes while the relay runs. The tests
      of rate control narrowed a link by dropping what goes beyond a rate,
      where a real link would queue it, and parity took the drops for
      losses of the path
      ([ADR 0027](adr/0027-rate-control.md),
      [ADR 0030](adr/0030-video-on-datagrams.md)) (#32)
- [x] A gate that builds each layer without its features
      ([ADR 0067](adr/0067-gates-that-hold.md))
- [x] `cargo xtask hardware`, for the tests that need the card or a node of
      PipeWire: over fifty are ignored and no gate runs them
      ([ADR 0067](adr/0067-gates-that-hold.md))
  - [ ] Its groups `direct3d`, `screen` and `sound-idle` run on Windows, and
        `node`, `node-on-card`, `sound-playing`, `desktop` and `gamepad` on
        Linux: only `nvidia` and `pipewire` have been
- [x] vcpkg pinned to a commit in the action that builds FFmpeg for
      Windows, and both caches keyed by it
- [x] A run started by hand that only packages, and does not cancel the run
      of the last push
- [ ] A send window of a few frames, or a `send` documented as it is: it
      buffers 10 MB before it blocks
- [x] A deadline for a handshake, which holds a place to wait meanwhile
      ([ADR 0064](adr/0064-pairing.md))
- [ ] What FFmpeg has to say, in the log. It is silenced, and a failure
      keeps only the reason for its code
      ([ADR 0013](adr/0013-hardware-encoding.md))
- [ ] Hardware encoders of cards that are not NVIDIA's. On Linux they
      take a DMA-BUF as it is, which a frame would then carry instead of
      memory of CUDA, without keeping the desktop's few buffers while a
      still picture is kept
      ([ADR 0031](adr/0031-a-screen-that-stays-on-the-card.md))
- [ ] Explicit synchronization of a picture on the card, when the desktop
      offers it: KWin 6.8 offers none, and a consumer that asks gets
      empty buffers ([ADR 0031](adr/0031-a-screen-that-stays-on-the-card.md))
- [ ] The floor on quality looked at on a real desktop, in colour: it was
      set by the brightness of one made for the purpose
      ([ADR 0021](adr/0021-a-still-picture-and-the-floor-on-quality.md))
- [ ] A client on Linux without an NVIDIA card that decodes HEVC, and H.264
      without being a frame late: Fedora's FFmpeg does neither
- [x] A client that decodes with OpenH264 ended at the first keyframe of what
      NVENC makes in H.264 of a 1440p picture, for its level, 6.0. NVENC keeps
      as many pictures as level 5.2 has room for now
      ([ADR 0066](adr/0066-what-a-machine-can-do.md))
- [x] A picture smaller than an NVIDIA card decodes (HEVC from 144x144 on, and
      H.264 from 48x16 on, on an RTX 3060 Ti) is refused with those sizes, and
      the processor decodes it where it has the codec. Where it does not, as with
      Fedora's FFmpeg, the client connects again without HEVC
      ([ADR 0076](adr/0076-streams-that-go-on.md))
- [ ] The CUDA driver is loaded and bound by hand in three crates, each with
      the functions it calls: `cast-capture`, `cast-codec` and `cast-render`.
      One home for it would be a foundation crate
- [ ] One suite of contract tests shared by every transport backend; today
      loopback and QUIC are tested separately and differ in small ways
- [ ] Test files split by what they cover, with one home for the helpers
      they repeat (`eventually`, `PATIENCE`): `cast-session/tests/loopback.rs`
      and `quic/tests.rs` are a thousand lines each
- [ ] One newest-only slot instead of two: `cast-session` and the PipeWire
      backend each have their own
- [ ] The second interrupt ends the process without flushing the log file
- [x] Tests for the pipeline of gates in `xtask`
- [x] A time limit per gate in `xtask`, so a hung test is reported on
      Windows too
      ([ADR 0067](adr/0067-gates-that-hold.md))
- [x] A memory limit for the test gate on Linux. A test that allocated
      without end took the whole machine down
      ([ADR 0067](adr/0067-gates-that-hold.md))
  - [ ] The same on Windows, where the job object of a gate could keep it
- [ ] A way to shorten the idle timeout in tests; one test waits the full
      five seconds
- [ ] A congestion controller that tells a machine that pauses from a
      queue: one that pauses for more than 30 ms, often, slows its stream
      down while the stream uses half of its rate or more. One that uses
      less is left alone
      ([ADR 0086](adr/0086-a-rate-that-holds.md)). The shortest round trip of a round, instead of the smoothed
      one, kept the rate of a distant link but lost the queue of a narrow
      one ([ADR 0024](adr/0024-a-link-on-time-and-a-machine-that-pauses.md))
- [ ] The relay on Windows with a delay that varies: it waits on a channel
      with a timeout, and such a wait lasts at least 15.6 ms there, so a
      datagram may leave that much after it is due
      ([ADR 0024](adr/0024-a-link-on-time-and-a-machine-that-pauses.md))
- [ ] A client that tries several addresses waits five seconds on each one
      that does not answer
- [ ] A test that runs the two programs and interrupts them. The path from
      an interrupt to an orderly close is checked by hand, and on Linux only
- [ ] `--print-fingerprint` on the host, so the value does not depend on the
      log level
- [ ] What a client's socket drops, in its report of every second: the
      transport would hand the count up through the receiving contract. On
      Windows only the machine's count exists
      ([ADR 0028](adr/0028-socket-buffers-for-a-keyframe.md))
- [ ] `connect` binds to the loopback address when the host is on it, to
      avoid firewall prompts on Windows
- [ ] Stop the share from the desktop's own controls and see the stream
      end in order: the code is there, nobody has tried it
      ([ADR 0011](adr/0011-screen-capture-on-linux.md))
- [x] Opening the screen waits for the user's answer without looking at the
      stop signal
      ([ADR 0051](adr/0051-a-host-that-says-why-not.md)) (#50)
- [x] A test of `cast-session` failed now and then with every processor taken
      twice over, 7 times in 120 runs:
      `a_frame_reaches_the_decoder_with_the_room_a_decoder_reads_past_its_end`
      in `tests/quic.rs`. It was the client that ended with "closed", and not
      its host: its first ping came when the host had closed already, and a
      ping that failed ended the stream. That was put right on 2026-12-28,
      after this was written down. The test passed 250 runs of 250 beside 32
      busy loops, and with that change taken back it failed again
- [x] An unused-dependency gate, and `tracing-subscriber` without the
      default features it does not use
      ([ADR 0067](adr/0067-gates-that-hold.md))
  - [ ] The same for what only tests depend on, which Cargo does not tell
- [x] CI actions pinned by commit instead of by tag
  - [ ] Something that says when a pinned action, or vcpkg, has fallen
        behind
- [x] `CLAUDE.md` said no `println!` outside `xtask`; `cast-core` has one,
      justified, for errors before logging starts
- [x] A client that was seconds behind when its host closed ended with an
      error: a ping failed on the closed connection, and the second it then
      waited to hear how the connection had ended went by while it decoded.
      It counts now only while it has nothing left to do
- [ ] What a client says of its decoder, on a decoder that works on the
      card while `decode` returns, as one on Windows may: the time a call
      takes would not be the time a frame takes
      ([ADR 0035](adr/0035-a-client-says-what-it-decodes.md))
