# SportsTube: architecture

Status: milestone 1.3 window output done; DeckLink deferred until there is a card. Last updated 2026-12-07.
The design and decisions are in [`BRIEF.md`](BRIEF.md); this document
describes how the code works.

## Crates

| Crate | Role |
|---|---|
| `stv-engine` | Video formats, timecode, timelines and markers, players, the per-frame tick, the frame pool. No I/O, no platform code. |
| `stv-backend` | Outputs: the program each output renders (engine + pre-rolls + picture + audio), the window output, DeckLink (next). |
| `stv-media` | Probing, decoding (AVFoundation on macOS, a test pattern everywhere), pre-roll, clip audio, decode benchmark. |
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

### Timed stops

`stop_at(player, F, fade)` stops a player on output frame `F` (cut, or a
fade-out that starts there). Timed stops are applied before timed starts
in a tick, so stopping one player and starting another at the same frame
swaps them with no gap: that's how a pad replaces what's playing on its
layer. A new start or an immediate stop of the player cancels a pending
timed stop.

### Path prediction (`path.rs`)

`timeline.path(start)` lists the frames a player left alone will show,
following the same rules as the engine: jumps, loops (counting), vamps
(they keep looping until released), holds and stops (the path ends),
fade-outs (it ends when the fade does) and the end action. A
`PathStart` says where playback starts and whether markers there fire.
`tests/path.rs` runs 2000 random timelines through both the engine and
the prediction and requires them to match exactly.

## Frame pool (`pool.rs`)

Frames are allocated once, then only moved, as `Box<Frame>` through two
lock-free queues: filled frames to the reader (output), used frames back
to the filler (decoder). Each frame records which source frame it holds.
The reading end never allocates or frees.

## Media (`stv-media`)

- `probe(path)` reads a clip's codec, size, exact frame rate, frame
  count, scan, alpha and audio. `MediaInfo::problems_for(format)` says
  why a clip can't play on an output as it is (size, rate or scan
  differ; there is no scaling or rate conversion yet).
- `Decoder` decodes frames into pool frames, in the output's pixel
  format, and reads all of a clip's audio at 48 kHz.
  - **macOS:** `AvDecoder` uses `AVAssetReader` (VideoToolbox does the
    ProRes decoding, on the media engine where the chip has one). It
    asks for BGRA (keeps ProRes 4444 alpha) or v210 directly, so there is
    no colour conversion of our own. Seeking starts a new reader at the
    frame. Audio tracks are read as 48 kHz float and placed side by side
    (two stereo tracks become four channels).
  - **Everywhere:** `TestPattern` writes the frame number into each
    frame and makes a tone, so tests check that the right picture arrives.
- `ClipAudio::for_frame(frame, rate)` gives the samples that go with a
  frame, using the same cadence as the output.

### Pre-roll (`preroll.rs`)

One pre-roll thread per player decodes along the predicted path into a
frame pool. On the output thread, `PrerollReader::frame(source, frame)`
finds the frame the engine asked for among the queued ones (frames
before it are recycled) and keeps it as the current frame, so a held
frame is shown again without decoding. If the frame isn't there it
repeats the current one and counts a **miss**; it never waits.

When a player's path changes (fire, seek, release), the session cues the
pre-roll with the player's new `PathStart`. There are three kinds of cue:

- `cue_fresh`: the player isn't on screen (after a stop, or on load).
  Everything decoded before is dropped (frames carry the cue's tag), so
  the next start finds its frames at once.
- `cue_switch(…, n)`: a timed start `n` frames ahead while the player is
  on screen (a restart). The worker decodes the old path until the start
  frame, then the new one, so the old clip plays on and the output
  switches on the start frame without a miss.
- `cue`: switch now, keeping what is queued.

A hold needs no cue: the path just pauses, and the frames decoded ahead
are the ones a resume needs. If the queue fills with frames nobody wants (a path that
was left without a new cue), the reader frees one per frame so decoding
can't stall.

Memory: each pre-roll holds `depth + 1` frames. At 2160p BGRA that is
33 MB a frame, so the session (milestone 1.4) gives pre-rolls only to
players that are loaded and likely to play.

### Decode benchmark (`bench.rs`)

Decodes a clip on N threads at full speed and reports total and
per-stream frame rates, whether every stream kept up, and an estimate of
how many streams would. It's in the app (Media check) and in CI (on
GitHub's Mac, for reference only).

## Outputs (`stv-backend`)

```
Output (control side)                         output thread
  load: prepare (probe, read audio,   ──▶  Program::render(frame, picture, audio)
        allocate pre-roll) then install      1. take new player media
  play / hold / resume / fade / stop          2. engine tick
  status, preview                ◀── frames  3. each layer: frame from its pre-roll
                                             4. draw the top layer at its opacity
                                             5. mix every layer's audio
```

- **`Program::render`** is what an output thread does each frame. New
  media for a player (its pre-roll reader and clip audio) arrives through
  a queue; replaced media goes back to be freed. Covered by the
  allocation-counting test (`stv-backend/tests/realtime_safety.rs`).
- **Picture:** for now only the top layer is drawn (layers are composited
  on the GPU in phase 3), at its opacity: a fill + key frame's key is
  scaled; a fill frame (v210) fades to black. Lower layers still take
  their frames so they stay in step. Nothing on screen gives the idle
  picture: black, and a clear key.
- **Audio:** each layer's clip audio is mixed at its opacity (so audio
  fades with the picture) into the output's 2 to 16 channels, as 32-bit
  integers. Each player keeps its place in the audio, so consecutive
  frames join without a gap even though clip and output cadences differ.
  A held frame is silent.
