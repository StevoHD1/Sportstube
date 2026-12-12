# SportsTube

A high-reliability video playback server for live sports: a native macOS
app that fires clips over SDI through Blackmagic DeckLink cards, including
fill + key, and grows into a controller Mac driving several frame-locked
render nodes. The video counterpart of
[Sportsball Jukebox](https://github.com/StevoHD1/Sportsball-Jukebox).

**Status:** render nodes under way. The operator app plays a show on
named outputs, each on a node: headless Macs running **`stv-node`** (see
[`docs/nodes.md`](docs/nodes.md)), or the operator's own Mac. Starts are
frame-timed across nodes. The **Show** tab has pads on a background and
an overlay layer, a rundown with standby and GO, undo/redo, a play log,
preflight and a library, over ProRes decoding with pre-roll, fades, loops
and embedded audio. There's also a decode test (**Media check**). Next:
watch folders and thumbnails, then MIDI, OSC and the remote. SDI output
through the DeckLink card comes once there's a card to test with.

See [`docs/BRIEF.md`](docs/BRIEF.md) for the brief, architecture, phases
and open questions.

## Building

- Rust core: `cargo test --workspace` (any platform).
- Mac app: on macOS, `brew install xcodegen && cd apple && xcodegen generate`,
  then open `apple/SportsTube.xcodeproj`. CI builds a `.dmg` on every push;
  see [`docs/install.md`](docs/install.md).
