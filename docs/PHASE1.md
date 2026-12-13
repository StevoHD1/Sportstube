# SportsTube phase 1 plan: one Mac, one DeckLink 8K Pro

Goal: an operator on one Mac fires ProRes clips from pads and a rundown,
and they play out frame-accurately over SDI (fill-only and fill + key)
with embedded audio, locked to house reference. See [`BRIEF.md`](BRIEF.md)
for the design and decisions.

Each milestone ends green on CI (Linux tests + macOS app build) and
produces a `.dmg` artifact. Milestones marked **Mac** or **card** need a
tester with that hardware; everything else is tested offline on Linux.

## 1.0 Scaffold — done (2026-12-07)

- Rust workspace (`stv-engine`, `stv-backend`, `stv-media`,
  `stv-session`, `stv-control`, `stv-ffi`), toolchain pinned as in
  Jukebox.
- CI, `build-rust-apple.sh`, `make-dmg.sh`, XcodeGen `project.yml`,
  release on `v*` tags: copied from Jukebox and renamed.
- `CLAUDE.md` with the hard rules (real-time safety, frame accuracy, C
  header in step, Swift 5 / macOS 14.2).
- Swift app that launches, shows an empty window and the engine version
  through the C ABI.

**Done when:** a CI-built `.dmg` opens on a Mac (**Mac**).

## 1.1 Formats and the frame engine — done (2026-12-07)

See [`architecture.md`](architecture.md). Built as planned; Hold markers
and a held state replaced audio-style Pause (a frozen frame stays on
screen), and timed starts (`Start::at`) were added for phase 2.


- `VideoFormat`: every format in the brief's list, with exact rational
  rates, size, progressive/interlaced, field order, and timecode
  (including drop-frame for 29.97/59.94).
- Frame timeline: clips placed on a timeline of `u64` frames, with
  markers: Jump, Loop (n times or vamp), Hold (freeze on a frame), Stop,
  Fade to black / fade key out, Start/Stop another player.
  Built and validated on the control side, swapped in whole.
- Output thread model: per output, a fixed set of players and a
  **preallocated frame pool** (a 2160p BGRA frame is ~33 MB, so frames
  are never allocated while playing). Commands in, events out, garbage
  back, as in Jukebox.
- `OfflineOutput` that runs the engine frame by frame in tests.
- Tests: marker behaviour, every format's timing over long runs (no
  drift at 59.94), and an allocation-counting real-time safety test.

## 1.2 Media: probe, decode, pre-roll — built (2026-12-07); benchmark on the Mac mini pending

See [`architecture.md`](architecture.md). Added path prediction to the
engine so pre-roll follows loops and jumps. The decode test is in the app
(Media check) for the tester to run on the Mac mini.


- `stv-media` with a `Decoder` trait:
  - macOS: AVFoundation / VideoToolbox (`AVAssetReader`) through Rust
    bindings (`objc2` crates), outputting BGRA (with alpha for 4444) or
    10-bit 4:2:2.
  - Linux/tests: a synthetic decoder that makes numbered test frames and
    tone, so the whole pipeline is tested without files or a Mac.
- Probe: codec, size, rate, field order, alpha, audio channels and rate.
- Pre-roll buffer per player: decode ahead on a background thread; the
  output thread only takes ready frames. A late frame repeats the
  previous one and is counted.
- Audio: decode, convert to 48 kHz, keep frame-aligned for embedding.
- Benchmark: how many 1080p / 2160p ProRes 422 and 4444 streams this Mac
  decodes in real time (**Mac**).

## 1.3 Outputs: window and DeckLink — window output built (2026-12-07); DeckLink deferred

Done: the program renderer (engine, pre-rolls, top layer with fades,
audio mixing), the window output, and a **Playback test** panel in the
app.

**DeckLink deferred** (decided 2026-12-07): there's no card to test with
yet, so the DeckLink part below moves after 1.6. Until then the window
output is the output, and everything else is built and tested without a
card.


- `VideoOutput` trait. `WindowOutput`: plays to a window on the Mac, for
  testing without a card and as a confidence monitor.
- DeckLink API headers committed under `third_party/decklink-sdk/`
  (see the brief); refresh them from the latest SDK download.
