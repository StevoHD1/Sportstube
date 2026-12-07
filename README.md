# SportsTube

A high-reliability video playback server for live sports: a native macOS
app that fires clips over SDI through Blackmagic DeckLink cards, including
fill + key, and grows into a controller Mac driving several frame-locked
render nodes. The video counterpart of
[Sportsball Jukebox](https://github.com/StevoHD1/Sportsball-Jukebox).

**Status:** milestone 1.4 under way. The **Show** tab plays a show in a
window: pads on a background and an overlay layer (a pad replaces what's
playing on its layer on the same frame), a rundown with standby and GO,
undo/redo, a play log, preflight and a library, over ProRes decoding with
pre-roll, fades, loops and embedded-audio mixing. There's also a decode
test (**Media check**). Next: watch folders and thumbnails, then MIDI,
OSC and the remote. SDI output through the DeckLink card comes once
there's a card to test with.

See [`docs/BRIEF.md`](docs/BRIEF.md) for the brief, architecture, phases
and open questions.

## Building

- Rust core: `cargo test --workspace` (any platform).
- Mac app: on macOS, `brew install xcodegen && cd apple && xcodegen generate`,
  then open `apple/SportsTube.xcodeproj`. CI builds a `.dmg` on every push;
  see [`docs/install.md`](docs/install.md).
