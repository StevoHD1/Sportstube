# Sportstube: project brief

Status: starting brief, rebuilt 2026-12-07 from the outline agreed in the
Sportsball Jukebox session (the original file was lost with that session's
scratchpad). Working name: **Sportstube** (to be confirmed, see Open
questions).

## What it is

A high-reliability **video playback server for live sports**, built as a
native macOS app. It is the video counterpart of
[Sportsball Jukebox](https://github.com/StevoHD1/Sportsball-Jukebox) (the
sound board): an operator fires clips (walk-ups, replays, sponsor stings,
crowd prompts, scoreboard and ribbon content) from a pad grid, a rundown,
MIDI, OSC, a Stream Deck or a phone, and they play out over **SDI through
Blackmagic DeckLink cards**, including **fill + key** for graphics with
transparency.

It starts as one Mac with one DeckLink card and grows into a **controller
Mac driving several render nodes**, each with its own DeckLink outputs,
started frame-accurately together.

## Goals, in priority order

Same order as Sportsball Jukebox, with video in place of audio:

1. **Reliability.** Output never drops a frame, freezes or goes black
   unexpectedly during a game. A UI hang, a slow disk, a bad file or a
   lost network link must not affect what is already on air. An output
   that has nothing to play shows a defined idle state (black, a holding
   slide, or clear key), never a frozen last frame by accident.
2. **Frame accuracy.** Clips start on the frame they were scheduled for.
   Loops, jumps and holds happen on the exact frame. Several outputs, and
   later several machines, start on the same frame.
3. **Native feel.** A real macOS app (SwiftUI + AppKit) that behaves like
   one.
4. **Portability of the core.** The core stays plain Rust with no platform
   dependencies, as in Sportsball Jukebox, so it is tested on Linux CI.

## Reuse from Sportsball Jukebox

Sportsball Jukebox is a Rust workspace (`sbj-engine`, `sbj-backend`,
`sbj-media`, `sbj-session`, `sbj-control`, `sbj-ffi`) with a Swift app on
top through a hand-written C ABI, and CI that lints and tests on Linux and
builds, packages and releases a universal `.dmg` on macOS. The structure
carries over directly; the code carries over selectively.

| From Sportsball Jukebox | Reuse in Sportstube |
|---|---|
| **Control**: MIDI listener (`midir`), OSC over UDP (`rosc`), the phone/tablet remote (HTTP server, PIN, QR, single-page UI) in `sbj-control` | Copy and adapt. Today they produce `sbj_session::ControlMessage`; here they produce Sportstube's own message type. Same rules: control threads go straight to the engine, never wait for the UI; a `0` first argument is a release and is ignored; PIN throttling as is. OSC prefix `/stv/…`, default port distinct from both QLab (53000) and Jukebox (53100). |
| **Show model**: versioned JSON show file, banks of pads, logical outputs with preferred + backup device, rundown with GO/standby, undo/redo, Save With Media, preflight | Same design, new schema (`*.stvshow`). Pads route to **logical outputs** ("Main board", "Ribbon", "Concourse"), never to a device or a machine, so a show moves between venues and failover is a property of the output. |
| **Watch folders** (`sbj-session/src/watch.rs`): settle detection, de-duplication, cloud-file download, subfolders | Copy; change the type list to video (`mov`, `mp4`, `m4v`, `mxf` later) and add a "probe" step (codec, size, frame rate, alpha) before a file is accepted. Replays exported during the game land in a watch folder and appear in the library. |
| **Logs**: JSON-lines play log per UTC day (licensing/sponsor reports), event log, diagnostics | Copy; entries gain output, machine and frame-accurate start/stop times. Sponsor reporting matters even more for video. |
| **Audio engine** (`sbj-engine`, `sbj-media`) | Two uses. (1) Clips with audio: decode the clip's audio and play it either **embedded in the SDI signal** (DeckLink scheduled audio, locked to the video clock) or to an audio interface through the existing engine. (2) Its design is the template for the video engine: control thread / real-time thread split, lock-free command and event queues, garbage queue, immutable timelines swapped whole, marker actions (Jump, Loop, Pause, Stop, Fade, Start/Stop another player), offline-render tests across block sizes, and the allocation-counting real-time safety test. Positions become **`u64` video frames** instead of sample frames. |
| **CI and release** (`.github/workflows/ci.yml`, `scripts/build-rust-apple.sh`, `scripts/make-dmg.sh`, `apple/project.yml` with XcodeGen, `docs/releasing.md`) | Copy and rename. Linux job: fmt, clippy `-D warnings`, tests, C smoke test against the header. macOS job (free because the repo is public): tests, universal Rust static lib, XcodeGen, ad-hoc signed universal app, `.dmg` artifact on every run, GitHub Release on `v*` tags. Signing/notarization steps as documented there, once there is a Developer account. |
| **Project rules** (`CLAUDE.md`) | Same hard rules: real-time safety, frame accuracy with tests, hand-written C header kept in step with `sbj_abi_check`-style struct-size checks, Swift kept conservative (Swift 5, macOS 14.2 APIs) because it only compiles on macOS CI. |

