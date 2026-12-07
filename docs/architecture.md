# SportsTube: architecture

Status: milestone 1.1 (formats and frame engine). Last updated 2026-12-07.
The design and decisions are in [`BRIEF.md`](BRIEF.md); this document
describes how the code works.

## Crates

| Crate | Role |
|---|---|
| `stv-engine` | Video formats, timecode, timelines and markers, players, the per-frame tick, the frame pool. No I/O, no platform code. |
| `stv-backend` | Video outputs (milestone 1.3): DeckLink, window, offline. |
| `stv-media` | Probing and decoding (milestone 1.2). |
| `stv-session` | The app model: show, pads, rundown, logs (milestone 1.4). |
| `stv-control` | MIDI, OSC, phone remote (milestone 1.5). |
| `stv-ffi` | C ABI for the Swift app (`include/sportstube.h`). |

## Formats (`stv-engine/src/format.rs`)

- `VideoFormat`: the 22 formats in the brief (720p, 1080i, 1080p,
  2160p). Names are the usual ones (`1080i59.94` uses the field rate).
- `FrameRate` is an exact fraction. Time conversions use 128-bit integer
  arithmetic, so there is no drift: frame N always starts at exactly
  N × den / num seconds (`frame_to_nanos` rounds up to the next whole
  nanosecond, so the round trip is exact).
- **Interlaced formats run in frames.** 1080i59.94 is 29.97 frames per
  second, each frame two fields. Clips cut and loop on frame boundaries.
- **Embedded audio cadence:** `audio_samples_in(frame)` is how many
  48 kHz samples go with a frame: constant at whole rates (800 at 60),
  a repeating pattern at 1000/1001 rates (800, 801, 801, 801, 801 at
  59.94; 8008 every 5 frames at 29.97). Every tick reports it.
- `PixelFormat`: `Bgra8` (keyed outputs) and `V210` (10-bit 4:2:2
  fill-only outputs, 48 pixels per 128 bytes). `video_bits_per_second`
  gives the PCIe load used for the Thunderbolt check.
- `Timecode` / `TimecodeBase`: SMPTE labels, drop-frame at 29.97 and
  59.94 (2 or 4 labels skipped each minute except every tenth), wrapping
  at 24 hours.

## The engine

One engine per output. Each has a fixed number of **players** (32 by
default); a player holds one timeline with its own transport and fade.
Players are layered by id: a higher id is on top.

```
Controller (control thread)  ── commands ──▶  Renderer (output thread)
                             ◀── events ────  tick(frame) → Composition
                             ◀── garbage ───
```

- **Controller** builds and validates timelines and sends commands:
  `load`, `unload`, `start` (resume or from the top, now or on a given
  output frame, with an optional fade-in), `hold`, `stop`, `seek`,
  `release`, `fade_out`, `stop_all`. It reads events and the published
  state (`state`, `position`, `is_vamping`, `frame`).
- **Renderer** runs on the output thread. The output calls
  `tick(frame, &mut composition)` once per frame it schedules. The
  `Composition` lists the layers bottom to top: player, source, source
  frame and opacity. An empty list means the output's idle state.
- **Events** carry the output frame they happened on, so logs are
  frame-accurate.

### Real-time rules

Nothing reachable from `Renderer::tick` allocates, frees, locks, blocks,
does I/O or logs:

| Banned on the output thread | Instead |
|---|---|
| Allocating or freeing | Timelines are built on the control side and sent in boxed; replaced ones go back through the garbage queue. The `Composition` and the cross-player action list are allocated once. |
| Locks | Lock-free SPSC queues (`rtrb`) and atomics. |
| I/O, logging | Events go out through a queue; a full queue drops and counts them. |

