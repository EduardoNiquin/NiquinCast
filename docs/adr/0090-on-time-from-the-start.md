# 0090. On time from the start

- Status: accepted
- Date: 2026-12-31
- Refines: 0083 (when a title changes)

## Context

[ADR 0083](0083-nothing-just-before-a-frame.md) has a title that changes go with
a frame. With a trace of every frame, a test pattern of 1080p at 60 frames a
second in KWin without a display, 21 seconds a run, showed that this still makes
frames late: in most seconds the frame of the title was shown a refresh late,
with one or two behind it. In the second ten seconds a stream without other
trouble lost 6 or 7 refreshes of 600.

SDL sends the title and the picture together, by its source. The compositor
seems to have the title at once, and the picture only when the graphics card is
done with it: that would explain it, and was not looked at further.

## Decision

**A title has a refresh to itself**

- It changes when no frame came for a refresh, as the window is painted again
  then (ADR 0083), and without waiting 100 ms first.
- A stream as fast as its display may leave no such refresh. After ten seconds
  the title takes one from the frames: it changes, and the next frame is handed
  over for the refresh after.
- Where nobody knows when the display refreshes it goes with a frame, or alone
  after 100 ms, as before.

Not chosen:

- **To send the title just after the frame.** The desktop would begin the picture
  for the next refresh with it, before the next frame is there.

## Consequences

- The title bar may be up to ten seconds behind. The report over the picture is
  not: it is drawn with every frame.
- A title should now cost a stream one refresh in ten seconds at the most. That
  is by design and by tests of the window in memory: **no compositor has run it
  yet**, and what it wins is not measured.

### A real stream of 60 on 60

A client on Windows with a display of 60 Hz, from before this record, showed 58.2
frames a second on average of the 60 that came, over 85 seconds of a video of 60
frames a second at 1440p. None was lost on the way, and 154 were left out. Its
log has one line a second. By that:

- **The two clocks drifting apart is at most one of the 154.** The time from
  capture to the screen, which goes in steps of a refresh, moved by about 28
  microseconds a second against them: a seventh of a refresh over the whole time.
  A drift costs one frame for a whole refresh.
- **The rest is the lead or frames that come unevenly**, and lines of a second
  do not tell the two apart. The averages of a second for the way beyond its
  fastest, `queue_ms`, went from 2 to 25 ms, half of them between 5.8 and 9.7. A
  frame that comes after its moment and one that comes before the next are then
  two for one refresh.
- **The learning alone costs about 20**, by a simulated desktop with the same
  drift and frames that come evenly, on average over ten places within a refresh.
  With frames that a host of 165 Hz takes at its own refreshes it was about 360,
  and with a way that adds 2 ms on average, by chance, 325: more than were left
  out in truth, so that frames came less unevenly than that. There a lead that is
  fixed is hardly better, with 350 and 305.
- **The simulation is not that machine.** There `screen_ms` was 12 to 16 for half
  of the time, where it is 3 in the simulation: that desktop was given frames far
  earlier, and why is not known. The learning may cost more there than 20.

So most of them are likely to come unevenly, which no lead wins back. To hold one
frame back would, at the price of a refresh more of latency. It is in the roadmap.

### To measure

None of this may run while somebody streams from the machine: it encodes on the
graphics card. It opens no window on the desktop. Build the client of each commit
to compare, `503366c` (before ADR 0083), `949e091` (with it) and those after, and
keep the host the same:

```sh
git switch --detach COMMIT
cargo build --release --locked -p cast-client -p cast-host
mkdir -p target/measure/NAME
cp target/release/cast-client target/release/cast-host target/measure/NAME/
```

Then, in one shell, out of reach of the desktop:

```sh
D=$(mktemp -d); mkdir -m 700 "$D/run" "$D/host" "$D/client"
apart() {
    env -i PATH="$PATH" LANG=C.UTF-8 XDG_RUNTIME_DIR="$D/run" NO_COLOR=1 \
        DBUS_SESSION_BUS_ADDRESS= CAST_LOG=info CAST_LOG_FILE=off "$@"
}
apart HOME="$D" kwin_wayland --virtual --no-lockscreen --no-global-shortcuts \
    --socket cast-m --width 1920 --height 1080 > "$D/kwin.log" 2>&1 &
apart HOME="$D/host" target/measure/after/cast-host --test-pattern \
    --width 1920 --height 1080 --fps 60 --no-sound --no-direct \
    --listen 127.0.0.1:47911 --pair watch > "$D/host.log" 2>&1 &
sleep 3
client() {  # NAME SECONDS [OPTIONS]
    name=$1; seconds=$2; shift 2
    apart HOME="$D/client" WAYLAND_DISPLAY=cast-m SDL_VIDEO_DRIVER=wayland \
        SDL_AUDIO_DRIVER=dummy timeout -s INT "$seconds" \
        "target/measure/$name/cast-client" 127.0.0.1:47911 \
        --no-direct --no-sound --no-explaining "$@"
}
client after 5 --pair "$(grep -oE '[0-9]{4}-[0-9]{4}' "$D/host.log" | head -1)"
for run in $(seq 10); do
    for name in before after; do
        client "$name" 23 > "$D/$name-$run.log" 2>&1
    done
done
kill %1 %2
for log in "$D"/before-*.log "$D"/after-*.log; do
    echo "$log"
    grep 'client stream ' "$log" | grep -v finished | sed -n '2,21p' |
        grep -oE '(fps|skipped|latency_ms|host_ms)=[0-9.]+' | paste - - - -
done
```

- The first ten lines of a run are its first ten seconds, the others what comes
  after. Compare the sum of `fps` and the median of `latency_ms` in each.
- Leave out a run whose `host_ms` is above 6 where 4 is usual: the machine was
  busy.
- Where in a refresh a stream falls is by chance in each run, and moves
  `latency_ms` by up to a refresh. It takes about ten runs of each to tell two
  clients apart.
- These lines were put together from a script that ran, and were not run as they
  stand here.

The tests of the window and of the pacing beside a machine that is busy:

```sh
cargo test --locked -p cast-render --all-features --lib --no-run
for i in $(seq 32); do (while :; do :; done) & done
for i in $(seq 20); do
    cargo test --locked -p cast-render --all-features --lib sdl3:: || break
done
kill $(jobs -p)
```