**How to share code:** in phases 1–3, copy the pieces above into this
repo (noting in each commit where they came from) rather than depending on
Jukebox crates, which are tied to its audio `Session`. In phase 4, pull
what both apps then share (control transports, show/rundown primitives,
logs, watch folders) into a common crate or repo that both depend on.

## Architecture

```
┌──────────────────────────────────────────────────────────────┐
│ macOS app — Swift (SwiftUI + AppKit)              apple/     │
│  pad grid, rundown, library, previews, output setup          │
└───────────────▲──────────────────────────────────────────────┘
                │ C ABI (stv-ffi, include/sportstube.h)
┌───────────────┴──────────────────────────────────────────────┐
│ stv-session: show, pads, rundown, outputs, logs, watch       │
│ stv-control: MIDI · OSC · phone remote                       │
│ stv-cluster (phase 2): controller ⇄ render nodes, clock      │
└───────────────▲──────────────────────────────────────────────┘
                │
┌───────────────┴──────────────────────────────────────────────┐
│ stv-engine (Rust, platform-independent)                      │
│  frame timeline, layers, marker actions, scheduling          │
│  Controller ──commands──▶ Output thread (one per output)     │
│             ◀──events───                                     │
└───────────────▲──────────────────────────────────────────────┘
                │ "give me frame N" / frame-completed callbacks
┌───────────────┴──────────────────────────────────────────────┐
│ stv-backend                                                  │
│  trait VideoOutput · OfflineOutput (tests, CI)               │
│  DeckLinkOutput (macOS, C++ shim over the DeckLink SDK)      │
│  WindowOutput (preview / no-hardware testing)                │
│ stv-media: decode (AVFoundation / VideoToolbox), probe       │
└──────────────────────────────────────────────────────────────┘
```

### Controller Mac and render nodes

- **Phase 1:** one Mac is both controller and renderer.
- **Phase 2:** a **controller** Mac runs the UI, show, control inputs and
  logs. **Render nodes** (headless Macs, each with one or more DeckLink
  cards) own their outputs. The same app runs in either role.