`tests/realtime_safety.rs` installs an allocator that counts heap
activity inside `tick` (and the frame pool's reading end) and fails on
any.

### Player states

| State | On screen | Playhead |
|---|---|---|
| Stopped | no | rewound to 0 (or where `seek` put it) |
| Playing | yes | moves one frame per tick |
| Held | yes, frozen | stays on the frame shown |

`hold` freezes on the frame last shown. Starting a held player (resume)
continues with the next frame.

### One tick

For output frame `F`:

1. Apply the commands that have arrived.
2. Start players whose timed start is due (`at <= F`). A start whose
   frame has already passed starts now and is reported as `LateStart`.
3. **Prepare** every player: settle a finished fade (a fade-out then
   stops the player), fire the markers at the playhead, handle the end
   of the timeline. Markers that act on other players only collect their
   actions here.
4. Apply the collected cross-player actions, in firing order.
5. **Show** every player on screen: add its layer, then move on a frame.

Because every player is prepared before any is shown, a marker on any
player starts or stops any other player on exactly the same frame,
whatever their order, and chains (A starts B, B's marker starts C) stay
exact.

### Timelines (`timeline.rs`)

- A timeline is a list of non-overlapping **clips** (source, start,
  source in point, length) and **markers**, with a length and an
  **end action**: stop (leave the screen), hold the last frame, or loop.
  Gaps between clips show nothing.
- Source frames map 1:1 to output frames; preflight makes sure a clip's
  rate matches the output (milestone 1.4).
- Timelines are validated and immutable. Editing means building a new one
  and loading it.

### Markers

| Action | Behaviour |
|---|---|
| `Jump { to }` | Move the playhead to `to` and keep playing. |
| `Loop { to, count }` | Jump back to `to`. `Times(n)` plays the section n+1 times, then continues, re-arming when passed. `Infinite` loops until stopped. `UntilReleased` is a vamp: it loops until the operator releases it, then exits the next time it reaches the marker. |
| `Hold` | Freeze on the marker's frame (it stays on screen). Starting again continues after it. |
| `Stop` | Leave the screen on the marker's frame and rewind. |
| `FadeOut { frames }` | Fade out, then stop. |
| `Start { player, fade_in }` | Start another player from the top on this frame. If it is vamping, release it instead. |
| `StopPlayer { player, fade }` | Stop another player on this frame (with a fade, or a cut). |
| `Notify` | Nothing in the engine; the session acts on the `MarkerReached` event. |

Marker rules (as in Sportsball Jukebox):

1. A marker fires when the playhead reaches it during playback, before
   that frame is shown. So a jump at frame 3 means frame 3 is never shown.
2. Several markers on one frame fire in the order they were added, until
   one moves the playhead or halts playback.
3. Markers where the playhead **lands** (after a jump, seek or start) do
   not fire. That makes every tick finish, even with a jump to itself.

### Fades

A fade over `n` frames shows `n` in-between levels and never repeats the
start or end level: frame k shows `from + (to − from) × (k + 1) / (n + 1)`.
A 3-frame fade-in shows 0.25, 0.5, 0.75, then 1.0. A fade-out started
mid-fade-in starts from the current level. The player leaves the screen
on the first frame after a fade-out ends.

### Timed starts

`Start::RESTART.at(F)` starts a player on output frame `F` exactly. This
is how a GO becomes a frame-locked start across outputs and, in phase 2,
across machines: the controller picks a frame a few frames ahead, every
output pre-rolls, and all of them start on that frame.

## Frame pool (`pool.rs`)

Frames are allocated once, then only moved, as `Box<Frame>` through two
lock-free queues: filled frames to the reader (output), used frames back
to the filler (decoder). Each frame records which source frame it holds.
The reading end never allocates or frees.

## C ABI (`stv-ffi`)

Same rules as Sportsball Jukebox: every function is panic-safe and
null-tolerant, reports failures through `StvStatus` and
`stv_last_error_message`, and `stv_abi_check` compares struct sizes at
launch. `include/sportstube.h` is hand-written and checked by
`tests/smoke.c` in CI.