- **Starts** are timed `LEAD_FRAMES` (3) ahead, giving the pre-roll time
  to have the first frame ready; a restart while playing takes 6.
- **Window output:** a thread renders on a software clock (it skips
  frames if it falls behind, as a card would drop them) into BGRA frames.
  The app shows the newest one, scaled and keyed over black. It's the
  output when there's no card, and later a preview.

## Render nodes (`stv-cluster`)

See [`nodes.md`](nodes.md) for setting them up.

```
operator app                                   node (stv-node, or "This Mac")
  Session ── NodeLink ──── JSON lines / TCP ──▶ Server ─▶ Node
    │         RemoteLink: commands, status,            │   channels: Output each
    │         previews (3 connections), clock pings    │   media cache, event logs
    │         LocalLink: same calls, in process        └── housekeeping thread
```

- **Protocol** (`protocol.rs`): one JSON request per line, one answer per
  line (`{"ok": …}` / `{"error": …}`); a preview answer is followed by
  raw BGRA. Requests: hello, time, configure/close a channel, load (onto
  one of the given players; a key says what's loaded, so a reconnecting
  operator finds it), play (at a node time, cutting other players off on
  the same frame), fade/stop/hold/resume/unload, status (with each
  channel's events after a sequence number), probe, preview.
- **Node** (`node.rs`): channels are `Output`s (window clock now,
  DeckLink later). A housekeeping thread drains output events into
  per-channel logs every 20 ms, so a node looks after itself with nobody
  connected. Probed clips and their audio are cached per file version
  (size and modification time).
- **Clock** (`clock.rs`): the operator pings each node (every 2 s) and
  keeps the estimate from the ping with the shortest round trip among the
  last 16; its error is at most half that round trip. To start
  something, the session takes the node's last reported frame timing
  (a frame and the node time it's shown), picks the first frame boundary
  `start_delay` frames from now on the node's clock, and sends that time.
  The node turns it into the nearest output frame (`Output::frame_at`).
  Choosing a boundary leaves half a frame of margin either way.
- **Firing together** (`Session::fire_many`, `start_times`): pads fired
  together (a rundown line, or several slots) get one start instant. The
  session picks the boundary on the first output's clock, turns it into
  an operator `Instant`, and maps that instant onto each node's clock
  (`NodeLink::node_time_at`). Each node starts on the frame shown at that
  instant, so genlocked outputs start on the same frame. Two pads on the
  same layer of the same output can't go together.
- **Links** (`link.rs`): a remote link reconnects by itself; each
  reconnection bumps its *generation*, and the session then sets up its
  outputs again (the same config changes nothing on the node) and reads
  back what each player has loaded.
- **Discovery** (`discovery.rs`): `mdns-sd` (pure Rust) advertises and
  browses `_sportstube._tcp`.

## Session (`stv-session`)

A `Session` is the operator's show and what it's doing on its outputs.

- **Show** (`show.rs`): a JSON `*.stvshow` file (`format:
  "sportstube-show"`, `version: 1`) with the house format, keying, audio
  channels, banks of pads, the rundown and the library. Clip paths are
  stored as given and resolved against the show's folder if missing.
  Saved atomically.
- **Outputs:** the show names its outputs, each a channel of a node
  ("This Mac" is a `Node` in the app's process, reached through a
  `LocalLink`). Pads name the output they play on.
- **Layers and players:** on each output, background uses players 0 and
  1, overlay 2 and 3. Firing a pad loads it onto its layer's free player
  and starts it at the next frame boundary `start_delay` frames ahead on
  the node's clock; the other player on the layer is cut off on the same
  frame. Firing the pad that's playing restarts it.
- **Standby** preloads every pad of the next rundown line on its layer's
  free player; **GO** fires the line's pads together (`slot` plus `also`,
  one start instant across outputs and nodes) and moves standby on.
- **Undo/redo** keep snapshots of the show (adapted from Jukebox).
- **Play log** (`log.rs`): `poll` turns output events into JSON-lines
  entries, one file per UTC day, with the start frame and timecode.
- **Media** is behind a trait so tests use synthetic clips
  (`test:FRAMES:TAG`).
- The app calls in through FFI; status uses `try_lock` and reports
  "busy" rather than wait, and previews come straight from each output's
  link (a remote link fetches them on its own connection, only while
  they're being shown).

## C ABI (`stv-ffi`)

Same rules as Sportsball Jukebox: every function is panic-safe and
null-tolerant, reports failures through `StvStatus` and
`stv_last_error_message`, and `stv_abi_check` compares struct sizes at
launch. `include/sportstube.h` is hand-written and checked by
`tests/smoke.c` in CI.

Functions so far: version and build info, `stv_formats`,
`stv_media_probe` and `stv_media_benchmark` (JSON results), and outputs
(`stv_output_open_window`, load, play, hold, resume, fade out, stop,
status as JSON, preview). Loading prepares the clip without holding the
output's lock, so the picture keeps updating.