- The controller sends **intents with a start time** ("output Ribbon:
  play clip X from frame 0 at shared-clock frame T"), never frames.
  Media is copied to each node ahead of time (show sync), and each node
  decodes locally.
- A node keeps playing what it was told if the controller or network
  goes away. Its outputs fall back to their idle state only at the end of
  what was scheduled. Losing a node is reported, not fatal.

### Fill + key over SDI

- Each **logical output** maps to either a single SDI output (fill only)
  or a **fill + key pair** on one DeckLink card, using the card's
  **external keyer** (fill on one SDI connector, key on its partner),
  feeding a production switcher's downstream keyer.
- Clips with transparency are **ProRes 4444** (with alpha). Others are
  ProRes 422 / H.264 / HEVC; for them the key is full white (opaque) or
  the output is fill-only.
- Frame formats: BGRA for keyed outputs, 10-bit YUV 4:2:2 for fill-only
  outputs where possible. Colour handling (Rec. 709, legal/full range)
  must be explicit and tested, so keys don't fringe and blacks match.

### The video pipeline

- Decoding runs on background threads into a **pre-roll buffer** of
  ready frames per layer (hardware ProRes decode on Apple silicon Pro/Max/
  Ultra chips; otherwise VideoToolbox/software). The output thread never
  decodes, allocates, locks or does I/O, which is the same rule as the
  audio thread in Jukebox.
- DeckLink **scheduled playback**: frames are scheduled a few frames
  ahead against the card's hardware clock; the frame-completed callback
  reports late and dropped frames, which go to the event log.
- If a decoder falls behind, the output repeats the last frame and counts
  it; it never blocks. Preflight warns about clips the machine can't
  decode in real time.
- Frame rate: an output runs at one format (e.g. 1080p59.94). A clip at a
  different rate is converted when loaded or flagged in preflight;
  phase 1 may simply require matching rates.

### Sync across outputs and machines

- **Genlock:** every DeckLink card on every node locks to the same
  reference signal (blackburst or tri-level), so all outputs' frames are
  **aligned in phase** and none drift.
- **Shared clock:** controller and nodes agree on a timeline (PTP or a
  controller-run time protocol over the LAN), accurate to well under half
  a frame (about 8 ms at 59.94). With genlock, a shared-clock time maps to
  one specific frame on every card.
- **Timed, pre-rolled starts:** GO is sent as "start at frame T", with T
  a few frames in the future (configurable latency, e.g. 4–6 frames).
  Each node pre-rolls the clip (first frames decoded and scheduled) and
  starts it on frame T. That gives frame-locked starts across machines,
  at the cost of a small, fixed delay after GO.
- Without genlock, the same scheme still starts outputs within about a
  frame of each other, but they slowly drift; the UI should say which
  mode is active.

### Graphics layers (phase 3)

Each output becomes a small compositor: background clip, one or more
keyed graphics/clip layers, and a "clear key" layer, composited on the
GPU (Metal) before output. Templates with live text (score, player name,
sponsor) come later and are out of scope for phases 1–3.

## Phases

1. **One Mac, one DeckLink card.** Repo, CI and release setup copied from
   Jukebox. Frame engine with offline tests. Library with watch folders
   and probing. Pads and rundown firing clips to logical outputs. DeckLink
   output (fill and fill + key), with a window output when there is no
   card. Embedded SDI audio. MIDI/OSC/remote. Play log. Preflight.
2. **Render nodes.** Controller/node roles, discovery, show and media
   sync to nodes, shared clock, genlock status per card, timed pre-rolled
   starts, node health in the UI, node failover between logical outputs.
3. **Graphics layers.** Per-output compositing, layered pads, clear and
   take-out actions, preview/program monitors in the UI.
4. **Shared control surface with Sportsball Jukebox.** One phone remote,
   Stream Deck layout and OSC namespace that can fire sound and video
   (e.g. a walk-up pad that fires both), shared show/rundown primitives
   and logs, extracted into a common crate.

## Constraints and risks

- **DeckLink SDK.** A free download from Blackmagic (registration form),
  in C++ with a COM-style API. Its licence must be checked before
  committing any of it; until then, assume it **can't be stored in the
  repo**. Plan: a thin C++ shim behind a C interface, built only when the
  SDK is present, behind a Cargo feature / build flag. Without it the app
  still builds and runs with the window output, so CI stays green. Getting
  the SDK into CI (downloading it during the build, or a private artifact)
  is a separate decision once the licence is clear.
- **Desktop Video drivers** must be installed on every Mac that outputs
  SDI; the app should detect and report a missing or mismatched driver.
- **Hardware testing** can't be done in CI. The tester needs a Mac with a
  DeckLink card and an SDI monitor or switcher (for fill + key, a switcher
  or a keyer). For several machines, a genlock reference generator. Every
  hardware feature ships with a short test script in
  `docs/testing-on-mac.md`, as in Jukebox.
- **Decode headroom.** Several simultaneous 1080p/2160p ProRes 4444
  streams per Mac need a Pro/Max/Ultra chip; the target machine sets how
  many layers are realistic.
- **Swift only builds on macOS CI**, as in Jukebox.

## Open questions (answers shape the phase 1 plan)

1. **Video formats:** which resolution(s) and frame rate(s)? (1080p59.94,
   1080p50, 1080i, 2160p?) Do LED boards or ribbons need unusual sizes?
2. **DeckLink models** owned or planned (e.g. DeckLink 8K Pro, Duo 2,
   Quad 2, Mini Monitor 4K)? This decides how many outputs and fill + key
   pairs each machine has, and whether each card has a reference input.
3. **Genlock:** is a house reference available at the venues?
4. **Product name:** keep **Sportstube**, or something else?
5. **Target Macs:** which models (chip) will render?
6. **Audio:** embedded SDI audio only, an audio interface, or both?
7. **Media sources:** mostly pre-made ProRes, or also replay exports
   (H.264/HEVC) arriving in watch folders mid-game?