- Measure the Thunderbolt enclosure's real throughput with 2160p
  outputs (**card**); output setup warns past the measured limit.
- `DeckLinkOutput` (macOS, `decklink` build feature): a small C++ shim
  over the DeckLink SDK behind a C interface; the API itself is loaded at
  run time from the installed Desktop Video drivers.
  - Enumerate cards and sub-devices; report driver version, missing
    drivers.
  - Connector profile for the 8K Pro; fill-only and **external keyer**
    fill + key outputs.
  - Scheduled playback against the card clock; late/dropped frame
    reporting.
  - **Genlock:** reference input status (locked / unlocked / missing),
    shown in the UI and logged.
  - Embedded audio (2 to 16 channels), scheduled with the video.
- Idle state per output: black, or clear key (fill black, key black).

**Done when:** (**card**) a 1080p59.94 clip and a 2160p59.94 clip play
to an SDI monitor; a ProRes 4444 clip keys cleanly over a background on a
switcher; reference lock is shown; audio is present on the SDI monitor.

## 1.4 Show, library and session

- Show schema v1 (`*.stvshow`): house format, logical outputs
  (connector or fill + key pair, idle state, backup), banks of pads,
  rundown, library.
- Library with watch folders (copied from Jukebox, video types, probed
  before they're accepted) and thumbnails.
- Pad behaviour: play mode (cut, replace, layer later), loop/vamp, hold
  on last frame or go to idle at the end.
- Rundown with GO and standby. Undo/redo. Play log (JSON lines per UTC
  day, frame-accurate start/stop). Event log.
- Preflight: missing files, wrong size/rate/field order, decode load
  beyond the benchmark, outputs without reference lock.

Progress: part 1 is done — show files (`stv-session`), pads on two
layers (background, overlay; a pad replaces its layer's clip on the same
frame via timed stop + start), rundown with standby preload and GO,
undo/redo, play log, preflight (missing files, wrong format) and a
library, all driven from the app's **Show** tab through the window
output. Still to do: watch folders, thumbnails, decode-load and
reference-lock preflight checks, the event log.

## Render nodes (phase 2, brought forward 2026-12-12) — part 1 built

Decided with the user: render Macs run headless nodes controlled by the
operator app, built now (before DeckLink, watch folders and control) so
everything after is built on it. See [`nodes.md`](nodes.md).

Done:
- `stv-cluster`: the node (`stv-node`, headless, a launchd daemon via
  `install-node.sh`), the protocol, links from the operator app (remote
  and in-process), the clock estimate and frame-timed starts, Bonjour
  discovery, reconnection that finds what nodes have loaded.
- Shows (version 2) name their outputs, each on a node; pads choose an
  output. Start delay per show (6 frames by default).
- Preflight checks clips on each output's node (missing, unfit, size
  differs from the operator's copy, node unreachable).
- App: a monitor per output with its node's state, a Nodes tab, an
  Outputs editor, an output picker on pads. CI packages
  `SportsTube-Node-<version>.zip` and smoke-tests the node.

Still to do: genlock status per card (with DeckLink), copying media to
nodes, failover of an output to a backup node, a password for nodes.

- GO across outputs (done): a rundown line holds several pads (`also`);
  GO fires them at one instant, mapped onto each node's clock, so they
  start on the same frame on every output. Pads on the same layer of the
  same output can't share a line.

## 1.5 Control

- MIDI, OSC (`/stv/…`, own default port) and the phone/tablet remote,
  copied from Jukebox and adapted. Stream Deck via OSC.

## 1.6 The app

- Pad grid with thumbnails and remaining time, library, rundown, output
  setup (card, connectors, keyer, reference), Now Playing per output, a
  preview of each output, and the logs.

## 1.7 Hardware test pass

- `docs/testing-on-mac.md`: step-by-step checks for the tester with an
  8K Pro, SDI monitor, switcher and reference generator. Every milestone
  marked **card** adds its steps here.
- Then tag `v0.1.0`.

## Out of scope for phase 1

Several machines (phase 2), compositing several layers on one output
(phase 3), scaling and frame-rate conversion of clips, non-ProRes codecs
beyond what AVFoundation decodes anyway, and audio interface output.
