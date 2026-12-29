# 0068. An encoder served on time on Windows

- Status: accepted
- Date: 2026-12-29
- Refines: 0058 (what the program around that encoder asks of Windows, and
  how a picture in memory is turned into NV12)

## Context

The encoder of [ADR 0058](0058-an-encoder-for-any-card-on-windows.md) was
slow on the first laptop it ran on, one with Intel's Iris Xe whose
processors were 60 to 90 % busy with other programs. A host there reported
35 to 46 ms for a frame of a 1080p test pattern in memory, and 20 to 24 ms
for its own screen of 2560×1600 on the card. The aim was less than 10 ms at
1080p on that machine while it is busy.

Each measure was taken in one stream, another one every second, so that all
of them met the same load. Milliseconds from a picture to its frame, the
median and what 95 of 100 stay under, for a 1080p picture in memory every
sixtieth of a second, with the processors 16 to 43 % busy:

| | Whole frame |
|---|---|
| As it was | 45.5 / 59.9 |
| The timer of Windows at 1 ms | 21.6 / 29.1 |
| Not slowed down to save power | 30.6 / 32.2 |
| Priority class "high" | 30.5 / 31.9 |
| MMCSS for the thread that encodes | 30.6 / 45.2 |
| Priority of the device on the card | 45.7 / 60.4 |
| Timer, not slowed down, and "high" | 11.9 / 14.3 |

The time went three ways:

- **Waiting for a tick.** Intel's driver waits by sleeping. Windows ends a
  sleep at a tick of its timer, every 15.6 ms unless a program asks for
  more. A frame that takes 6 ms took one or two ticks, and so did the wait
  until the encoder wants the next picture.
- **A program run slowly.** Windows ran the console program at a low speed
  to save power. Handing a picture over took 14 ms and takes 5 without that.
- **The conversion to NV12**, about 5 of those.

## Decision

**The timer ticks every millisecond while a stream runs** (`timeBeginPeriod`).
It costs power, so it is given back when the encoder closes its stream.

**The program is never slowed down to save power**
(`SetProcessInformation`, `ProcessPowerThrottling`), from when an encoder of
Media Foundation is found until it ends. The same call has Windows heed the
timer of a program that it takes to be in the background. That part made no
difference where it was measured.

**No priority is raised.** Once those two are asked for, a higher class,
MMCSS and the priority on the card gained nothing. With the processors at
least 60 % busy, and pictures at 1080p on the card, the medians of three runs
were:

| | Median | 95 of 100 |
|---|---|---|
| Normal | 8.0, 9.1, 9.9 | 12.6, 32.5, 26.2 |
| Above normal | 8.2, 8.6, 9.3 | 12.6, 25.0, 24.9 |
| High | 8.4, 8.8, 9.6 | 11.6, 20.5, 29.5 |
| MMCSS | 8.3, 8.8, 9.0 | 12.2, 25.7, 21.6 |

The runs differ more from each other than the rows do. A priority takes time
from the programs that the user streams, so it would have to be worth it.

**The conversion is compiled a second time for AVX2**, and chosen where the
processor has it. The colour of a square is computed from pixels taken as
whole numbers, which the compiler turns into wide instructions. On the laptop
it takes 2.1 ms instead of 4.9 at 1080p.

**The test pattern leaves out frames that are late**, as a screen does.
It delivered every one, so a host that could not keep up sent older and older
pictures: 37 s old after a minute. The capturer still delivers every frame
unless it is told to leave them out, because tests count on it.

## Consequences

- Milliseconds from a picture to its frame on that laptop:

  | | Before | After | After, at least 60 % busy |
  |---|---|---|---|
  | 1080p on the card | 30.6 / 31.8 | 5.4 / 7.1 | 8.0 to 9.9 / 13 to 33 |
  | 1080p from memory | 45.5 / 59.9 | 10.5 / 15.5 | 16.9 / 30.4 |
  | 2560×1600 on the card | 20.4 / 30.9 | 10.8 / 14.9 | not measured apart |

- **The aim is met by half**: on the card the median stays under 10 ms on a
  busy machine, and the slowest frames do not. A picture from memory does
  not reach it there. A host that streams its screen has it on the card.
- What a finer timer costs a battery was not measured.
- The timer and the speed are asked for by the backend of Media Foundation
  alone. NVENC on Windows would have to be measured first.
- A test on the card fails when a frame takes longer than the time between
  two frames at 60 a second, as it does without the finer timer.
