# SportsTube: project brief

Status: brief rebuilt 2026-12-07 from the outline agreed in the
Sportsball Jukebox session; decisions recorded 2026-12-07 (see
[Decisions](#decisions)). Phase 1 plan: [`PHASE1.md`](PHASE1.md).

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

| From Sportsball Jukebox | Reuse in SportsTube |
|---|---|
| **Control**: MIDI listener (`midir`), OSC over UDP (`rosc`), the phone/tablet remote (HTTP server, PIN, QR, single-page UI) in `sbj-control` | Copy and adapt. Today they produce `sbj_session::ControlMessage`; here they produce SportsTube's own message type. Same rules: control threads go straight to the engine, never wait for the UI; a `0` first argument is a release and is ignored; PIN throttling as is. OSC prefix `/stv/…`, default port distinct from both QLab (53000) and Jukebox (53100). |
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
- **Phase 2:** **every render Mac runs a headless node** (`stv-node`,
  decided 2026-12-12) that owns its outputs. The **operator app** runs
  the UI, show, control inputs and logs, on its own Mac or one of the
  render Macs, and can also play outputs itself ("This Mac").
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

- Media is **local files on each Mac**, mostly ProRes (422 family, and
  4444 for alpha).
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
- Formats: one **house format** per show, used by every output (see
  Decisions). A clip whose size or rate doesn't match is flagged by
  preflight; scaling and rate conversion come later.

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

## Decisions

Answers given 2026-12-07:

| Question | Decision |
|---|---|
| Video formats | The standard SDI formats: **720p, 1080i, 1080p, 2160p** at their standard rates (see below). |
| DeckLink model | **DeckLink 8K Pro** (four bidirectional 12G-SDI connectors and a reference input). |
| Genlock | **Available.** Frame-locked multi-machine output is the normal mode, not an option. |
| Product name | **SportsTube** for now. Code prefix `stv`, show files `*.stvshow`. |
| Which Macs render | **All of them.** The controller also renders (see "Controller Mac and render nodes"). |
| Audio | **SDI embedded** only. No audio interface output in phase 1. |
| Media | **Local files**, mostly **ProRes**. |
| Platform (2026-12-12) | **Stay on the Mac.** Hardware ProRes decoding on Apple silicon makes ProRes 4444 with alpha cheap; outputs scale by adding Macs, not by bigger machines. No hardware bought yet: buy one node first and measure. |
| Nodes (2026-12-12) | **Headless render nodes, controlled by the operator app**, brought forward ahead of DeckLink, watch folders and control. Each render Mac runs `stv-node` (no UI, a launchd daemon); the operator app holds the show. See [`nodes.md`](nodes.md). |

### What that means for the design

- **Format list (phase 1):**
  - 720p 50, 59.94, 60
  - 1080i 50, 59.94, 60
  - 1080p 23.98, 24, 25, 29.97, 30, 50, 59.94, 60
  - 2160p 23.98, 24, 25, 29.97, 30, 50, 59.94, 60 (single-link 12G-SDI)

  Rates are stored as exact fractions (59.94 = 60000/1001), never floats.
  Interlaced formats run the engine in **frames** (one frame = two
  fields); clips cut and loop on frame boundaries, and field order is
  checked by preflight.
- **One house format per show**, shared by every output on every
  machine. Genlocked outputs of mixed rates are possible but not needed
  yet, and one format keeps preflight and sync simple.
- **Outputs per card:** the 8K Pro's four connectors give **four
  fill-only outputs, or two fill + key pairs, or one pair plus two
  fill-only outputs**. The card's connector mapping is part of each
  machine's output setup. Whether the 8K Pro's keyer supports external
  fill + key at 2160p must be confirmed on the hardware early in phase 1.
- **Mac mini + Thunderbolt PCIe enclosure** on every machine (decided
  2026-12-07). The 8K Pro is a PCIe 3.0 x8 card; in an enclosure it runs
  over Thunderbolt's PCIe link, and that link, not the card, sets how
  much 2160p a machine can output. Estimated per output at 59.94/60
  (half at 25/29.97):

  | Output | Frame format | Bandwidth |
  |---|---|---|
  | 2160p fill + key pair | BGRA (one stream; the card makes fill and key) | ~16 Gbit/s |
  | 2160p fill only | 10-bit YUV 4:2:2 | ~10.6 Gbit/s |
  | 1080p fill + key pair | BGRA | ~4 Gbit/s |
  | 1080p fill only | 10-bit YUV 4:2:2 | ~2.7 Gbit/s |

  A Thunderbolt 3/4 enclosure carries roughly 22–25 Gbit/s of PCIe data
  (one 2160p59.94 keyed pair, or two fill-only outputs). The chosen
  **M4 Pro + Thunderbolt 5 enclosure** about doubles that (see below).
  All four connectors are fine at 1080p and 720p. Output setup should warn when a configuration exceeds the
  link, and the real numbers are measured on the tester's enclosure in
  milestone 1.3.
- **ProRes decode** load on a Mac mini is measured by the milestone 1.2
  benchmark; it, with the link above, sets the per-machine limits that
  preflight enforces.
- **Audio** is decoded from each clip, converted to 48 kHz and embedded
  in the SDI output through DeckLink's scheduled audio, on the same clock
  as the video. Channel count per output: 2 by default, up to 16.
  `sbj-engine` is not used for output in phase 1; its design is still the
  template.
- **Media sync** across machines (phase 2) means *checking* each node has
  the same files (path, size, hash), not copying them. Copying can be
  added later.

- **DeckLink SDK:** the SDK download is free, and its API headers and
  dispatch source carry Blackmagic's permissive licence, which allows
  copying and distributing them with the notice kept. They are committed
  under `third_party/decklink-sdk/` (only the macOS `include` files, with
  the SDK version noted), so CI builds DeckLink support into every
  `.dmg`. The DeckLink framework itself is loaded at run time from the
  Desktop Video drivers installed on the Mac.

- **Render Macs: Mac mini with M4 Pro, Thunderbolt 5 enclosure**
  (decided 2026-12-07). The Thunderbolt 5 PCIe link (about twice
  Thunderbolt 3/4) should carry two 2160p59.94 fill + key pairs, or one
  pair plus two fill-only outputs, per machine; the card's own PCIe 3.0 x8
  interface is then the next limit. To be measured in milestone 1.3.

## Open questions

None at the moment.
